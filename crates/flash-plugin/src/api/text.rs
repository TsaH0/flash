//! Views, revisions, text and lines; selections, edits and per-view state.

use std::any::Any;
use std::sync::Arc;

use flash_core::{
    ChangeSet, Editor, Effects, ProposeError, Range, Revision, Selection, Transaction,
};
use mlua::{AnyUserData, Table, UserDataMethods, Value};

use super::convert::{bulk, err, ext, redraw, sequence, whole, wholes};
use super::{MAX_BULK, MAX_TEXT_BYTES};
use crate::boundary::{Kept, document, noted, shared_of, view_object, view_of};

/// Views, revisions, text and lines.
pub(super) fn reads(reg: &mut mlua::UserDataRegistry<Editor>) {
    reg.add_method("focus", |lua, ed, ()| {
        ed.focus().map(|v| view_object(lua, ed, v)).transpose()
    });
    // Every open view.
    reg.add_method("views", |lua, ed, ()| {
        let views = ed
            .views()
            .map(|(v, _)| view_object(lua, ed, v))
            .collect::<mlua::Result<Vec<_>>>()?;
        lua.create_sequence_from(views)
    });
    // The views on screen as tiles, in tiling order: not the hidden ones
    // (a buffer not shown keeps its view), nor the panels' panes.
    reg.add_method("tiles", |lua, ed, ()| {
        let tiles = ed
            .tiles()
            .iter()
            .map(|&(v, _)| view_object(lua, ed, v))
            .collect::<mlua::Result<Vec<_>>>()?;
        lua.create_sequence_from(tiles)
    });
    // The primary range's place in `ranges`, 1-based.
    reg.add_method("primary", |_, ed, view: AnyUserData| {
        let sel = ed
            .selection(view_of(&view)?)
            .ok_or_else(|| err("no such view"))?;
        Ok(sel.primary_index() + 1)
    });
    reg.add_method("revision", |_, ed, view: AnyUserData| {
        Ok(document(ed, view_of(&view)?)?.revision().get())
    });
    reg.add_method("len", |_, ed, view: AnyUserData| {
        Ok(document(ed, view_of(&view)?)?.text().byte_len())
    });
    reg.add_method("line_count", |_, ed, view: AnyUserData| {
        Ok(document(ed, view_of(&view)?)?.text().line_count())
    });
    reg.add_method(
        "text",
        |lua, ed, (view, from, to): (AnyUserData, Value, Value)| {
            let (from, to) = (whole(&from)?, whole(&to)?);
            if to < from || to - from > MAX_TEXT_BYTES {
                return Err(err(format!(
                    "text: at most {MAX_TEXT_BYTES} bytes, from <= to"
                )));
            }
            let text = document(ed, view_of(&view)?)?.text();
            let slice = text.slice(from..to).map_err(ext)?;
            lua.create_string(slice.to_string())
        },
    );
    // The line of each offset.
    reg.add_method("lines", |lua, ed, (view, offsets): (AnyUserData, Table)| {
        let text = document(ed, view_of(&view)?)?.text();
        let lines = wholes(&offsets, "lines")?
            .into_iter()
            .map(|o| text.line_of_offset(o).map_err(ext))
            .collect::<mlua::Result<Vec<_>>>()?;
        sequence(lua, lines.into_iter())
    });
    // `move_graphemes(v, offset, count)`: the offset `count` grapheme
    // clusters on (back if negative), stopping at either end: a block
    // cursor's cluster is `move_graphemes(v, head, -1)`.
    reg.add_method(
        "move_graphemes",
        |_, ed, (view, offset, count): (AnyUserData, usize, i64)| {
            let text = document(ed, view_of(&view)?)?.text();
            let direction = if count < 0 {
                flash_core::Direction::Backward
            } else {
                flash_core::Direction::Forward
            };
            let steps = usize::try_from(count.unsigned_abs()).unwrap_or(usize::MAX);
            text.move_graphemes(offset, steps, direction).map_err(ext)
        },
    );
    // Each line's start and end (past its terminator): 2 entries a line.
    reg.add_method(
        "line_spans",
        |lua, ed, (view, lines): (AnyUserData, Table)| {
            let text = document(ed, view_of(&view)?)?.text();
            let lines = wholes(&lines, "line_spans")?;
            if 2 * lines.len() > MAX_BULK {
                return Err(err(format!("line_spans: at most {MAX_BULK} entries")));
            }
            let mut spans = Vec::with_capacity(2 * lines.len());
            for line in lines {
                let r = text.line_range_with_terminator(line).map_err(ext)?;
                spans.extend([r.start, r.end]);
            }
            sequence(lua, spans.into_iter())
        },
    );
}

/// Selections, proposals and per-view state.
pub(super) fn selections_and_edits(reg: &mut mlua::UserDataRegistry<Editor>) {
    // Every range, as one flat array: anchor, head, anchor, head, ...
    reg.add_method("ranges", |lua, ed, view: AnyUserData| {
        let sel = ed
            .selection(view_of(&view)?)
            .ok_or_else(|| err("no such view"))?;
        if 2 * sel.ranges().len() > MAX_BULK {
            return Err(err(format!("ranges: at most {MAX_BULK} entries")));
        }
        let t = lua.create_table_with_capacity(2 * sel.ranges().len(), 0)?;
        for r in sel.ranges() {
            t.raw_push(r.anchor())?;
            t.raw_push(r.head())?;
        }
        Ok(t)
    });
    // `ed:set_ranges(v, {anchor, head, ...}, primary)`, primary 1-based.
    reg.add_method_mut(
        "set_ranges",
        |lua, ed, (view, flat, primary): (AnyUserData, Table, Option<Value>)| {
            let view = view_of(&view)?;
            let ends = wholes(&flat, "set_ranges")?;
            if ends.is_empty() || !ends.len().is_multiple_of(2) {
                return Err(err("ranges: anchor, head pairs, at least one"));
            }
            let primary = primary.as_ref().map(whole).transpose()?.unwrap_or(1);
            if primary == 0 || primary > ends.len() / 2 {
                return Err(err("set_ranges: the primary is one of the ranges"));
            }
            let ranges = ends
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&[a, h]| Range::new(a, h));
            let sel = Selection::new(ranges, primary - 1).map_err(ext)?;
            ed.set_selection(view, sel).map_err(ext)?;
            noted(
                lua,
                Effects {
                    selection: true,
                    scroll: true,
                    ..Effects::default()
                },
            );
            Ok(())
        },
    );
    // Edits as one flat array: from, to, text, from, to, text, ... (sorted,
    // not overlapping). The new revision, or nil and "stale".
    reg.add_method_mut(
        "propose",
        |lua, ed, (view, revision, edits): (AnyUserData, Value, Table)| {
            let view = view_of(&view)?;
            let revision = whole(&revision)? as u64;
            let doc = document(ed, view)?;
            // Stale first: the offsets were for a text that is gone, so
            // they are not checked against this one.
            if doc.revision().get() != revision {
                return Ok((None, Some("stale")));
            }
            let len = doc.text().byte_len();
            let values = bulk(&edits, "propose")?;
            if !values.len().is_multiple_of(3) {
                return Err(err("edits: from, to, text triples"));
            }
            // The replacement text is copied out of the VM: bounded, before
            // any of it is, by the VM's own memory limit.
            let cap = shared_of(lua)?.limits().memory;
            let mut bytes = 0usize;
            for edit in values.chunks(3) {
                match &edit[2] {
                    Value::String(s) => bytes = bytes.saturating_add(s.as_bytes().len()),
                    _ => return Err(err("edits: `text` is a string")),
                }
            }
            if bytes > cap {
                return Err(err(format!(
                    "propose: at most {cap} bytes of text (plugin-memory-mib)"
                )));
            }
            let mut triples = Vec::with_capacity(values.len() / 3);
            for edit in values.chunks(3) {
                let (from, to) = (whole(&edit[0])?, whole(&edit[1])?);
                let text = match &edit[2] {
                    Value::String(s) => s.to_str()?.to_owned(),
                    _ => return Err(err("edits: `text` is a string")),
                };
                if to < from {
                    return Err(err("edits: from <= to"));
                }
                triples.push((from..to, text));
            }
            let changes = ChangeSet::from_edits(len, triples).map_err(ext)?;
            match ed.propose(
                view,
                Revision::from_raw(revision),
                Transaction::new(changes, None),
            ) {
                Ok(r) => {
                    noted(lua, redraw());
                    Ok((Some(r.get()), None))
                }
                Err(ProposeError::Stale { .. }) => Ok((None, Some("stale"))),
                Err(e) => Err(ext(e)),
            }
        },
    );
    // `ed:state(view, key)` reads, `ed:state(view, key, value)` keeps.
    reg.add_method_mut(
        "state",
        |lua, ed, (view, key, value): (AnyUserData, String, Option<Value>)| {
            let view = view_of(&view)?;
            let owner = ed.acting();
            match value {
                Some(value) => {
                    let kept: Arc<dyn Any> = Arc::new(Kept(lua.create_registry_value(value)?));
                    ed.set_view_state(view, owner, &key, kept).map_err(ext)?;
                    Ok(Value::Nil)
                }
                None => match ed
                    .view_state(view, owner, &key)
                    .and_then(|v| v.downcast_ref::<Kept>())
                {
                    Some(Kept(k)) => lua.registry_value::<Value>(k),
                    None => Ok(Value::Nil),
                },
            }
        },
    );
    reg.add_method_mut(
        "clear_state",
        |_, ed, (view, key): (AnyUserData, String)| {
            let view = view_of(&view)?;
            let owner = ed.acting();
            ed.remove_view_state(view, owner, &key);
            Ok(())
        },
    );
}
