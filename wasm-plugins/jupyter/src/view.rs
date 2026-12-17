//! How a notebook looks: cell headers, signs and output previews, redrawn when
//! editing pauses.

use std::collections::HashMap;

use flash_wasm_sdk as d;

use super::cells::{CellBounds, CellKind, cell_at_line, cell_bounds};
use super::state::{
    CellOutput, PendingRun, STATE, State, cur_cursor_line, notebook_doc, sync_cells,
};

const NS_CELLS: &str = "jupyter-cells";

/// How long after the last edit the cells are found again and redrawn:
/// typing pays nothing per key (the decorations are markers, which follow
/// their lines meanwhile).
const REFRESH_AFTER_EDIT_MS: u64 = 150;

/// How long after the cursor enters another cell the cells are redrawn
/// with it active.
const ACTIVE_CELL_REDRAW_MS: u64 = 30;

/// An edit in a notebook: its cells are redrawn once editing pauses (or
/// at once, if a redraw at once waits already: the edit was the plugin's
/// own, as a notebook's conversion to cells).
pub(super) fn schedule_refresh() {
    if STATE.with(|st| st.borrow().refresh_now) {
        return;
    }
    schedule_refresh_in(REFRESH_AFTER_EDIT_MS);
}

/// Cancels the redraw waiting, if any.
fn cancel_refresh() {
    let old = STATE.with(|st| {
        let mut st = st.borrow_mut();
        st.refresh_now = false;
        st.refresh_active = false;
        st.refresh_timer.take()
    });
    if let Some(id) = old {
        d::cancel_timer(id);
    }
}

/// The focused notebook's cells are redrawn in `ms`, in place of a redraw
/// already waiting.
pub(super) fn schedule_refresh_in(ms: u64) {
    cancel_refresh();
    let id = d::add_timer(ms, false);
    if id > 0 {
        STATE.with(|st| {
            let mut st = st.borrow_mut();
            st.refresh_timer = Some(id as u64);
            st.refresh_now = ms == 0;
        });
    } else {
        refresh_decorations(true);
    }
}

/// The cursor rests in another cell: the cells found last are drawn
/// again with it active, in [`ACTIVE_CELL_REDRAW_MS`] (a redraw waiting
/// already does it).
fn schedule_active_redraw() {
    if STATE.with(|st| st.borrow().refresh_timer.is_some()) {
        return;
    }
    let id = d::add_timer(ACTIVE_CELL_REDRAW_MS, false);
    if id > 0 {
        STATE.with(|st| {
            let mut st = st.borrow_mut();
            st.refresh_timer = Some(id as u64);
            st.refresh_active = true;
        });
    }
}

/// Redraws the cell decorations of the focused buffer, if it is a notebook
/// (only it: `decorate_lines` draws on the focused buffer). With `force`,
/// the cells are found again in the text; without, as on a cursor move,
/// the cells found last are used, and a move into another cell schedules
/// a redraw: a move copies no text and draws nothing.
pub(super) fn refresh_decorations(force: bool) {
    if let Some(doc) = notebook_doc() {
        refresh_notebook(doc, if force { Redraw::Full } else { Redraw::Move });
    }
}

/// What a redraw of a notebook's cells does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Redraw {
    /// A cursor move: finds the cursor's cell in the cells found last, and
    /// if it is another cell, schedules an [`Redraw::Active`] redraw.
    Move,
    /// Draws the cells found last (nothing was edited since), with the
    /// cursor's cell active.
    Active,
    /// Finds the cells again in the text, and draws them.
    Full,
}

/// [`refresh_decorations`] for `doc`, the focused buffer, a notebook.
pub(super) fn refresh_notebook(doc: u64, how: Redraw) {
    if how == Redraw::Move {
        // No text copied, no cell found again: this runs on every key.
        // An edit waits to be redrawn (typing): that redraw follows the
        // cursor, and the cursor is not even asked for.
        let (waiting, known) = STATE.with(|st| {
            let st = st.borrow();
            (
                st.refresh_timer.is_some(),
                st.bounds.as_ref().is_some_and(|(d, _)| *d == doc),
            )
        });
        if waiting {
            return;
        }
        let line = if known { cur_cursor_line() } else { 0 };
        let moved = STATE.with(|st| {
            let mut guard = st.borrow_mut();
            let st = &mut *guard;
            let (d, cells) = st.bounds.as_ref()?;
            if *d != doc {
                return None;
            }
            let active = (doc, cell_at_line(cells, line));
            let moved = st.last_active_cell != Some(active);
            st.last_active_cell = Some(active);
            Some(moved)
        });
        match moved {
            // The cursor went into another cell: redrawn once it rests, so
            // a held key through a long notebook does not redraw every cell
            // it passes.
            Some(true) => schedule_active_redraw(),
            Some(false) => {}
            // No cells found yet for this notebook: found on the command
            // budget (an event's is for a frame).
            None => schedule_refresh_in(0),
        }
        return;
    }
    let line = cur_cursor_line();
    let cached = how == Redraw::Active
        && STATE.with(|st| st.borrow().bounds.as_ref().is_some_and(|(d, _)| *d == doc));
    if !cached {
        cancel_refresh();
        let cells = cell_bounds(&d::buffer_text());
        sync_cells(doc, &cells.iter().map(|c| c.sig).collect::<Vec<_>>());
        STATE.with(|st| st.borrow_mut().bounds = Some((doc, cells)));
    }
    // Drawn from the state in place: a notebook's outputs (images too)
    // are not copied for it.
    let no_outputs = HashMap::new();
    let json = STATE.with(|st| {
        let mut guard = st.borrow_mut();
        let st = &mut *guard;
        let (_, cells) = st.bounds.as_ref()?;
        let active = cell_at_line(cells, line);
        st.last_active_cell = Some((doc, active));
        let st = &*st;
        let outputs = st.notebooks.get(&doc).map_or(&no_outputs, |nb| &nb.outputs);
        let running = running_cells(st, doc);
        Some(decorations_json(
            cells,
            active,
            &running,
            outputs,
            &kernel_label(st),
        ))
    });
    if let Some(json) = json {
        d::overlay_clear(NS_CELLS);
        d::decorate_lines_json(NS_CELLS, &json);
    }
}

/// The cells of notebook `doc` that run now (each run its own process,
/// so several can).
fn running_cells(st: &State, doc: u64) -> Vec<usize> {
    st.pending_runs
        .values()
        .filter_map(|run| match run {
            PendingRun::ExecCell {
                doc: d, cell_index, ..
            } if *d == doc => *cell_index,
            _ => None,
        })
        .collect()
}

/// The name of the kernel the cells run on: as the status line shows it
/// (Colab's when `:colab-use-as-kernel` chose it), else the one picked.
pub(super) fn kernel_label(st: &State) -> String {
    d::get_global_var("jupyter.kernel")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| st.kernel_short.clone())
}

/// `n` in decimal, without the formatting machinery (slow interpreted,
/// and this runs once per notebook line).
fn push_decimal(out: &mut String, mut n: usize) {
    let mut digits = [0u8; 20];
    let mut i = digits.len();
    loop {
        i -= 1;
        digits[i] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    for &b in &digits[i..] {
        out.push(b as char);
    }
}

/// `s` as a JSON string, quoted.
fn push_json_str(out: &mut String, s: &str) {
    out.push_str(&serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into()));
}

/// The `decorate_lines` JSON for `cells`: each header's sign, row scope and
/// badge, each body line's rail sign, and a code cell's first output line
/// at the end of its last line. Written directly: a notebook has a
/// decoration per line, and building and serializing a struct for each
/// cost more than the rest of a redraw.
fn decorations_json(
    cells: &[CellBounds],
    active_idx: usize,
    running: &[usize],
    outputs: &HashMap<usize, CellOutput>,
    kernel_label: &str,
) -> String {
    let total = cells.len();
    let lines = cells.last().map_or(0, |c| c.end_line + 1);
    let mut out = String::with_capacity(64 * lines + 128 * total);
    out.push('[');
    let mut first = true;
    let mut sep = |out: &mut String| {
        if !first {
            out.push(',');
        }
        first = false;
    };
    for (index, cell) in cells.iter().enumerate() {
        let is_active = index == active_idx;
        let is_running = running.contains(&index);
        let out_cell = outputs.get(&index);

        let (sign_ch, sign_scope) = if is_running {
            ("⟳", "ui.notebook.cell.running")
        } else if out_cell.is_some_and(|o| o.is_error) {
            ("✗", "ui.notebook.cell.error")
        } else if is_active {
            ("▶", "ui.notebook.gutter.active")
        } else {
            match cell.kind {
                CellKind::Code => ("▶", "ui.notebook.gutter.code"),
                CellKind::Markdown => ("¶", "ui.notebook.gutter.markdown"),
                CellKind::Raw => ("§", "ui.notebook.cell.raw"),
            }
        };
        let header_scope = if is_active {
            "ui.notebook.cell.active"
        } else {
            match cell.kind {
                CellKind::Code => "ui.notebook.cell.code",
                CellKind::Markdown => "ui.notebook.cell.markdown",
                CellKind::Raw => "ui.notebook.cell.raw",
            }
        };
        let badge = if cell.kind == CellKind::Code {
            if is_running {
                format!(
                    "  ── Cell {}/{total} · Python [⟳ running…] · {kernel_label}",
                    index + 1
                )
            } else if let Some(o) = out_cell {
                let status = if o.is_error { "✗ err" } else { "✓" };
                let count_s = if o.exec_count > 0 {
                    format!("[{}]", o.exec_count)
                } else {
                    "[ ]".into()
                };
                let time_s = if o.ms > 0 {
                    format!(" {}ms", o.ms)
                } else {
                    String::new()
                };
                format!(
                    "  ── Cell {}/{total} · Python {count_s} {status}{time_s} · {kernel_label}",
                    index + 1
                )
            } else {
                format!(
                    "  ── Cell {}/{total} · Python [ ] · {kernel_label}",
                    index + 1
                )
            }
        } else {
            format!("  ── Cell {}/{total} · {}", index + 1, cell.kind.label())
        };
        sep(&mut out);
        // A cell with no header line (the text above the first header)
        // shows its badge on its first line of code, without the bar.
        let bar = if cell.headless {
            String::new()
        } else {
            format!(",\"line_scope\":\"{header_scope}\"")
        };
        out.push_str(&format!(
            "{{\"line\":{},\"sign\":[\"{sign_ch}\",\"{sign_scope}\"]{bar},\"text\":[",
            cell.header_line
        ));
        push_json_str(&mut out, &badge);
        out.push_str(&format!(",\"{header_scope}\"]}}"));

        // A rail down the body; the output preview on its last line.
        let rail = if is_active {
            "\"sign\":[\"▌\",\"ui.notebook.gutter.active\"]"
        } else if cell.kind == CellKind::Code {
            "\"sign\":[\"│\",\"ui.notebook.gutter.code\"]"
        } else {
            "\"sign\":[\"┆\",\"ui.notebook.gutter.markdown\"]"
        };
        let preview = out_cell.and_then(|o| {
            let first = if o.is_error {
                o.stderr.lines().find(|l| !l.trim().is_empty())
            } else {
                o.stdout.lines().find(|l| !l.trim().is_empty())
            }?;
            let clipped: String = first.chars().take(72).collect();
            let prefix = if o.is_error { "  ✗ " } else { "  → " };
            let scope = if o.is_error {
                "ui.notebook.output.error"
            } else {
                "ui.notebook.output"
            };
            Some((format!("{prefix}{clipped}"), scope))
        });
        for line_idx in (cell.header_line + 1)..=cell.end_line {
            sep(&mut out);
            out.push_str("{\"line\":");
            push_decimal(&mut out, line_idx);
            out.push(',');
            out.push_str(rail);
            if line_idx == cell.end_line
                && let Some((text, scope)) = &preview
            {
                out.push_str(",\"text\":[");
                push_json_str(&mut out, text);
                out.push_str(&format!(",\"{scope}\"]"));
            }
            out.push('}');
        }
    }
    out.push(']');
    out
}
