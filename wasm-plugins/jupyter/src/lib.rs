//! Jupyter Notebook editor, cell frontend, and kernel/environment picker for Flash (WASM).
//!
//! Features:
//! - Parses `.ipynb` (nbformat v4) JSON into an editable percent-cell buffer
//!   (`# %% [code]`, `# %% [markdown]`, `# %% [raw]`) with full Tree-sitter
//!   Python syntax highlighting and zero broken syntax across markdown cells.
//! - Renders a visual cell frontend via gutter signs (`▶`, `¶`, `▌`, `│`, `⟳`, `✗`),
//!   themed cell header bars, active-cell indicators, inline output previews, and
//!   a toggleable `*notebook-output*` dock panel.
//! - Discovers and picks Python virtualenvs (`.venv`, `venv`, `conda`, `pyenv`, `uv`,
//!   system `python3`, Jupyter kernelspecs) plus active Google Colab GPU/TPU runtimes.
//! - Saves edits, execution counts, and captured outputs back to valid `.ipynb` v4 JSON.

mod cells;
mod edit;
mod ipynb;
mod output;
mod run;
mod state;
mod view;

use cells::CellKind;
use edit::{
    delete_current_cell, insert_cell, jump_cell, move_current_cell, toggle_current_cell_type,
};
use flash_wasm_sdk as d;
use flash_wasm_sdk::{PickItem, RunProcessOutput};
use ipynb::{create_new_notebook, notebook_json, open_current_ipynb, save_current_notebook};
use output::{clear_outputs, toggle_output_panel, update_output_panel};
use run::{execute_cell_by_index, run_all_cells, run_current_cell, start_env_discovery};
use state::{
    CellOutput, EnvOption, PendingRun, STATE, buf_info, cur_doc, get_buf_path, is_notebook_buffer,
    notebook_doc, sync_doc, with_nb,
};
use view::{Redraw, refresh_decorations, refresh_notebook, schedule_refresh, schedule_refresh_in};

// Command callback IDs
const CMD_OPEN: u32 = 1;
const CMD_NEW: u32 = 2;
const CMD_SAVE: u32 = 3;
const CMD_NEXT_CELL: u32 = 4;
const CMD_PREV_CELL: u32 = 5;
const CMD_NEW_CELL_BELOW: u32 = 6;
const CMD_NEW_CELL_ABOVE: u32 = 7;
const CMD_NEW_MARKDOWN_CELL: u32 = 8;
const CMD_DELETE_CELL: u32 = 9;
const CMD_TOGGLE_CELL_TYPE: u32 = 10;
const CMD_MOVE_CELL_UP: u32 = 11;
const CMD_MOVE_CELL_DOWN: u32 = 12;
const CMD_RUN_CELL: u32 = 13;
const CMD_RUN_CELL_NEXT: u32 = 14;
const CMD_RUN_ALL: u32 = 15;
const CMD_PICK_ENV: u32 = 16;
const CMD_TOGGLE_OUTPUT: u32 = 17;
const CMD_CLEAR_OUTPUTS: u32 = 18;
const CMD_REFRESH: u32 = 19;

// Event callback IDs
const EV_BUFFER: u32 = 100;
const EV_EDIT: u32 = 101;
const EV_SELECTION: u32 = 102;
const EV_FOCUS: u32 = 103;
const EV_VIEW_FOCUS: u32 = 104;

#[unsafe(no_mangle)]
pub extern "C" fn flash_init() -> i32 {
    d::register_command(
        "nb-open",
        "Open current .ipynb buffer in Jupyter cell frontend",
        CMD_OPEN,
    );
    d::register_command("nb-new", "Create a new Jupyter notebook buffer", CMD_NEW);
    d::register_command(
        "nb-save",
        "Save current Jupyter notebook back to .ipynb JSON",
        CMD_SAVE,
    );
    d::register_command("nb-next-cell", "Jump to next notebook cell", CMD_NEXT_CELL);
    d::register_command(
        "nb-prev-cell",
        "Jump to previous notebook cell",
        CMD_PREV_CELL,
    );
    d::register_command(
        "nb-new-cell-below",
        "Insert a new code cell below current cell",
        CMD_NEW_CELL_BELOW,
    );
    d::register_command(
        "nb-new-cell-above",
        "Insert a new code cell above current cell",
        CMD_NEW_CELL_ABOVE,
    );
    d::register_command(
        "nb-new-markdown-cell",
        "Insert a new markdown cell below current cell",
        CMD_NEW_MARKDOWN_CELL,
    );
    d::register_command(
        "nb-delete-cell",
        "Delete the current notebook cell",
        CMD_DELETE_CELL,
    );
    d::register_command(
        "nb-toggle-cell-type",
        "Toggle current cell between code and markdown",
        CMD_TOGGLE_CELL_TYPE,
    );
    d::register_command(
        "nb-move-cell-up",
        "Move current notebook cell up",
        CMD_MOVE_CELL_UP,
    );
    d::register_command(
        "nb-move-cell-down",
        "Move current notebook cell down",
        CMD_MOVE_CELL_DOWN,
    );
    d::register_command(
        "nb-run-cell",
        "Execute the current notebook cell",
        CMD_RUN_CELL,
    );
    d::register_command(
        "nb-run-cell-and-next",
        "Execute current cell and jump to next cell",
        CMD_RUN_CELL_NEXT,
    );
    d::register_command(
        "nb-run-all",
        "Execute all code cells in the notebook",
        CMD_RUN_ALL,
    );
    d::register_command(
        "nb-pick-env",
        "Pick Python environment, Jupyter kernel, or Colab runtime",
        CMD_PICK_ENV,
    );
    d::register_command(
        "nb-toggle-output",
        "Toggle the notebook output panel",
        CMD_TOGGLE_OUTPUT,
    );
    d::register_command(
        "nb-clear-outputs",
        "Clear all notebook cell outputs",
        CMD_CLEAR_OUTPUTS,
    );
    d::register_command(
        "nb-refresh",
        "Refresh notebook cell decorations and Python highlighting",
        CMD_REFRESH,
    );

    d::on_event("buffer", EV_BUFFER);
    d::on_event("edit", EV_EDIT);
    d::on_event("selection", EV_SELECTION);
    d::on_event("focus", EV_FOCUS);
    d::on_event("view-focus", EV_VIEW_FOCUS);
    bind_notebook_keys();
    // A notebook opened before this plugin loaded (the file named on the
    // command line opens before the plugins boot) had its buffer event
    // already: show it as cells now.
    if get_buf_path().is_some_and(|p| p.ends_with(".ipynb")) {
        open_current_ipynb(false);
    }
    0
}

/// The notebook keys (as helix-mode binds them when this plugin loads
/// first). Bound here too, for a load after the keymap's
/// (`:wasm-load jupyter`); a mode the keymap lacks is skipped.
fn bind_notebook_keys() {
    const KEYS: &[(&str, &str)] = &[
        ("] x", "nb-next-cell"),
        ("[ x", "nb-prev-cell"),
        ("space n n", "nb-new-cell-below"),
        ("space n N", "nb-new-cell-above"),
        ("space n m", "nb-new-markdown-cell"),
        ("space n d", "nb-delete-cell"),
        ("space n r", "nb-run-cell"),
        ("space n R", "nb-run-cell-and-next"),
        ("space n a", "nb-run-all"),
        ("space n t", "nb-toggle-cell-type"),
        ("space n k", "nb-pick-env"),
        ("space n o", "nb-toggle-output"),
        ("space n s", "nb-save"),
        ("space n c", "nb-clear-outputs"),
    ];
    for mode in ["normal", "extend"] {
        for &(keys, cmd) in KEYS {
            d::bind_key(mode, keys, cmd);
        }
        d::flush_keys();
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn flash_on_command(cb_id: u32, arg_ptr: i32, arg_len: i32) -> i32 {
    let arg = d::read_slice(arg_ptr, arg_len).trim().to_owned();
    match cb_id {
        CMD_OPEN => open_current_ipynb(true),
        CMD_NEW => create_new_notebook(&arg),
        CMD_SAVE => save_current_notebook(&arg),
        CMD_NEXT_CELL => jump_cell(1),
        CMD_PREV_CELL => jump_cell(-1),
        CMD_NEW_CELL_BELOW => insert_cell(CellKind::Code, true),
        CMD_NEW_CELL_ABOVE => insert_cell(CellKind::Code, false),
        CMD_NEW_MARKDOWN_CELL => insert_cell(CellKind::Markdown, true),
        CMD_DELETE_CELL => delete_current_cell(),
        CMD_TOGGLE_CELL_TYPE => toggle_current_cell_type(),
        CMD_MOVE_CELL_UP => move_current_cell(-1),
        CMD_MOVE_CELL_DOWN => move_current_cell(1),
        CMD_RUN_CELL => run_current_cell(false),
        CMD_RUN_CELL_NEXT => run_current_cell(true),
        CMD_RUN_ALL => run_all_cells(),
        CMD_PICK_ENV => start_env_discovery(),
        CMD_TOGGLE_OUTPUT => toggle_output_panel(),
        CMD_CLEAR_OUTPUTS => clear_outputs(),
        CMD_REFRESH if is_notebook_buffer() => {
            d::set_buffer_language("python");
            refresh_decorations(true);
            d::set_message("Notebook view refreshed");
        }
        _ => {}
    }
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn flash_on_event(cb_id: u32, _payload_ptr: i32, _payload_len: i32) -> i32 {
    // Asked once: an edit or a move comes here on every key.
    let Some(info) = buf_info().filter(|b| b.doc_id != 0) else {
        return 0;
    };
    let doc = info.doc_id;
    let is_nb = STATE.with(|st| st.borrow().notebooks.contains_key(&doc));
    match cb_id {
        EV_BUFFER | EV_FOCUS | EV_VIEW_FOCUS => {
            if is_nb {
                // On the command budget, as the open (a large notebook's
                // redraw overruns an event's).
                schedule_refresh_in(0);
            } else if info.path.is_some_and(|p| p.ends_with(".ipynb")) {
                schedule_open(doc);
            }
        }
        EV_EDIT if is_nb => schedule_refresh(),
        EV_SELECTION if is_nb => refresh_notebook(doc, Redraw::Move),
        _ => {}
    }
    0
}

/// A `.ipynb` was opened or focused: it is shown as cells from a timer
/// due at once. An event callback runs on the small per-frame fuel
/// budget, which a notebook of more than a few kilobytes overruns; a
/// timer runs on the command budget.
fn schedule_open(doc: u64) {
    if STATE.with(|st| st.borrow().open_timer.is_some_and(|(d, _)| d == doc)) {
        return;
    }
    let id = d::add_timer(0, false);
    if id > 0 {
        STATE.with(|st| st.borrow_mut().open_timer = Some((doc, id as u64)));
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn flash_on_timer(timer_id: i64) -> i32 {
    let id = timer_id as u64;
    let open = STATE.with(|st| {
        let mut st = st.borrow_mut();
        match st.open_timer {
            Some((doc, t)) if t == id => {
                st.open_timer = None;
                Some(doc)
            }
            _ => None,
        }
    });
    if let Some(doc) = open {
        // Still focused (another buffer's focus event schedules its own).
        if cur_doc() == Some(doc) && !is_notebook_buffer() {
            open_current_ipynb(false);
        }
        return 0;
    }
    let refresh = STATE.with(|st| {
        let mut st = st.borrow_mut();
        if st.refresh_timer != Some(id) {
            return None;
        }
        st.refresh_timer = None;
        st.refresh_now = false;
        Some(if std::mem::take(&mut st.refresh_active) {
            Redraw::Active
        } else {
            Redraw::Full
        })
    });
    if let Some(how) = refresh
        && let Some(doc) = notebook_doc()
    {
        refresh_notebook(doc, how);
    }
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn flash_on_pick(ticket: i32, index: i32) -> i32 {
    let chosen = STATE.with(|st| {
        let mut st = st.borrow_mut();
        if st.env_picker_ticket != Some(ticket) {
            return None;
        }
        st.env_picker_ticket = None;
        if index < 0 {
            return None;
        }
        st.env_choices.get(index as usize).cloned()
    });
    if let Some(env) = chosen {
        STATE.with(|st| {
            let mut st = st.borrow_mut();
            st.kernel_target = env.target.clone();
            st.kernel_short = env.short_name.clone();
        });
        d::set_global_var("jupyter.kernel", &env.short_name);
        d::set_global_var("jupyter.backend", &env.target);
        if is_notebook_buffer() {
            refresh_decorations(true);
        }
        d::notify("info", &format!("Jupyter kernel: {}", env.label));
    }
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn flash_on_run(ticket: i32, ok: i32, ptr: i32, len: i32) -> i32 {
    let raw = d::read_slice(ptr, len);
    // A run's cell, and the cells after it, as the notebook has them now.
    let exec_doc = STATE.with(|st| match st.borrow().pending_runs.get(&ticket) {
        Some(PendingRun::ExecCell { doc, .. }) => Some(*doc),
        _ => None,
    });
    if let Some(doc) = exec_doc {
        sync_doc(doc);
    }
    let pending = STATE.with(|st| st.borrow_mut().pending_runs.remove(&ticket));
    let Some(pending) = pending else {
        return 0;
    };
    let parsed: Result<RunProcessOutput, _> = serde_json::from_str(raw);
    match pending {
        PendingRun::DiscoverEnvs => {
            let mut choices = Vec::new();
            // Always surface active Colab GPU/TPU runtime first if connected
            if let Some(colab_sess) = d::get_global_var("colab.active_session")
                && !colab_sess.is_empty()
            {
                let hw = d::get_global_var("colab.active_hw").unwrap_or_else(|| "Colab".into());
                choices.push(EnvOption {
                    label: format!("⚡ Google Colab [{colab_sess}] ({hw})"),
                    target: format!("colab:{colab_sess}"),
                    short_name: format!("Colab:{hw}"),
                });
            }
            if ok != 0
                && let Ok(out) = parsed
            {
                for line in out.stdout.lines() {
                    let mut parts = line.splitn(3, '\t');
                    if let (Some(short), Some(label), Some(target)) =
                        (parts.next(), parts.next(), parts.next())
                        && !target.is_empty()
                        && !choices.iter().any(|c| c.target == target)
                    {
                        choices.push(EnvOption {
                            label: label.to_owned(),
                            target: target.to_owned(),
                            short_name: short.to_owned(),
                        });
                    }
                }
            }
            if choices.is_empty() {
                choices.push(EnvOption {
                    label: "python3 (system PATH)".into(),
                    target: "python3".into(),
                    short_name: "python3".into(),
                });
            }
            let items: Vec<PickItem> = choices
                .iter()
                .map(|c| PickItem {
                    text: c.label.clone(),
                    detail: c.target.clone(),
                    preview: None,
                    language: None,
                })
                .collect();
            let pick_ticket =
                d::open_custom_picker_ticket("Select Jupyter Kernel / Python Environment", &items);
            if pick_ticket >= 0 {
                STATE.with(|st| {
                    let mut st = st.borrow_mut();
                    st.env_picker_ticket = Some(pick_ticket);
                    st.env_choices = choices;
                });
            }
        }
        PendingRun::ExecCell {
            doc,
            cell_index,
            mut run_all_remaining,
        } => {
            let (stdout, stderr, is_error, ms) = match parsed {
                Ok(out) if ok != 0 => {
                    let is_err = out.error.is_some() || out.timed_out || out.code.unwrap_or(0) != 0;
                    let mut stderr = out.stderr;
                    if let Some(e) = out.error {
                        if !stderr.is_empty() {
                            stderr.push('\n');
                        }
                        stderr.push_str(&e);
                    }
                    if out.timed_out {
                        stderr.push_str("\n[execution timed out]");
                    }
                    (out.stdout, stderr, is_err, out.ms)
                }
                Ok(out) => (
                    String::new(),
                    out.error.unwrap_or_else(|| "process failed".into()),
                    true,
                    out.ms,
                ),
                Err(_) => (
                    String::new(),
                    "failed to parse execution output".into(),
                    true,
                    0,
                ),
            };
            let Some(cell_index) = cell_index else {
                // The cell was deleted while it ran.
                d::set_message("A deleted cell's run finished; its output was dropped");
                if cur_doc() == Some(doc) {
                    refresh_decorations(true);
                }
                if !is_error && !run_all_remaining.is_empty() {
                    let next_idx = run_all_remaining.remove(0);
                    execute_cell_by_index(doc, next_idx, run_all_remaining);
                }
                return 0;
            };
            // The notebook may have closed meanwhile: then nothing to record.
            let recorded = with_nb(doc, |nb| {
                nb.exec_counter += 1;
                nb.outputs.insert(
                    cell_index,
                    CellOutput {
                        exec_count: nb.exec_counter,
                        stdout,
                        stderr,
                        is_error,
                        ms,
                        raw: None,
                    },
                );
            });
            if recorded.is_none() {
                return 0;
            }
            update_output_panel(Some(doc), true);
            if cur_doc() == Some(doc) {
                refresh_decorations(true);
            }

            if is_error {
                d::notify("error", &format!("Cell {} failed ({ms}ms)", cell_index + 1));
            } else {
                d::set_message(&format!("Cell {} completed in {ms}ms", cell_index + 1));
                if !run_all_remaining.is_empty() {
                    let next_idx = run_all_remaining.remove(0);
                    execute_cell_by_index(doc, next_idx, run_all_remaining);
                }
            }
        }
    }
    0
}

/// The text a save of notebook `doc_id` writes (its saves are claimed):
/// the `.ipynb` JSON for its cells, or `0` to fail the save.
#[unsafe(no_mangle)]
pub extern "C" fn flash_on_save(doc_id: i64) -> i64 {
    let doc = doc_id as u64;
    let Some(text) = d::doc_text(doc) else {
        return 0;
    };
    match notebook_json(doc, &text) {
        Ok(json) => d::return_text(json),
        Err(_) => 0,
    }
}
