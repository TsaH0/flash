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

use std::collections::HashMap;

use dragon_core::{Editor, Owner};
use mlua::{AnyUserData, Function, Lua, MultiValue, RegistryKey, Table, UserDataMethods, Value};

use crate::boundary::{Buffer, Panel, View, shared_of};

/// Services at once, at most.
pub const MAX_SERVICES: usize = 256;
/// How deep a copied argument or result may be.
const MAX_DEPTH: usize = 32;

fn err(m: impl Into<String>) -> mlua::Error {
    mlua::Error::runtime(m.into())
}

/// The services published: name → (provider, frozen table).
#[derive(Default)]
pub(crate) struct Services {
    by_name: HashMap<String, (Owner, RegistryKey)>,
}

impl Services {
    /// The provider's services go.
    pub(crate) fn drop_owner(&mut self, owner: Owner) {
        self.by_name.retain(|_, (o, _)| *o != owner);
    }

    fn provides(&self, name: &str, owner: Owner) -> bool {
        self.by_name.get(name).is_some_and(|(o, _)| *o == owner)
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
    reg.add_method_mut("provide", |lua, ed, (name, table): (String, Table)| {
        if name.is_empty() || name.len() > 64 || name.chars().any(char::is_whitespace) {
            return Err(err("provide: a name of 1 to 64 bytes without blanks"));
        }
        let owner = ed.acting();
        let shared = shared_of(lua)?;
        {
            let services = shared.services.borrow();
            match services.by_name.get(&name) {
                Some((o, _)) if *o != owner => {
                    return Err(err(format!("provide: {name:?} is another plugin's")));
                }
                None if services.by_name.len() >= MAX_SERVICES => {
                    return Err(err(format!("provide: at most {MAX_SERVICES} services")));
                }
                _ => {}
            }
        }
        let out = lua.create_table()?;
        for pair in table.pairs::<String, Value>() {
            let (k, v) = pair?;
            let Value::Function(f) = v else {
                return Err(err(format!("provide: {k:?} is not a function")));
            };
            out.raw_set(k, wrapper(lua, name.clone(), owner, f)?)?;
        }
        out.set_readonly(true);
        let key = lua.create_registry_value(out)?;
        shared
            .services
            .borrow_mut()
            .by_name
            .insert(name, (owner, key));
        Ok(())
    });
    reg.add_method("service", |lua, _, name: String| {
        let shared = shared_of(lua)?;
        let services = shared.services.borrow();
        match services.by_name.get(&name) {
            Some((_, key)) => lua.registry_value::<Value>(key),
            None => Ok(Value::Nil),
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
                dragon_core::MAX_PLUGIN_EVENTS
            )));
        }
        Ok(())
    });
}

/// `json.null`.
pub(crate) fn json_null(lua: &Lua) -> mlua::Result<Table> {
    lua.globals().get::<Table>("json")?.get::<Table>("null")
}
