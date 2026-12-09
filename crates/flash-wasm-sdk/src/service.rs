//! Typed services across runtimes (ABI v2.1, ADR-019).
//!
//! A plugin may call any service in the editor's registry (the core's
//! `core.buffer`, `core.fs` and `core.proc`, a Luau plugin's
//! `ed:provide`, another module's), as itself and under its own grants,
//! and provide its own:
//!
//! ```ignore
//! use flash_wasm_sdk::service::{self, Method, Spec, Value};
//!
//! #[unsafe(no_mangle)]
//! pub extern "C" fn flash_init() -> i32 {
//!     let spec = Spec::new("my.math", (1, 0))
//!         .method(Method::new("twice", &["int"], "int"));
//!     service::register(&spec).map_or(1, |()| 0)
//! }
//!
//! #[unsafe(no_mangle)]
//! pub extern "C" fn flash_service_invoke(ptr: i32, len: i32) -> i64 {
//!     service::answer(ptr, len, |call| match call.method.as_str() {
//!         "twice" => Ok(Value::Int(2 * call.args[0].as_int().unwrap_or(0))),
//!         m => Err(format!("no method {m}")),
//!     })
//! }
//! ```

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value as Json, json};

#[link(wasm_import_module = "flash")]
unsafe extern "C" {
    #[link_name = "service_register"]
    fn host_service_register(spec_ptr: i32, spec_len: i32) -> i32;
    #[link_name = "service_discover"]
    fn host_service_discover(name_ptr: i32, name_len: i32, out_ptr: i32, out_cap: i32) -> i32;
    #[link_name = "service_list"]
    fn host_service_list(out_ptr: i32, out_cap: i32) -> i32;
    #[link_name = "service_call"]
    fn host_service_call(req_ptr: i32, req_len: i32, out_ptr: i32, out_cap: i32) -> i32;
}

/// A value crossing a service call.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Bytes(Vec<u8>),
    Str(String),
    List(Vec<Value>),
    Map(BTreeMap<String, Value>),
    /// A view's ID.
    View(u64),
    /// A buffer's ID (as `doc_id` elsewhere in the SDK).
    Doc(u64),
    /// A buffer revision (as [`buffer_revision`](crate::buffer_revision)).
    Revision(u64),
    /// A panel's number (`core.ui`'s surfaces, ADR-020).
    Panel(u64),
}

const TAGS: [&str; 6] = ["$bytes", "$view", "$doc", "$rev", "$panel", "$map"];

impl Value {
    pub fn as_int(&self) -> Option<i64> {
        match self {
            Value::Int(i) => Some(*i),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_list(&self) -> Option<&[Value]> {
        match self {
            Value::List(items) => Some(items),
            _ => None,
        }
    }

    /// Its wire form.
    pub fn to_json(&self) -> Json {
        match self {
            Value::Null => Json::Null,
            Value::Bool(b) => json!(b),
            Value::Int(i) => json!(i),
            Value::Float(f) => serde_json::Number::from_f64(*f).map_or(Json::Null, Json::Number),
            Value::Bytes(b) => json!({ "$bytes": b }),
            Value::Str(s) => json!(s),
            Value::List(items) => Json::Array(items.iter().map(Value::to_json).collect()),
            Value::Map(map) => {
                let out: Map<String, Json> =
                    map.iter().map(|(k, v)| (k.clone(), v.to_json())).collect();
                if out.len() == 1 && out.keys().all(|k| TAGS.contains(&k.as_str())) {
                    json!({ "$map": out })
                } else {
                    Json::Object(out)
                }
            }
            Value::View(id) => json!({ "$view": id }),
            Value::Doc(id) => json!({ "$doc": id }),
            Value::Revision(r) => json!({ "$rev": r }),
            Value::Panel(p) => json!({ "$panel": p }),
        }
    }

    /// From its wire form (`None`: malformed).
    pub fn from_json(v: &Json) -> Option<Value> {
        Some(match v {
            Json::Null => Value::Null,
            Json::Bool(b) => Value::Bool(*b),
            Json::Number(n) => match n.as_i64() {
                Some(i) => Value::Int(i),
                None => Value::Float(n.as_f64()?),
            },
            Json::String(s) => Value::Str(s.clone()),
            Json::Array(items) => {
                Value::List(items.iter().map(Value::from_json).collect::<Option<_>>()?)
            }
            Json::Object(map) => {
                let tag = (map.len() == 1)
                    .then(|| map.iter().next())
                    .flatten()
                    .filter(|(k, _)| TAGS.contains(&k.as_str()));
                match tag {
                    Some((k, v)) => match k.as_str() {
                        "$bytes" => Value::Bytes(serde_json::from_value(v.clone()).ok()?),
                        "$view" => Value::View(v.as_u64()?),
                        "$doc" => Value::Doc(v.as_u64()?),
                        "$rev" => Value::Revision(v.as_u64()?),
                        "$panel" => Value::Panel(v.as_u64()?),
                        _ => Value::Map(map_of(v.as_object()?)?),
                    },
                    None => Value::Map(map_of(map)?),
                }
            }
        })
    }
}

fn map_of(map: &Map<String, Json>) -> Option<BTreeMap<String, Value>> {
    map.iter()
        .map(|(k, v)| Some((k.clone(), Value::from_json(v)?)))
        .collect()
}

impl From<&str> for Value {
    fn from(s: &str) -> Value {
        Value::Str(s.to_owned())
    }
}

impl From<String> for Value {
    fn from(s: String) -> Value {
        Value::Str(s)
    }
}

impl From<i64> for Value {
    fn from(i: i64) -> Value {
        Value::Int(i)
    }
}

impl From<bool> for Value {
    fn from(b: bool) -> Value {
        Value::Bool(b)
    }
}

/// One method of a service: its parameters' and result's type names
/// (`any`, `null`, `bool`, `int`, `float`, `number`, `bytes`, `str`,
/// `list`, `map`, `view`, `doc`, `panel`, `marker`, `revision`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Method {
    pub name: String,
    #[serde(default)]
    pub params: Vec<String>,
    /// How many of `params` are required (all, if none is given).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<usize>,
    /// More arguments may follow.
    #[serde(default)]
    pub variadic: bool,
    #[serde(default = "any")]
    pub returns: String,
    /// The grant a caller needs (`"fs.read:~/notes"`), if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capability: Option<String>,
    /// The answer may come later (the core's services only).
    #[serde(default, rename = "async")]
    pub is_async: bool,
}

fn any() -> String {
    "any".into()
}

impl Method {
    pub fn new(name: &str, params: &[&str], returns: &str) -> Method {
        Method {
            name: name.into(),
            params: params.iter().map(|p| (*p).to_owned()).collect(),
            required: None,
            variadic: false,
            returns: returns.into(),
            capability: None,
            is_async: false,
        }
    }

    /// Parameters from the `n`th on may be left out.
    pub fn optional_from(mut self, n: usize) -> Method {
        self.required = Some(n);
        self
    }

    pub fn variadic(mut self) -> Method {
        self.variadic = true;
        self
    }

    /// A caller needs grant `cap` (spelled as in the config).
    pub fn requires(mut self, cap: &str) -> Method {
        self.capability = Some(cap.into());
        self
    }
}

/// A service to [`register`], or one [`discover`] found.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Spec {
    pub name: String,
    /// `(major, minor)`: a caller of major `m` works with any `(m, _)`.
    pub version: (u16, u16),
    pub methods: Vec<Method>,
    /// Its provider's name (from [`discover`] only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
}

impl Spec {
    pub fn new(name: &str, version: (u16, u16)) -> Spec {
        Spec {
            name: name.into(),
            version,
            methods: Vec::new(),
            provider: None,
        }
    }

    pub fn method(mut self, m: Method) -> Spec {
        self.methods.push(m);
        self
    }
}

/// Why [`register`] failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegisterFail {
    /// A malformed spec: a type or grant name unknown.
    Invalid,
    /// The module exports no `flash_service_invoke`.
    NoExport,
    /// The name is reserved (`core.`) or another plugin's, or there are
    /// too many services.
    Refused,
}

/// Publishes `spec`: its calls come to the module's
/// `flash_service_invoke` export (see [`answer`]).
pub fn register(spec: &Spec) -> Result<(), RegisterFail> {
    let Ok(bytes) = serde_json::to_vec(spec) else {
        return Err(RegisterFail::Invalid);
    };
    match unsafe { host_service_register(bytes.as_ptr() as i32, bytes.len() as i32) } {
        0 => Ok(()),
        -2 => Err(RegisterFail::NoExport),
        -3 => Err(RegisterFail::Refused),
        _ => Err(RegisterFail::Invalid),
    }
}

/// Reads what `f` writes, growing the buffer once to the size asked.
fn read_grown(mut f: impl FnMut(*mut u8, i32) -> i32) -> Option<Vec<u8>> {
    let mut buf = vec![0u8; 4096];
    let n = f(buf.as_mut_ptr(), buf.len() as i32);
    if n == 0 {
        return None;
    }
    if n < -1 {
        buf = vec![0u8; n.unsigned_abs() as usize];
        let m = f(buf.as_mut_ptr(), buf.len() as i32);
        if m < 0 {
            return None;
        }
        buf.truncate(m as usize);
    } else if n < 0 {
        return None;
    } else {
        buf.truncate(n as usize);
    }
    Some(buf)
}

/// Service `name`'s descriptor, if there is one.
pub fn discover(name: &str) -> Option<Spec> {
    let bytes = read_grown(|ptr, cap| unsafe {
        host_service_discover(name.as_ptr() as i32, name.len() as i32, ptr as i32, cap)
    })?;
    serde_json::from_slice(&bytes).ok()
}

/// A service's name, version and provider.
#[derive(Debug, Clone, Deserialize)]
pub struct Listed {
    pub name: String,
    pub version: (u16, u16),
    pub provider: Option<String>,
}

/// Every service, by name.
pub fn list() -> Vec<Listed> {
    read_grown(|ptr, cap| unsafe { host_service_list(ptr as i32, cap) })
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// A call's answer.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Ready(Value),
    /// An asynchronous method's answer comes later, with this ticket, to
    /// `flash_on_fs` or `flash_on_run` (the core's `core.fs`, `core.proc`).
    Pending(u64),
}

/// Why a call failed: `kind` is `not-found`, `method-not-found`,
/// `incompatible-version`, `invalid-arg`, `depth-exceeded`,
/// `capability-denied`, `provider-withdrawn`, `reentrancy-limit` or
/// `runtime`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CallError {
    pub kind: String,
    pub message: String,
}

/// Calls `method` of `service` (written against major version `major`)
/// with `args`, as this plugin, under its grants.
pub fn call(service: &str, major: u16, method: &str, args: &[Value]) -> Result<Outcome, CallError> {
    let request = json!({
        "service": service,
        "major": major,
        "method": method,
        "args": Json::Array(args.iter().map(Value::to_json).collect()),
    })
    .to_string();
    let malformed = || CallError {
        kind: "runtime".into(),
        message: "a malformed reply".into(),
    };
    let mut first = true;
    let bytes = read_grown(|ptr, cap| {
        // The retry reads the reply the host kept: no second call.
        let (req, len) = if first {
            (request.as_ptr() as i32, request.len() as i32)
        } else {
            (0, 0)
        };
        first = false;
        unsafe { host_service_call(req, len, ptr as i32, cap) }
    })
    .ok_or_else(malformed)?;
    let reply: Json = serde_json::from_slice(&bytes).map_err(|_| malformed())?;
    if let Some(v) = reply.get("ok") {
        return Value::from_json(v)
            .map(Outcome::Ready)
            .ok_or_else(malformed);
    }
    if let Some(t) = reply.get("pending").and_then(Json::as_u64) {
        return Ok(Outcome::Pending(t));
    }
    reply
        .get("err")
        .and_then(|e| serde_json::from_value(e.clone()).ok())
        .map_or_else(|| Err(malformed()), Err)
}

/// A call to a service this module provides.
#[derive(Debug, Clone)]
pub struct Call {
    pub service: String,
    pub method: String,
    pub args: Vec<Value>,
    /// The calling plugin's name, if a plugin called.
    pub caller: Option<String>,
}

/// Answers the call `flash_service_invoke(ptr, len)` was given with
/// `f`'s value, or its error: the export's return value.
pub fn answer(ptr: i32, len: i32, f: impl FnOnce(&Call) -> Result<Value, String>) -> i64 {
    let request: Option<Json> = serde_json::from_str(crate::read_slice(ptr, len)).ok();
    let call = request.as_ref().and_then(|r| {
        Some(Call {
            service: r.get("service")?.as_str()?.to_owned(),
            method: r.get("method")?.as_str()?.to_owned(),
            args: match Value::from_json(r.get("args")?)? {
                Value::List(items) => items,
                Value::Null => Vec::new(),
                other => vec![other],
            },
            caller: r.get("caller").and_then(Json::as_str).map(str::to_owned),
        })
    });
    let reply = match call {
        Some(call) => match f(&call) {
            Ok(v) => json!({ "ok": v.to_json() }),
            Err(e) => json!({ "err": e }),
        },
        None => json!({ "err": "a malformed call" }),
    };
    crate::return_json(&reply)
}
