//! Services and events between plugins (Stage 13c D7).
//!
//! - `ed:provide(name, {fn, ...})` publishes a frozen table of wrappers
//!   under `name` (one provider per name); `ed:service(name)` returns it,
//!   or nil. Calling a wrapper runs the provider's function **as the
//!   provider** (its grants), with the caller's `ed`.
//! - Because the provider acts, nothing of the caller's runs inside it:
//!   arguments and results are copied (strings, numbers, booleans, tables
//!   deep and without metatables, and the editor's handles: views,
//!   buffers, panels); a function anywhere in them is refused. No table is
//!   shared either way.
//! - An unload withdraws the plugin's services; a wrapper kept past that
//!   raises.
//! - `ed:emit(name, data)` sends `{kind = "plugin", name = "<plugin>:<name>",
//!   from, data}` to hooks on `ed:on("plugin", {name = ...}, fn)`, at the
//!   end of the operation. `data` goes through the JSON value model.
//!
//! The editor's service registry (ADR-019) is the source of truth for
//! names: `ed:provide` also registers the service there, behind a
//! [`LuauServiceBridge`], so WASM plugins and the core can call it; and
//! `ed:service` gives, for a service of another runtime or of the core,
//! a frozen table of the same shape whose functions call it through
//! [`Editor::call_service`] (as the calling plugin, under its grants).
//! Between Luau plugins the copying wrappers above stay as they were.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use flash_core::service::{
    MAX_SERVICE_DEPTH, MethodSchema, Name, RegisterError, ServiceDescriptor, ServiceError,
    ServiceHandler, ServiceOutcome, ServiceValue, ValueType,
};
use flash_core::{Editor, Owner};
use mlua::{AnyUserData, Function, Lua, MultiValue, RegistryKey, Table, UserDataMethods, Value};

use crate::boundary::{Buffer, Panel, View, shared_of};

/// Services at once, at most.
pub const MAX_SERVICES: usize = 256;
/// How deep a copied argument or result may be.
const MAX_DEPTH: usize = 32;

fn err(m: impl Into<String>) -> mlua::Error {
    mlua::Error::runtime(m.into())
}

/// A service published: its provider, its frozen table of wrappers, and
/// its bridge in the editor's registry, if it has one.
struct Published {
    owner: Owner,
    table: RegistryKey,
    bridge: Option<u64>,
}

/// The services published, by name.
#[derive(Default)]
pub(crate) struct Services {
    by_name: HashMap<String, Published>,
}

impl Services {
    /// The provider's services go (the editor's registry drops its own
    /// entries when the owner is removed).
    pub(crate) fn drop_owner(&mut self, owner: Owner) {
        self.by_name.retain(|_, p| {
            if p.owner == owner {
                forget_bridge(p.bridge);
            }
            p.owner != owner
        });
    }

    fn provides(&self, name: &str, owner: Owner) -> bool {
        self.by_name.get(name).is_some_and(|p| p.owner == owner)
    }
}

/// A Luau service's functions, for its bridge: the VM (weakly) and a
/// table of the provider's own functions by method.
struct Bridged {
    lua: mlua::WeakLua,
    functions: RegistryKey,
}

thread_local! {
    /// The bridges' functions by bridge ID: the registry's handlers are
    /// `Send + Sync`, a VM is neither, so a handler holds only its ID.
    static BRIDGED: RefCell<HashMap<u64, Bridged>> = RefCell::new(HashMap::new());
}

static NEXT_BRIDGE: AtomicU64 = AtomicU64::new(1);

fn forget_bridge(id: Option<u64>) {
    if let Some(id) = id {
        // Taken out first: a registry key dropped inside the borrow could
        // run nothing, but keep the borrow short anyway.
        let gone = BRIDGED.with(|b| b.borrow_mut().remove(&id));
        drop(gone);
    }
}

/// A Luau `ed:provide` service in the editor's registry (ADR-019): it
/// runs the provider's function as the provider, in a boundary entry of
/// its own, with the arguments and result converted to and from
/// [`ServiceValue`]s.
pub(crate) struct LuauServiceBridge {
    id: u64,
    name: String,
    owner: Owner,
}

impl ServiceHandler for LuauServiceBridge {
    fn invoke(
        &self,
        editor: &mut Editor,
        _caller: Owner,
        method: &str,
        args: ServiceValue,
    ) -> Result<ServiceOutcome, ServiceError> {
        let withdrawn = || ServiceError::ProviderWithdrawn(Name::from(self.name.as_str()));
        let (lua, f) = BRIDGED
            .with(|b| {
                let b = b.borrow();
                let bridged = b.get(&self.id)?;
                let lua = bridged.lua.try_upgrade()?;
                let functions: Table = lua.registry_value(&bridged.functions).ok()?;
                let f: Function = functions.raw_get(method).ok()?;
                Some((lua, f))
            })
            .ok_or_else(withdrawn)?;
        let shared = shared_of(&lua).map_err(|e| ServiceError::Runtime(e.to_string()))?;
        if !shared.services.borrow().provides(&self.name, self.owner) {
            return Err(withdrawn());
        }
        let args = match args {
            ServiceValue::List(items) => items,
            ServiceValue::Null => Vec::new(),
            other => vec![other],
        };
        let due = Instant::now() + shared.limits().command_budget;
        // Its effects go to the caller, not to the next Luau entry's.
        let outer_fx = shared.fx_take();
        let before = crate::boundary::seen(editor);
        let out = RefCell::new(None);
        let entered = crate::boundary::enter(&lua, &shared, self.owner, due, editor, |h| {
            let mut values = h.borrow_scoped::<Editor, _>(|ed| {
                args.iter()
                    .map(|v| from_service(&lua, ed, v))
                    .collect::<mlua::Result<MultiValue>>()
            })??;
            values.push_front(Value::UserData(h));
            *out.borrow_mut() = Some(f.call::<MultiValue>(values)?);
            Ok(())
        });
        let fx = shared.fx_replace(outer_fx);
        editor.note_service_effects(fx.or(crate::boundary::changed(editor, before)));
        if let Err(e) = entered {
            return Err(ServiceError::Runtime(format!("{}: {e}", self.name)));
        }
        let results = out.into_inner().unwrap_or_default();
        let mut values: Vec<ServiceValue> = results
            .iter()
            .map(|v| to_service(v, 0))
            .collect::<mlua::Result<_>>()
            .map_err(|e| ServiceError::Runtime(format!("{}: {e}", self.name)))?;
        Ok(ServiceOutcome::Ready(match values.len() {
            0 => ServiceValue::Null,
            1 => values.pop().unwrap_or(ServiceValue::Null),
            _ => ServiceValue::List(values),
        }))
    }
}

/// A Luau value as a [`ServiceValue`]: whole numbers are integers,
/// strings that are not UTF-8 bytes, a table with keys 1..n (or none) a
/// list and one with string keys a map; views, buffers and panels cross
/// as handles. Functions and the editor handle do not cross.
pub(crate) fn to_service(v: &Value, depth: usize) -> mlua::Result<ServiceValue> {
    if depth >= MAX_SERVICE_DEPTH {
        return Err(err(format!(
            "service: a value deeper than {MAX_SERVICE_DEPTH} (or a cycle)"
        )));
    }
    Ok(match v {
        Value::Nil => ServiceValue::Null,
        Value::Boolean(b) => ServiceValue::Bool(*b),
        Value::Integer(i) => ServiceValue::Int(*i),
        Value::Number(n) => {
            // Exactly representable whole numbers in i64's range.
            if n.fract() == 0.0 && n.abs() < 9.2e18 {
                ServiceValue::Int(*n as i64)
            } else {
                ServiceValue::Float(*n)
            }
        }
        Value::String(s) => match s.to_str() {
            Ok(text) => ServiceValue::str(&text),
            Err(_) => ServiceValue::Bytes(s.as_bytes().to_vec()),
        },
        Value::Table(t) => {
            let len = t.raw_len();
            let mut count = 0usize;
            let mut strings = true;
            for pair in t.pairs::<Value, Value>() {
                let (k, _) = pair?;
                count += 1;
                strings &= matches!(k, Value::String(_));
            }
            if count == len {
                let mut items = Vec::with_capacity(len);
                for i in 1..=len {
                    items.push(to_service(&t.raw_get::<Value>(i)?, depth + 1)?);
                }
                ServiceValue::List(items)
            } else if strings {
                let mut map = BTreeMap::new();
                for pair in t.pairs::<mlua::LuaString, Value>() {
                    let (k, v) = pair?;
                    map.insert(Name::from(k.to_str()?.as_ref()), to_service(&v, depth + 1)?);
                }
                ServiceValue::Map(map)
            } else {
                return Err(err(
                    "service: a table is a list (keys 1..n) or a map (string keys)",
                ));
            }
        }
        Value::UserData(u) => {
            if let Ok(view) = u.borrow::<View>() {
                ServiceValue::View(view.0)
            } else if let Ok(buffer) = u.borrow::<Buffer>() {
                ServiceValue::Doc(buffer.0)
            } else if let Ok(panel) = u.borrow::<Panel>() {
                ServiceValue::Panel(panel.0)
            } else {
                return Err(err("service: this handle cannot cross between runtimes"));
            }
        }
        other => {
            return Err(err(format!(
                "service: a {} cannot cross between runtimes",
                other.type_name()
            )));
        }
    })
}

/// A [`ServiceValue`] as a Luau value (revisions are numbers).
pub(crate) fn from_service(lua: &Lua, ed: &Editor, v: &ServiceValue) -> mlua::Result<Value> {
    Ok(match v {
        ServiceValue::Null => Value::Nil,
        ServiceValue::Bool(b) => Value::Boolean(*b),
        ServiceValue::Int(i) => Value::Number(*i as f64),
        ServiceValue::Float(f) => Value::Number(*f),
        ServiceValue::Bytes(b) => Value::String(lua.create_string(b)?),
        ServiceValue::Str(s) => Value::String(lua.create_string(s.as_str())?),
        ServiceValue::List(items) => {
            let t = lua.create_table_with_capacity(items.len(), 0)?;
            for (i, item) in items.iter().enumerate() {
                t.raw_set(i + 1, from_service(lua, ed, item)?)?;
            }
            Value::Table(t)
        }
        ServiceValue::Map(map) => {
            let t = lua.create_table_with_capacity(0, map.len())?;
            for (k, item) in map {
                t.raw_set(k.as_str(), from_service(lua, ed, item)?)?;
            }
            Value::Table(t)
        }
        ServiceValue::View(view) => Value::UserData(crate::boundary::view_object(lua, ed, *view)?),
        ServiceValue::Doc(doc) => Value::UserData(lua.create_any_userdata(Buffer(*doc))?),
        ServiceValue::Panel(panel) => Value::UserData(lua.create_any_userdata(Panel(*panel))?),
        ServiceValue::Revision(r) => Value::Number(r.get() as f64),
        ServiceValue::Marker(_) => {
            return Err(err("service: a marker cannot cross into Luau"));
        }
    })
}

/// A frozen table calling `desc`'s methods through the editor's registry
/// (`svc.method(ed, ...)`): one value back, or an error raised. An
/// asynchronous method's pending answer is awaited in a task (the task
/// waits on the answer's ticket, as on `ed:fs_read`, and gets what that
/// call would return), and outside one is `{ticket = n}`.
fn proxy(lua: &Lua, desc: &ServiceDescriptor) -> mlua::Result<Table> {
    let out = lua.create_table()?;
    let awaiting = awaiting(lua)?;
    for m in &desc.methods {
        let service = desc.name.clone();
        let major = desc.version.0;
        let method = m.name.clone();
        // `(pending, value)`: the Luau around it yields on a pending one.
        let raw = lua.create_function(move |lua, args: MultiValue| {
            let mut args = args;
            let first = args.pop_front().unwrap_or(Value::Nil);
            let ed = live_editor(lua, &first)?;
            let list = args
                .iter()
                .map(|v| to_service(v, 1))
                .collect::<mlua::Result<Vec<_>>>()?;
            ed.borrow_mut_scoped::<Editor, _>(|e| {
                let result = e.call_service(&service, major, &method, ServiceValue::List(list));
                crate::boundary::noted(lua, e.take_service_effects());
                match result {
                    Ok(ServiceOutcome::Ready(v)) => Ok((false, from_service(lua, e, &v)?)),
                    Ok(ServiceOutcome::Pending(ticket)) => {
                        let shared = shared_of(lua)?;
                        if let Some(task) = shared.current_task.get() {
                            shared.tasks.borrow_mut().wait_on(task, ticket.0)?;
                            return Ok((true, Value::Number(ticket.0 as f64)));
                        }
                        let t = lua.create_table()?;
                        t.raw_set("ticket", ticket.0)?;
                        Ok((false, Value::Table(t)))
                    }
                    Err(e) => Err(err(format!("service {service}.{method}: {e}"))),
                }
            })?
        })?;
        out.raw_set(m.name.as_str(), awaiting.call::<Function>(raw)?)?;
    }
    out.set_readonly(true);
    Ok(out)
}

/// Wraps a proxy's `(pending, value)` function: a pending answer yields
/// the task (a Rust function cannot yield through mlua's safe API).
const AWAIT: &str = r#"local raw = ...
return function(...)
    local pending, v = raw(...)
    if pending then
        return coroutine.yield(v)
    end
    return v
end"#;

/// The function making [`AWAIT`] wrappers, made once per VM.
fn awaiting(lua: &Lua) -> mlua::Result<Function> {
    const KEY: &str = "flash.service_await";
    if let Ok(f) = lua.named_registry_value::<Function>(KEY) {
        return Ok(f);
    }
    let f = lua.load(AWAIT).set_name("=service").into_function()?;
    lua.set_named_registry_value(KEY, f.clone())?;
    Ok(f)
}

/// `ed:provide`'s optional version: a major number, or `{major, minor}`.
fn version_of(v: Option<Value>) -> mlua::Result<(u16, u16)> {
    let part = |v: Value| -> mlua::Result<u16> {
        match v {
            Value::Nil => Ok(0),
            Value::Integer(i) => {
                u16::try_from(i).map_err(|_| err("provide: a version of 0..65535"))
            }
            Value::Number(n) if n.fract() == 0.0 && (0.0..=65535.0).contains(&n) => Ok(n as u16),
            _ => Err(err("provide: a version is a number or {major, minor}")),
        }
    };
    match v {
        None | Some(Value::Nil) => Ok((1, 0)),
        Some(Value::Table(t)) => Ok((part(t.raw_get(1)?)?, part(t.raw_get(2)?)?)),
        Some(n) => Ok((part(n)?, 0)),
    }
}

/// A copy of `v` for the other side of a service call.
fn copy(lua: &Lua, v: Value, depth: usize) -> mlua::Result<Value> {
    if depth > MAX_DEPTH {
        return Err(err(format!(
            "service: a value deeper than {MAX_DEPTH} (or a cycle)"
        )));
    }
    Ok(match v {
        Value::Nil
        | Value::Boolean(_)
        | Value::Integer(_)
        | Value::Number(_)
        | Value::String(_) => v,
        Value::Table(t) => {
            let out = lua.create_table()?;
            for pair in t.pairs::<Value, Value>() {
                let (k, v) = pair?;
                out.raw_set(copy(lua, k, depth + 1)?, copy(lua, v, depth + 1)?)?;
            }
            Value::Table(out)
        }
        Value::UserData(u)
            if u.is::<View>() || u.is::<Buffer>() || u.is::<Panel>() || u.is::<Editor>() =>
        {
            Value::UserData(u)
        }
        other => {
            return Err(err(format!(
                "service: a {} cannot cross between plugins",
                other.type_name()
            )));
        }
    })
}

fn copy_all(lua: &Lua, values: MultiValue) -> mlua::Result<MultiValue> {
    values.into_iter().map(|v| copy(lua, v, 0)).collect()
}

/// The live editor handle behind `ed`: the handle itself, or, for a task
/// handle, the running task's.
fn live_editor(lua: &Lua, ed: &Value) -> mlua::Result<AnyUserData> {
    if let Value::UserData(u) = ed
        && u.is::<Editor>()
    {
        return Ok(u.clone());
    }
    let shared = shared_of(lua)?;
    let id = shared
        .current_task
        .get()
        .ok_or_else(|| err("service: call it with your ed"))?;
    let tasks = shared.tasks.borrow();
    tasks
        .live_handle(id)
        .ok_or_else(|| err("service: call it with your ed"))
}

/// A wrapper running `f` (provider `owner`'s, in service `name`) as the
/// provider, its arguments and results copied.
fn wrapper(lua: &Lua, name: String, owner: Owner, f: Function) -> mlua::Result<Function> {
    let key = lua.create_registry_value(f)?;
    lua.create_function(move |lua, args: MultiValue| {
        let shared = shared_of(lua)?;
        if !shared.services.borrow().provides(&name, owner) {
            return Err(err(format!("service {name:?} was withdrawn")));
        }
        let mut args = args;
        let first = args.pop_front().unwrap_or(Value::Nil);
        let ed = live_editor(lua, &first)?;
        let mut args = copy_all(lua, args)?;
        args.push_front(Value::UserData(ed.clone()));
        let caller = ed.borrow_mut_scoped::<Editor, _>(|e| e.set_acting(owner))?;
        let f: Function = lua.registry_value(&key)?;
        let result = f.call::<MultiValue>(args);
        ed.borrow_mut_scoped::<Editor, _>(|e| e.set_acting(caller))?;
        copy_all(lua, result?)
    })
}

/// `ed:provide`, `ed:service`, `ed:emit`.
pub(crate) fn register(reg: &mut mlua::UserDataRegistry<Editor>) {
    reg.add_method_mut(
        "provide",
        |lua, ed, (name, table, version): (String, Table, Option<Value>)| {
            if name.is_empty() || name.len() > 64 || name.chars().any(char::is_whitespace) {
                return Err(err("provide: a name of 1 to 64 bytes without blanks"));
            }
            let version = version_of(version)?;
            let owner = ed.acting();
            let shared = shared_of(lua)?;
            {
                let services = shared.services.borrow();
                match services.by_name.get(&name) {
                    Some(p) if p.owner != owner => {
                        return Err(err(format!("provide: {name:?} is another plugin's")));
                    }
                    None if services.by_name.len() >= MAX_SERVICES => {
                        return Err(err(format!("provide: at most {MAX_SERVICES} services")));
                    }
                    _ => {}
                }
            }
            let out = lua.create_table()?;
            let functions = lua.create_table()?;
            let mut methods = Vec::new();
            for pair in table.pairs::<String, Value>() {
                let (k, v) = pair?;
                let Value::Function(f) = v else {
                    return Err(err(format!("provide: {k:?} is not a function")));
                };
                functions.raw_set(k.as_str(), f.clone())?;
                methods.push(MethodSchema::new(&k, &[], ValueType::Any).variadic());
                out.raw_set(k, wrapper(lua, name.clone(), owner, f)?)?;
            }
            out.set_readonly(true);
            // In the editor's registry too, for the other runtimes. A name
            // or method the registry refuses (a reserved `core.` name, a
            // control character) stays among Luau plugins, as before; one
            // another runtime's plugin holds is refused.
            let id = NEXT_BRIDGE.fetch_add(1, Ordering::Relaxed);
            let desc = ServiceDescriptor {
                name: Name::from(name.as_str()),
                version,
                owner,
                methods,
            };
            let bridge = Arc::new(LuauServiceBridge {
                id,
                name: name.clone(),
                owner,
            });
            let bridge = match ed.register_service(desc, bridge) {
                Ok(()) => {
                    let functions = lua.create_registry_value(functions)?;
                    BRIDGED.with(|b| {
                        b.borrow_mut().insert(
                            id,
                            Bridged {
                                lua: lua.weak(),
                                functions,
                            },
                        )
                    });
                    Some(id)
                }
                Err(RegisterError::Taken(_)) => {
                    return Err(err(format!("provide: {name:?} is another plugin's")));
                }
                Err(RegisterError::TooMany) => {
                    return Err(err("provide: the editor's services are full"));
                }
                Err(_) => {
                    // An earlier version of it in the registry goes too.
                    ed.withdraw_service(owner, &name);
                    None
                }
            };
            let key = lua.create_registry_value(out)?;
            let old = shared.services.borrow_mut().by_name.insert(
                name,
                Published {
                    owner,
                    table: key,
                    bridge,
                },
            );
            if let Some(old) = old
                && old.bridge != bridge
            {
                forget_bridge(old.bridge);
            }
            Ok(())
        },
    );
    reg.add_method("service", |lua, ed, name: String| {
        let shared = shared_of(lua)?;
        let native = {
            let services = shared.services.borrow();
            match services.by_name.get(&name) {
                Some(p) => Some((p.owner, lua.registry_value::<Value>(&p.table)?)),
                None => None,
            }
        };
        match (native, ed.services().get(&name)) {
            (Some((_, table)), None) => Ok(table),
            (Some((owner, table)), Some(desc)) if desc.owner == owner => Ok(table),
            (_, Some(desc)) => Ok(Value::Table(proxy(lua, desc)?)),
            (None, None) => Ok(Value::Nil),
        }
    });
    reg.add_method_mut("emit", |lua, ed, (name, data): (String, Value)| {
        if name.is_empty() || name.len() > 64 || name.chars().any(char::is_whitespace) {
            return Err(err("emit: a name of 1 to 64 bytes without blanks"));
        }
        let from = ed
            .owner_name(ed.acting())
            .map(str::to_owned)
            .ok_or_else(|| err("emit: no plugin is acting"))?;
        let null = json_null(lua)?;
        let json = crate::libs::to_json(&data, &null, 0)?;
        if !ed.emit_plugin_event(&format!("{from}:{name}"), json) {
            return Err(err(format!(
                "emit: at most {} events in one operation",
                flash_core::MAX_PLUGIN_EVENTS
            )));
        }
        Ok(())
    });
}

/// `json.null`.
pub(crate) fn json_null(lua: &Lua) -> mlua::Result<Table> {
    lua.globals().get::<Table>("json")?.get::<Table>("null")
}
