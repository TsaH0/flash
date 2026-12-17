//! Running cells, and finding the environments to run them in.

use flash_wasm_sdk as d;
use flash_wasm_sdk::RunProcessSpec;
use serde::Deserialize;

use super::cells::{CellKind, active_cell_index, parse_cells, sigs_of};
use super::edit::jump_cell;
use super::state::{PendingRun, STATE, cur_cursor_line, cur_doc, notebook_doc_or_say, sync_cells};
use super::view::refresh_decorations;

pub(super) fn run_current_cell(advance: bool) {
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

pub(super) fn run_all_cells() {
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

pub(super) fn execute_cell_by_index(doc: u64, cell_index: usize, remaining: Vec<usize>) {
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
    let inside = dir == root
        || dir
            .strip_prefix(root)
            .is_some_and(|rest| rest.starts_with('/'));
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

pub(super) fn start_env_discovery() {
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
