//! Buffer text, edits, selections, and the open buffers.

use std::path::PathBuf;

use flash_core::{ChangeSetBuilder, DocumentId, Place, Range, Selection, Transaction};
use slotmap::{Key, KeyData};
use wasmi::{Caller, Linker};

use crate::PluginStoreData;
use crate::calls::invoke_save;
use crate::guest::{read_str, write_out};

/// Registers this module's imports.
pub(super) fn register(linker: &mut Linker<PluginStoreData>) -> Result<(), wasmi::Error> {
    linker.func_wrap(
        "flash",
        "get_buffer_info",
        |mut caller: Caller<'_, PluginStoreData>, out_ptr: i32, out_cap: i32| -> i32 {
            let json = caller
                .data()
                .editor_cell
                .with_editor(|ed| {
                    let Some(view) = ed.focus() else {
                        return "{}".to_owned();
                    };
                    let Some((v, doc)) = ed.view_document(view) else {
                        return "{}".to_owned();
                    };
                    let mode = ed
                        .modes()
                        .info(v.mode())
                        .map(|m| m.name)
                        .unwrap_or("normal");
                    serde_json::json!({
                        "doc_id": v.doc().data().as_ffi(),
                        "path": doc.path().map(|p| p.display().to_string()),
                        "name": doc.name().map(str::to_owned).or_else(|| doc.path().and_then(|p| p.file_name()).and_then(|s| s.to_str()).map(str::to_owned)).unwrap_or_else(|| "[scratch]".to_owned()),
                        "lines": doc.text().line_count(),
                        "bytes": doc.text().byte_len(),
                        "modified": doc.is_modified(),
                        "mode": mode,
                    })
                    .to_string()
                })
                .unwrap_or_else(|| "{}".to_owned());
            write_out(&mut caller, out_ptr, out_cap, json.as_bytes())
        },
    )?;

    linker.func_wrap(
        "flash",
        "buffer_text",
        |mut caller: Caller<'_, PluginStoreData>, out_ptr: i32, out_cap: i32| -> i32 {
            if out_cap == 0 {
                return caller
                    .data()
                    .editor_cell
                    .with_editor(|ed| {
                        let view = ed.focus()?;
                        let (_, doc) = ed.view_document(view)?;
                        Some(doc.text().byte_len() as i32)
                    })
                    .flatten()
                    .unwrap_or(0);
            }
            let content = caller
                .data()
                .editor_cell
                .with_editor(|ed| {
                    let view = ed.focus()?;
                    let (_, doc) = ed.view_document(view)?;
                    let len = doc.text().byte_len().min(out_cap.max(0) as usize);
                    let mut out = String::with_capacity(len);
                    for chunk in doc.text().chunks() {
                        if out.len() >= len {
                            break;
                        }
                        let rem = len - out.len();
                        if chunk.len() <= rem {
                            out.push_str(chunk);
                        } else {
                            let mut cut = rem;
                            while cut > 0 && !chunk.is_char_boundary(cut) {
                                cut -= 1;
                            }
                            out.push_str(&chunk[..cut]);
                            break;
                        }
                    }
                    Some(out)
                })
                .flatten()
                .unwrap_or_default();
            write_out(&mut caller, out_ptr, out_cap, content.as_bytes())
        },
    )?;

    linker.func_wrap(
        "flash",
        "buffer_slice",
        |mut caller: Caller<'_, PluginStoreData>,
         start: i32,
         end: i32,
         out_ptr: i32,
         out_cap: i32|
         -> i32 {
            if start < 0 || end < start {
                return -1;
            }
            let slice = caller
                .data()
                .editor_cell
                .with_editor(|ed| {
                    let view = ed.focus()?;
                    let (_, doc) = ed.view_document(view)?;
                    let len = doc.text().byte_len();
                    let s = (start as usize).min(len);
                    let e = (end as usize).min(len);
                    doc.text().slice(s..e).ok().map(|sl| sl.to_string())
                })
                .flatten();
            let Some(slice) = slice else {
                return -1;
            };
            write_out(&mut caller, out_ptr, out_cap, slice.as_bytes())
        },
    )?;

    linker.func_wrap(
        "flash",
        "buffer_line",
        |mut caller: Caller<'_, PluginStoreData>,
         line_idx: i32,
         out_ptr: i32,
         out_cap: i32|
         -> i32 {
            if line_idx < 0 {
                return -1;
            }
            let line = caller
                .data()
                .editor_cell
                .with_editor(|ed| {
                    let view = ed.focus()?;
                    let (_, doc) = ed.view_document(view)?;
                    let range = doc.text().line_range(line_idx as usize).ok()?;
                    doc.text().slice(range).ok().map(|sl| sl.to_string())
                })
                .flatten();
            let Some(line) = line else {
                return -1;
            };
            write_out(&mut caller, out_ptr, out_cap, line.as_bytes())
        },
    )?;

    linker.func_wrap(
        "flash",
        "buffer_replace",
        |mut caller: Caller<'_, PluginStoreData>,
         start: i32,
         end: i32,
         text_ptr: i32,
         text_len: i32|
         -> i32 {
            if start < 0 || end < start {
                return -1;
            }
            let Some(replacement) = read_str(&caller, text_ptr, text_len) else {
                return -1;
            };
            let res = caller.data().editor_cell.with_editor(|ed| {
                let view = ed.focus()?;
                let (_, doc) = ed.view_document(view)?;
                let len = doc.text().byte_len();
                let s = (start as usize).min(len);
                let e = (end as usize).min(len);
                if s > e {
                    return None;
                }
                let mut builder = ChangeSetBuilder::new(len);
                if s > 0 {
                    builder.retain(s);
                }
                if e > s {
                    builder.delete(e - s);
                }
                if !replacement.is_empty() {
                    builder.insert(&replacement);
                }
                builder.retain_rest();
                let cs = builder.finish().ok()?;
                let new_cursor = s + replacement.len();
                let txn = Transaction::new(cs, Some(Selection::point(new_cursor)));
                ed.commit(view, txn).ok()?;
                Some(())
            });
            match res {
                Some(Some(())) => {
                    caller.data_mut().effects.text = true;
                    0
                }
                _ => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "buffer_insert_at_cursor",
        |mut caller: Caller<'_, PluginStoreData>, text_ptr: i32, text_len: i32| -> i32 {
            let Some(insert_text) = read_str(&caller, text_ptr, text_len) else {
                return -1;
            };
            let res = caller.data().editor_cell.with_editor(|ed| {
                let view = ed.focus()?;
                // Where the cursor is drawn: before the block cursor's
                // grapheme in normal mode, else at the head.
                let at = ed.cursor_position(view)?;
                let (_, doc) = ed.view_document(view)?;
                let len = doc.text().byte_len();
                let pos = at.min(len);
                let mut builder = ChangeSetBuilder::new(len);
                if pos > 0 {
                    builder.retain(pos);
                }
                if !insert_text.is_empty() {
                    builder.insert(&insert_text);
                }
                builder.retain_rest();
                let cs = builder.finish().ok()?;
                let txn = Transaction::new(cs, Some(Selection::point(pos + insert_text.len())));
                ed.commit(view, txn).ok()?;
                Some(())
            });
            match res {
                Some(Some(())) => {
                    caller.data_mut().effects.text = true;
                    0
                }
                _ => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "buffer_undo",
        |mut caller: Caller<'_, PluginStoreData>| -> i32 {
            let res = caller.data().editor_cell.with_editor(|ed| {
                let view = ed.focus()?;
                ed.undo(view).ok()
            });
            match res {
                Some(Some(_)) => {
                    caller.data_mut().effects.text = true;
                    0
                }
                _ => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "buffer_redo",
        |mut caller: Caller<'_, PluginStoreData>| -> i32 {
            let res = caller.data().editor_cell.with_editor(|ed| {
                let view = ed.focus()?;
                ed.redo(view).ok()
            });
            match res {
                Some(Some(_)) => {
                    caller.data_mut().effects.text = true;
                    0
                }
                _ => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "selection_get",
        |mut caller: Caller<'_, PluginStoreData>, out_ptr: i32, out_cap: i32| -> i32 {
            let json = caller
                .data()
                .editor_cell
                .with_editor(|ed| {
                    let view = ed.focus()?;
                    let sel = ed.selection(view)?;
                    let r = sel.primary();
                    let cursor = ed.cursor_position(view)?;
                    let (v, doc) = ed.view_document(view)?;
                    let loc = v.cursor();
                    // The cursor's line, in O(log n): plugins edit the line
                    // without copying the whole buffer.
                    let text = doc.text();
                    let cursor_line = text.line_of_offset(cursor).ok()?;
                    let content = text.line_range(cursor_line).ok()?;
                    let full = text.line_range_with_terminator(cursor_line).ok()?;
                    Some(
                        serde_json::json!({
                            "anchor": r.anchor(),
                            "head": r.head(),
                            "cursor": cursor,
                            "start": r.start(),
                            "end": r.end(),
                            "line": loc.map(|l| l.line).unwrap_or(0),
                            "col": loc.map(|l| l.column).unwrap_or(0),
                            "bytes": text.byte_len(),
                            "lines": text.line_count(),
                            "line_start": content.start,
                            "line_end": content.end,
                            "line_next": full.end,
                        })
                        .to_string(),
                    )
                })
                .flatten()
                .unwrap_or_else(|| "{}".to_owned());
            write_out(&mut caller, out_ptr, out_cap, json.as_bytes())
        },
    )?;

    linker.func_wrap(
        "flash",
        "selection_set",
        |caller: Caller<'_, PluginStoreData>, anchor: i32, head: i32| -> i32 {
            if anchor < 0 || head < 0 {
                return -1;
            }
            let res = caller.data().editor_cell.with_editor(|ed| {
                let view = ed.focus()?;
                let (_, doc) = ed.view_document(view)?;
                let len = doc.text().byte_len();
                let a = (anchor as usize).min(len);
                let h = (head as usize).min(len);
                let sel = Selection::single(Range::new(a, h));
                ed.set_selection(view, sel).ok()
            });
            match res {
                Some(Some(())) => 0,
                _ => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "list_buffers",
        |mut caller: Caller<'_, PluginStoreData>, out_ptr: i32, out_cap: i32| -> i32 {
            let json = caller
                .data()
                .editor_cell
                .with_editor(|ed| {
                    let active_doc = ed
                        .focus()
                        .and_then(|v| ed.view(v))
                        .map(|v| v.doc());
                    let items: Vec<serde_json::Value> = ed
                        .documents()
                        .map(|(id, doc)| {
                            serde_json::json!({
                                "doc_id": id.data().as_ffi(),
                                "path": doc.path().map(|p| p.display().to_string()),
                                "name": doc.name().map(str::to_owned).or_else(|| doc.path().and_then(|p| p.file_name()).and_then(|s| s.to_str()).map(str::to_owned)).unwrap_or_else(|| "[scratch]".to_owned()),
                                "modified": doc.is_modified(),
                                "lines": doc.text().line_count(),
                                "bytes": doc.text().byte_len(),
                                "active": active_doc == Some(id),
                            })
                        })
                        .collect();
                    serde_json::Value::Array(items).to_string()
                })
                .unwrap_or_else(|| "[]".to_owned());
            write_out(&mut caller, out_ptr, out_cap, json.as_bytes())
        },
    )?;

    linker.func_wrap(
        "flash",
        "open_file",
        |mut caller: Caller<'_, PluginStoreData>, path_ptr: i32, path_len: i32| -> i32 {
            let Some(path) = read_str(&caller, path_ptr, path_len) else {
                return -1;
            };
            if let Some(fx) = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.open_file(PathBuf::from(path), Place::Focused))
            {
                caller.data_mut().effects = caller.data().effects.or(fx);
                0
            } else {
                -1
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "switch_buffer",
        |mut caller: Caller<'_, PluginStoreData>, doc_bits: i64| -> i32 {
            let doc_id = DocumentId::from(KeyData::from_ffi(doc_bits as u64));
            let res = caller.data().editor_cell.with_editor(|ed| {
                let existing = ed
                    .views()
                    .find(|(_, v)| v.doc() == doc_id)
                    .map(|(vid, _)| vid);
                let target_view = match existing {
                    Some(v) => v,
                    None => ed.open_view(doc_id).ok()?,
                };
                ed.set_focus(target_view).ok()
            });
            match res {
                Some(Some(())) => {
                    caller.data_mut().effects.resize = true;
                    0
                }
                _ => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "buffer_line_count",
        |caller: Caller<'_, PluginStoreData>| -> i32 {
            caller
                .data()
                .editor_cell
                .with_editor(|ed| {
                    let view = ed.focus()?;
                    let doc = ed.view(view)?.doc();
                    Some(ed.document(doc)?.text().line_count() as i32)
                })
                .flatten()
                .unwrap_or(-1)
        },
    )?;

    linker.func_wrap(
        "flash",
        "doc_text",
        |mut caller: Caller<'_, PluginStoreData>, doc_id: i64, out_ptr: i32, out_cap: i32| -> i32 {
            let doc = DocumentId::from(KeyData::from_ffi(doc_id as u64));
            let text = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.document(doc).map(|d| d.text().to_string()));
            match text {
                Some(Some(s)) => write_out(&mut caller, out_ptr, out_cap, s.as_bytes()),
                _ => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "set_buffer_language",
        |mut caller: Caller<'_, PluginStoreData>, lang_ptr: i32, lang_len: i32| -> i32 {
            let Some(lang) = read_str(&caller, lang_ptr, lang_len) else {
                return -1;
            };
            let res = caller.data().editor_cell.with_editor(|ed| {
                let view = ed.focus()?;
                let doc = ed.view(view)?.doc();
                let opt = if lang.is_empty() {
                    None
                } else {
                    Some(lang.as_str())
                };
                ed.set_language(doc, opt).ok()
            });
            match res {
                Some(Some(())) => {
                    caller.data_mut().effects.requests = true;
                    caller.data_mut().effects.markers = true;
                    0
                }
                _ => -1,
            }
        },
    )?;

    // `claim_saves(doc)`: every save of `doc` (0: the focused buffer's)
    // writes what the plugin's `flash_on_save(doc)` returns.
    linker.func_wrap(
        "flash",
        "claim_saves",
        |caller: Caller<'_, PluginStoreData>, doc_id: i64| -> i64 {
            let owner = caller.data().owner;
            let host_weak = caller.data().host_weak.clone();
            let plugin_weak = caller.data().self_weak.clone();
            caller
                .data()
                .editor_cell
                .with_editor(|ed| {
                    let doc = match doc_id {
                        0 => ed.focus().and_then(|v| ed.view(v)).map(|v| v.doc())?,
                        id => DocumentId::from(KeyData::from_ffi(id as u64)),
                    };
                    ed.claim_saves(doc, owner, move |ed, doc| {
                        invoke_save(&plugin_weak, &host_weak, ed, doc)
                    })
                    .ok()?;
                    Some(doc.data().as_ffi() as i64)
                })
                .flatten()
                .unwrap_or(-1)
        },
    )?;

    linker.func_wrap(
        "flash",
        "release_saves",
        |caller: Caller<'_, PluginStoreData>, doc_id: i64| -> i32 {
            let owner = caller.data().owner;
            let doc = DocumentId::from(KeyData::from_ffi(doc_id as u64));
            caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.release_saves(doc, owner))
                .map_or(-1, |()| 0)
        },
    )?;

    Ok(())
}
