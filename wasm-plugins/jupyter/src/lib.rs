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

use std::cell::RefCell;
use std::collections::HashMap;

use flash_wasm_sdk::{
    self as d, PaneSpec, PanelSpec, PickItem, RunProcessOutput, RunProcessSpec,
};
use serde::Deserialize;

#[derive(Deserialize)]
struct BufInfo {
    #[serde(default)]
    doc_id: u64,
    #[serde(default)]
    path: Option<String>,
}

#[derive(Deserialize)]
struct SelInfo { #[serde(default)] line: usize }

fn buf_info() -> Option<BufInfo> {
    serde_json::from_str::<BufInfo>(&d::get_buffer_info()).ok()
}

fn get_buf_path() -> Option<String> {
    buf_info().and_then(|b| b.path).filter(|p| !p.is_empty())
}

/// The focused buffer's document id.
fn cur_doc() -> Option<u64> {
    buf_info().map(|b| b.doc_id).filter(|&id| id != 0)
}

/// Runs `f` on notebook `doc`'s state, if it is one.
fn with_nb<R>(doc: u64, f: impl FnOnce(&mut Notebook) -> R) -> Option<R> {
    STATE.with(|st| st.borrow_mut().notebooks.get_mut(&doc).map(f))
}

/// Moves notebook `doc`'s per-cell state (outputs, ids, metadata, the
/// running cell and the cells waiting to run) to the cells it has now,
/// `sigs` ([`Notebook::follow`]).
fn sync_cells(doc: u64, sigs: &[u64]) {
    STATE.with(|st| {
        let mut st = st.borrow_mut();
        let Some(map) = st.notebooks.get_mut(&doc).and_then(|nb| nb.follow(sigs)) else {
            return;
        };
        let f = |i: usize| map.get(i).copied().flatten();
        for run in st.pending_runs.values_mut() {
            if let PendingRun::ExecCell {
                doc: d,
                cell_index,
                run_all_remaining,
            } = run
                && *d == doc
            {
                // A cell deleted while it runs: its output goes nowhere.
                *cell_index = cell_index.and_then(f);
                *run_all_remaining = run_all_remaining.iter().filter_map(|&i| f(i)).collect();
            }
        }
    });
}

fn cur_cursor_line() -> usize {
    serde_json::from_str::<SelInfo>(&d::selection_get_json()).map(|s| s.line).unwrap_or(0)
}
use serde_json::{Value, json};

const NS_CELLS: &str = "jupyter-cells";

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CellKind {
    Code,
    Markdown,
    Raw,
}

impl CellKind {
    fn tag(self) -> &'static str {
        match self {
            CellKind::Code => "code",
            CellKind::Markdown => "markdown",
            CellKind::Raw => "raw",
        }
    }

    fn label(self) -> &'static str {
        match self {
            CellKind::Code => "Python",
            CellKind::Markdown => "Markdown",
            CellKind::Raw => "Raw",
        }
    }
}

#[derive(Debug, Clone)]
struct ParsedCell {
    index: usize,
    kind: CellKind,
    /// The text above the first `# %%` header (or a text with none): a
    /// code cell with no header line; `header_line` is its first line.
    headless: bool,
    header_line: usize,
    #[allow(dead_code)]
    body_start_line: usize,
    /// Inclusive end line of this cell.
    #[allow(dead_code)]
    end_line: usize,
    /// Byte offset of header line start.
    start_byte: usize,
    /// Byte offset of first body line start (or header end if empty).
    body_start_byte: usize,
    /// Exclusive byte offset of the end of this cell (including trailing newline if any).
    end_byte: usize,
    /// Raw source text (for markdown/raw, with `# ` prefix stripped).
    source: String,
    /// Its [signature](SigHasher).
    sig: u64,
}

#[derive(Debug, Clone)]
struct CellOutput {
    exec_count: u32,
    stdout: String,
    stderr: String,
    is_error: bool,
    ms: u64,
    /// The cell's outputs as the `.ipynb` had them (images, HTML, ...),
    /// written back unchanged until the cell runs again.
    raw: Option<Vec<Value>>,
}

#[derive(Debug, Clone)]
struct EnvOption {
    label: String,
    /// Either a local python executable path or `"colab:<session>"`.
    target: String,
    short_name: String,
}

#[derive(Debug, Clone)]
enum PendingRun {
    DiscoverEnvs,
    ExecCell {
        /// The notebook's document.
        doc: u64,
        /// The cell, `None` once it is deleted.
        cell_index: Option<usize>,
        run_all_remaining: Vec<usize>,
    },
}

/// One open notebook: what its `.ipynb` holds beside the cell text.
#[derive(Debug, Clone, Default)]
struct Notebook {
    /// Top-level notebook metadata (kernelspec, language_info, ...).
    meta: Value,
    /// The file's `nbformat_minor` (4.5 and later give each cell an id).
    minor: u64,
    /// Cell outputs keyed by cell index.
    outputs: HashMap<usize, CellOutput>,
    /// Each cell's `id`, `metadata` and `attachments`, keyed by cell index.
    extras: HashMap<usize, Value>,
    /// Monotonic execution counter.
    exec_counter: u32,
    /// The cells the per-cell state is keyed by, by their signatures
    /// ([`Notebook::follow`]); `None` before the first look at them.
    sigs: Option<Vec<u64>>,
    /// Deleted cells' state, by signature, oldest first: an undo that
    /// brings a cell back brings its state back.
    gone: Vec<(u64, Option<CellOutput>, Option<Value>)>,
}

/// A new notebook's cells.
const NEW_NOTEBOOK: &str = "\
# %% [markdown]
# # New Notebook
# Edit markdown cells as `#` comments — saved cleanly to `.ipynb` without breaking Python highlighting.

# %% [code]
import sys
print('Python', sys.version.split()[0])
";

impl Notebook {
    /// A notebook not read from a file: Python kernel metadata, cell ids.
    fn new_default() -> Self {
        Notebook {
            meta: json!({
                "kernelspec": {
                    "display_name": "Python 3",
                    "language": "python",
                    "name": "python3"
                },
                "language_info": { "name": "python" }
            }),
            minor: 5,
            ..Notebook::default()
        }
    }

    /// Moves every per-cell entry from index `i` to `f(i)` (`None`: drops it),
    /// after cells were inserted, deleted or moved.
    fn remap(&mut self, f: impl Fn(usize) -> Option<usize>) {
        let outputs = std::mem::take(&mut self.outputs);
        self.outputs = outputs.into_iter().filter_map(|(k, v)| Some((f(k)?, v))).collect();
        let extras = std::mem::take(&mut self.extras);
        self.extras = extras.into_iter().filter_map(|(k, v)| Some((f(k)?, v))).collect();
    }

    /// Follows the cells to `new`, the cells' [signatures](SigHasher) as
    /// the text has them now: each cell's state moves to where its cell
    /// went. The old and new lists are matched as a diff would: the cells
    /// the same at either end stay; in between, a cell found again (moved)
    /// keeps its state, the others pair up in order (edited, retyped as
    /// Markdown, split in two). A cell gone keeps its state aside, and a
    /// cell that comes back (an undo of its delete) gets it again. The map
    /// from old index to new, if anything moved.
    fn follow(&mut self, new: &[u64]) -> Option<Vec<Option<usize>>> {
        let Some(old) = self.sigs.take() else {
            // The first look at the cells: the state is theirs as read.
            self.sigs = Some(new.to_vec());
            return None;
        };
        if old == new {
            self.sigs = Some(old);
            return None;
        }
        let (n, m) = (old.len(), new.len());
        let mut pre = 0;
        while pre < n.min(m) && old[pre] == new[pre] {
            pre += 1;
        }
        let mut suf = 0;
        while suf < (n - pre).min(m - pre) && old[n - 1 - suf] == new[m - 1 - suf] {
            suf += 1;
        }
        let mut map: Vec<Option<usize>> = vec![None; n];
        for (i, slot) in map.iter_mut().enumerate().take(pre) {
            *slot = Some(i);
        }
        for k in 0..suf {
            map[n - 1 - k] = Some(m - 1 - k);
        }
        let (old_mid, new_mid) = (pre..n - suf, pre..m - suf);
        let mut free: Vec<bool> = vec![true; m];
        let mut unmatched = Vec::new();
        for i in old_mid {
            match new_mid.clone().find(|&j| free[j] && new[j] == old[i]) {
                Some(j) => {
                    free[j] = false;
                    map[i] = Some(j);
                }
                None => unmatched.push(i),
            }
        }
        let mut rest = new_mid.filter(|&j| free[j]);
        for &i in &unmatched {
            match rest.next() {
                Some(j) => map[i] = Some(j),
                None => {
                    let output = self.outputs.remove(&i);
                    let extra = self.extras.remove(&i);
                    if output.is_some() || extra.is_some() {
                        if self.gone.len() >= MAX_GONE {
                            self.gone.remove(0);
                        }
                        self.gone.push((old[i], output, extra));
                    }
                }
            }
        }
        let back: Vec<usize> = rest.collect();
        self.remap(|i| map.get(i).copied().flatten());
        for j in back {
            if let Some(at) = self.gone.iter().rposition(|g| g.0 == new[j]) {
                let (_, output, extra) = self.gone.remove(at);
                if let Some(o) = output {
                    self.outputs.insert(j, o);
                }
                if let Some(e) = extra {
                    self.extras.insert(j, e);
                }
            }
        }
        self.sigs = Some(new.to_vec());
        Some(map)
    }

    /// Every cell's state set aside, as for cells all deleted; `sigs` the
    /// cells now.
    fn bury_all(&mut self, sigs: Vec<u64>) {
        if let Some(old) = self.sigs.take() {
            for (i, sig) in old.into_iter().enumerate() {
                let output = self.outputs.remove(&i);
                let extra = self.extras.remove(&i);
                if output.is_some() || extra.is_some() {
                    if self.gone.len() >= MAX_GONE {
                        self.gone.remove(0);
                    }
                    self.gone.push((sig, output, extra));
                }
            }
        }
        self.outputs.clear();
        self.extras.clear();
        self.sigs = Some(sigs);
    }

    /// The ids of the cells set aside: a new cell's id is none of these,
    /// so a cell coming back cannot share its id.
    fn gone_ids(&self) -> impl Iterator<Item = &str> {
        self.gone
            .iter()
            .filter_map(|g| g.2.as_ref()?.get("id")?.as_str())
    }
}

/// Cells set aside per notebook, at most (the oldest go first).
const MAX_GONE: usize = 64;

/// A cell's signature: its kind and its lines, the blank lines that end
/// it left out (the blank line between cells is not the cell's). The
/// same for [`parse_cells`] and [`cell_bounds`], which feed it the same
/// lines.
struct SigHasher {
    h: u64,
    blanks: usize,
}

impl SigHasher {
    const K: u64 = 0x517c_c1b7_2722_0a95;

    fn new(kind: CellKind) -> Self {
        let seed = kind as u64 + 1;
        SigHasher { h: seed.wrapping_mul(Self::K), blanks: 0 }
    }

    fn mix(&mut self, w: u64) {
        self.h = (self.h.rotate_left(5) ^ w).wrapping_mul(Self::K);
    }

    /// One line, without its line break.
    fn line(&mut self, line: &str) {
        if line.is_empty() {
            self.blanks += 1;
            return;
        }
        for _ in 0..std::mem::take(&mut self.blanks) {
            self.mix(0xff);
        }
        let bytes = line.as_bytes();
        let (words, tail) = bytes.as_chunks::<8>();
        for &w in words {
            self.mix(u64::from_le_bytes(w));
        }
        if !tail.is_empty() {
            let mut buf = [0u8; 8];
            buf[..tail.len()].copy_from_slice(tail);
            self.mix(u64::from_le_bytes(buf));
        }
        self.mix(bytes.len() as u64 | 1 << 63);
    }

    fn finish(self) -> u64 {
        self.h
    }
}

struct State {
    /// Active kernel target: local python path (default `"python3"`) or `"colab:<session>"`.
    kernel_target: String,
    kernel_short: String,
    /// The open notebooks, by document id: their saves are claimed.
    notebooks: HashMap<u64, Notebook>,
    /// Output scratch doc & dock panel handles.
    output_doc: Option<u64>,
    output_panel: Option<u64>,
    /// Pending async process tickets.
    pending_runs: HashMap<i32, PendingRun>,
    /// Pending env picker ticket and choices.
    env_picker_ticket: Option<i32>,
    env_choices: Vec<EnvOption>,
    /// Last decorated (document, active cell), to skip redundant decoration work on cursor movement.
    last_active_cell: Option<(u64, usize)>,
    /// The cells of the document decorated last, as found then: a cursor
    /// move finds its cell in these, copying no text.
    bounds: Option<(u64, Vec<CellBounds>)>,
    /// The redraw waiting for editing to pause ([`schedule_refresh`]).
    refresh_timer: Option<u64>,
    /// Whether that redraw is due at once.
    refresh_now: bool,
    /// Whether that redraw only shows another cell active (the cursor
    /// moved; nothing was edited): it draws the cells found last.
    refresh_active: bool,
    /// A notebook to show as cells, and the timer that will.
    open_timer: Option<(u64, u64)>,
}

impl State {
    fn new() -> Self {
        Self {
            kernel_target: "python3".into(),
            kernel_short: "python3".into(),
            notebooks: HashMap::new(),
            output_doc: None,
            output_panel: None,
            pending_runs: HashMap::new(),
            env_picker_ticket: None,
            env_choices: Vec::new(),
            last_active_cell: None,
            bounds: None,
            refresh_timer: None,
            refresh_now: false,
            refresh_active: false,
            open_timer: None,
        }
    }
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::new());
}

#[unsafe(no_mangle)]
pub extern "C" fn flash_init() -> i32 {
    d::register_command("nb-open", "Open current .ipynb buffer in Jupyter cell frontend", CMD_OPEN);
    d::register_command("nb-new", "Create a new Jupyter notebook buffer", CMD_NEW);
    d::register_command("nb-save", "Save current Jupyter notebook back to .ipynb JSON", CMD_SAVE);
    d::register_command("nb-next-cell", "Jump to next notebook cell", CMD_NEXT_CELL);
    d::register_command("nb-prev-cell", "Jump to previous notebook cell", CMD_PREV_CELL);
    d::register_command("nb-new-cell-below", "Insert a new code cell below current cell", CMD_NEW_CELL_BELOW);
    d::register_command("nb-new-cell-above", "Insert a new code cell above current cell", CMD_NEW_CELL_ABOVE);
    d::register_command("nb-new-markdown-cell", "Insert a new markdown cell below current cell", CMD_NEW_MARKDOWN_CELL);
    d::register_command("nb-delete-cell", "Delete the current notebook cell", CMD_DELETE_CELL);
    d::register_command("nb-toggle-cell-type", "Toggle current cell between code and markdown", CMD_TOGGLE_CELL_TYPE);
    d::register_command("nb-move-cell-up", "Move current notebook cell up", CMD_MOVE_CELL_UP);
    d::register_command("nb-move-cell-down", "Move current notebook cell down", CMD_MOVE_CELL_DOWN);
    d::register_command("nb-run-cell", "Execute the current notebook cell", CMD_RUN_CELL);
    d::register_command("nb-run-cell-and-next", "Execute current cell and jump to next cell", CMD_RUN_CELL_NEXT);
    d::register_command("nb-run-all", "Execute all code cells in the notebook", CMD_RUN_ALL);
    d::register_command("nb-pick-env", "Pick Python environment, Jupyter kernel, or Colab runtime", CMD_PICK_ENV);
    d::register_command("nb-toggle-output", "Toggle the notebook output panel", CMD_TOGGLE_OUTPUT);
    d::register_command("nb-clear-outputs", "Clear all notebook cell outputs", CMD_CLEAR_OUTPUTS);
    d::register_command("nb-refresh", "Refresh notebook cell decorations and Python highlighting", CMD_REFRESH);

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
        CMD_REFRESH
            if is_notebook_buffer() => {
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
        Some(if std::mem::take(&mut st.refresh_active) { Redraw::Active } else { Redraw::Full })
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
                && !colab_sess.is_empty() {
                    let hw = d::get_global_var("colab.active_hw").unwrap_or_else(|| "Colab".into());
                    choices.push(EnvOption {
                        label: format!("⚡ Google Colab [{colab_sess}] ({hw})"),
                        target: format!("colab:{colab_sess}"),
                        short_name: format!("Colab:{hw}"),
                    });
                }
            if ok != 0
                && let Ok(out) = parsed {
                    for line in out.stdout.lines() {
                        let mut parts = line.splitn(3, '\t');
                        if let (Some(short), Some(label), Some(target)) =
                            (parts.next(), parts.next(), parts.next())
                            && !target.is_empty() && !choices.iter().any(|c| c.target == target) {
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
            let pick_ticket = d::open_custom_picker_ticket("Select Jupyter Kernel / Python Environment", &items);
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
                    let is_err = out.error.is_some()
                        || out.timed_out
                        || out.code.unwrap_or(0) != 0;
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

/// Whether the focused buffer is an open notebook (in the cell view).
fn is_notebook_buffer() -> bool {
    notebook_doc().is_some()
}

/// The focused buffer's document, if it is an open notebook.
fn notebook_doc() -> Option<u64> {
    cur_doc().filter(|doc| STATE.with(|st| st.borrow().notebooks.contains_key(doc)))
}

const NOT_A_NOTEBOOK: &str = "Not a notebook buffer: open a .ipynb file or run :nb-open";

/// [`notebook_doc`] for a cell command: the keys are bound in every
/// buffer, and a cell command in another buffer changes nothing.
fn notebook_doc_or_say() -> Option<u64> {
    let doc = notebook_doc();
    if doc.is_none() {
        d::set_message(NOT_A_NOTEBOOK);
    }
    doc
}

/// Parses percent-format cell headers: `# %% [code]`, `# %% [markdown]`, `# %% [raw]`, or bare `# %%`.
///
/// The kind is a `[tag]` among the words after `# %%` (jupytext writes
/// one after a title: `# %% Intro [markdown]`), or the one word there.
/// Other words are a code cell's title: `# %% raw data` is code.
fn parse_header_line(line: &str) -> Option<CellKind> {
    let rest = line.trim().strip_prefix("# %%")?.trim();
    let kind = |word: &str| match word {
        "markdown" | "md" => Some(CellKind::Markdown),
        "raw" => Some(CellKind::Raw),
        _ => None,
    };
    let tagged = rest
        .split_whitespace()
        .find_map(|w| w.strip_prefix('[')?.strip_suffix(']').and_then(kind));
    Some(tagged.or_else(|| kind(rest)).unwrap_or(CellKind::Code))
}

fn parse_cells(text: &str) -> Vec<ParsedCell> {
    let mut lines: Vec<(&str, usize, usize)> = Vec::new();
    let mut offset = 0usize;
    for chunk in text.split_inclusive('\n') {
        let content = chunk.strip_suffix('\n').unwrap_or(chunk);
        let content = content.strip_suffix('\r').unwrap_or(content);
        let start = offset;
        offset += chunk.len();
        lines.push((content, start, offset));
    }
    if lines.is_empty() {
        lines.push(("", 0, 0));
    }

    // Where each cell starts: its header's line, its kind, and whether it
    // has no header (the text above the first header, if not blank; or
    // the whole text, if it has no header at all).
    let mut starts: Vec<(usize, CellKind, bool)> = Vec::new();
    for (idx, (line, _, _)) in lines.iter().enumerate() {
        if let Some(kind) = parse_header_line(line) {
            if starts.is_empty() && lines[..idx].iter().any(|l| !l.0.trim().is_empty()) {
                starts.push((0, CellKind::Code, true));
            }
            starts.push((idx, kind, false));
        }
    }
    if starts.is_empty() {
        starts.push((0, CellKind::Code, true));
    }

    let mut cells = Vec::with_capacity(starts.len());
    for (ci, &(h_line, kind, headless)) in starts.iter().enumerate() {
        let last = ci + 1 == starts.len();
        let next_h = starts.get(ci + 1).map_or(lines.len(), |&(l, _, _)| l);
        let end_line = next_h.saturating_sub(1).max(h_line);
        let first_body = if headless { h_line } else { h_line + 1 };
        let body_start_line = first_body.min(end_line);
        let start_byte = lines[h_line].1;
        let body_start_byte = if headless {
            start_byte
        } else {
            lines.get(h_line + 1).map(|l| l.1).unwrap_or(lines[h_line].2)
        };
        let end_byte = lines[end_line].2;

        let mut src_lines = Vec::new();
        let mut sig = SigHasher::new(kind);
        for &(line_str, _, _) in &lines[first_body.min(next_h)..next_h] {
            sig.line(line_str);
            if kind == CellKind::Code {
                src_lines.push(line_str);
            } else if let Some(stripped) = line_str.strip_prefix("# ") {
                src_lines.push(stripped);
            } else if line_str == "#" {
                src_lines.push("");
            } else {
                src_lines.push(line_str);
            }
        }
        // Trim trailing empty separator line between cells
        while src_lines.last() == Some(&"") && !last {
            src_lines.pop();
        }
        cells.push(ParsedCell {
            index: ci,
            kind,
            headless,
            header_line: h_line,
            body_start_line,
            end_line,
            start_byte,
            body_start_byte,
            end_byte,
            source: src_lines.join("\n"),
            sig: sig.finish(),
        });
    }
    cells
}

/// The index of the cell holding `cursor_line`, as [`cell_at_line`] finds
/// it for the redraw: the last cell starting at or before it, the first
/// for a blank line above the first header (in no cell), the last past
/// the end.
fn active_cell_index(cells: &[ParsedCell], cursor_line: usize) -> usize {
    cells
        .partition_point(|c| c.header_line <= cursor_line)
        .saturating_sub(1)
        .min(cells.len().saturating_sub(1))
}

/// Shows the focused buffer as notebook cells. A `.ipynb` buffer's JSON
/// becomes `# %%` cells (an empty one, a new notebook's starting cells),
/// and its saves are claimed first, so every save (`:w`, `:wq`, save-all)
/// writes notebook JSON, never the cells. Another buffer already in
/// `# %%` form only gets the cell view.
fn open_current_ipynb(notify_non_json: bool) {
    let Some(doc) = cur_doc() else {
        return;
    };
    if STATE.with(|st| st.borrow().notebooks.contains_key(&doc)) {
        refresh_decorations(true);
        if notify_non_json {
            d::set_message("Jupyter cell view active");
        }
        return;
    }
    let text = d::buffer_text();
    let path = get_buf_path().unwrap_or_default();
    let is_ipynb = path.ends_with(".ipynb");
    let trimmed = text.trim_start();

    let (cells_text, nb) = if trimmed.starts_with('{') {
        if !is_ipynb {
            if notify_non_json {
                d::notify("error", "Notebook JSON in a buffer not named .ipynb: save it as .ipynb first");
            }
            return;
        }
        match ipynb_json_to_percent(&text) {
            Ok(parsed) => parsed,
            Err(e) => {
                if notify_non_json {
                    d::notify("error", &format!("Invalid .ipynb JSON: {e}"));
                }
                return;
            }
        }
    } else if trimmed.is_empty() && is_ipynb {
        (NEW_NOTEBOOK.to_owned(), Notebook::new_default())
    } else {
        (text.clone(), Notebook::new_default())
    };

    if is_ipynb && d::claim_saves(doc) < 0 {
        d::notify(
            "error",
            "jupyter: could not take over this notebook's saves; left as JSON",
        );
        return;
    }
    STATE.with(|st| {
        let mut st = st.borrow_mut();
        st.notebooks.insert(doc, nb);
        st.last_active_cell = None;
    });
    if cells_text != text {
        d::buffer_replace(0, text.len(), &cells_text);
        d::selection_set(0, 0);
    }
    d::set_buffer_language("python");
    d::set_buffer_var("jupyter.active", "1");
    // The label of the kernel the cells run on: a kernel picked already
    // (`:colab-use-as-kernel` too) keeps its own.
    if d::get_global_var("jupyter.kernel").is_none_or(|k| k.is_empty()) {
        let kernel = STATE.with(|st| st.borrow().kernel_short.clone());
        d::set_global_var("jupyter.kernel", &kernel);
    }
    // Drawn from a timer: on its own fuel, as a large notebook's
    // conversion takes much of one budget.
    schedule_refresh_in(0);
    if is_ipynb {
        d::notify("info", "Opened Jupyter Notebook in cell view (saves write .ipynb JSON)");
    } else if notify_non_json {
        d::set_message("Jupyter cell view active");
    }
}

/// Opens `name` (`.ipynb` added; `untitled.ipynb` by default) as a
/// notebook: a new file starts with a markdown and a code cell, and its
/// first save writes it.
fn create_new_notebook(name: &str) {
    let path = if name.is_empty() {
        "untitled.ipynb".to_owned()
    } else if name.ends_with(".ipynb") {
        name.to_owned()
    } else {
        format!("{name}.ipynb")
    };
    // The buffer event that follows the open shows it as cells.
    if d::open_file(&path) {
        d::set_message(&format!("Opening notebook {path}…"));
    } else {
        d::notify("error", &format!("Could not open {path}"));
    }
}

/// A cell's `source` (a string, or the list of its lines), read straight
/// into one string: a notebook is mostly its sources, and a `Value` per
/// line, joined after, cost the interpreter several times as much.
#[derive(Default)]
struct Source(String);

impl<'de> serde::Deserialize<'de> for Source {
    fn deserialize<D: serde::Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = Source;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a string or a list of strings")
            }
            fn visit_str<E>(self, s: &str) -> Result<Source, E> {
                Ok(Source(s.to_owned()))
            }
            fn visit_unit<E>(self) -> Result<Source, E> {
                Ok(Source::default())
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Source, A::Error> {
                let mut out = String::new();
                while seq.next_element_seed(AppendTo(&mut out))?.is_some() {}
                Ok(Source(out))
            }
        }
        de.deserialize_any(V)
    }
}

/// Appends one line of a [`Source`] to the string (a non-string item
/// adds nothing), with no string of its own.
struct AppendTo<'s>(&'s mut String);

impl<'de> serde::de::DeserializeSeed<'de> for AppendTo<'_> {
    type Value = ();
    fn deserialize<D: serde::Deserializer<'de>>(self, de: D) -> Result<(), D::Error> {
        de.deserialize_any(self)
    }
}

impl<'de> serde::de::Visitor<'de> for AppendTo<'_> {
    type Value = ();
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a string")
    }
    fn visit_str<E>(self, s: &str) -> Result<(), E> {
        self.0.push_str(s);
        Ok(())
    }
    fn visit_unit<E>(self) -> Result<(), E> {
        Ok(())
    }
    fn visit_bool<E>(self, _: bool) -> Result<(), E> {
        Ok(())
    }
    fn visit_i64<E>(self, _: i64) -> Result<(), E> {
        Ok(())
    }
    fn visit_u64<E>(self, _: u64) -> Result<(), E> {
        Ok(())
    }
    fn visit_f64<E>(self, _: f64) -> Result<(), E> {
        Ok(())
    }
}

/// A `.ipynb` as far as the cell view reads it; the rest of each cell is
/// kept as it is (`Value`) for the save.
#[derive(Deserialize)]
struct IpynbFile {
    cells: Vec<IpynbCell>,
    #[serde(default)]
    metadata: Option<Value>,
    #[serde(default)]
    nbformat_minor: Option<Value>,
}

#[derive(Deserialize)]
struct IpynbCell {
    #[serde(default)]
    cell_type: Option<Value>,
    #[serde(default)]
    execution_count: Option<Value>,
    #[serde(default)]
    source: Source,
    #[serde(default)]
    id: Option<Value>,
    #[serde(default)]
    metadata: Option<Value>,
    #[serde(default)]
    attachments: Option<Value>,
    #[serde(default)]
    outputs: Option<Value>,
}

fn ipynb_json_to_percent(raw: &str) -> Result<(String, Notebook), String> {
    let root: IpynbFile = serde_json::from_str(raw).map_err(|e| {
        if e.to_string().starts_with("missing field `cells`") {
            "missing `cells` array".to_owned()
        } else {
            e.to_string()
        }
    })?;
    let cells = &root.cells;
    let mut nb = Notebook {
        meta: root.metadata.clone().unwrap_or_else(|| json!({})),
        minor: root.nbformat_minor.as_ref().and_then(Value::as_u64).unwrap_or(4),
        ..Notebook::default()
    };
    let mut out = String::with_capacity(raw.len() / 2);
    for (idx, cell) in cells.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        let kind_str = cell.cell_type.as_ref().and_then(|v| v.as_str()).unwrap_or("code");
        let kind = match kind_str {
            "markdown" => CellKind::Markdown,
            "raw" => CellKind::Raw,
            _ => CellKind::Code,
        };
        let exec_count = cell.execution_count.as_ref().and_then(|v| v.as_u64()).map(|n| n as u32);

        if kind == CellKind::Code {
            if let Some(n) = exec_count {
                out.push_str(&format!("# %% [code] [{n}]\n"));
            } else {
                out.push_str("# %% [code]\n");
            }
        } else {
            out.push_str(&format!("# %% [{}]\n", kind.tag()));
        }

        let source = &cell.source.0;
        if kind == CellKind::Code {
            out.push_str(source);
            if !source.ends_with('\n') {
                out.push('\n');
            }
        } else {
            for line in source.lines() {
                if line.is_empty() {
                    out.push_str("#\n");
                } else {
                    out.push_str("# ");
                    out.push_str(line);
                    out.push('\n');
                }
            }
            if source.is_empty() {
                out.push_str("# \n");
            }
        }

        // What the cell text does not hold, kept for the save.
        let mut extra = serde_json::Map::new();
        for (key, v) in [("id", &cell.id), ("metadata", &cell.metadata), ("attachments", &cell.attachments)] {
            if let Some(v) = v {
                extra.insert(key.to_owned(), v.clone());
            }
        }
        if !extra.is_empty() {
            nb.extras.insert(idx, Value::Object(extra));
        }

        // Existing outputs: text shown in the cell view, all of it kept.
        if let Some(arr) = cell.outputs.as_ref().and_then(|v| v.as_array())
            && !arr.is_empty() {
                let mut stdout = String::new();
                let mut stderr = String::new();
                let mut is_error = false;
                for item in arr {
                    let otype = item.get("output_type").and_then(|v| v.as_str()).unwrap_or("");
                    match otype {
                        "stream" => {
                            let txt = extract_source(item.get("text"));
                            if item.get("name").and_then(|v| v.as_str()) == Some("stderr") {
                                stderr.push_str(&txt);
                            } else {
                                stdout.push_str(&txt);
                            }
                        }
                        "execute_result" | "display_data" => {
                            if let Some(plain) = item.get("data").and_then(|d| d.get("text/plain")) {
                                stdout.push_str(&extract_source(Some(plain)));
                                if !stdout.ends_with('\n') {
                                    stdout.push('\n');
                                }
                            }
                        }
                        "error" => {
                            is_error = true;
                            let ename = item.get("ename").and_then(|v| v.as_str()).unwrap_or("Error");
                            let evalue = item.get("evalue").and_then(|v| v.as_str()).unwrap_or("");
                            stderr.push_str(&format!("{ename}: {evalue}\n"));
                        }
                        _ => {}
                    }
                }
                nb.outputs.insert(
                    idx,
                    CellOutput {
                        exec_count: exec_count.unwrap_or(0),
                        stdout,
                        stderr,
                        is_error,
                        ms: 0,
                        raw: Some(arr.clone()),
                    },
                );
            }
        if let Some(n) = exec_count {
            nb.exec_counter = nb.exec_counter.max(n);
        }
    }

    if cells.is_empty() {
        out.push_str("# %% [code]\n\n");
    }
    Ok((out, nb))
}

fn extract_source(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(|x| x.as_str())
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    }
}

fn source_to_json_lines(s: &str) -> Vec<String> {
    if s.is_empty() {
        return Vec::new();
    }
    s.split_inclusive('\n').map(str::to_owned).collect()
}

/// `:nb-save [path]`: the editor's own save (a notebook's saves write its
/// JSON, see [`flash_on_save`]).
fn save_current_notebook(arg_path: &str) {
    if !is_notebook_buffer() {
        d::notify("error", NOT_A_NOTEBOOK);
        return;
    }
    d::run_command("save", arg_path);
}

/// A cell's source as nbformat writes it: its lines, each with its `\n`.
struct SourceLines<'a>(&'a str);

impl serde::Serialize for SourceLines<'_> {
    fn serialize<S: serde::Serializer>(&self, ser: S) -> Result<S::Ok, S::Error> {
        ser.collect_seq(self.0.split_inclusive('\n'))
    }
}

/// A cell as saved. Fields in key order: a `Value` object, as the save
/// wrote before, sorts its keys, and the file stays the same.
#[derive(serde::Serialize)]
struct SavedCell<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    attachments: Option<&'a Value>,
    cell_type: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    execution_count: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<Value>,
    metadata: std::borrow::Cow<'a, Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    outputs: Option<std::borrow::Cow<'a, [Value]>>,
    source: SourceLines<'a>,
}

#[derive(serde::Serialize)]
struct SavedNotebook<'a> {
    cells: Vec<SavedCell<'a>>,
    metadata: &'a Value,
    nbformat: u32,
    nbformat_minor: u64,
}

/// The `.ipynb` JSON of `cells` with `nb`'s state, and the cell ids it
/// gave cells that had none.
fn notebook_json_of(nb: &Notebook, cells: &[ParsedCell]) -> Result<(String, Vec<(usize, String)>), String> {
    // Cell ids (nbformat 4.5+): kept, or made unique and remembered, so
    // the next save writes the same ones.
    let mut new_ids: Vec<(usize, String)> = Vec::new();
    if nb.minor >= 5 {
        let mut taken: std::collections::HashSet<String> = nb
            .extras
            .values()
            .filter_map(|e| e.get("id").and_then(Value::as_str))
            .chain(nb.gone_ids())
            .map(str::to_owned)
            .collect();
        let mut n = 0usize;
        for cell in cells {
            let has = nb
                .extras
                .get(&cell.index)
                .is_some_and(|e| e.get("id").is_some_and(Value::is_string));
            if !has {
                let id = loop {
                    n += 1;
                    let id = format!("flash-{n}");
                    if taken.insert(id.clone()) {
                        break id;
                    }
                };
                new_ids.push((cell.index, id));
            }
        }
    }
    let made: HashMap<usize, &str> = new_ids.iter().map(|(i, id)| (*i, id.as_str())).collect();
    let empty = json!({});
    let mut saved = Vec::with_capacity(cells.len());
    for cell in cells {
        let extra = nb.extras.get(&cell.index);
        let id = (nb.minor >= 5)
            .then(|| {
                extra
                    .and_then(|e| e.get("id"))
                    .filter(|v| v.is_string())
                    .cloned()
                    .or_else(|| made.get(&cell.index).map(|id| json!(id)))
            })
            .flatten();
        let metadata = match extra.and_then(|e| e.get("metadata")) {
            Some(m) => std::borrow::Cow::Borrowed(m),
            None => std::borrow::Cow::Owned(empty.clone()),
        };
        let (execution_count, outputs, attachments) = if cell.kind == CellKind::Code {
            let out = nb.outputs.get(&cell.index);
            let exec_count = out.filter(|o| o.exec_count > 0).map_or(Value::Null, |o| json!(o.exec_count));
            let outputs: std::borrow::Cow<'_, [Value]> = match out {
                Some(CellOutput { raw: Some(raw), .. }) => std::borrow::Cow::Borrowed(raw.as_slice()),
                Some(o) => {
                    let mut v = Vec::new();
                    if !o.stdout.is_empty() {
                        v.push(json!({
                            "output_type": "stream",
                            "name": "stdout",
                            "text": source_to_json_lines(&o.stdout),
                        }));
                    }
                    if !o.stderr.is_empty() {
                        v.push(json!({
                            "output_type": "stream",
                            "name": "stderr",
                            "text": source_to_json_lines(&o.stderr),
                        }));
                    }
                    std::borrow::Cow::Owned(v)
                }
                None => std::borrow::Cow::Owned(Vec::new()),
            };
            (Some(exec_count), Some(outputs), None)
        } else {
            (None, None, extra.and_then(|e| e.get("attachments")))
        };
        saved.push(SavedCell {
            attachments,
            cell_type: cell.kind.tag(),
            execution_count,
            id,
            metadata,
            outputs,
            source: SourceLines(&cell.source),
        });
    }
    let notebook = SavedNotebook {
        cells: saved,
        metadata: &nb.meta,
        nbformat: 4,
        nbformat_minor: nb.minor,
    };
    let mut serialized = serde_json::to_string_pretty(&notebook).map_err(|e| e.to_string())?;
    serialized.push('\n');
    Ok((serialized, new_ids))
}

/// Notebook `doc`'s `.ipynb` JSON for cell text `text`. Text that is
/// still notebook JSON (an undo past the cell view) is written as it is.
fn notebook_json(doc: u64, text: &str) -> Result<String, String> {
    // (Only notebook JSON: a first cell of code can start with `{` too.)
    if text.trim_start().starts_with('{')
        && serde_json::from_str::<Value>(text).is_ok_and(|v| v.get("cells").is_some_and(Value::is_array))
    {
        return Ok(text.to_owned());
    }
    let cells = parse_cells(text);
    sync_cells(doc, &sigs_of(&cells));
    // Read in place: a notebook's state holds every output it opened
    // with (images too), which a copy per save would clone.
    let (serialized, new_ids) = STATE.with(|st| {
        let st = st.borrow();
        let default;
        let nb = match st.notebooks.get(&doc) {
            Some(nb) => nb,
            None => {
                default = Notebook::new_default();
                &default
            }
        };
        notebook_json_of(nb, &cells)
    })?;

    if !new_ids.is_empty() {
        with_nb(doc, |nb| {
            for (index, id) in new_ids {
                let extra = nb.extras.entry(index).or_insert_with(|| json!({}));
                if let Some(obj) = extra.as_object_mut() {
                    obj.insert("id".into(), json!(id));
                }
            }
        });
    }
    Ok(serialized)
}

fn jump_cell(delta: isize) {
    if notebook_doc_or_say().is_none() {
        return;
    }
    let text = d::buffer_text();
    let cells = parse_cells(&text);
    if cells.is_empty() {
        return;
    }
    let cur_line = cur_cursor_line();
    let cur_idx = active_cell_index(&cells, cur_line);
    let target_idx = if delta > 0 {
        (cur_idx + 1).min(cells.len() - 1)
    } else {
        cur_idx.saturating_sub(1)
    };
    let target = &cells[target_idx];
    let pos = target.body_start_byte.min(text.len());
    d::selection_set(pos, pos);
    refresh_decorations(true);
    d::set_message(&format!(
        "Cell {}/{} ({})",
        target_idx + 1,
        cells.len(),
        target.kind.label()
    ));
}

fn insert_cell(kind: CellKind, below: bool) {
    let Some(doc) = notebook_doc_or_say() else {
        return;
    };
    let text = d::buffer_text();
    let cells = parse_cells(&text);
    sync_cells(doc, &sigs_of(&cells));
    let cur_line = cur_cursor_line();
    let cur_idx = active_cell_index(&cells, cur_line);
    let cur = &cells[cur_idx];

    let snippet = match kind {
        CellKind::Code => "# %% [code]\n\n",
        CellKind::Markdown => "# %% [markdown]\n# \n",
        CellKind::Raw => "# %% [raw]\n# \n",
    };

    if below {
        let insert_at = cur.end_byte.min(text.len());
        let needs_nl = insert_at > 0 && !text[..insert_at].ends_with('\n');
        let prefix = if needs_nl { "\n\n" } else { "\n" };
        let full = format!("{prefix}{snippet}");
        d::buffer_replace(insert_at, insert_at, &full);
        let body_offset = insert_at + prefix.len() + snippet.find('\n').unwrap_or(0) + 1;
        d::selection_set(body_offset, body_offset);
    } else {
        let insert_at = cur.start_byte.min(text.len());
        // A cell with no header gets one, or its text would join the
        // new cell's.
        let header = if cur.headless { "# %% [code]\n" } else { "" };
        let full = format!("{snippet}\n{header}");
        d::buffer_replace(insert_at, insert_at, &full);
        let body_offset = insert_at + snippet.find('\n').unwrap_or(0) + 1;
        d::selection_set(body_offset, body_offset);
    }
    // The cells' state follows them in the redraw.
    refresh_decorations(true);
    d::set_message(&format!("Inserted {} cell", kind.label()));
}

fn delete_current_cell() {
    let Some(doc) = notebook_doc_or_say() else {
        return;
    };
    let text = d::buffer_text();
    let cells = parse_cells(&text);
    if cells.is_empty() {
        return;
    }
    sync_cells(doc, &sigs_of(&cells));
    let cur_line = cur_cursor_line();
    let cur_idx = active_cell_index(&cells, cur_line);
    if cells.len() == 1 {
        const EMPTY: &str = "# %% [code]\n\n";
        d::buffer_replace(0, text.len(), EMPTY);
        d::selection_set(12, 12);
        // A new cell, not the old one emptied.
        let sigs = sigs_of(&parse_cells(EMPTY));
        with_nb(doc, |nb| nb.bury_all(sigs));
        refresh_decorations(true);
        d::set_message("Reset last notebook cell");
        return;
    }
    let cur = &cells[cur_idx];
    let start = cur.start_byte;
    let end = cur.end_byte.min(text.len());
    d::buffer_replace(start, end, "");
    let next_pos = start.min(text.len().saturating_sub(end - start));
    d::selection_set(next_pos, next_pos);
    // The cell's state is set aside (an undo brings it back), the
    // others' follow their cells, in the redraw.
    refresh_decorations(true);
    d::set_message(&format!("Deleted cell {}", cur_idx + 1));
}

fn toggle_current_cell_type() {
    let Some(doc) = notebook_doc_or_say() else {
        return;
    };
    let text = d::buffer_text();
    let cells = parse_cells(&text);
    if cells.is_empty() {
        return;
    }
    sync_cells(doc, &sigs_of(&cells));
    let cur_line = cur_cursor_line();
    let cur_idx = active_cell_index(&cells, cur_line);
    let cur = &cells[cur_idx];

    let next_kind = match cur.kind {
        CellKind::Code => CellKind::Markdown,
        CellKind::Markdown | CellKind::Raw => CellKind::Code,
    };

    let mut rebuilt = format!("# %% [{}]\n", next_kind.tag());
    if next_kind == CellKind::Code {
        rebuilt.push_str(&cur.source);
        if !rebuilt.ends_with('\n') {
            rebuilt.push('\n');
        }
    } else {
        for line in cur.source.lines() {
            if line.is_empty() {
                rebuilt.push_str("#\n");
            } else {
                rebuilt.push_str("# ");
                rebuilt.push_str(line);
                rebuilt.push('\n');
            }
        }
        if cur.source.is_empty() {
            rebuilt.push_str("# \n");
        }
    }
    if cur_idx + 1 < cells.len() {
        rebuilt.push('\n');
    }

    d::buffer_replace(cur.start_byte, cur.end_byte, &rebuilt);
    refresh_decorations(true);
    d::set_message(&format!("Switched cell {} to {}", cur_idx + 1, next_kind.label()));
}

fn move_current_cell(delta: isize) {
    let Some(doc) = notebook_doc_or_say() else {
        return;
    };
    let text = d::buffer_text();
    let cells = parse_cells(&text);
    if cells.len() < 2 {
        return;
    }
    sync_cells(doc, &sigs_of(&cells));
    let cur_line = cur_cursor_line();
    let cur_idx = active_cell_index(&cells, cur_line);
    let target_idx = if delta < 0 {
        if cur_idx == 0 {
            return;
        }
        cur_idx - 1
    } else {
        if cur_idx + 1 >= cells.len() {
            return;
        }
        cur_idx + 1
    };

    // The two cells swap: only their text is replaced, the rest of the
    // notebook (and the blank line after them) stays as it is.
    let (upper, lower) = (&cells[cur_idx.min(target_idx)], &cells[cur_idx.max(target_idx)]);
    let block = |c: &ParsedCell| text[c.start_byte..c.end_byte].trim_end_matches('\n');
    let low = block(lower);
    let tail = &text[lower.start_byte + low.len()..lower.end_byte];
    // The text above the first header gets a header of its own, as it
    // goes below another cell.
    let up = if upper.headless {
        format!("# %% [code]\n{}", block(upper))
    } else {
        block(upper).to_owned()
    };
    let up = up.as_str();
    d::buffer_replace(upper.start_byte, lower.end_byte, &format!("{low}\n\n{up}{tail}"));
    // The cursor goes with the cell, to its first line.
    let (at, moved) = if delta < 0 {
        (upper.start_byte, low)
    } else {
        (upper.start_byte + low.len() + 2, up)
    };
    let body = at + moved.find('\n').map_or(moved.len(), |i| i + 1);
    d::selection_set(body, body);
    // The two cells' state swaps with them, in the redraw.
    refresh_decorations(true);
    d::set_message(&format!("Moved cell to position {}", target_idx + 1));
}

fn run_current_cell(advance: bool) {
    let Some(doc) = notebook_doc_or_say() else {
        return;
    };
    let text = d::buffer_text();
    let cells = parse_cells(&text);
    if cells.is_empty() {
        return;
    }
    sync_cells(doc, &sigs_of(&cells));
    let cur_line = cur_cursor_line();
    let cur_idx = active_cell_index(&cells, cur_line);
    let cur = &cells[cur_idx];
    if cur.kind != CellKind::Code {
        if advance {
            jump_cell(1);
        } else {
            d::set_message("Current cell is Markdown/Raw (nothing to execute)");
        }
        return;
    }
    execute_cell_by_index(doc, cur_idx, Vec::new());
    if advance && cur_idx + 1 < cells.len() {
        jump_cell(1);
    }
}

fn run_all_cells() {
    let Some(doc) = notebook_doc_or_say() else {
        return;
    };
    let text = d::buffer_text();
    let cells = parse_cells(&text);
    sync_cells(doc, &sigs_of(&cells));
    let code_indices: Vec<usize> = cells
        .iter()
        .filter(|c| c.kind == CellKind::Code)
        .map(|c| c.index)
        .collect();
    if code_indices.is_empty() {
        d::set_message("No code cells to run");
        return;
    }
    let first = code_indices[0];
    let rest = code_indices[1..].to_vec();
    execute_cell_by_index(doc, first, rest);
}

/// Wraps a Python snippet so the last expression prints its `repr()` just like Jupyter/IPython.
const PY_CELL_RUNNER: &str = r#"
import ast, sys
code = sys.stdin.read()
tree = ast.parse(code, '<cell>', 'exec')
ns = {'__name__': '__main__'}
if tree.body and isinstance(tree.body[-1], ast.Expr):
    last = ast.Expression(tree.body.pop().value)
    exec(compile(tree, '<cell>', 'exec'), ns)
    val = eval(compile(last, '<cell>', 'eval'), ns)
    if val is not None:
        print(repr(val))
else:
    exec(compile(tree, '<cell>', 'exec'), ns)
"#;

fn execute_cell_by_index(doc: u64, cell_index: usize, remaining: Vec<usize>) {
    // The notebook may no longer be focused (a run-all going on).
    let Some(text) = d::doc_text(doc) else {
        return;
    };
    let cells = parse_cells(&text);
    sync_cells(doc, &sigs_of(&cells));
    let Some(cell) = cells.get(cell_index) else {
        return;
    };
    // A run-all's next cell, made Markdown since: on to the one after.
    if cell.kind != CellKind::Code {
        let mut remaining = remaining;
        if !remaining.is_empty() {
            let next = remaining.remove(0);
            execute_cell_by_index(doc, next, remaining);
        }
        return;
    }
    // In the notebook's directory, as Jupyter runs it, if the plugin may
    // run programs there (inside Flash's own directory).
    let cwd = notebook_dir(doc);

    // Respect cross-plugin Colab backend override if set via `:colab-use-as-kernel`
    let backend = d::get_global_var("jupyter.backend")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| STATE.with(|st| st.borrow().kernel_target.clone()));

    let spec = if let Some(colab_sess) = backend.strip_prefix("colab:") {
        let mut cmd = vec!["colab".into(), "exec".into()];
        if !colab_sess.is_empty() && colab_sess != "default" {
            cmd.push("-s".into());
            cmd.push(colab_sess.to_owned());
        }
        RunProcessSpec {
            cmd,
            cwd,
            stdin: Some(cell.source.clone()),
            timeout_ms: Some(120_000),
        }
    } else {
        RunProcessSpec {
            cmd: vec![backend.clone(), "-c".into(), PY_CELL_RUNNER.into()],
            cwd,
            stdin: Some(cell.source.clone()),
            timeout_ms: Some(60_000),
        }
    };

    let ticket = d::run_process(&spec);
    if ticket >= 0 {
        STATE.with(|st| {
            st.borrow_mut().pending_runs.insert(
                ticket,
                PendingRun::ExecCell {
                    doc,
                    cell_index: Some(cell_index),
                    run_all_remaining: remaining,
                },
            );
        });
        if cur_doc() == Some(doc) {
            refresh_decorations(true);
        }
        d::set_message(&format!("Running cell {}…", cell_index + 1));
    } else {
        d::notify("error", "Failed to start cell execution");
    }
}

/// The directory of notebook `doc`'s file, if it is inside Flash's
/// working directory (the plugin's grants let it run programs there).
fn notebook_dir(doc: u64) -> Option<String> {
    #[derive(Deserialize)]
    struct Buf {
        doc_id: u64,
        #[serde(default)]
        path: Option<String>,
    }
    let bufs: Vec<Buf> = serde_json::from_str(&d::list_buffers_json()).ok()?;
    let path = bufs.into_iter().find(|b| b.doc_id == doc)?.path?;
    // By the text: `std::path` on this target counts no path absolute.
    let (dir, _) = path.rsplit_once('/')?;
    let root = d::get_working_dir();
    let root = root.trim_end_matches('/');
    let inside = dir == root || dir.strip_prefix(root).is_some_and(|rest| rest.starts_with('/'));
    (path.starts_with('/') && !root.is_empty() && inside).then(|| dir.to_owned())
}

/// Discovers local virtualenvs, conda envs, pyenv/uv/system Pythons, and Jupyter kernelspecs.
const PY_DISCOVER_ENVS: &str = r#"
import json, os, shutil, subprocess, sys
seen = set()
def emit(short, label, path):
    if not path or not os.path.isfile(path):
        return
    # Not by its real path alone: a venv's python is a symlink to the one
    # it was made from, and only its own directory makes it the venv's.
    key = (os.path.realpath(os.path.dirname(path)), os.path.realpath(path))
    if key in seen:
        return
    seen.add(key)
    print(f"{short}\t{label}\t{path}")

cwd = os.getcwd()
for name in ('.venv', 'venv', 'env', '.env', '.conda'):
    p = os.path.join(cwd, name, 'bin', 'python')
    if os.path.isfile(p):
        emit(name, f"🐍 {name} (workspace) — {p}", p)

for exe in ('python3', 'python'):
    p = shutil.which(exe)
    if p:
        emit(exe, f"🐍 {exe} (PATH) — {p}", p)

conda_list = os.path.expanduser('~/.conda/environments.txt')
if os.path.isfile(conda_list):
    for line in open(conda_list, errors='ignore'):
        d = line.strip()
        p = os.path.join(d, 'bin', 'python')
        if os.path.isfile(p):
            name = os.path.basename(d) or 'conda'
            emit(f"conda:{name}", f"🐍 conda:{name} — {p}", p)

jup = shutil.which('jupyter')
if jup:
    try:
        out = subprocess.check_output([jup, 'kernelspec', 'list', '--json'], timeout=3, text=True)
        data = json.loads(out)
        for kname, info in data.get('kernelspecs', {}).items():
            spec = info.get('spec', {})
            argv = spec.get('argv', [])
            disp = spec.get('display_name', kname)
            if argv and os.path.isfile(argv[0]):
                emit(kname, f"🪐 jupyter:{disp} — {argv[0]}", argv[0])
    except Exception:
        pass
"#;

fn start_env_discovery() {
    let ticket = d::run_process(&RunProcessSpec {
        cmd: vec!["python3".into(), "-c".into(), PY_DISCOVER_ENVS.into()],
        cwd: None,
        stdin: None,
        timeout_ms: Some(8_000),
    });
    if ticket >= 0 {
        STATE.with(|st| {
            st.borrow_mut()
                .pending_runs
                .insert(ticket, PendingRun::DiscoverEnvs);
        });
        d::set_message("Discovering Python environments & Jupyter kernels…");
    } else {
        d::notify("error", "Could not start environment discovery");
    }
}

/// A cell's lines, as the decorations need them (no source text).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CellBounds {
    kind: CellKind,
    /// As [`ParsedCell::headless`].
    headless: bool,
    header_line: usize,
    /// Inclusive.
    end_line: usize,
    /// Its [signature](SigHasher).
    sig: u64,
}

/// The cells of `text` by their lines, as [`parse_cells`] finds them, in
/// one pass and without copying any cell's source.
fn cell_bounds(text: &str) -> Vec<CellBounds> {
    let mut cells: Vec<CellBounds> = Vec::new();
    let mut line = 0usize;
    // The lines before the first header (a cell with no header if one is
    // not blank), then each cell's.
    let mut sig = SigHasher::new(CellKind::Code);
    let mut text_above = false;
    for chunk in text.split_inclusive('\n') {
        let content = chunk.strip_suffix('\n').unwrap_or(chunk);
        let content = content.strip_suffix('\r').unwrap_or(content);
        // Only a line starting `# %%` (after blanks) can be a header.
        let header = if content.trim_start().starts_with("# %%") {
            parse_header_line(content)
        } else {
            None
        };
        match header {
            Some(kind) => {
                let done = std::mem::replace(&mut sig, SigHasher::new(kind)).finish();
                match cells.last_mut() {
                    Some(prev) => {
                        prev.end_line = line.saturating_sub(1).max(prev.header_line);
                        prev.sig = done;
                    }
                    None if text_above => cells.push(CellBounds {
                        kind: CellKind::Code,
                        headless: true,
                        header_line: 0,
                        end_line: line - 1,
                        sig: done,
                    }),
                    None => {}
                }
                cells.push(CellBounds { kind, headless: false, header_line: line, end_line: line, sig: 0 });
            }
            None => {
                if cells.is_empty() && !content.trim().is_empty() {
                    text_above = true;
                }
                sig.line(content);
            }
        }
        line += 1;
    }
    let lines = line.max(1);
    let sig = sig.finish();
    match cells.last_mut() {
        Some(last) => {
            last.end_line = (lines - 1).max(last.header_line);
            last.sig = sig;
        }
        None => cells.push(CellBounds {
            kind: CellKind::Code,
            headless: true,
            header_line: 0,
            end_line: lines - 1,
            sig,
        }),
    }
    cells
}

/// [`sync_cells`] for notebook `doc`'s text now (it may not be focused).
fn sync_doc(doc: u64) {
    if !STATE.with(|st| st.borrow().notebooks.contains_key(&doc)) {
        return;
    }
    if let Some(text) = d::doc_text(doc) {
        let sigs: Vec<u64> = cell_bounds(&text).iter().map(|c| c.sig).collect();
        sync_cells(doc, &sigs);
    }
}

/// The signatures of `cells`.
fn sigs_of(cells: &[ParsedCell]) -> Vec<u64> {
    cells.iter().map(|c| c.sig).collect()
}

/// The index of the cell holding `line` (the last cell past the end).
fn cell_at_line(cells: &[CellBounds], line: usize) -> usize {
    // Cells are in line order: the last one starting at or before `line`.
    cells
        .partition_point(|c| c.header_line <= line)
        .saturating_sub(1)
        .min(cells.len().saturating_sub(1))
}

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
fn schedule_refresh() {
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
fn schedule_refresh_in(ms: u64) {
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
fn refresh_decorations(force: bool) {
    if let Some(doc) = notebook_doc() {
        refresh_notebook(doc, if force { Redraw::Full } else { Redraw::Move });
    }
}

/// What a redraw of a notebook's cells does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Redraw {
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
fn refresh_notebook(doc: u64, how: Redraw) {
    if how == Redraw::Move {
        // No text copied, no cell found again: this runs on every key.
        // An edit waits to be redrawn (typing): that redraw follows the
        // cursor, and the cursor is not even asked for.
        let (waiting, known) = STATE.with(|st| {
            let st = st.borrow();
            (st.refresh_timer.is_some(), st.bounds.as_ref().is_some_and(|(d, _)| *d == doc))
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
        Some(decorations_json(cells, active, &running, outputs, &kernel_label(st)))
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
            PendingRun::ExecCell { doc: d, cell_index, .. } if *d == doc => *cell_index,
            _ => None,
        })
        .collect()
}

/// The name of the kernel the cells run on: as the status line shows it
/// (Colab's when `:colab-use-as-kernel` chose it), else the one picked.
fn kernel_label(st: &State) -> String {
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
                format!("  ── Cell {}/{total} · Python [⟳ running…] · {kernel_label}", index + 1)
            } else if let Some(o) = out_cell {
                let status = if o.is_error { "✗ err" } else { "✓" };
                let count_s = if o.exec_count > 0 {
                    format!("[{}]", o.exec_count)
                } else {
                    "[ ]".into()
                };
                let time_s = if o.ms > 0 { format!(" {}ms", o.ms) } else { String::new() };
                format!(
                    "  ── Cell {}/{total} · Python {count_s} {status}{time_s} · {kernel_label}",
                    index + 1
                )
            } else {
                format!("  ── Cell {}/{total} · Python [ ] · {kernel_label}", index + 1)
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
            let scope = if o.is_error { "ui.notebook.output.error" } else { "ui.notebook.output" };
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

fn format_output_panel_text(doc: Option<u64>) -> String {
    STATE.with(|st| {
        let st = st.borrow();
        let mut s = format!("Jupyter Outputs  (kernel: {})\n", kernel_label(&st));
        s.push_str("────────────────────────────────────────────────────────\n");
        let outputs = doc.and_then(|doc| st.notebooks.get(&doc)).map(|nb| &nb.outputs);
        let Some(outputs) = outputs.filter(|o| !o.is_empty()) else {
            s.push_str("(no cell outputs yet — press `space n r` or run `:nb-run-cell`)\n");
            return s;
        };
        let mut keys: Vec<usize> = outputs.keys().copied().collect();
        keys.sort_unstable();
        for idx in keys {
            let o = &outputs[&idx];
            let status = if o.is_error { "ERROR" } else { "OK" };
            s.push_str(&format!(
                "\n[Cell {} · In [{}] · {status} · {}ms]\n",
                idx + 1,
                o.exec_count,
                o.ms
            ));
            if !o.stdout.is_empty() {
                s.push_str(&o.stdout);
                if !o.stdout.ends_with('\n') {
                    s.push('\n');
                }
            }
            if !o.stderr.is_empty() {
                s.push_str("stderr:\n");
                s.push_str(&o.stderr);
                if !o.stderr.ends_with('\n') {
                    s.push('\n');
                }
            }
            if o.stdout.is_empty() && o.stderr.is_empty() {
                s.push_str("(no output)\n");
            }
        }
        s
    })
}

/// Whether a pane still shows scratch `doc_id` (closing a panel's pane
/// closes the panel, without telling its plugin).
fn doc_shown(doc_id: u64) -> bool {
    serde_json::from_str::<Vec<Value>>(&d::list_views_json())
        .map(|views| {
            views
                .iter()
                .any(|v| v.get("doc_id").and_then(Value::as_u64) == Some(doc_id))
        })
        .unwrap_or(false)
}

/// Shows notebook `doc`'s outputs in the output scratch, opening the panel
/// when `open_if_closed` (also when it was closed by closing its pane).
fn update_output_panel(doc: Option<u64>, open_if_closed: bool) {
    let content = format_output_panel_text(doc);
    let (doc_id, panel_id) = STATE.with(|st| {
        let st = st.borrow();
        (st.output_doc, st.output_panel)
    });

    // A scratch closed since is made again.
    let doc_id = match doc_id.filter(|&id| d::set_scratch_text(id, &content)) {
        Some(id) => id,
        None => {
            let id = d::create_scratch("*notebook-output*", &content);
            if id == 0 {
                return;
            }
            STATE.with(|st| st.borrow_mut().output_doc = Some(id));
            id
        }
    };

    let open = panel_id.is_some() && doc_shown(doc_id);
    if !open {
        STATE.with(|st| st.borrow_mut().output_panel = None);
    }
    if open_if_closed && !open {
        let pid = d::open_panel(&PanelSpec {
            kind: "bottom".into(),
            size: 28,
            percent: true,
            collapse_below: 12,
            title: " Notebook Output ".into(),
            header: " Jupyter Cell Outputs ".into(),
            footer: " :nb-toggle-output to close ".into(),
            focus: Some(None),
            panes: vec![PaneSpec {
                doc_id,
                width: None,
                width_percent: false,
                primary: true,
            }],
        });
        if pid != 0 {
            STATE.with(|st| st.borrow_mut().output_panel = Some(pid));
        }
    }
}

fn toggle_output_panel() {
    // A panel already gone (its pane closed) fails to close: then this
    // opens a new one, so one press always does something visible.
    let existing = STATE.with(|st| st.borrow_mut().output_panel.take());
    if existing.is_some_and(d::close_panel) {
        return;
    }
    update_output_panel(cur_doc(), true);
}

fn clear_outputs() {
    let Some(doc) = notebook_doc_or_say() else {
        return;
    };
    with_nb(doc, |nb| {
        nb.outputs.clear();
        nb.exec_counter = 0;
    });
    update_output_panel(Some(doc), false);
    refresh_decorations(true);
    d::set_message("Cleared notebook outputs");
}
