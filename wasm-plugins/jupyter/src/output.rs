//! The output panel.

use flash_wasm_sdk as d;
use flash_wasm_sdk::{PaneSpec, PanelSpec};
use serde_json::Value;

use super::state::{STATE, cur_doc, notebook_doc_or_say, with_nb};
use super::view::{kernel_label, refresh_decorations};

fn format_output_panel_text(doc: Option<u64>) -> String {
    STATE.with(|st| {
        let st = st.borrow();
        let mut s = format!("Jupyter Outputs  (kernel: {})\n", kernel_label(&st));
        s.push_str("────────────────────────────────────────────────────────\n");
        let outputs = doc
            .and_then(|doc| st.notebooks.get(&doc))
            .map(|nb| &nb.outputs);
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
pub(super) fn update_output_panel(doc: Option<u64>, open_if_closed: bool) {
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

pub(super) fn toggle_output_panel() {
    // A panel already gone (its pane closed) fails to close: then this
    // opens a new one, so one press always does something visible.
    let existing = STATE.with(|st| st.borrow_mut().output_panel.take());
    if existing.is_some_and(d::close_panel) {
        return;
    }
    update_output_panel(cur_doc(), true);
}

pub(super) fn clear_outputs() {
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
