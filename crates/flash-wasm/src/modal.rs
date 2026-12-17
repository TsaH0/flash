//! Host functions for modal keymaps (ADR-015): every selection, edits as
//! one transaction, the next key, counts and registers for the commands a
//! plugin runs, regex search, positions that follow edits, and a plugin's
//! own `:` language and search syntax.

use std::cell::RefCell;
use std::num::NonZeroUsize;
use std::rc::{Rc, Weak};

use flash_core::marker::{MarkerId, MarkerSpec};
use flash_core::search::Matcher;
use flash_core::{Assoc, Context, DocumentId, Editor, Effects, Range, Selection};
use serde::Serialize;
use slotmap::Key;
use wasmi::{Caller, Linker};

use crate::guest::{read_bytes, read_str, write_out};
use crate::{HostInner, PluginStoreData, WasmPlugin, settle_callback};

/// Commands one callback may queue to run after it.
const MAX_DEFERRED: usize = 256;

/// Marks one plugin may keep.
const MAX_MARKS: usize = 4096;

/// A command to run once the plugin's callback has returned.
pub(crate) struct Deferred {
    name: String,
    arg: String,
    count: Option<NonZeroUsize>,
    register: Option<char>,
}

/// A plugin's mark: a point that follows edits. `local` names are per
/// document.
pub(crate) struct Mark {
    name: String,
    local: bool,
    doc: DocumentId,
    marker: MarkerId,
}

// What goes back and forth with every key is passed as little-endian u32
// words (and text after them), not as JSON: reading and writing JSON in
// the interpreter costs more than the rest of a key.

/// A missing number among the words.
const NONE: u32 = u32::MAX;

fn word(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(NONE)
}

fn bytes_of(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|w| w.to_le_bytes()).collect()
}

/// Words and text read from a plugin.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(head)
    }

    fn word(&mut self) -> Option<usize> {
        let bytes = self.take(4)?.try_into().ok()?;
        usize::try_from(u32::from_le_bytes(bytes)).ok()
    }

    /// `n` groups of `K` words. `None` if there are not as many.
    fn words<const K: usize>(&mut self, n: usize) -> Option<Vec<[usize; K]>> {
        let bytes = self.take(n.checked_mul(4 * K)?)?;
        let mut words = Reader(bytes);
        (0..n)
            .map(|_| {
                let mut group = [0; K];
                for w in &mut group {
                    *w = words.word()?;
                }
                Some(group)
            })
            .collect()
    }

    fn text(&mut self, n: usize) -> Option<String> {
        std::str::from_utf8(self.take(n)?).ok().map(str::to_owned)
    }
}

/// `primary`, how many, and each range's anchor, head and goal column.
fn pack_selection(sel: &Selection) -> Vec<u8> {
    let mut words = vec![word(sel.primary_index()), word(sel.ranges().len())];
    for r in sel.ranges() {
        words.extend([
            word(r.anchor()),
            word(r.head()),
            r.goal_column().map_or(NONE, word),
        ]);
    }
    bytes_of(&words)
}

fn read_selection(from: &mut Reader<'_>) -> Option<Selection> {
    let (primary, n) = (from.word()?, from.word()?);
    let ranges = from.words::<3>(n)?.into_iter().map(|[a, h, goal]| {
        Range::new(a, h).with_goal_column(Some(goal).filter(|&g| g != NONE as usize))
    });
    Selection::new(ranges, primary).ok()
}

/// Edits as one transaction: whether they join the open undo group, as
/// typing does, and the selection afterwards, in the new text.
struct WasmEdits {
    group: bool,
    selection: Option<Selection>,
    edits: Vec<(std::ops::Range<usize>, String)>,
}

impl WasmEdits {
    /// `group`, how many edits, each one's start, end and text length, the
    /// selection (as [`pack_selection`]; of no ranges for none), and the
    /// texts.
    fn read(from: &mut Reader<'_>) -> Option<WasmEdits> {
        let (group, n) = (from.word()? != 0, from.word()?);
        let places = from.words::<3>(n)?;
        let selection = match from.0.get(4..8)? {
            [0, 0, 0, 0] => from.take(8).map(|_| None)?,
            _ => Some(read_selection(from)?),
        };
        let edits = places
            .into_iter()
            .map(|[s, e, len]| Some((s..e, from.text(len)?)))
            .collect::<Option<_>>()?;
        Some(WasmEdits {
            group,
            selection,
            edits,
        })
    }
}

#[derive(Debug, Serialize)]
struct WasmMark<'a> {
    name: &'a str,
    local: bool,
    doc_id: u64,
    offset: usize,
}

/// Runs what a callback queued with `run_command_with(.., after)`, the
/// plugin free again: such a command may call back into it.
pub(crate) fn run_deferred(editor: &mut Editor, queued: Vec<Deferred>) -> Effects {
    let mut fx = Effects::default();
    for d in queued {
        fx = fx.or(run_with(editor, &d));
    }
    fx
}

fn run_with(ed: &mut Editor, d: &Deferred) -> Effects {
    let cx = Context {
        count: d.count,
        arg: Some(d.arg.as_str()).filter(|a| !a.is_empty()),
        ..Context::default()
    };
    ed.run_named_with(&d.name, &cx, d.register)
}

/// Calls `flash_on_command_line` with a `:` line: `None` if the plugin
/// leaves it to the editor.
fn invoke_line(
    plugin_weak: &Weak<RefCell<WasmPlugin>>,
    host_weak: &Weak<RefCell<HostInner>>,
    editor: &mut Editor,
    line: &str,
) -> Option<Effects> {
    let (plugin_rc, host_rc) = (plugin_weak.upgrade()?, host_weak.upgrade()?);
    let (editor_cell, fuel) = {
        let h = host_rc.borrow();
        (
            Rc::clone(&h.editor_cell),
            super::command_budget(h.limits, editor),
        )
    };
    let (taken, done) = {
        let _guard = editor_cell.enter(editor).ok()?;
        let mut plugin = plugin_rc.try_borrow_mut().ok()?;
        let func = plugin.on_command_line?;
        let _ = plugin.store.set_fuel(fuel);
        plugin.store.data_mut().effects = Effects::default();
        let (ptr, len) = super::write_guest(&mut plugin, line.as_bytes()).ok()?;
        let res = func.call(&mut plugin.store, (ptr, len));
        super::free_guest(&mut plugin, ptr, len);
        let taken = !matches!(res, Ok(0));
        let done = super::finish_callback(&mut plugin, res.map(drop).map_err(|e| e.to_string()));
        (taken, done)
    };
    let fx = settle_callback(editor, done);
    taken.then_some(fx)
}

/// Calls `flash_search_pattern` with a typed pattern: the regex it means.
/// A pure function: the editor is not lent.
fn invoke_search_pattern(
    plugin_weak: &Weak<RefCell<WasmPlugin>>,
    host_weak: &Weak<RefCell<HostInner>>,
    typed: &str,
) -> Option<String> {
    let (plugin_rc, host_rc) = (plugin_weak.upgrade()?, host_weak.upgrade()?);
    let fuel = host_rc.borrow().limits.render_fuel;
    let mut plugin = plugin_rc.try_borrow_mut().ok()?;
    let func = plugin.search_pattern?;
    let _ = plugin.store.set_fuel(fuel);
    let (ptr, len) = super::write_guest(&mut plugin, typed.as_bytes()).ok()?;
    let packed = func.call(&mut plugin.store, (ptr, len));
    super::free_guest(&mut plugin, ptr, len);
    let packed = packed.ok().filter(|&p| p != 0)? as u64;
    let (ptr, len) = ((packed >> 32) as u32, packed as u32);
    let text = crate::guest::guest_str(plugin.memory.data(&plugin.store), ptr as i32, len as i32);
    super::free_guest(&mut plugin, ptr as i32, len as i32);
    text
}

/// The marks' namespace for the plugin, registered on first use.
fn mark_namespace(
    caller: &mut Caller<'_, PluginStoreData>,
) -> Option<flash_core::marker::Namespace> {
    let owner = caller.data().owner;
    let name = format!("wasm-marks-{}", owner.get());
    if let Some(ns) = caller.data().namespaces.get(&name) {
        return Some(*ns);
    }
    let ns = caller
        .data()
        .editor_cell
        .with_editor(|ed| ed.register_namespace(&name, owner).ok())??;
    caller.data_mut().namespaces.insert(name, ns);
    Some(ns)
}

fn focused_doc(caller: &Caller<'_, PluginStoreData>) -> Option<DocumentId> {
    caller
        .data()
        .editor_cell
        .with_editor(|ed| Some(ed.view(ed.focus()?)?.doc()))
        .flatten()
}

/// Where a mark is now; `None` once its document closed.
fn mark_at(ed: &Editor, mark: &Mark) -> Option<usize> {
    Some(ed.document(mark.doc)?.markers().get(mark.marker)?.start)
}

pub(crate) fn register(linker: &mut Linker<PluginStoreData>) -> Result<(), wasmi::Error> {
    // `read_key(command)`: the next key goes to `command` as its argument.
    linker.func_wrap(
        "flash",
        "read_key",
        |mut caller: Caller<'_, PluginStoreData>, ptr: i32, len: i32| -> i32 {
            let Some(name) = read_str(&caller, ptr, len) else {
                return -1;
            };
            match caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.read_key(&name))
            {
                Some(Ok(fx)) => {
                    caller.data_mut().effects = caller.data().effects.or(fx);
                    0
                }
                _ => -1,
            }
        },
    )?;

    // `read_line(label, initial, command)`: a line typed goes to `command`.
    linker.func_wrap(
        "flash",
        "read_line",
        |mut caller: Caller<'_, PluginStoreData>,
         label_ptr: i32,
         label_len: i32,
         init_ptr: i32,
         init_len: i32,
         ptr: i32,
         len: i32|
         -> i32 {
            let (Some(label), Some(initial), Some(name)) = (
                read_str(&caller, label_ptr, label_len),
                read_str(&caller, init_ptr, init_len),
                read_str(&caller, ptr, len),
            ) else {
                return -1;
            };
            match caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.read_line(&label, &initial, &name))
            {
                Some(Ok(fx)) => {
                    caller.data_mut().effects = caller.data().effects.or(fx);
                    0
                }
                _ => -1,
            }
        },
    )?;

    // `stop_replay()`: the macro replaying ends here.
    linker.func_wrap(
        "flash",
        "stop_replay",
        |caller: Caller<'_, PluginStoreData>| {
            caller.data().editor_cell.with_editor(Editor::stop_replay);
        },
    )?;

    linker.func_wrap(
        "flash",
        "command_count",
        |caller: Caller<'_, PluginStoreData>| -> i32 {
            caller
                .data()
                .count
                .map_or(0, |n| i32::try_from(n.get()).unwrap_or(i32::MAX))
        },
    )?;

    linker.func_wrap(
        "flash",
        "command_register",
        |caller: Caller<'_, PluginStoreData>| -> i32 {
            caller.data().register.map_or(0, |c| c as i32)
        },
    )?;

    // A register's pieces, one per selection it was taken from: how many,
    // their lengths, and their texts.
    linker.func_wrap(
        "flash",
        "register_pieces",
        |mut caller: Caller<'_, PluginStoreData>, name: i32, out_ptr: i32, out_cap: i32| -> i32 {
            let packed = char::from_u32(name as u32).and_then(|name| {
                caller
                    .data()
                    .editor_cell
                    .with_editor(|ed| ed.read_register(name, ed.focus()?).ok())
                    .flatten()
                    .map(|pieces| {
                        let mut words = vec![word(pieces.len())];
                        words.extend(pieces.iter().map(|p| word(p.len())));
                        let mut bytes = bytes_of(&words);
                        bytes.extend(pieces.iter().flat_map(|p| p.as_bytes()));
                        bytes
                    })
            });
            match packed {
                Some(packed) => write_out(&mut caller, out_ptr, out_cap, &packed),
                None => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "set_register_pieces",
        |mut caller: Caller<'_, PluginStoreData>, name: i32, ptr: i32, len: i32| -> i32 {
            let (Some(name), Some(pieces)) = (
                char::from_u32(name as u32),
                read_bytes(&caller, ptr, len).and_then(|bytes| {
                    let mut from = Reader(&bytes);
                    let n = from.word()?;
                    let lens = from.words::<1>(n)?;
                    lens.into_iter()
                        .map(|[len]| from.text(len))
                        .collect::<Option<Vec<_>>>()
                }),
            ) else {
                return -1;
            };
            let written = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.write_register(name, pieces));
            caller.data_mut().effects.requests = true;
            if matches!(written, Some(Ok(()))) {
                0
            } else {
                -1
            }
        },
    )?;

    // `yank_flash(ranges)`: highlights them (how many, each one's start and
    // end) as just copied.
    linker.func_wrap(
        "flash",
        "yank_flash",
        |mut caller: Caller<'_, PluginStoreData>, ptr: i32, len: i32| -> i32 {
            let Some(ranges) = read_bytes(&caller, ptr, len).and_then(|bytes| {
                let mut from = Reader(&bytes);
                let n = from.word()?;
                from.words::<2>(n)
            }) else {
                return -1;
            };
            let fx = caller.data().editor_cell.with_editor(|ed| {
                let view = ed.focus()?;
                let ranges = ranges.into_iter().map(|[s, e]| Range::new(s, e)).collect();
                Some(ed.flash_yank(view, ranges))
            });
            match fx.flatten() {
                Some(fx) => {
                    caller.data_mut().effects = caller.data().effects.or(fx);
                    0
                }
                None => -1,
            }
        },
    )?;

    // `run_command_with(name, arg, count, register, after)`: `run_command`
    // with a count (0: none) and a register (0: none); `after` queues it
    // until the plugin's callback returns.
    linker.func_wrap(
        "flash",
        "run_command_with",
        |mut caller: Caller<'_, PluginStoreData>,
         name_ptr: i32,
         name_len: i32,
         arg_ptr: i32,
         arg_len: i32,
         count: i32,
         register: i32,
         after: i32|
         -> i32 {
            let (Some(name), Some(arg)) = (
                read_str(&caller, name_ptr, name_len),
                read_str(&caller, arg_ptr, arg_len),
            ) else {
                return -1;
            };
            let command = Deferred {
                name,
                arg,
                count: usize::try_from(count).ok().and_then(NonZeroUsize::new),
                register: char::from_u32(register as u32).filter(|&c| c != '\0'),
            };
            let known = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.commands().id(&command.name).is_some())
                == Some(true);
            if after != 0 {
                let queue = &mut caller.data_mut().deferred;
                if !known || queue.len() >= MAX_DEFERRED {
                    return -1;
                }
                queue.push(command);
                return 0;
            }
            let fx = caller
                .data()
                .editor_cell
                .with_editor(|ed| run_with(ed, &command));
            if let Some(fx) = fx {
                caller.data_mut().effects = caller.data().effects.or(fx);
            }
            if known { 0 } else { -1 }
        },
    )?;

    linker.func_wrap(
        "flash",
        "selections_get",
        |mut caller: Caller<'_, PluginStoreData>, out_ptr: i32, out_cap: i32| -> i32 {
            let packed = caller
                .data()
                .editor_cell
                .with_editor(|ed| Some(pack_selection(ed.selection(ed.focus()?)?)))
                .flatten();
            match packed {
                Some(packed) => write_out(&mut caller, out_ptr, out_cap, &packed),
                None => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "selections_set",
        |mut caller: Caller<'_, PluginStoreData>, ptr: i32, len: i32| -> i32 {
            let sel =
                read_bytes(&caller, ptr, len).and_then(|bytes| read_selection(&mut Reader(&bytes)));
            let Some(sel) = sel else {
                return -1;
            };
            let ok = caller.data().editor_cell.with_editor(|ed| {
                let view = ed.focus()?;
                ed.set_selection(view, sel).ok()
            });
            caller.data_mut().effects.selection = true;
            if ok.flatten().is_some() { 0 } else { -1 }
        },
    )?;

    // `change_origin_set(selections)`: what undoing the next change
    // selects, when a command moves the cursor before the typing it starts.
    linker.func_wrap(
        "flash",
        "change_origin_set",
        |caller: Caller<'_, PluginStoreData>, ptr: i32, len: i32| -> i32 {
            let sel =
                read_bytes(&caller, ptr, len).and_then(|bytes| read_selection(&mut Reader(&bytes)));
            let ok = sel.and_then(|sel| {
                caller.data().editor_cell.with_editor(|ed| {
                    let view = ed.focus()?;
                    ed.set_change_origin(view, sel).ok()
                })?
            });
            if ok.is_some() { 0 } else { -1 }
        },
    )?;

    // `redo_origin()`: the byte the cursor was at before the change redo
    // would make again; -1 with none.
    linker.func_wrap(
        "flash",
        "redo_origin",
        |caller: Caller<'_, PluginStoreData>| -> i32 {
            caller
                .data()
                .editor_cell
                .with_editor(|ed| {
                    let (_, doc) = ed.view_document(ed.focus()?)?;
                    let r = doc.redo_origin()?.primary();
                    i32::try_from(r.anchor().min(r.head())).ok()
                })
                .flatten()
                .unwrap_or(-1)
        },
    )?;

    linker.func_wrap(
        "flash",
        "buffer_edit",
        |mut caller: Caller<'_, PluginStoreData>, ptr: i32, len: i32| -> i32 {
            let Some(spec) = read_bytes(&caller, ptr, len)
                .and_then(|bytes| WasmEdits::read(&mut Reader(&bytes)))
            else {
                return -1;
            };
            let fx = caller.data().editor_cell.with_editor(|ed| {
                let view = ed.focus()?;
                match ed.apply_edits(view, spec.edits, spec.selection, spec.group) {
                    Ok(fx) => Some(fx),
                    Err(e) => {
                        ed.notify(e);
                        None
                    }
                }
            });
            match fx.flatten() {
                Some(fx) => {
                    caller.data_mut().effects = caller.data().effects.or(fx);
                    0
                }
                None => {
                    caller.data_mut().effects.message = true;
                    -1
                }
            }
        },
    )?;

    // `line_info(by_offset, at, out)`: the line numbered `at`, or holding
    // the byte `at`, as four i32: line, start, end, start of the next.
    linker.func_wrap(
        "flash",
        "line_info",
        |mut caller: Caller<'_, PluginStoreData>, by_offset: i32, at: i32, out: i32| -> i32 {
            let Ok(at) = usize::try_from(at) else {
                return -1;
            };
            let info = caller
                .data()
                .editor_cell
                .with_editor(|ed| {
                    let (_, doc) = ed.view_document(ed.focus()?)?;
                    let text = doc.text();
                    let line = if by_offset != 0 {
                        text.line_of_offset(at).ok()?
                    } else {
                        at
                    };
                    let range = text.line_range(line).ok()?;
                    let next = text.line_range_with_terminator(line).ok()?.end;
                    Some([line, range.start, range.end, next])
                })
                .flatten();
            let Some(info) = info else {
                return -1;
            };
            let mut bytes = [0u8; 16];
            for (chunk, n) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(info) {
                *chunk = word(n).to_le_bytes();
            }
            write_out(&mut caller, out, 16, &bytes).min(0)
        },
    )?;

    // `buffer_search(pattern, start, end, limit)`: the matches
    // starting in the range: how many, how many groups each has (the match
    // first), and each group's start and end, all ones for one that took no
    // part. A pattern
    // that does not compile: -1, and why as the message.
    linker.func_wrap(
        "flash",
        "buffer_search",
        |mut caller: Caller<'_, PluginStoreData>,
         ptr: i32,
         len: i32,
         start: i32,
         end: i32,
         limit: i32,
         out_ptr: i32,
         out_cap: i32|
         -> i32 {
            let Some(pattern) = read_str(&caller, ptr, len) else {
                return -1;
            };
            let found = caller.data().editor_cell.with_editor(|ed| {
                let matcher = match Matcher::new(&pattern) {
                    Ok(m) => m,
                    Err(e) => {
                        ed.notify(e);
                        return None;
                    }
                };
                let (_, doc) = ed.view_document(ed.focus()?)?;
                let text = doc.text();
                let clamp = |n: i32| text.floor_char_boundary(usize::try_from(n).unwrap_or(0));
                matcher
                    .captures_in(
                        text,
                        clamp(start)..clamp(end),
                        usize::try_from(limit).unwrap_or(0),
                    )
                    .ok()
            });
            let Some(found) = found.flatten() else {
                caller.data_mut().effects.message = true;
                return -1;
            };
            let mut words = vec![
                word(found.len()),
                found.first().map_or(0, |m| word(m.len())),
            ];
            for group in found.iter().flatten() {
                words.extend(
                    group
                        .as_ref()
                        .map_or([NONE; 2], |g| [word(g.start), word(g.end)]),
                );
            }
            write_out(&mut caller, out_ptr, out_cap, &bytes_of(&words))
        },
    )?;

    // `last_find()`: the editor's last find-a-character motion, as its
    // character, plus 1 << 32 if it stopped before it and 1 << 33 if it
    // went backward; -1 if there was none.
    linker.func_wrap(
        "flash",
        "last_find",
        |caller: Caller<'_, PluginStoreData>| -> i64 {
            caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.last_find())
                .flatten()
                .map_or(-1, |(ch, till, back)| {
                    i64::from(u32::from(ch)) | i64::from(till) << 32 | i64::from(back) << 33
                })
        },
    )?;

    // `buffer_id()`: the focused buffer's `doc_id`; -1 with none.
    linker.func_wrap(
        "flash",
        "buffer_id",
        |caller: Caller<'_, PluginStoreData>| -> i64 {
            focused_doc(&caller).map_or(-1, |doc| doc.data().as_ffi() as i64)
        },
    )?;

    // `indent_unit(out, cap)`: one level of the buffer's indentation, 0
    // bytes if its text does not show one clearly.
    linker.func_wrap(
        "flash",
        "indent_unit",
        |mut caller: Caller<'_, PluginStoreData>, out_ptr: i32, out_cap: i32| -> i32 {
            let unit = caller
                .data()
                .editor_cell
                .with_editor(|ed| {
                    let (_, doc) = ed.view_document(ed.focus()?)?;
                    flash_core::indent::detect(doc.text()).map(|style| style.unit())
                })
                .flatten()
                .unwrap_or_default();
            write_out(&mut caller, out_ptr, out_cap, unit.as_bytes())
        },
    )?;

    // `set_search(typed, regex)`: what `search-next` finds and the view
    // highlights; the `/` register reads `typed`.
    linker.func_wrap(
        "flash",
        "set_search",
        |mut caller: Caller<'_, PluginStoreData>,
         ptr: i32,
         len: i32,
         regex_ptr: i32,
         regex_len: i32|
         -> i32 {
            let (Some(typed), Some(regex)) = (
                read_str(&caller, ptr, len),
                read_str(&caller, regex_ptr, regex_len),
            ) else {
                return -1;
            };
            let set = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.set_search_pattern(&typed, &regex));
            match set {
                Some(Ok(fx)) => {
                    caller.data_mut().effects = caller.data().effects.or(fx);
                    0
                }
                _ => -1,
            }
        },
    )?;

    // Marks: named points that follow edits.
    linker.func_wrap(
        "flash",
        "mark_set",
        |mut caller: Caller<'_, PluginStoreData>,
         ptr: i32,
         len: i32,
         local: i32,
         offset: i32|
         -> i32 {
            let (Some(name), Ok(offset)) = (read_str(&caller, ptr, len), usize::try_from(offset))
            else {
                return -1;
            };
            let (Some(ns), Some(doc)) = (mark_namespace(&mut caller), focused_doc(&caller)) else {
                return -1;
            };
            let (local, owner) = (local != 0, caller.data().owner);
            let marker = caller
                .data()
                .editor_cell
                .with_editor(|ed| {
                    let spec = MarkerSpec {
                        end_gravity: Assoc::After,
                        ..MarkerSpec::new(offset, offset, ns, owner)
                    };
                    ed.add_marker(doc, spec).ok()
                })
                .flatten();
            let Some(marker) = marker else {
                return -1;
            };
            let mut marks = std::mem::take(&mut caller.data_mut().marks);
            let same = |m: &Mark| m.name == name && m.local == local && (!local || m.doc == doc);
            let old = marks.iter().position(same).map(|i| marks.swap_remove(i));
            marks.push(Mark {
                name,
                local,
                doc,
                marker,
            });
            caller.data().editor_cell.with_editor(|ed| {
                if let Some(old) = old {
                    ed.remove_marker(old.doc, old.marker);
                }
                if marks.len() > MAX_MARKS {
                    marks.retain(|m| ed.document(m.doc).is_some());
                }
            });
            caller.data_mut().marks = marks;
            0
        },
    )?;

    linker.func_wrap(
        "flash",
        "mark_del",
        |mut caller: Caller<'_, PluginStoreData>, ptr: i32, len: i32, local: i32| -> i32 {
            let (Some(name), doc) = (read_str(&caller, ptr, len), focused_doc(&caller)) else {
                return -1;
            };
            let local = local != 0;
            let marks = &mut caller.data_mut().marks;
            let Some(i) = marks
                .iter()
                .position(|m| m.name == name && m.local == local && (!local || Some(m.doc) == doc))
            else {
                return -1;
            };
            let old = marks.swap_remove(i);
            caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.remove_marker(old.doc, old.marker));
            0
        },
    )?;

    // Every live mark: the global ones and the focused document's, as a
    // JSON array of `{name, local, doc_id, offset}`.
    linker.func_wrap(
        "flash",
        "marks_get",
        |mut caller: Caller<'_, PluginStoreData>, out_ptr: i32, out_cap: i32| -> i32 {
            let doc = focused_doc(&caller);
            let data = caller.data();
            let json = data
                .editor_cell
                .with_editor(|ed| {
                    let marks: Vec<WasmMark<'_>> = data
                        .marks
                        .iter()
                        .filter(|m| !m.local || Some(m.doc) == doc)
                        .filter_map(|m| {
                            Some(WasmMark {
                                name: &m.name,
                                local: m.local,
                                doc_id: m.doc.data().as_ffi(),
                                offset: mark_at(ed, m)?,
                            })
                        })
                        .collect();
                    serde_json::to_vec(&marks).ok()
                })
                .flatten();
            match json {
                Some(json) => write_out(&mut caller, out_ptr, out_cap, &json),
                None => -1,
            }
        },
    )?;

    // `track_ranges(ranges)`: follows them (how many, each one's start and
    // end) in the focused document through edits, in place of those
    // tracked before.
    linker.func_wrap(
        "flash",
        "track_ranges",
        |mut caller: Caller<'_, PluginStoreData>, ptr: i32, len: i32| -> i32 {
            let ranges = read_bytes(&caller, ptr, len).and_then(|bytes| {
                let mut from = Reader(&bytes);
                let n = from.word()?;
                from.words::<2>(n)
            });
            let (Some(ranges), Some(ns), Some(doc)) =
                (ranges, mark_namespace(&mut caller), focused_doc(&caller))
            else {
                return -1;
            };
            let owner = caller.data().owner;
            let old = std::mem::take(&mut caller.data_mut().tracked);
            let ids = caller.data().editor_cell.with_editor(|ed| {
                for (doc, id) in old {
                    ed.remove_marker(doc, id);
                }
                let specs = ranges.into_iter().map(|[start, end]| MarkerSpec {
                    end_gravity: Assoc::After,
                    ..MarkerSpec::new(start, end, ns, owner)
                });
                ed.add_markers(doc, specs).ok()
            });
            let Some(ids) = ids.flatten() else {
                return -1;
            };
            caller.data_mut().tracked = ids.into_iter().map(|id| (doc, id)).collect();
            0
        },
    )?;

    // `tracked_range(i, out)`: where range `i` is now, as two i32; -1 if
    // it is gone.
    linker.func_wrap(
        "flash",
        "tracked_range",
        |mut caller: Caller<'_, PluginStoreData>, i: i32, out: i32| -> i32 {
            let data = caller.data();
            let range = usize::try_from(i)
                .ok()
                .and_then(|i| data.tracked.get(i).copied())
                .and_then(|(doc, id)| {
                    data.editor_cell
                        .with_editor(|ed| {
                            ed.document(doc)?
                                .markers()
                                .get(id)
                                .map(|m| (m.start, m.end))
                        })
                        .flatten()
                });
            match range {
                Some((s, e)) => {
                    write_out(&mut caller, out, 8, &bytes_of(&[word(s), word(e)])).min(0)
                }
                None => -1,
            }
        },
    )?;

    // `whole_keys()`: the plugin's keys never wait on those of the layers
    // under it.
    linker.func_wrap(
        "flash",
        "whole_keys",
        |caller: Caller<'_, PluginStoreData>| -> i32 {
            let owner = caller.data().owner;
            let set = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.set_whole_keys(owner));
            if matches!(set, Some(Ok(()))) { 0 } else { -1 }
        },
    )?;

    // `register_command_line()`: `flash_on_command_line(ptr, len)` reads
    // every `:` line first; 0 leaves it to the editor.
    linker.func_wrap(
        "flash",
        "register_command_line",
        |caller: Caller<'_, PluginStoreData>| -> i32 {
            let data = caller.data();
            let owner = data.owner;
            let (host, plugin) = (data.host_weak.clone(), data.self_weak.clone());
            data.editor_cell
                .with_editor(|ed| {
                    ed.set_line_handler(owner, move |ed, line| {
                        invoke_line(&plugin, &host, ed, line)
                    })
                    .map_or(-1, |()| 0)
                })
                .unwrap_or(-1)
        },
    )?;

    // `register_search_syntax()`: `flash_search_pattern(ptr, len)` gives
    // the regex a typed search pattern means (0: as typed).
    linker.func_wrap(
        "flash",
        "register_search_syntax",
        |caller: Caller<'_, PluginStoreData>| -> i32 {
            let data = caller.data();
            let owner = data.owner;
            let (host, plugin) = (data.host_weak.clone(), data.self_weak.clone());
            data.editor_cell
                .with_editor(|ed| {
                    ed.set_search_syntax(owner, move |typed| {
                        invoke_search_pattern(&plugin, &host, typed)
                    })
                    .map_or(-1, |()| 0)
                })
                .unwrap_or(-1)
        },
    )?;

    Ok(())
}
