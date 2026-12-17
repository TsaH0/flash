//! Themes, the focus, what a view's document is, and the plugin's own buffers
//! and panels.

use flash_core::Editor;
use mlua::{AnyUserData, Table, UserDataMethods, Value};

use super::MAX_TEXT_BYTES;
use super::convert::{bulk, err, ext, panel_spec, size_of, whole};
use crate::boundary::{Buffer, Panel, buffer_of, noted, shared_of, view_object, view_of};

/// Themes, the focus, and what a view's document is.
pub(super) fn documents(reg: &mut mlua::UserDataRegistry<Editor>) {
    // `ed:theme(styles)` -> count: the plugin's theme layer, under the
    // user's `[theme]`; each value `"bold italic"` or `{fg?, bg?,
    // modifiers?}`. nil or `{}` clears it; an unload too. `{base = true}`:
    // the base layer, over Flash's defaults and under the `theme` preset (a
    // look plugin's colors).
    reg.add_method_mut(
        "theme",
        |lua, ed, (styles, opts): (Option<Table>, Option<Table>)| {
            let base = opts
                .as_ref()
                .map(|t| t.get::<Option<bool>>("base"))
                .transpose()?
                .flatten()
                .unwrap_or(false);
            use flash_core::theme::Style;
            let mut out = std::collections::BTreeMap::new();
            if let Some(styles) = styles {
                for pair in styles.pairs::<String, Value>() {
                    let (scope, value) = pair?;
                    if scope.is_empty() || scope.len() > 128 {
                        return Err(err("theme: a scope name of 1 to 128 bytes"));
                    }
                    if !Editor::themable_scope(&scope) {
                        return Err(err(format!("theme: unknown ui scope {scope:?}")));
                    }
                    let style = match value {
                        Value::String(s) => {
                            let words: Vec<String> =
                                s.to_str()?.split_whitespace().map(str::to_owned).collect();
                            Style::from_parts(None, None, &words)
                        }
                        Value::Table(t) => {
                            let fg = t.get::<Option<String>>("fg")?;
                            let bg = t.get::<Option<String>>("bg")?;
                            let modifiers = t
                                .get::<Option<Vec<String>>>("modifiers")?
                                .unwrap_or_default();
                            Style::from_parts(fg.as_deref(), bg.as_deref(), &modifiers)
                        }
                        _ => Err("a style is a string or {fg?, bg?, modifiers?}".into()),
                    }
                    .map_err(|why| err(format!("theme: {scope}: {why}")))?;
                    out.insert(scope, style);
                    if out.len() > 4096 {
                        return Err(err("theme: at most 4096 scopes"));
                    }
                }
            }
            let n = out.len();
            let fx = if base {
                ed.set_plugin_base_theme(ed.acting(), out)
            } else {
                ed.set_plugin_theme(ed.acting(), out)
            };
            noted(lua, fx);
            Ok(n)
        },
    );
    // `ed:set_focus(v)`: focuses view `v` (shown in the focused tile if it
    // is not on screen).
    reg.add_method_mut("set_focus", |lua, ed, v: AnyUserData| {
        ed.set_focus(view_of(&v)?).map_err(ext)?;
        noted(
            lua,
            flash_core::Effects {
                selection: true,
                scroll: true,
                resize: true,
                ..flash_core::Effects::default()
            },
        );
        Ok(())
    });
    // `ed:modified(v)`: whether view `v`'s document has changes not saved.
    reg.add_method("modified", |_, ed, v: AnyUserData| {
        let (_, doc) = ed
            .view_document(view_of(&v)?)
            .ok_or_else(|| err("no such view"))?;
        Ok(doc.is_modified())
    });
    // `ed:saves_claimed(v)`: whether a plugin writes the saves of view
    // `v`'s document in place of its text (`Editor::claim_saves`: a
    // notebook shown as cells saves as its JSON). Its text is then not the
    // file's form, so a formatter for the file's name must not read it.
    reg.add_method("saves_claimed", |_, ed, v: AnyUserData| {
        let (view, _) = ed
            .view_document(view_of(&v)?)
            .ok_or_else(|| err("no such view"))?;
        Ok(ed.saves_claimed(view.doc()))
    });
    // `ed:language(v)`: the name of the language view `v`'s document is in,
    // or nil.
    reg.add_method("language", |_, ed, v: AnyUserData| {
        let (view, _) = ed
            .view_document(view_of(&v)?)
            .ok_or_else(|| err("no such view"))?;
        Ok(ed.language_name(view.doc()).map(str::to_owned))
    });
    // `ed:indent(v)`: the indent level view `v`'s document uses, as the
    // editor indents (its detected style, else `tab-width` spaces): the
    // width in columns and whether it is a tab.
    reg.add_method("indent", |_, ed, v: AnyUserData| {
        let view = view_of(&v)?;
        let (vw, _) = ed.view_document(view).ok_or_else(|| err("no such view"))?;
        let tab = vw.options().tab_width;
        let style = ed.indent_style(view).ok_or_else(|| err("no such view"))?;
        Ok((
            style.width(tab),
            style == flash_core::indent::IndentStyle::Tabs,
        ))
    });
}

/// The plugin's own buffers, its files' directory and its panels.
pub(super) fn panels(reg: &mut mlua::UserDataRegistry<Editor>) {
    // `ed:buffer{name, text?, language?, read_only?, listed?}`.
    reg.add_method_mut("buffer", |lua, ed, spec: Table| {
        let name: String = spec.get("name")?;
        let text: String = spec.get::<Option<String>>("text")?.unwrap_or_default();
        if text.len() > MAX_TEXT_BYTES {
            return Err(err(format!("buffer: text over {MAX_TEXT_BYTES} bytes")));
        }
        let spec = flash_core::ScratchSpec {
            name,
            text: flash_core::Text::from(text.as_str()),
            language: spec.get("language")?,
            read_only: spec.get::<Option<bool>>("read_only")?.unwrap_or(false),
            listed: spec.get::<Option<bool>>("listed")?.unwrap_or(false),
        };
        let doc = ed.open_scratch(ed.acting(), spec).map_err(ext)?;
        lua.create_any_userdata(Buffer(doc))
    });
    // `ed:buffer_close(buffer)`: the plugin's own buffer and its views go
    // (a terminal's program too).
    reg.add_method_mut("buffer_close", |lua, ed, b: AnyUserData| {
        let doc = buffer_of(&b)?;
        ed.close_scratch(ed.acting(), doc).map_err(ext)?;
        noted(
            lua,
            flash_core::Effects {
                resize: true,
                selection: true,
                requests: true,
                ..flash_core::Effects::default()
            },
        );
        Ok(())
    });
    // `ed:set_text(buffer, text)`: the plugin's own buffer, whole.
    reg.add_method_mut("set_text", |lua, ed, (b, text): (AnyUserData, String)| {
        if text.len() > MAX_TEXT_BYTES {
            return Err(err(format!("set_text: text over {MAX_TEXT_BYTES} bytes")));
        }
        let doc = buffer_of(&b)?;
        let fx = ed
            .replace_scratch_text(ed.acting(), doc, &text)
            .map_err(|_| err("set_text: not a buffer of this plugin"))?;
        noted(lua, fx);
        Ok(())
    });
    // `ed:set_excerpts(buffer, {{line, count, source_line, source?}, ...})`:
    // lines of the plugin's own buffer that show lines of view `source`'s
    // document (none: a file not open), in order. They are numbered and
    // coloured as there.
    reg.add_method_mut(
        "set_excerpts",
        |lua, ed, (b, items): (AnyUserData, Table)| {
            let doc = buffer_of(&b)?;
            let mut specs = Vec::new();
            for item in bulk(&items, "set_excerpts")? {
                let Value::Table(t) = item else {
                    return Err(err("set_excerpts: each item is a table {line, ...}"));
                };
                let source = match t.get::<Option<AnyUserData>>("source")? {
                    Some(v) => Some(
                        ed.view(view_of(&v)?)
                            .ok_or_else(|| err("no such view"))?
                            .doc(),
                    ),
                    None => None,
                };
                specs.push(flash_core::ExcerptSpec {
                    line: whole(&t.get::<Value>("line")?)?,
                    count: whole(&t.get::<Value>("count")?)?,
                    source_line: whole(&t.get::<Value>("source_line")?)?,
                    source,
                });
            }
            let fx = ed.set_excerpts(ed.acting(), doc, &specs).map_err(ext)?;
            noted(lua, fx);
            Ok(())
        },
    );
    // `ed:excerpts(buffer)` -> `{{line, count, source_line}, ...}`: the
    // excerpts where edits, here and in their files, have moved them.
    reg.add_method_mut("excerpts", |lua, ed, b: AnyUserData| {
        let list = ed.excerpts(buffer_of(&b)?);
        let out = lua.create_table_with_capacity(list.len(), 0)?;
        for e in list {
            let t = lua.create_table_with_capacity(0, 3)?;
            t.raw_set("line", e.line)?;
            t.raw_set("count", e.count)?;
            t.raw_set("source_line", e.source_line)?;
            out.raw_push(t)?;
        }
        Ok(out)
    });
    // `ed:append(buffer, text)` -> the buffer's new length: the plugin's
    // own buffer, at its end; O(text) for a read-only one.
    reg.add_method_mut("append", |lua, ed, (b, text): (AnyUserData, String)| {
        if text.len() > MAX_TEXT_BYTES {
            return Err(err(format!("append: text over {MAX_TEXT_BYTES} bytes")));
        }
        let doc = buffer_of(&b)?;
        let fx = ed
            .append_scratch_text(ed.acting(), doc, &text)
            .map_err(|_| err("append: not a buffer of this plugin"))?;
        noted(lua, fx);
        Ok(ed.document(doc).map_or(0, |d| d.text().byte_len()))
    });
    // `ed:data_dir()` -> the plugin's own directory:
    // `$XDG_DATA_HOME/flash/plugins/<name>`, readable and writable by it
    // without a grant (made on its first file operation).
    reg.add_method("data_dir", |lua, ed, ()| {
        let name = ed
            .owner_name(ed.acting())
            .map(str::to_owned)
            .ok_or_else(|| err("data_dir: no plugin is acting"))?;
        let data = shared_of(lua)?.places.borrow().2.clone();
        let dir = data.join("flash/plugins").join(name);
        Ok(crate::boundary::encode_path(&dir))
    });
    // `ed:panel{kind, side?, size?, collapse_below?, title?, header?,
    // footer?, panes = {{buffer, width?, primary?}, …}, focus?}` -> Panel
    // (laid out in Rust).
    reg.add_method_mut("panel", |lua, ed, spec: Table| {
        let spec_rs = panel_spec(&spec)?;
        let focus = spec
            .get::<Option<usize>>("focus")?
            .map(|i| {
                i.checked_sub(1)
                    .ok_or_else(|| err("panel: focus is 1-based"))
            })
            .transpose()?;
        let id = ed.open_panel(ed.acting(), spec_rs, focus).map_err(ext)?;
        noted(
            lua,
            flash_core::Effects {
                resize: true,
                ..flash_core::Effects::default()
            },
        );
        lua.create_any_userdata(Panel(id))
    });
    // `ed:panel_pane(panel, i)` -> the View of pane `i` (1-based).
    reg.add_method("panel_pane", |lua, ed, (p, i): (AnyUserData, usize)| {
        let id = p.borrow::<Panel>()?.0;
        let v = *i
            .checked_sub(1)
            .and_then(|i| ed.panel_views(id).get(i))
            .ok_or_else(|| err("no such pane"))?;
        view_object(lua, ed, v)
    });
    // `ed:panel_set(panel, {title?, header?, footer?})`.
    reg.add_method_mut("panel_set", |lua, ed, (p, t): (AnyUserData, Table)| {
        let id = p.borrow::<Panel>()?.0;
        let get = |k: &str| t.get::<Option<String>>(k);
        ed.set_panel_text(
            ed.acting(),
            id,
            get("title")?,
            get("header")?,
            get("footer")?,
        )
        .map_err(ext)?;
        if let Some(size) = size_of(t.get("size")?)? {
            ed.set_panel_size(ed.acting(), id, size).map_err(ext)?;
        }
        noted(
            lua,
            flash_core::Effects {
                resize: true,
                ..flash_core::Effects::default()
            },
        );
        Ok(())
    });
    // `ed:panel_focus(panel, i)`.
    reg.add_method_mut("panel_focus", |lua, ed, (p, i): (AnyUserData, usize)| {
        let id = p.borrow::<Panel>()?.0;
        let i = i.checked_sub(1).ok_or_else(|| err("panes are 1-based"))?;
        ed.focus_panel(ed.acting(), id, i).map_err(ext)?;
        noted(
            lua,
            flash_core::Effects {
                selection: true,
                scroll: true,
                ..flash_core::Effects::default()
            },
        );
        Ok(())
    });
    // `ed:panel_close(panel)`.
    reg.add_method_mut("panel_close", |lua, ed, p: AnyUserData| {
        let id = p.borrow::<Panel>()?.0;
        ed.close_panel(ed.acting(), id).map_err(ext)?;
        noted(
            lua,
            flash_core::Effects {
                resize: true,
                selection: true,
                ..flash_core::Effects::default()
            },
        );
        Ok(())
    });
    // `ed:show(buffer, {target = "here" | "split" | "vsplit" | "auto"})` ->
    // View: the plugin's own buffer in the focused tile (a hidden view of
    // it reused), or in a new tile below, beside, or along the focused
    // tile's longer side; focused.
    reg.add_method_mut("show", |lua, ed, (b, o): (AnyUserData, Option<Table>)| {
        let doc = buffer_of(&b)?;
        let target = match &o {
            Some(t) => t.get::<Option<String>>("target")?,
            None => None,
        };
        let at = match target.as_deref().unwrap_or("here") {
            "here" => flash_core::ShowAt::Here,
            "split" => flash_core::ShowAt::Split { vertical: false },
            "vsplit" => flash_core::ShowAt::Split { vertical: true },
            "auto" => flash_core::ShowAt::Auto,
            other => {
                return Err(err(format!(
                    "show: target {other:?}: here, split, vsplit or auto"
                )));
            }
        };
        let view = ed.show_buffer(ed.acting(), doc, at).map_err(ext)?;
        noted(
            lua,
            flash_core::Effects {
                resize: true,
                selection: true,
                scroll: true,
                ..flash_core::Effects::default()
            },
        );
        view_object(lua, ed, view)
    });
    // `ed:buffer_of(view)`: the buffer a view shows.
    reg.add_method("buffer_of", |lua, ed, v: AnyUserData| {
        let (view, _) = ed
            .view_document(view_of(&v)?)
            .ok_or_else(|| err("no such view"))?;
        lua.create_any_userdata(Buffer(view.doc()))
    });
}
