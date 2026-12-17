//! Quickfix & compilation plugin for Flash (WASM).
//!
//! Provides `:qf-run`, compiler error shortcuts, and `:qf-panel` (a
//! toggleable bottom dock created through Flash's WASM panel API).

use core::sync::atomic::{AtomicU64, Ordering};
use flash_wasm_sdk as d;

const CMD_RUN: u32 = 1;
const CMD_PANEL: u32 = 4;

static QF_PANEL_ID: AtomicU64 = AtomicU64::new(0);
static QF_DOC_ID: AtomicU64 = AtomicU64::new(0);

#[unsafe(no_mangle)]
pub extern "C" fn flash_init() -> i32 {
    d::register_command(
        "qf-run",
        "Run a compile/build command into quickfix",
        CMD_RUN,
    );
    d::register_command("qf-panel", "Toggle the quickfix dock panel", CMD_PANEL);

    d::bind_key("normal", "space x", "qf-run");
    // Dispatch as user keypresses: a guest callback cannot open files
    // through the editor's commands when the diagnostic names a new file.
    for mode in ["normal", "extend"] {
        d::bind_key(mode, "] q", "next-error");
        d::bind_key(mode, "[ q", "previous-error");
    }
    d::bind_key("normal", "space q", "qf-panel");
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn flash_on_command(cb_id: u32, arg_ptr: i32, arg_len: i32) -> i32 {
    let arg = d::read_slice(arg_ptr, arg_len);
    match cb_id {
        CMD_RUN => {
            d::compile_run(arg);
        }
        CMD_PANEL => {
            // The panel may already be gone (closing its pane closes it):
            // then the close fails and the toggle opens a new one, so one
            // press always does something visible.
            let cur = QF_PANEL_ID.swap(0, Ordering::Relaxed);
            if cur != 0 && d::close_panel(cur) {
                return 0;
            }
            {
                let mut doc = QF_DOC_ID.load(Ordering::Relaxed);
                let header = "Flash Quickfix Panel\n\nUse `Space x` or `:qf-run <cmd>` to run a build.\nUse `] q` / `[ q` to jump between diagnostics and compiler errors.\nUse `Space q` to close this panel.\n";
                // A scratch buffer closed since is made again.
                if doc == 0 || !d::set_scratch_text(doc, header) {
                    doc = d::create_scratch("*quickfix*", header);
                    QF_DOC_ID.store(doc, Ordering::Relaxed);
                }
                if doc != 0 {
                    let spec = d::PanelSpec {
                        kind: "bottom".to_owned(),
                        size: 25,
                        percent: true,
                        collapse_below: 60,
                        title: " Quickfix ".to_owned(),
                        header: " ]q next · [q prev ".to_owned(),
                        footer: " Space q to toggle ".to_owned(),
                        panes: vec![d::PaneSpec {
                            doc_id: doc,
                            width: None,
                            width_percent: false,
                            primary: true,
                        }],
                        focus: None,
                    };
                    let id = d::open_panel(&spec);
                    QF_PANEL_ID.store(id, Ordering::Relaxed);
                }
            }
        }
        _ => {}
    }
    0
}
