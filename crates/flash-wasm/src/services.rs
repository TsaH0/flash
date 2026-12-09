//! Typed services across runtimes (ADR-019), ABI v2.1, additive.
//!
//! Four imports reach the editor's service registry:
//!
//! - `service_register(spec_ptr, spec_len) -> i32` publishes a service
//!   the module answers through its `flash_service_invoke` export: `0`, or
//!   `-1` (malformed spec), `-2` (no `flash_service_invoke`), `-3`
//!   (refused: a reserved or taken name, too many).
//! - `service_discover(name_ptr, name_len, out_ptr, out_cap) -> i32`
//!   writes a service's descriptor as JSON: its length, `0` if there is
//!   no such service, or minus the length needed.
//! - `service_list(out_ptr, out_cap) -> i32`: every service's name,
//!   version and provider, the same way.
//! - `service_call(req_ptr, req_len, out_ptr, out_cap) -> i32` calls a
//!   method as the module, under its grants: the reply's length, or minus
//!   the length needed; then a call with `req_len == 0` writes the reply
//!   kept from the call before.
//!
//! Values are JSON: integers are `int`s, other numbers `float`s; tagged
//! objects carry the rest (`{"$bytes": [..]}`, `{"$view": id}`,
//! `{"$doc": id}`, `{"$rev": n}`, `{"$panel": n}`), and a map whose one
//! key is a tag is spelled `{"$map": {..}}`. Markers do not cross. A
//! panel's number is the one its surface's events carry (ADR-020), and a
//! plain integer is taken where a panel is expected.
//!
//! `flash_service_invoke(req_ptr, req_len) -> i64` gets
//! `{"service", "method", "args", "caller"}` and answers, as a render
//! callback does, with a packed `(ptr << 32) | len` buffer holding
//! `{"ok": value}` or `{"err": "why"}`. It runs on the module's own
//! instance, under the command fuel budget; a module already running (a
//! call to itself, directly or around a loop) is refused.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use flash_core::service::{
    MAX_SERVICE_DEPTH, MethodSchema, Name, ServiceDescriptor, ServiceError, ServiceHandler,
    ServiceOutcome, ServiceValue, ValueType,
};
use flash_core::{Capability, DocumentId, Editor, Owner, Revision, ViewId};
use serde_json::{Map, Value as Json, json};
use slotmap::{Key, KeyData};
use wasmi::{Caller, Linker};

use super::{
    Effects, HostInner, PluginStoreData, WasmPlugin, apply_binds_reporting, free_guest, read_str,
    take_returned, write_guest, write_out,
};

/// Largest reply a provider may give.
const MAX_REPLY: usize = 16 << 20;

/// Tags of values JSON has no type for.
const TAGS: [&str; 6] = ["$bytes", "$view", "$doc", "$rev", "$panel", "$map"];

/// A value as JSON (see the module docs). Markers are refused.
pub(crate) fn to_json(v: &ServiceValue) -> Result<Json, String> {
    Ok(match v {
        ServiceValue::Null => Json::Null,
        ServiceValue::Bool(b) => json!(b),
        ServiceValue::Int(i) => json!(i),
        ServiceValue::Float(f) => {
            json!(serde_json::Number::from_f64(*f).ok_or("a float that is not finite")?)
        }
        ServiceValue::Bytes(b) => json!({ "$bytes": b }),
        ServiceValue::Str(s) => json!(s.as_str()),
        ServiceValue::List(items) => {
            Json::Array(items.iter().map(to_json).collect::<Result<_, _>>()?)
        }
        ServiceValue::Map(map) => {
            let mut out = Map::new();
            for (k, item) in map {
                out.insert(k.to_string(), to_json(item)?);
            }
            let tagged = out.len() == 1 && out.keys().all(|k| TAGS.contains(&k.as_str()));
            if tagged {
                json!({ "$map": out })
            } else {
                Json::Object(out)
            }
        }
        ServiceValue::View(view) => json!({ "$view": view.data().as_ffi() }),
        ServiceValue::Doc(doc) => json!({ "$doc": doc.data().as_ffi() }),
        ServiceValue::Revision(r) => json!({ "$rev": r.get() }),
        ServiceValue::Panel(panel) => json!({ "$panel": panel.to_raw() }),
        ServiceValue::Marker(_) => {
            return Err("markers do not cross into WebAssembly".into());
        }
    })
}

/// A value from JSON (see the module docs).
pub(crate) fn from_json(v: &Json, depth: usize) -> Result<ServiceValue, String> {
    if depth >= MAX_SERVICE_DEPTH {
        return Err(format!("a value deeper than {MAX_SERVICE_DEPTH}"));
    }
    Ok(match v {
        Json::Null => ServiceValue::Null,
        Json::Bool(b) => ServiceValue::Bool(*b),
        Json::Number(n) => match n.as_i64() {
            Some(i) => ServiceValue::Int(i),
            None => ServiceValue::Float(n.as_f64().ok_or("a number out of range")?),
        },
        Json::String(s) => ServiceValue::str(s),
        Json::Array(items) => ServiceValue::List(
            items
                .iter()
                .map(|i| from_json(i, depth + 1))
                .collect::<Result<_, _>>()?,
        ),
        Json::Object(map) => {
            let tag = (map.len() == 1)
                .then(|| map.iter().next())
                .flatten()
                .filter(|(k, _)| TAGS.contains(&k.as_str()));
            let id = |v: &Json| v.as_u64().ok_or_else(|| "a handle is a number".to_string());
            match tag {
                Some((k, v)) => match k.as_str() {
                    "$bytes" => ServiceValue::Bytes(
                        serde_json::from_value(v.clone()).map_err(|_| "bytes are 0..=255")?,
                    ),
                    "$view" => ServiceValue::View(ViewId::from(KeyData::from_ffi(id(v)?))),
                    "$doc" => ServiceValue::Doc(DocumentId::from(KeyData::from_ffi(id(v)?))),
                    "$rev" => ServiceValue::Revision(Revision::from_raw(id(v)?)),
                    "$panel" => ServiceValue::Panel(flash_core::PanelId::from_raw(id(v)?)),
                    _ => {
                        let Json::Object(inner) = v else {
                            return Err("$map holds an object".into());
                        };
                        map_of(inner, depth)?
                    }
                },
                None => map_of(map, depth)?,
            }
        }
    })
}

fn map_of(map: &Map<String, Json>, depth: usize) -> Result<ServiceValue, String> {
    let mut out = BTreeMap::new();
    for (k, v) in map {
        out.insert(Name::from(k.as_str()), from_json(v, depth + 1)?);
    }
    Ok(ServiceValue::Map(out))
}

/// A descriptor as JSON, for `service_discover`.
fn descriptor_json(ed: &Editor, d: &ServiceDescriptor) -> Json {
    let methods: Vec<Json> = d
        .methods
        .iter()
        .map(|m| {
            json!({
                "name": m.name.as_str(),
                "params": m.params.iter().map(|t| t.name()).collect::<Vec<_>>(),
                "required": m.required,
                "variadic": m.variadic,
                "returns": m.returns.name(),
                "async": m.is_async,
                "capability": m.capability.as_ref().map(Capability::name),
            })
        })
        .collect();
    json!({
        "name": d.name.as_str(),
        "version": [d.version.0, d.version.1],
        "provider": ed.owner_name(d.owner),
        "methods": methods,
    })
}

#[derive(serde::Deserialize)]
struct SpecMethod {
    name: String,
    #[serde(default)]
    params: Vec<String>,
    #[serde(default)]
    required: Option<usize>,
    #[serde(default)]
    variadic: bool,
    #[serde(default = "any")]
    returns: String,
    #[serde(default, rename = "async")]
    is_async: bool,
    #[serde(default)]
    capability: Option<String>,
}

fn any() -> String {
    "any".into()
}

#[derive(serde::Deserialize)]
struct Spec {
    name: String,
    #[serde(default = "first_version")]
    version: (u16, u16),
    methods: Vec<SpecMethod>,
}

fn first_version() -> (u16, u16) {
    (1, 0)
}

#[derive(serde::Deserialize)]
struct CallRequest {
    service: String,
    #[serde(default = "one")]
    major: u16,
    method: String,
    #[serde(default)]
    args: Json,
}

fn one() -> u16 {
    1
}

/// `spec` as a descriptor for `owner`, or why not.
fn descriptor(spec: Spec, owner: Owner) -> Option<ServiceDescriptor> {
    let mut methods = Vec::with_capacity(spec.methods.len());
    for m in spec.methods {
        let params: Vec<ValueType> = m
            .params
            .iter()
            .map(|p| ValueType::parse(p))
            .collect::<Option<_>>()?;
        let mut schema = MethodSchema::new(&m.name, &params, ValueType::parse(&m.returns)?);
        if let Some(required) = m.required {
            if required > params.len() {
                return None;
            }
            schema = schema.optional_from(required);
        }
        if m.variadic {
            schema = schema.variadic();
        }
        // The module answers at once: nothing it returns is pending.
        let _ = m.is_async;
        if let Some(cap) = m.capability {
            schema = schema.requires(Capability::from_name(&cap)?);
        }
        methods.push(schema);
    }
    Some(ServiceDescriptor {
        name: Name::from(spec.name.as_str()),
        version: spec.version,
        owner,
        methods,
    })
}

type Provider = (Weak<RefCell<WasmPlugin>>, Weak<RefCell<HostInner>>);

thread_local! {
    /// The bridges' modules by bridge ID: the registry's handlers are
    /// `Send + Sync`, a module's instance is neither, so a handler holds
    /// only its ID.
    static PROVIDERS: RefCell<HashMap<u64, Provider>> = RefCell::new(HashMap::new());
}

static NEXT_BRIDGE: AtomicU64 = AtomicU64::new(1);

/// Forgets the bridges of modules gone.
pub(crate) fn prune() {
    PROVIDERS.with(|p| {
        p.borrow_mut()
            .retain(|_, (plugin, _)| plugin.strong_count() > 0)
    });
}

/// A module's service in the editor's registry (ADR-019).
pub(crate) struct WasmServiceBridge {
    id: u64,
    name: String,
}

impl ServiceHandler for WasmServiceBridge {
    fn invoke(
        &self,
        editor: &mut Editor,
        caller: Owner,
        method: &str,
        args: ServiceValue,
    ) -> Result<ServiceOutcome, ServiceError> {
        let withdrawn = || ServiceError::ProviderWithdrawn(Name::from(self.name.as_str()));
        let (plugin_rc, host_rc) = PROVIDERS
            .with(|p| {
                let p = p.borrow();
                let (plugin, host) = p.get(&self.id)?;
                Some((plugin.upgrade()?, host.upgrade()?))
            })
            .ok_or_else(withdrawn)?;
        let request = json!({
            "service": self.name,
            "method": method,
            "args": to_json(&args).map_err(ServiceError::InvalidArg)?,
            "caller": editor.owner_name(caller),
        })
        .to_string();
        let (cell, fuel) = {
            let h = host_rc.borrow();
            (Rc::clone(&h.editor_cell), h.limits.command_fuel)
        };
        let guard = cell
            .enter(editor)
            .map_err(|_| ServiceError::ReentrancyLimit)?;
        let mut plugin = plugin_rc
            .try_borrow_mut()
            .map_err(|_| ServiceError::ReentrancyLimit)?;
        let Some(func) = plugin.service_invoke else {
            return Err(withdrawn());
        };
        let _ = plugin.store.set_fuel(fuel);
        let (ptr, len) = write_guest(&mut plugin, request.as_bytes())
            .map_err(|e| ServiceError::Runtime(e.to_string()))?;
        let res = func.call(&mut plugin.store, (ptr, len));
        free_guest(&mut plugin, ptr, len);
        let reply = match res {
            Ok(packed) => Ok(take_returned(&mut plugin, packed, MAX_REPLY)),
            Err(e) => Err(e.to_string()),
        };
        let owner = plugin.owner;
        let name = plugin.name.clone();
        let data = plugin.store.data_mut();
        let pending = std::mem::take(&mut data.pending_binds);
        let mut fx = std::mem::take(&mut data.effects);
        drop(plugin);
        drop(guard);
        editor.mark_statusline_dirty();
        fx = fx.or(apply_binds_reporting(editor, owner, &name, pending));
        editor.note_service_effects(fx);
        let runtime = |m: String| ServiceError::Runtime(format!("wasm:{name}: {m}"));
        let reply = reply
            .map_err(runtime)?
            .ok_or_else(|| runtime("no reply".into()))?;
        let reply: Json = serde_json::from_slice(&reply).map_err(|e| runtime(e.to_string()))?;
        match (reply.get("ok"), reply.get("err")) {
            (Some(v), None) => from_json(v, 0).map(ServiceOutcome::Ready).map_err(runtime),
            (None, Some(e)) => Err(runtime(e.as_str().unwrap_or("failed").to_owned())),
            _ => Err(runtime("a reply is {\"ok\": ..} or {\"err\": ..}".into())),
        }
    }
}

/// Adds the service imports.
pub(crate) fn register(linker: &mut Linker<PluginStoreData>) -> Result<(), wasmi::Error> {
    linker.func_wrap(
        "flash",
        "service_register",
        |caller: Caller<'_, PluginStoreData>, spec_ptr: i32, spec_len: i32| -> i32 {
            let Some(raw) = read_str(&caller, spec_ptr, spec_len) else {
                return -1;
            };
            let Ok(spec) = serde_json::from_str::<Spec>(&raw) else {
                return -1;
            };
            if caller
                .get_export("flash_service_invoke")
                .and_then(|e| e.into_func())
                .is_none()
            {
                return -2;
            }
            let data = caller.data();
            let owner = data.owner;
            let Some(desc) = descriptor(spec, owner) else {
                return -1;
            };
            let id = NEXT_BRIDGE.fetch_add(1, Ordering::Relaxed);
            let name = desc.name.to_string();
            let bridge = Arc::new(WasmServiceBridge {
                id,
                name: name.clone(),
            });
            let provider = (data.self_weak.clone(), data.host_weak.clone());
            let cell = Rc::clone(&data.editor_cell);
            let registered = cell.with_editor(|ed| ed.register_service(desc, bridge));
            match registered {
                Some(Ok(())) => {
                    prune();
                    PROVIDERS.with(|p| p.borrow_mut().insert(id, provider));
                    0
                }
                _ => -3,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "service_discover",
        |mut caller: Caller<'_, PluginStoreData>,
         name_ptr: i32,
         name_len: i32,
         out_ptr: i32,
         out_cap: i32|
         -> i32 {
            let Some(name) = read_str(&caller, name_ptr, name_len) else {
                return -1;
            };
            let cell = Rc::clone(&caller.data().editor_cell);
            let found = cell.with_editor(|ed| {
                ed.services()
                    .get(&name)
                    .map(|d| descriptor_json(ed, d).to_string())
            });
            match found.flatten() {
                Some(text) => write_out(&mut caller, out_ptr, out_cap, text.as_bytes()),
                None => 0,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "service_list",
        |mut caller: Caller<'_, PluginStoreData>, out_ptr: i32, out_cap: i32| -> i32 {
            let cell = Rc::clone(&caller.data().editor_cell);
            let list = cell.with_editor(|ed| {
                let all: Vec<Json> = ed
                    .services()
                    .list()
                    .map(|d| {
                        json!({
                            "name": d.name.as_str(),
                            "version": [d.version.0, d.version.1],
                            "provider": ed.owner_name(d.owner),
                        })
                    })
                    .collect();
                Json::Array(all).to_string()
            });
            match list {
                Some(text) => write_out(&mut caller, out_ptr, out_cap, text.as_bytes()),
                None => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "service_call",
        |mut caller: Caller<'_, PluginStoreData>,
         req_ptr: i32,
         req_len: i32,
         out_ptr: i32,
         out_cap: i32|
         -> i32 {
            // The reply kept from a call whose buffer was too small.
            if req_len == 0 {
                let Some(kept) = caller.data_mut().service_reply.take() else {
                    return -1;
                };
                let n = write_out(&mut caller, out_ptr, out_cap, &kept);
                if n < -1 {
                    caller.data_mut().service_reply = Some(kept);
                }
                return n;
            }
            let Some(raw) = read_str(&caller, req_ptr, req_len) else {
                return -1;
            };
            let reply = match serde_json::from_str::<CallRequest>(&raw) {
                Err(e) => error_reply("invalid-arg", &e.to_string()),
                Ok(req) => match from_json(&req.args, 0) {
                    Err(e) => error_reply("invalid-arg", &e),
                    Ok(args) => {
                        let owner = caller.data().owner;
                        let cell = Rc::clone(&caller.data().editor_cell);
                        let done = cell.with_editor(|ed| {
                            let result = ed.acting_as(owner, |ed| {
                                ed.call_service(&req.service, req.major, &req.method, args)
                            });
                            (result, ed.take_service_effects())
                        });
                        let Some((result, fx)) = done else {
                            return -1;
                        };
                        let data = caller.data_mut();
                        data.effects = data.effects.or(fx).or(Effects {
                            text: true,
                            selection: true,
                            scroll: true,
                            message: true,
                            ..Effects::default()
                        });
                        match result {
                            Ok(ServiceOutcome::Ready(v)) => match to_json(&v) {
                                Ok(v) => json!({ "ok": v }).to_string(),
                                Err(e) => error_reply("runtime", &e),
                            },
                            Ok(ServiceOutcome::Pending(ticket)) => {
                                json!({ "pending": ticket.0 }).to_string()
                            }
                            Err(e) => error_reply(e.kind(), &e.to_string()),
                        }
                    }
                },
            };
            let n = write_out(&mut caller, out_ptr, out_cap, reply.as_bytes());
            if n < -1 {
                caller.data_mut().service_reply = Some(reply.into_bytes());
            }
            n
        },
    )?;
    Ok(())
}

fn error_reply(kind: &str, message: &str) -> String {
    json!({ "err": { "kind": kind, "message": message } }).to_string()
}

#[cfg(test)]
mod tests {
    use crate::{WasmHost, WasmLimits};
    use flash_core::service::{ServiceError, ServiceOutcome, ServiceValue as V};
    use flash_core::{Editor, Text};

    /// Provides `wasm.p` (`answer` is 42, after a call to itself, which
    /// must be refused), and, at init, discovers, lists and calls the
    /// core's `core.buffer`, once into a buffer too small.
    const PROVIDER: &str = r##"
    (module
      (import "flash" "service_register" (func $reg (param i32 i32) (result i32)))
      (import "flash" "service_call" (func $call (param i32 i32 i32 i32) (result i32)))
      (import "flash" "service_discover" (func $disc (param i32 i32 i32 i32) (result i32)))
      (import "flash" "service_list" (func $list (param i32 i32) (result i32)))
      (memory (export "memory") 1)
      (data (i32.const 0) "{\"name\":\"wasm.p\",\"version\":[1,2],\"methods\":[{\"name\":\"answer\",\"params\":[\"int\"],\"returns\":\"int\"}]}")
      (data (i32.const 300) "{\"ok\":42}")
      (data (i32.const 400) "{\"service\":\"wasm.p\",\"method\":\"answer\",\"args\":[1]}")
      (data (i32.const 500) "wasm.p")
      (data (i32.const 510) "nope")
      (data (i32.const 600) "{\"service\":\"core.buffer\",\"method\":\"focused\",\"args\":[]}")
      (func (export "flash_alloc") (param i32) (result i32) (i32.const 4096))
      (func (export "flash_dealloc") (param i32 i32))
      (func (export "flash_init") (result i32)
        (local $n i32)
        (if (i32.ne (call $reg (i32.const 0) (i32.const 96)) (i32.const 0)) (then (return (i32.const 1))))
        ;; Discovered: too small a buffer, then whole; an unknown name is 0.
        (if (i32.ge_s (call $disc (i32.const 500) (i32.const 6) (i32.const 8192) (i32.const 4)) (i32.const 0)) (then (return (i32.const 2))))
        (if (i32.le_s (call $disc (i32.const 500) (i32.const 6) (i32.const 8192) (i32.const 2048)) (i32.const 0)) (then (return (i32.const 3))))
        (if (i32.ne (call $disc (i32.const 510) (i32.const 4) (i32.const 8192) (i32.const 2048)) (i32.const 0)) (then (return (i32.const 4))))
        (if (i32.le_s (call $list (i32.const 8192) (i32.const 2048)) (i32.const 0)) (then (return (i32.const 5))))
        ;; The core's service, its reply first too big for 4 bytes, then kept.
        (local.set $n (call $call (i32.const 600) (i32.const 54) (i32.const 8192) (i32.const 4)))
        (if (i32.ge_s (local.get $n) (i32.const 0)) (then (return (i32.const 6))))
        (if (i32.ne (call $call (i32.const 0) (i32.const 0) (i32.const 8192) (i32.const 2048)) (i32.sub (i32.const 0) (local.get $n)))
          (then (return (i32.const 7))))
        (if (i32.ne (i32.load (i32.const 8192)) (i32.const 0x6b6f227b)) (then (return (i32.const 8))))
        (i32.const 0))
      (func (export "flash_service_invoke") (param i32 i32) (result i64)
        ;; A call to itself is refused while it runs.
        (drop (call $call (i32.const 400) (i32.const 49) (i32.const 8192) (i32.const 2048)))
        (if (i32.ne (i32.load (i32.const 8208)) (i32.const 0x6e656572))
          (then (return (i64.const 0))))
        (i64.const 1288490188809))
    )"##;

    /// Registers a service without `flash_service_invoke`.
    const NO_EXPORT: &str = r##"
    (module
      (import "flash" "service_register" (func $reg (param i32 i32) (result i32)))
      (memory (export "memory") 1)
      (data (i32.const 0) "{\"name\":\"wasm.p\",\"version\":[1,2],\"methods\":[{\"name\":\"answer\",\"params\":[\"int\"],\"returns\":\"int\"}]}")
      (func (export "flash_alloc") (param i32) (result i32) (i32.const 4096))
      (func (export "flash_init") (result i32)
        (if (i32.ne (call $reg (i32.const 0) (i32.const 96)) (i32.const -2)) (then (return (i32.const 1))))
        (i32.const 0))
    )"##;

    #[test]
    fn a_module_provides_a_service_the_editor_calls() {
        let mut ed = Editor::new(40, 10);
        let doc = ed.open(Text::from("abc"), None);
        ed.open_view(doc).unwrap();
        let host = WasmHost::new(WasmLimits::default());
        host.load_bytes(&mut ed, "p", &wat::parse_str(PROVIDER).unwrap(), None)
            .unwrap();
        let desc = ed.services().get("wasm.p").unwrap();
        assert_eq!(desc.version, (1, 2));
        assert_eq!(ed.owner_name(desc.owner), Some("wasm:p"));
        let call = |ed: &mut Editor, major, args| ed.call_service("wasm.p", major, "answer", args);
        assert_eq!(
            call(&mut ed, 1, V::List(vec![V::Int(1)])),
            Ok(ServiceOutcome::Ready(V::Int(42)))
        );
        assert!(matches!(
            call(&mut ed, 1, V::List(vec![V::str("x")])),
            Err(ServiceError::InvalidArg(_))
        ));
        assert!(matches!(
            call(&mut ed, 2, V::List(vec![V::Int(1)])),
            Err(ServiceError::IncompatibleVersion { .. })
        ));
        host.unload(&mut ed, "p").unwrap();
        assert!(matches!(
            call(&mut ed, 1, V::List(vec![V::Int(1)])),
            Err(ServiceError::NotFound(_))
        ));
        assert!(super::PROVIDERS.with(|p| p.borrow().is_empty()));
    }

    #[test]
    fn a_module_without_the_export_provides_nothing() {
        let mut ed = Editor::new(40, 10);
        let host = WasmHost::new(WasmLimits::default());
        host.load_bytes(&mut ed, "q", &wat::parse_str(NO_EXPORT).unwrap(), None)
            .unwrap();
        assert!(ed.services().get("wasm.p").is_none());
    }

    #[test]
    fn values_cross_as_tagged_json_and_back() {
        use super::{from_json, to_json};
        use flash_core::service::Name;
        let map = |pairs: &[(&str, V)]| {
            V::Map(
                pairs
                    .iter()
                    .map(|(k, v)| (Name::from(*k), v.clone()))
                    .collect(),
            )
        };
        let values = [
            V::Null,
            V::Bool(true),
            V::Int(-7),
            V::Float(1.5),
            V::Bytes(vec![0, 255]),
            V::str("é"),
            V::List(vec![V::Int(1), V::Null]),
            map(&[("a", V::Int(1)), ("b", V::str("x"))]),
            map(&[("$doc", V::Int(1))]),
            V::Revision(flash_core::Revision::from_raw(9)),
        ];
        for v in values {
            let json = to_json(&v).unwrap();
            assert_eq!(from_json(&json, 0).unwrap(), v, "{json}");
        }
        let deep = (0..40).fold(serde_json::json!(1), |v, _| serde_json::json!([v]));
        assert!(from_json(&deep, 0).is_err());
    }
}
