//! What the plugin keeps: the open notebooks with their outputs and metadata,
//! the kernel, and the runs and timers under way.

use std::cell::RefCell;
use std::collections::HashMap;

use flash_wasm_sdk as d;
use serde::Deserialize;
use serde_json::{Value, json};

use super::cells::{CellBounds, cell_bounds};

#[derive(Deserialize)]
pub(super) struct BufInfo {
    #[serde(default)]
    pub(super) doc_id: u64,
    #[serde(default)]
    pub(super) path: Option<String>,
}

#[derive(Deserialize)]
struct SelInfo {
    #[serde(default)]
    line: usize,
}

pub(super) fn buf_info() -> Option<BufInfo> {
    serde_json::from_str::<BufInfo>(&d::get_buffer_info()).ok()
}

pub(super) fn get_buf_path() -> Option<String> {
    buf_info().and_then(|b| b.path).filter(|p| !p.is_empty())
}

/// The focused buffer's document id.
pub(super) fn cur_doc() -> Option<u64> {
    buf_info().map(|b| b.doc_id).filter(|&id| id != 0)
}

/// Runs `f` on notebook `doc`'s state, if it is one.
pub(super) fn with_nb<R>(doc: u64, f: impl FnOnce(&mut Notebook) -> R) -> Option<R> {
    STATE.with(|st| st.borrow_mut().notebooks.get_mut(&doc).map(f))
}

/// Moves notebook `doc`'s per-cell state (outputs, ids, metadata, the
/// running cell and the cells waiting to run) to the cells it has now,
/// `sigs` ([`Notebook::follow`]).
pub(super) fn sync_cells(doc: u64, sigs: &[u64]) {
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

pub(super) fn cur_cursor_line() -> usize {
    serde_json::from_str::<SelInfo>(&d::selection_get_json())
        .map(|s| s.line)
        .unwrap_or(0)
}

#[derive(Debug, Clone)]
pub(super) struct CellOutput {
    pub(super) exec_count: u32,
    pub(super) stdout: String,
    pub(super) stderr: String,
    pub(super) is_error: bool,
    pub(super) ms: u64,
    /// The cell's outputs as the `.ipynb` had them (images, HTML, ...),
    /// written back unchanged until the cell runs again.
    pub(super) raw: Option<Vec<Value>>,
}

#[derive(Debug, Clone)]
pub(super) struct EnvOption {
    pub(super) label: String,
    /// Either a local python executable path or `"colab:<session>"`.
    pub(super) target: String,
    pub(super) short_name: String,
}

#[derive(Debug, Clone)]
pub(super) enum PendingRun {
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
pub(super) struct Notebook {
    /// Top-level notebook metadata (kernelspec, language_info, ...).
    pub(super) meta: Value,
    /// The file's `nbformat_minor` (4.5 and later give each cell an id).
    pub(super) minor: u64,
    /// Cell outputs keyed by cell index.
    pub(super) outputs: HashMap<usize, CellOutput>,
    /// Each cell's `id`, `metadata` and `attachments`, keyed by cell index.
    pub(super) extras: HashMap<usize, Value>,
    /// Monotonic execution counter.
    pub(super) exec_counter: u32,
    /// The cells the per-cell state is keyed by, by their signatures
    /// ([`Notebook::follow`]); `None` before the first look at them.
    pub(super) sigs: Option<Vec<u64>>,
    /// Deleted cells' state, by signature, oldest first: an undo that
    /// brings a cell back brings its state back.
    pub(super) gone: Vec<(u64, Option<CellOutput>, Option<Value>)>,
}

impl Notebook {
    /// A notebook not read from a file: Python kernel metadata, cell ids.
    pub(super) fn new_default() -> Self {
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
        self.outputs = outputs
            .into_iter()
            .filter_map(|(k, v)| Some((f(k)?, v)))
            .collect();
        let extras = std::mem::take(&mut self.extras);
        self.extras = extras
            .into_iter()
            .filter_map(|(k, v)| Some((f(k)?, v)))
            .collect();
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
    pub(super) fn bury_all(&mut self, sigs: Vec<u64>) {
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
    pub(super) fn gone_ids(&self) -> impl Iterator<Item = &str> {
        self.gone
            .iter()
            .filter_map(|g| g.2.as_ref()?.get("id")?.as_str())
    }
}

/// Cells set aside per notebook, at most (the oldest go first).
const MAX_GONE: usize = 64;

pub(super) struct State {
    /// Active kernel target: local python path (default `"python3"`) or `"colab:<session>"`.
    pub(super) kernel_target: String,
    pub(super) kernel_short: String,
    /// The open notebooks, by document id: their saves are claimed.
    pub(super) notebooks: HashMap<u64, Notebook>,
    /// Output scratch doc & dock panel handles.
    pub(super) output_doc: Option<u64>,
    pub(super) output_panel: Option<u64>,
    /// Pending async process tickets.
    pub(super) pending_runs: HashMap<i32, PendingRun>,
    /// Pending env picker ticket and choices.
    pub(super) env_picker_ticket: Option<i32>,
    pub(super) env_choices: Vec<EnvOption>,
    /// Last decorated (document, active cell), to skip redundant decoration work on cursor movement.
    pub(super) last_active_cell: Option<(u64, usize)>,
    /// The cells of the document decorated last, as found then: a cursor
    /// move finds its cell in these, copying no text.
    pub(super) bounds: Option<(u64, Vec<CellBounds>)>,
    /// The redraw waiting for editing to pause ([`schedule_refresh`]).
    pub(super) refresh_timer: Option<u64>,
    /// Whether that redraw is due at once.
    pub(super) refresh_now: bool,
    /// Whether that redraw only shows another cell active (the cursor
    /// moved; nothing was edited): it draws the cells found last.
    pub(super) refresh_active: bool,
    /// A notebook to show as cells, and the timer that will.
    pub(super) open_timer: Option<(u64, u64)>,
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
    pub(super) static STATE: RefCell<State> = RefCell::new(State::new());
}

/// Whether the focused buffer is an open notebook (in the cell view).
pub(super) fn is_notebook_buffer() -> bool {
    notebook_doc().is_some()
}

/// The focused buffer's document, if it is an open notebook.
pub(super) fn notebook_doc() -> Option<u64> {
    cur_doc().filter(|doc| STATE.with(|st| st.borrow().notebooks.contains_key(doc)))
}

pub(super) const NOT_A_NOTEBOOK: &str = "Not a notebook buffer: open a .ipynb file or run :nb-open";

/// [`notebook_doc`] for a cell command: the keys are bound in every
/// buffer, and a cell command in another buffer changes nothing.
pub(super) fn notebook_doc_or_say() -> Option<u64> {
    let doc = notebook_doc();
    if doc.is_none() {
        d::set_message(NOT_A_NOTEBOOK);
    }
    doc
}

/// [`sync_cells`] for notebook `doc`'s text now (it may not be focused).
pub(super) fn sync_doc(doc: u64) {
    if !STATE.with(|st| st.borrow().notebooks.contains_key(&doc)) {
        return;
    }
    if let Some(text) = d::doc_text(doc) {
        let sigs: Vec<u64> = cell_bounds(&text).iter().map(|c| c.sig).collect();
        sync_cells(doc, &sigs);
    }
}
