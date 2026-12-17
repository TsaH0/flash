//! Timers, programs, files and terminals.

use std::path::PathBuf;
use std::time::Duration;

use flash_core::fsjob::{FsOpKind, MAX_READ};
use flash_core::procjob::{DEFAULT_OUTPUT, DEFAULT_TIMEOUT, MAX_TIMEOUT, RunJob};
use flash_core::term::TermJob;
use flash_core::{DocumentId, Editor, Effects, Owner, PluginIoOp, ShowAt};
use serde::{Deserialize, Serialize};
use slotmap::{Key, KeyData};
use wasmi::{Caller, Linker};

use crate::PluginStoreData;
use crate::guest::{read_str, write_out};

/// Registers this module's imports.
pub(super) fn register(linker: &mut Linker<PluginStoreData>) -> Result<(), wasmi::Error> {
    linker.func_wrap(
        "flash",
        "add_timer",
        |caller: Caller<'_, PluginStoreData>, delay_ms: i64, repeat: i32| -> i64 {
            if delay_ms < 0 {
                return -1;
            }
            let owner = caller.data().owner;
            let res = caller.data().editor_cell.with_editor(|ed| {
                ed.add_plugin_timer(owner, Duration::from_millis(delay_ms as u64), repeat != 0)
            });
            match res {
                Some(Ok(id)) => id as i64,
                _ => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "cancel_timer",
        |caller: Caller<'_, PluginStoreData>, timer_id: i64| -> i32 {
            let owner = caller.data().owner;
            let res = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.cancel_plugin_timer(owner, timer_id as u64));
            if res == Some(true) { 0 } else { -1 }
        },
    )?;

    linker.func_wrap(
        "flash",
        "run_process",
        |mut caller: Caller<'_, PluginStoreData>, spec_ptr: i32, spec_len: i32| -> i32 {
            let Some(raw) = read_str(&caller, spec_ptr, spec_len) else {
                return -1;
            };
            let Ok(spec): Result<WasmRunProcessSpec, _> = serde_json::from_str(&raw) else {
                return -1;
            };
            if spec.cmd.is_empty() {
                return -1;
            }
            let owner = caller.data().owner;
            let ticket = caller.data().next_ticket;
            caller.data_mut().next_ticket += 1;
            let timeout = spec
                .timeout_ms
                .map(|ms| Duration::from_millis(ms).min(MAX_TIMEOUT))
                .unwrap_or(DEFAULT_TIMEOUT);
            let job = RunJob {
                cmd: spec.cmd,
                cwd: spec.cwd.map(PathBuf::from),
                stdin: spec.stdin,
                timeout,
                max_output: DEFAULT_OUTPUT,
            };
            let fx = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.ask_plugin_io(owner, ticket, PluginIoOp::Run(Box::new(job))));
            match fx {
                Some(fx) => {
                    caller.data_mut().effects = caller.data().effects.or(fx);
                    ticket as i32
                }
                None => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "fs_read",
        |mut caller: Caller<'_, PluginStoreData>, path_ptr: i32, path_len: i32| -> i32 {
            let Some(path) = read_str(&caller, path_ptr, path_len) else {
                return -1;
            };
            let owner = caller.data().owner;
            let ticket = caller.data().next_ticket;
            caller.data_mut().next_ticket += 1;
            let op = PluginIoOp::Fs(FsOpKind::Read {
                path: PathBuf::from(path),
                max: MAX_READ,
            });
            let fx = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.ask_plugin_io(owner, ticket, op));
            match fx {
                Some(fx) => {
                    caller.data_mut().effects = caller.data().effects.or(fx);
                    ticket as i32
                }
                None => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "fs_write",
        |mut caller: Caller<'_, PluginStoreData>,
         path_ptr: i32,
         path_len: i32,
         data_ptr: i32,
         data_len: i32|
         -> i32 {
            let Some(path) = read_str(&caller, path_ptr, path_len) else {
                return -1;
            };
            let Some(data) = read_str(&caller, data_ptr, data_len) else {
                return -1;
            };
            let owner = caller.data().owner;
            let ticket = caller.data().next_ticket;
            caller.data_mut().next_ticket += 1;
            let op = PluginIoOp::Fs(FsOpKind::Write {
                path: PathBuf::from(path),
                text: data.into_bytes(),
            });
            let fx = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.ask_plugin_io(owner, ticket, op));
            match fx {
                Some(fx) => {
                    caller.data_mut().effects = caller.data().effects.or(fx);
                    ticket as i32
                }
                None => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "fs_list",
        |mut caller: Caller<'_, PluginStoreData>, path_ptr: i32, path_len: i32| -> i32 {
            let Some(path) = read_str(&caller, path_ptr, path_len) else {
                return -1;
            };
            let owner = caller.data().owner;
            let ticket = caller.data().next_ticket;
            caller.data_mut().next_ticket += 1;
            let op = PluginIoOp::Fs(FsOpKind::List {
                dir: PathBuf::from(path),
                hidden: false,
            });
            let fx = caller
                .data()
                .editor_cell
                .with_editor(|ed| ed.ask_plugin_io(owner, ticket, op));
            match fx {
                Some(fx) => {
                    caller.data_mut().effects = caller.data().effects.or(fx);
                    ticket as i32
                }
                None => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "open_terminal",
        |mut caller: Caller<'_, PluginStoreData>, spec_ptr: i32, spec_len: i32| -> i64 {
            let Some(raw) = read_str(&caller, spec_ptr, spec_len) else {
                return -1;
            };
            let Ok(spec): Result<WasmTerminalSpec, _> = serde_json::from_str(&raw) else {
                return -1;
            };
            if spec.cmd.is_empty() {
                return -1;
            }
            let owner = caller.data().owner;
            let ticket = caller.data().next_ticket;
            caller.data_mut().next_ticket += 1;
            let show_at = match spec.show_at.as_str() {
                "here" => ShowAt::Here,
                "vsplit" => ShowAt::Split { vertical: true },
                "hsplit" => ShowAt::Split { vertical: false },
                _ => ShowAt::Auto,
            };
            let res = caller.data().editor_cell.with_editor(|ed| {
                let doc = ed.open_terminal(owner, &spec.title, (80, 24), true).ok()?;
                let view = ed.show_buffer(owner, doc, show_at).ok()?;
                let mut fx = Effects {
                    text: true,
                    selection: true,
                    scroll: true,
                    mode: true,
                    markers: true,
                    ..Effects::default()
                };
                if spec.enter {
                    fx = fx.or(ed.terminal_enter(view));
                }
                let job = TermJob {
                    doc,
                    run: RunJob {
                        cmd: spec.cmd,
                        cwd: spec.cwd.map(PathBuf::from),
                        stdin: None,
                        timeout: DEFAULT_TIMEOUT,
                        max_output: DEFAULT_OUTPUT,
                    },
                    env: spec.env,
                };
                fx = fx.or(ed.ask_plugin_io(owner, ticket, PluginIoOp::Terminal(Box::new(job))));
                Some((doc, fx))
            });
            match res {
                Some(Some((doc, fx))) => {
                    caller.data_mut().effects = caller.data().effects.or(fx);
                    doc.data().as_ffi() as i64
                }
                _ => -1,
            }
        },
    )?;

    linker.func_wrap(
        "flash",
        "terminal_send",
        |mut caller: Caller<'_, PluginStoreData>, doc_id: i64, ptr: i32, len: i32| -> i32 {
            let Some(text) = read_str(&caller, ptr, len) else {
                return -1;
            };
            let doc = DocumentId::from(KeyData::from_ffi(doc_id as u64));
            let owner = caller.data().owner;
            // Only the plugin's own terminals, as for Luau's
            // `ed:terminal_send`: typing into the user's shell would run
            // programs past the plugin's `run:` grants.
            let fx = caller.data().editor_cell.with_editor(|ed| {
                owns_terminal(ed, owner, doc).then(|| ed.terminal_send(doc, text.into_bytes()))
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

    linker.func_wrap(
        "flash",
        "get_working_dir",
        |mut caller: Caller<'_, PluginStoreData>, out_ptr: i32, out_cap: i32| -> i32 {
            let dir = caller.data().editor_cell.with_editor(|ed| {
                ed.working_dir()
                    .map(|p| p.to_string_lossy().into_owned())
                    .or_else(|| {
                        std::env::current_dir()
                            .ok()
                            .map(|p| p.to_string_lossy().into_owned())
                    })
            });
            match dir {
                Some(Some(s)) => write_out(&mut caller, out_ptr, out_cap, s.as_bytes()),
                _ => -1,
            }
        },
    )?;

    Ok(())
}

/// Whether `doc` is a terminal `owner` opened: the only ones a plugin may
/// type into.
fn owns_terminal(ed: &Editor, owner: Owner, doc: DocumentId) -> bool {
    ed.is_terminal(doc) && ed.scratch_owner(doc) == Some(owner)
}

#[derive(Debug, Deserialize)]
struct WasmRunProcessSpec {
    cmd: Vec<String>,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    stdin: Option<String>,
    #[serde(default)]
    timeout_ms: Option<u64>,
}

#[derive(Debug, Serialize)]
pub(crate) struct WasmRunOutput {
    pub(crate) code: Option<i32>,
    pub(crate) signal: Option<i32>,
    pub(crate) stdout: String,
    pub(crate) stderr: String,
    pub(crate) timed_out: bool,
    pub(crate) truncated: bool,
    pub(crate) ms: u64,
    pub(crate) error: Option<String>,
}

#[derive(Debug, Serialize)]
pub(crate) struct WasmFsEntry {
    pub(crate) name: String,
    pub(crate) path: String,
    pub(crate) kind: String,
    pub(crate) size: u64,
}

#[derive(Debug, Serialize)]
pub(crate) struct WasmFsOutput {
    pub(crate) kind: String,
    pub(crate) text: Option<String>,
    pub(crate) entries: Vec<WasmFsEntry>,
    pub(crate) error: Option<String>,
}

#[derive(Debug, Deserialize)]
struct WasmTerminalSpec {
    title: String,
    cmd: Vec<String>,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    env: Vec<(String, String)>,
    #[serde(default)]
    show_at: String,
    #[serde(default)]
    enter: bool,
}

#[cfg(test)]
mod terminal_owner_tests {
    use super::owns_terminal;
    use flash_core::Editor;

    /// `terminal_send` reaches only the plugin's own terminals: never
    /// another plugin's, nor the user's shell.
    #[test]
    fn a_plugin_types_only_into_its_own_terminals() {
        let mut ed = Editor::new_minimal(80, 24);
        let mine = ed.new_owner("wasm:mine").unwrap();
        let theirs = ed.new_owner("wasm:theirs").unwrap();
        let term = ed.open_terminal(mine, "t", (80, 24), true).unwrap();
        let other = ed.open_terminal(theirs, "u", (80, 24), true).unwrap();
        assert!(owns_terminal(&ed, mine, term));
        assert!(!owns_terminal(&ed, mine, other));
        assert!(!owns_terminal(&ed, theirs, term));
        // A scratch of its own that is not a terminal is not one either.
        let scratch = ed
            .open_scratch(
                mine,
                flash_core::ScratchSpec {
                    name: "s".into(),
                    text: flash_core::Text::from(""),
                    language: None,
                    read_only: true,
                    listed: false,
                },
            )
            .unwrap();
        assert!(!owns_terminal(&ed, mine, scratch));
    }
}
