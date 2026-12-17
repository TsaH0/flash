//! Options and markers.

use flash_core::marker::MarkerSpec;
use flash_core::{Assoc, Editor, Effects, Scope};
use mlua::{AnyUserData, Table, UserDataMethods, Value};

use super::convert::{
    bulk, err, ext, from_option, namespace_name, open_view, option_id, option_kind, to_option,
    whole, wholes,
};
use crate::boundary::{noted, view_of};

/// Options and markers.
pub(super) fn options_and_markers(reg: &mut mlua::UserDataRegistry<Editor>) {
    // `ed:option{name, doc, kind, default, min, max, choices, max_len}`.
    reg.add_method_mut("option", |_, ed, spec: Table| {
        let name: String = spec.get("name")?;
        let doc: String = spec.get::<Option<String>>("doc")?.unwrap_or_default();
        let kind = option_kind(&spec)?;
        let default = to_option(&name, &kind, spec.get("default")?)?;
        ed.register_option(&name, ed.acting(), &doc, kind, default)
            .map(drop)
            .map_err(ext)
    });
    // The value `view` sees, or the global one without a view.
    reg.add_method(
        "get",
        |lua, ed, (name, view): (String, Option<AnyUserData>)| {
            let id = option_id(ed, &name)?;
            let view = view.as_ref().map(|v| open_view(ed, v)).transpose()?;
            let info = ed.options().info(id).ok_or_else(|| err("no such option"))?;
            match ed.option(id, view) {
                Some(v) => from_option(lua, &name, info.kind, &v),
                None => Ok(Value::Nil),
            }
        },
    );
    // Sets the value for `view`, or globally without a view.
    reg.add_method_mut(
        "set",
        |lua, ed, (name, value, view): (String, Value, Option<AnyUserData>)| {
            let id = option_id(ed, &name)?;
            let scope = match view.as_ref().map(|v| open_view(ed, v)).transpose()? {
                Some(v) => Scope::View(v),
                None => Scope::Global,
            };
            let kind = ed
                .options()
                .info(id)
                .ok_or_else(|| err("no such option"))?
                .kind
                .clone();
            let value = to_option(&name, &kind, value)?;
            ed.set_option(scope, id, value).map_err(ext)?;
            noted(
                lua,
                Effects {
                    text: true,
                    scroll: true,
                    ..Effects::default()
                },
            );
            Ok(())
        },
    );
    // The plugin's default for an option (a look plugin turning
    // `echo-area` on): under the user's config and `:set`; it goes when
    // the plugin unloads.
    reg.add_method_mut("set_default", |lua, ed, (name, value): (String, Value)| {
        let id = option_id(ed, &name)?;
        let kind = ed
            .options()
            .info(id)
            .ok_or_else(|| err("no such option"))?
            .kind
            .clone();
        let value = to_option(&name, &kind, value)?;
        ed.set_option_default(ed.acting(), id, value).map_err(ext)?;
        noted(
            lua,
            Effects {
                text: true,
                scroll: true,
                ..Effects::default()
            },
        );
        Ok(())
    });
    // One marker per `start, end` pair in the view's document, in the
    // plugin's own namespace, drawn in theme scope `scope`; `{read_only =
    // true}` refuses edits inside them; with `{block = true}` the lines of
    // each are one framed block instead, its first line the header in
    // `scope`.
    reg.add_method_mut(
        "mark",
        |lua, ed, (view, flat, scope, opts): (AnyUserData, Table, String, Option<Table>)| {
            let flag = |name: &str| -> mlua::Result<bool> {
                match &opts {
                    Some(t) => Ok(t.get::<Option<bool>>(name)?.unwrap_or(false)),
                    None => Ok(false),
                }
            };
            let (read_only, block) = (flag("read_only")?, flag("block")?);
            let view = view_of(&view)?;
            let doc = ed.view(view).ok_or_else(|| err("no such view"))?.doc();
            let ends = wholes(&flat, "mark")?;
            if !ends.len().is_multiple_of(2) {
                return Err(err("mark: start, end pairs"));
            }
            let owner = ed.acting();
            let ns = ed
                .register_namespace(&namespace_name(ed)?, owner)
                .map_err(ext)?;
            let scope = ed.plugin_scope(&scope).map_err(err)?;
            let specs = ends
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&[start, end]| MarkerSpec {
                    decoration: (!block).then_some(scope),
                    read_only,
                    // Lines added at a block's end are in it.
                    end_gravity: if block { Assoc::After } else { Assoc::Before },
                    ..MarkerSpec::new(start, end, ns, owner)
                });
            let ids = ed.add_markers(doc, specs).map_err(ext)?;
            if block {
                ed.set_blocks(doc, &ids, scope);
            }
            let n = ids.len();
            noted(
                lua,
                Effects {
                    markers: true,
                    ..Effects::default()
                },
            );
            Ok(n)
        },
    );
    // `ed:decorate(v, {{line, sign?, sign_scope?, line_scope?, text?,
    // text_scope?}, ...})`: line decorations as markers in the plugin's
    // namespace (gone with `unmark`); a count.
    reg.add_method_mut(
        "decorate",
        |lua, ed, (view, items): (AnyUserData, Table)| {
            use flash_core::marker::{Decor, Sign};
            let view = view_of(&view)?;
            let doc = ed.view(view).ok_or_else(|| err("no such view"))?.doc();
            let owner = ed.acting();
            let ns = ed
                .register_namespace(&namespace_name(ed)?, owner)
                .map_err(ext)?;
            let mut list = Vec::new();
            for item in bulk(&items, "decorate")? {
                let Value::Table(t) = item else {
                    return Err(err("decorate: each item is a table {line, ...}"));
                };
                let line = whole(&t.get::<Value>("line")?)?;
                let scope = |ed: &mut Editor,
                             key: &str,
                             default: &str|
                 -> mlua::Result<flash_core::marker::ScopeId> {
                    let name = t
                        .get::<Option<String>>(key)?
                        .unwrap_or_else(|| default.to_owned());
                    ed.plugin_scope(&name).map_err(err)
                };
                let sign = match t.get::<Option<String>>("sign")? {
                    Some(s) => {
                        let mut chars = s.chars();
                        match (chars.next(), chars.next()) {
                            (Some(ch), None) if !ch.is_control() => Some(Sign {
                                ch,
                                scope: scope(ed, "sign_scope", "ui.sign.changed")?,
                            }),
                            _ => return Err(err("decorate: a sign is one character")),
                        }
                    }
                    None => None,
                };
                let line_scope = match t.get::<Option<String>>("line_scope")? {
                    Some(name) => Some(ed.plugin_scope(&name).map_err(err)?),
                    None => None,
                };
                let text = match t.get::<Option<String>>("text")? {
                    Some(s) if s.len() > 256 || s.contains(['\n', '\r']) => {
                        return Err(err("decorate: text is one line of at most 256 bytes"));
                    }
                    Some(s) => Some((
                        s.into_boxed_str(),
                        scope(ed, "text_scope", "ui.virtual-text")?,
                    )),
                    None => None,
                };
                list.push((
                    line,
                    Decor {
                        sign,
                        line_scope,
                        text,
                        block: None,
                    },
                ));
            }
            let n = ed.decorate_lines(doc, ns, owner, list).map_err(ext)?.len();
            noted(
                lua,
                Effects {
                    markers: true,
                    resize: true,
                    ..Effects::default()
                },
            );
            Ok(n)
        },
    );
    // Removes the plugin's markers from the view's document.
    reg.add_method_mut("unmark", |lua, ed, view: AnyUserData| {
        let view = view_of(&view)?;
        let doc = ed.view(view).ok_or_else(|| err("no such view"))?.doc();
        let owner = ed.acting();
        let Some(ns) = ed
            .namespace(&namespace_name(ed)?)
            .filter(|&ns| ed.namespace_info(ns).is_some_and(|(_, o)| o == owner))
        else {
            return Ok(0);
        };
        let n = ed.clear_namespace_in(doc, ns);
        if n > 0 {
            noted(
                lua,
                Effects {
                    markers: true,
                    ..Effects::default()
                },
            );
        }
        Ok(n)
    });
}
