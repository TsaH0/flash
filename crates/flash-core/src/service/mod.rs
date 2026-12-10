//! Typed services between plugins, whatever runtime they run in, and the
//! core (ADR-019).
//!
//! A **service** is a named, versioned set of methods that one owner
//! provides: the core (`core.*`), a WebAssembly plugin, or a Luau plugin.
//! Anyone may discover it and call its methods through
//! [`Editor::call_service`], the one way in:
//!
//! 1. **Lookup.** The service must exist and its major version must be
//!    the one the caller was written against (minor versions only add).
//! 2. **Validation.** The method must exist; its arguments (a
//!    [`ServiceValue::List`], one item per parameter) must match its
//!    schema and be at most [`MAX_SERVICE_DEPTH`] deep. Nothing invalid
//!    reaches a provider.
//! 3. **Reentrancy.** Calls nest at most [`MAX_CALL_DEPTH`] deep (a
//!    provider calling a service calling a provider...).
//! 4. **Capabilities.** The method's static capability and the one its
//!    handler asks for these arguments
//!    ([`ServiceHandler::required_capability`]) are checked against the
//!    caller, the owner acting ([`Editor::plugin_allows`]); a refusal is
//!    shown as the editor shows every refusal.
//! 5. **Invocation**, with the provider acting
//!    ([`Editor::acting_as`]): what it starts is its own, and its grants
//!    apply to what it does.
//!
//! Values cross by copy: [`ServiceValue`] holds data and opaque handles
//! (views, documents, panels, markers, revisions), never a closure or a
//! reference into either side. A handle is a key: one that outlived its
//! object resolves to nothing, never to another object.
//!
//! Removing an owner ([`Editor::remove_owner`]) withdraws its services; a
//! later call finds nothing ([`ServiceError::NotFound`]), and a handler
//! whose runtime already let its provider go answers
//! [`ServiceError::ProviderWithdrawn`].

mod builtin;
mod language;
mod ui;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use compact_str::CompactString;

use crate::document::Revision;
use crate::editor::{Capability, DocumentId, Editor, Owner, PanelId, ViewId};
use crate::marker::MarkerId;

pub(crate) use builtin::register as register_builtin;
pub use builtin::{CORE_BUFFER, CORE_FS, CORE_PROC};
/// Names and map keys (re-exported for the runtimes' bridges).
pub use compact_str::CompactString as Name;
pub use language::CORE_LANGUAGE;
pub use ui::CORE_UI;

/// How deep a value may nest (lists and maps in lists and maps).
pub const MAX_SERVICE_DEPTH: usize = 32;
/// Services registered at once, at most.
pub const MAX_SERVICES: usize = 512;
/// Methods one service may have, at most.
pub const MAX_METHODS: usize = 128;
/// Parameters one method may have, at most.
pub const MAX_PARAMS: usize = 16;
/// How deep service calls may nest.
pub const MAX_CALL_DEPTH: u32 = 16;
/// A service or method name's bytes, at most.
pub const MAX_NAME: usize = 64;
/// Where the tickets of pending answers start ([`ServiceOutcome::Pending`]):
/// above any ticket a plugin host hands out itself, and still a positive
/// 32-bit number for hosts that pass tickets as one.
pub const SERVICE_TICKET_BASE: u64 = 1 << 30;

/// A value crossing a service call.
#[derive(Debug, Clone, PartialEq)]
pub enum ServiceValue {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Bytes(Vec<u8>),
    Str(CompactString),
    List(Vec<ServiceValue>),
    Map(BTreeMap<CompactString, ServiceValue>),
    View(ViewId),
    Doc(DocumentId),
    Panel(PanelId),
    Marker(MarkerId),
    Revision(Revision),
}

impl ServiceValue {
    /// A string value.
    pub fn str(s: &str) -> ServiceValue {
        ServiceValue::Str(CompactString::from(s))
    }

    /// The type this value has.
    pub fn value_type(&self) -> ValueType {
        match self {
            ServiceValue::Null => ValueType::Null,
            ServiceValue::Bool(_) => ValueType::Bool,
            ServiceValue::Int(_) => ValueType::Int,
            ServiceValue::Float(_) => ValueType::Float,
            ServiceValue::Bytes(_) => ValueType::Bytes,
            ServiceValue::Str(_) => ValueType::Str,
            ServiceValue::List(_) => ValueType::List,
            ServiceValue::Map(_) => ValueType::Map,
            ServiceValue::View(_) => ValueType::View,
            ServiceValue::Doc(_) => ValueType::Doc,
            ServiceValue::Panel(_) => ValueType::Panel,
            ServiceValue::Marker(_) => ValueType::Marker,
            ServiceValue::Revision(_) => ValueType::Revision,
        }
    }

    /// How deep the value nests: 1 for a scalar, one more per list or map
    /// around it. Stops counting past `limit` (so a deep value costs no
    /// more than `limit` levels of recursion), returning `limit + 1`.
    pub fn depth(&self, limit: usize) -> usize {
        fn walk(v: &ServiceValue, at: usize, limit: usize) -> usize {
            if at > limit {
                return at;
            }
            let children = match v {
                ServiceValue::List(items) => items.iter().map(|i| walk(i, at + 1, limit)).max(),
                ServiceValue::Map(map) => map.values().map(|i| walk(i, at + 1, limit)).max(),
                _ => None,
            };
            children.unwrap_or(at).max(at)
        }
        walk(self, 1, limit).min(limit + 1)
    }

    /// The items of a list (`None` for anything else).
    pub fn as_list(&self) -> Option<&[ServiceValue]> {
        match self {
            ServiceValue::List(items) => Some(items),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            ServiceValue::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_int(&self) -> Option<i64> {
        match self {
            ServiceValue::Int(i) => Some(*i),
            _ => None,
        }
    }

    /// A panel, or its number ([`PanelId::to_raw`]; runtimes without
    /// handles pass panels as non-negative integers, ADR-020).
    pub fn as_panel(&self) -> Option<PanelId> {
        match self {
            ServiceValue::Panel(p) => Some(*p),
            ServiceValue::Int(n) => u64::try_from(*n).ok().map(PanelId::from_raw),
            _ => None,
        }
    }

    /// A revision, or the number of one (runtimes without the type pass
    /// revisions as non-negative integers).
    pub fn as_revision(&self) -> Option<Revision> {
        match self {
            ServiceValue::Revision(r) => Some(*r),
            ServiceValue::Int(n) => u64::try_from(*n).ok().map(Revision::from_raw),
            _ => None,
        }
    }
}

/// A parameter's or result's type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ValueType {
    /// Anything, `Null` included.
    Any,
    Null,
    Bool,
    Int,
    Float,
    /// An `Int` or a `Float`.
    Number,
    Bytes,
    Str,
    List,
    Map,
    View,
    Doc,
    Panel,
    Marker,
    Revision,
}

impl ValueType {
    /// Every type, in [`name`](Self::name) order of declaration.
    pub const ALL: [ValueType; 15] = [
        ValueType::Any,
        ValueType::Null,
        ValueType::Bool,
        ValueType::Int,
        ValueType::Float,
        ValueType::Number,
        ValueType::Bytes,
        ValueType::Str,
        ValueType::List,
        ValueType::Map,
        ValueType::View,
        ValueType::Doc,
        ValueType::Panel,
        ValueType::Marker,
        ValueType::Revision,
    ];

    /// Whether `value` is of this type.
    pub fn accepts(self, value: &ServiceValue) -> bool {
        match self {
            ValueType::Any => true,
            ValueType::Number => {
                matches!(value, ServiceValue::Int(_) | ServiceValue::Float(_))
            }
            ValueType::Revision => value.as_revision().is_some(),
            ValueType::Panel => value.as_panel().is_some(),
            t => value.value_type() == t,
        }
    }

    /// Its name in schemas (`"str"`, `"doc"`, ...).
    pub fn name(self) -> &'static str {
        match self {
            ValueType::Any => "any",
            ValueType::Null => "null",
            ValueType::Bool => "bool",
            ValueType::Int => "int",
            ValueType::Float => "float",
            ValueType::Number => "number",
            ValueType::Bytes => "bytes",
            ValueType::Str => "str",
            ValueType::List => "list",
            ValueType::Map => "map",
            ValueType::View => "view",
            ValueType::Doc => "doc",
            ValueType::Panel => "panel",
            ValueType::Marker => "marker",
            ValueType::Revision => "revision",
        }
    }

    /// The type named `name`.
    pub fn parse(name: &str) -> Option<ValueType> {
        ValueType::ALL.into_iter().find(|t| t.name() == name)
    }
}

/// One method's signature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MethodSchema {
    pub name: CompactString,
    /// The parameters' types, in order.
    pub params: Vec<ValueType>,
    /// How many leading parameters must be given: the rest may be left
    /// out (they read as `Null`).
    pub required: usize,
    /// Whether more arguments than `params` may follow (of any type).
    pub variadic: bool,
    pub returns: ValueType,
    /// Whether the answer may come later ([`ServiceOutcome::Pending`]).
    pub is_async: bool,
    /// What the caller must be granted to call it at all.
    pub capability: Option<Capability>,
}

impl MethodSchema {
    /// A synchronous method taking exactly `params`.
    pub fn new(name: &str, params: &[ValueType], returns: ValueType) -> MethodSchema {
        MethodSchema {
            name: CompactString::from(name),
            params: params.to_vec(),
            required: params.len(),
            variadic: false,
            returns,
            is_async: false,
            capability: None,
        }
    }

    /// Parameters from `from` on may be left out.
    pub fn optional_from(mut self, from: usize) -> MethodSchema {
        self.required = from.min(self.params.len());
        self
    }

    /// More arguments may follow.
    pub fn variadic(mut self) -> MethodSchema {
        self.variadic = true;
        self
    }

    /// The answer may come later.
    pub fn asynchronous(mut self) -> MethodSchema {
        self.is_async = true;
        self
    }

    /// Callers need `capability`.
    pub fn requires(mut self, capability: Capability) -> MethodSchema {
        self.capability = Some(capability);
        self
    }

    /// Whether `args` fit the parameters: why not, if they do not.
    fn check_args(&self, args: &ServiceValue) -> Result<(), ServiceError> {
        let items: &[ServiceValue] = match args {
            ServiceValue::List(items) => items,
            ServiceValue::Null => &[],
            other => {
                return Err(ServiceError::InvalidArg(format!(
                    "{}: arguments are a list, not {}",
                    self.name,
                    other.value_type().name()
                )));
            }
        };
        if items.len() < self.required {
            return Err(ServiceError::InvalidArg(format!(
                "{}: takes at least {} arguments, got {}",
                self.name,
                self.required,
                items.len()
            )));
        }
        if items.len() > self.params.len() && !self.variadic {
            return Err(ServiceError::InvalidArg(format!(
                "{}: takes at most {} arguments, got {}",
                self.name,
                self.params.len(),
                items.len()
            )));
        }
        for (i, (ty, value)) in self.params.iter().zip(items).enumerate() {
            let optional_null = i >= self.required && *value == ServiceValue::Null;
            if !ty.accepts(value) && !optional_null {
                return Err(ServiceError::InvalidArg(format!(
                    "{}: argument {} is a {}, not a {}",
                    self.name,
                    i + 1,
                    value.value_type().name(),
                    ty.name()
                )));
            }
        }
        Ok(())
    }
}

/// A service: who provides it, its version, its methods.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceDescriptor {
    pub name: CompactString,
    /// `(major, minor)`: a caller written against major `m` works with any
    /// `(m, _)`.
    pub version: (u16, u16),
    pub owner: Owner,
    pub methods: Vec<MethodSchema>,
}

impl ServiceDescriptor {
    pub fn method(&self, name: &str) -> Option<&MethodSchema> {
        self.methods.iter().find(|m| m.name == name)
    }
}

/// The ticket a pending answer will come back with: as a plugin I/O answer
/// ([`crate::IoAnswer`]) for the calling owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct IoTicket(pub u64);

/// What a call gave.
#[derive(Debug, Clone, PartialEq)]
pub enum ServiceOutcome {
    Ready(ServiceValue),
    /// The answer comes later, for this ticket.
    Pending(IoTicket),
}

/// Why a call gave nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceError {
    NotFound(CompactString),
    MethodNotFound {
        service: CompactString,
        method: CompactString,
    },
    /// The service's major version is not the one asked for.
    IncompatibleVersion {
        service: CompactString,
        have: (u16, u16),
        want: u16,
    },
    InvalidArg(String),
    /// A value nests deeper than [`MAX_SERVICE_DEPTH`].
    DepthExceeded,
    /// The caller may not: the refusal, with the config that would allow
    /// it.
    CapabilityDenied(String),
    /// The provider was unloaded while the call was on its way.
    ProviderWithdrawn(CompactString),
    /// Calls nest deeper than [`MAX_CALL_DEPTH`], or the provider is busy
    /// in a call that led here.
    ReentrancyLimit,
    /// The provider failed.
    Runtime(String),
}

impl ServiceError {
    /// A short, stable name for the kind of error (`"not-found"`, ...),
    /// for plugins to match on.
    pub fn kind(&self) -> &'static str {
        match self {
            ServiceError::NotFound(_) => "not-found",
            ServiceError::MethodNotFound { .. } => "method-not-found",
            ServiceError::IncompatibleVersion { .. } => "incompatible-version",
            ServiceError::InvalidArg(_) => "invalid-arg",
            ServiceError::DepthExceeded => "depth-exceeded",
            ServiceError::CapabilityDenied(_) => "capability-denied",
            ServiceError::ProviderWithdrawn(_) => "provider-withdrawn",
            ServiceError::ReentrancyLimit => "reentrancy-limit",
            ServiceError::Runtime(_) => "runtime",
        }
    }
}

impl fmt::Display for ServiceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ServiceError::NotFound(s) => write!(f, "no service {s:?}"),
            ServiceError::MethodNotFound { service, method } => {
                write!(f, "service {service:?} has no method {method:?}")
            }
            ServiceError::IncompatibleVersion {
                service,
                have,
                want,
            } => write!(
                f,
                "service {service:?} is version {}.{}, not {want}.x",
                have.0, have.1
            ),
            ServiceError::InvalidArg(m) => write!(f, "invalid argument: {m}"),
            ServiceError::DepthExceeded => {
                write!(f, "a value nests deeper than {MAX_SERVICE_DEPTH}")
            }
            ServiceError::CapabilityDenied(m) => f.write_str(m),
            ServiceError::ProviderWithdrawn(s) => write!(f, "service {s:?} was withdrawn"),
            ServiceError::ReentrancyLimit => {
                write!(
                    f,
                    "service calls nest deeper than {MAX_CALL_DEPTH}, or loop"
                )
            }
            ServiceError::Runtime(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for ServiceError {}

/// Why a service was not registered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegisterError {
    /// A name of 1 to [`MAX_NAME`] bytes without blanks or control
    /// characters (service or method).
    InvalidName(String),
    /// `core.*` names are the editor's.
    Reserved(CompactString),
    /// Another owner provides it.
    Taken(CompactString),
    TooMany,
    /// The owner was removed.
    Retired(Owner),
    InvalidSchema(String),
}

impl fmt::Display for RegisterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RegisterError::InvalidName(n) => {
                write!(f, "{n:?}: a name of 1 to {MAX_NAME} bytes without blanks")
            }
            RegisterError::Reserved(n) => write!(f, "{n:?}: core.* names are the editor's"),
            RegisterError::Taken(n) => write!(f, "{n:?} is another plugin's"),
            RegisterError::TooMany => write!(f, "at most {MAX_SERVICES} services"),
            RegisterError::Retired(o) => write!(f, "owner {} was removed", o.get()),
            RegisterError::InvalidSchema(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for RegisterError {}

/// What runs a service's methods. Handlers hold no reference into a plugin
/// runtime: a runtime's handler names its provider, and finds it (or
/// finds it gone) when called.
pub trait ServiceHandler: Send + Sync {
    /// The capability `method` needs for these `args` (a file's path, a
    /// program's name), beyond its schema's static one.
    fn required_capability(&self, _method: &str, _args: &ServiceValue) -> Option<Capability> {
        None
    }

    /// Runs `method` for `caller` with `args` (already checked against the
    /// schema), the provider acting.
    fn invoke(
        &self,
        editor: &mut Editor,
        caller: Owner,
        method: &str,
        args: ServiceValue,
    ) -> Result<ServiceOutcome, ServiceError>;
}

#[derive(Clone)]
struct Entry {
    desc: Arc<ServiceDescriptor>,
    handler: Arc<dyn ServiceHandler>,
}

/// The services registered, by name.
#[derive(Clone, Default)]
pub struct ServiceRegistry {
    by_name: BTreeMap<CompactString, Entry>,
    /// Calls in progress.
    depth: u32,
    next_ticket: u64,
    /// What providers reported doing during calls, for the caller.
    fx: crate::editor::Effects,
}

impl fmt::Debug for ServiceRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServiceRegistry")
            .field("services", &self.by_name.keys().collect::<Vec<_>>())
            .field("depth", &self.depth)
            .finish_non_exhaustive()
    }
}

impl ServiceRegistry {
    /// The service named `name`.
    pub fn get(&self, name: &str) -> Option<&ServiceDescriptor> {
        self.by_name.get(name).map(|e| &*e.desc)
    }

    /// Every service, by name.
    pub fn list(&self) -> impl Iterator<Item = &ServiceDescriptor> {
        self.by_name.values().map(|e| &*e.desc)
    }

    pub fn len(&self) -> usize {
        self.by_name.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_name.is_empty()
    }

    /// Service calls in progress now.
    pub fn depth(&self) -> u32 {
        self.depth
    }

    /// `owner`'s services go; how many.
    fn remove_owner(&mut self, owner: Owner) -> usize {
        let before = self.by_name.len();
        self.by_name.retain(|_, e| e.desc.owner != owner);
        before - self.by_name.len()
    }

    /// A ticket for a pending answer.
    fn ticket(&mut self) -> IoTicket {
        let span = u64::from(i32::MAX as u32) - SERVICE_TICKET_BASE;
        let t = SERVICE_TICKET_BASE + self.next_ticket % span;
        self.next_ticket = self.next_ticket.wrapping_add(1);
        IoTicket(t)
    }
}

/// Whether `name` is a valid service or method name.
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME
        && !name.chars().any(|c| c.is_whitespace() || c.is_control())
}

impl Editor {
    /// The services registered.
    pub fn services(&self) -> &ServiceRegistry {
        &self.services
    }

    /// Registers `desc` with `handler` for `desc.owner` (replacing the
    /// owner's own service of that name).
    pub fn register_service(
        &mut self,
        desc: ServiceDescriptor,
        handler: Arc<dyn ServiceHandler>,
    ) -> Result<(), RegisterError> {
        if !valid_name(&desc.name) {
            return Err(RegisterError::InvalidName(desc.name.to_string()));
        }
        if desc.name.starts_with("core.") && desc.owner != Owner::BUILTIN {
            return Err(RegisterError::Reserved(desc.name));
        }
        if !self.owner_live(desc.owner) {
            return Err(RegisterError::Retired(desc.owner));
        }
        if desc.methods.len() > MAX_METHODS {
            return Err(RegisterError::InvalidSchema(format!(
                "{}: at most {MAX_METHODS} methods",
                desc.name
            )));
        }
        for (i, m) in desc.methods.iter().enumerate() {
            if !valid_name(&m.name) {
                return Err(RegisterError::InvalidName(m.name.to_string()));
            }
            if desc.methods[..i].iter().any(|o| o.name == m.name) {
                return Err(RegisterError::InvalidSchema(format!(
                    "{}: method {} twice",
                    desc.name, m.name
                )));
            }
            if m.params.len() > MAX_PARAMS || m.required > m.params.len() {
                return Err(RegisterError::InvalidSchema(format!(
                    "{}.{}: at most {MAX_PARAMS} parameters, required among them",
                    desc.name, m.name
                )));
            }
        }
        match self.services.by_name.get(&desc.name) {
            Some(e) if e.desc.owner != desc.owner => {
                return Err(RegisterError::Taken(desc.name));
            }
            None if self.services.by_name.len() >= MAX_SERVICES => {
                return Err(RegisterError::TooMany);
            }
            _ => {}
        }
        self.services.by_name.insert(
            desc.name.clone(),
            Entry {
                desc: Arc::new(desc),
                handler,
            },
        );
        Ok(())
    }

    /// Withdraws `owner`'s service `name`; whether it was there.
    pub fn withdraw_service(&mut self, owner: Owner, name: &str) -> bool {
        match self.services.by_name.get(name) {
            Some(e) if e.desc.owner == owner => {
                self.services.by_name.remove(name);
                true
            }
            _ => false,
        }
    }

    /// Part of `remove_owner`: its services go.
    pub(crate) fn remove_services_of(&mut self, owner: Owner) -> usize {
        self.services.remove_owner(owner)
    }

    /// A ticket for a pending answer ([`ServiceOutcome::Pending`]).
    pub fn service_ticket(&mut self) -> IoTicket {
        self.services.ticket()
    }

    /// A provider reports what its call changed (a runtime's bridge, whose
    /// effects would otherwise stay with it), for the caller to take.
    pub fn note_service_effects(&mut self, fx: crate::editor::Effects) {
        self.services.fx = self.services.fx.or(fx);
    }

    /// What providers reported since the last call: a caller takes it
    /// after [`call_service`](Self::call_service), with its own effects.
    pub fn take_service_effects(&mut self) -> crate::editor::Effects {
        std::mem::take(&mut self.services.fx)
    }

    /// Calls `method` of service `service`, written against major version
    /// `expected_major`, with `args`, for the owner acting (see the module
    /// docs for the steps).
    pub fn call_service(
        &mut self,
        service: &str,
        expected_major: u16,
        method: &str,
        args: ServiceValue,
    ) -> Result<ServiceOutcome, ServiceError> {
        // 1. Lookup and version.
        let entry = self
            .services
            .by_name
            .get(service)
            .cloned()
            .ok_or_else(|| ServiceError::NotFound(service.into()))?;
        let desc = &entry.desc;
        if desc.version.0 != expected_major {
            return Err(ServiceError::IncompatibleVersion {
                service: desc.name.clone(),
                have: desc.version,
                want: expected_major,
            });
        }
        // 2. Schema and depth.
        let schema = desc
            .method(method)
            .ok_or_else(|| ServiceError::MethodNotFound {
                service: desc.name.clone(),
                method: method.into(),
            })?;
        if args.depth(MAX_SERVICE_DEPTH) > MAX_SERVICE_DEPTH {
            return Err(ServiceError::DepthExceeded);
        }
        schema.check_args(&args)?;
        // 3. Reentrancy.
        if self.services.depth >= MAX_CALL_DEPTH {
            return Err(ServiceError::ReentrancyLimit);
        }
        // 4. Capabilities, against the caller.
        let caller = self.acting();
        let dynamic = entry.handler.required_capability(method, &args);
        for cap in schema.capability.iter().chain(dynamic.iter()) {
            if !self.plugin_allows(caller, cap) {
                let message = self.refusal(caller, cap.clone());
                self.notify(&message);
                return Err(ServiceError::CapabilityDenied(message));
            }
        }
        // 5. Invocation, as the provider; the depth comes back down
        // however the handler returns.
        let returns = schema.returns;
        let is_async = schema.is_async;
        let provider = desc.owner;
        let name = desc.name.clone();
        let handler = Arc::clone(&entry.handler);
        let outcome = self.counting_call(|ed| {
            ed.acting_as(provider, |ed| handler.invoke(ed, caller, method, args))
        })?;
        match &outcome {
            ServiceOutcome::Ready(value) => {
                if value.depth(MAX_SERVICE_DEPTH) > MAX_SERVICE_DEPTH {
                    return Err(ServiceError::DepthExceeded);
                }
                if !returns.accepts(value) {
                    return Err(ServiceError::Runtime(format!(
                        "{name}.{method} returned a {}, not a {}",
                        value.value_type().name(),
                        returns.name()
                    )));
                }
            }
            ServiceOutcome::Pending(_) if !is_async => {
                return Err(ServiceError::Runtime(format!(
                    "{name}.{method} answered later, but is not asynchronous"
                )));
            }
            ServiceOutcome::Pending(_) => {}
        }
        Ok(outcome)
    }

    /// Runs `f` with one more call in progress; the count is restored if
    /// `f` panics too.
    fn counting_call<R>(&mut self, f: impl FnOnce(&mut Editor) -> R) -> R {
        struct Restore<'a> {
            ed: &'a mut Editor,
            depth: u32,
        }
        impl Drop for Restore<'_> {
            fn drop(&mut self) {
                self.ed.services.depth = self.depth;
            }
        }
        let depth = self.services.depth;
        self.services.depth = depth + 1;
        let restore = Restore { ed: self, depth };
        f(restore.ed)
    }
}
