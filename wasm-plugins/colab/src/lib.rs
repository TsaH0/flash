//! Google Colab CLI plugin for Flash (WASM).
//!
//! Integrates with Google's official `google-colab-cli` (`colab`) to:
//! - Sign in via OAuth2 or Application Default Credentials (`gcloud`), authenticate GCP, and sign out.
//! - Provision and manage CPU, GPU (`T4`, `L4`, `G4`, `A100`, `H100`), TPU (`v5e1`, `v6e1`),
//!   and `--high-mem` Colab runtimes.
//! - Run local `.py` files, `.ipynb` notebooks, visual selections, or ephemeral jobs (`colab run`)
//!   on remote Colab accelerators, streaming results to `*colab-output*`.
//! - Open interactive `colab repl`, `colab console`, and `colab ssh` sessions inside Flash PTY panes.
//! - Bridge the active Colab runtime into the `jupyter` plugin so notebook cells execute on Colab GPUs/TPUs.

use std::cell::RefCell;
use std::collections::HashMap;

use flash_wasm_sdk::{
    self as d, PaneSpec, PanelSpec, PickItem, RunProcessOutput, RunProcessSpec, TerminalSpec,
};
use serde::Deserialize;

#[derive(Deserialize)]
struct BufInfo {
    #[serde(default)]
    path: String,
}

#[derive(Deserialize)]
struct SelInfo {
    #[serde(default)]
    start: usize,
    #[serde(default)]
    end: usize,
    #[serde(default)]
    line: usize,
}

fn get_buf_path() -> Option<String> {
    serde_json::from_str::<BufInfo>(&d::get_buffer_info())
        .ok()
        .map(|b| b.path)
        .filter(|p| !p.is_empty())
}

fn get_sel() -> Option<SelInfo> {
    serde_json::from_str::<SelInfo>(&d::selection_get_json()).ok()
}

// Command IDs
const CMD_MENU: u32 = 1;
const CMD_SIGNIN: u32 = 2;
const CMD_SIGNIN_ADC: u32 = 3;
const CMD_AUTH_GCP: u32 = 4;
const CMD_LOGOUT: u32 = 5;
const CMD_NEW: u32 = 6;
const CMD_SESSIONS: u32 = 7;
const CMD_STATUS: u32 = 8;
const CMD_STOP: u32 = 9;
const CMD_RESTART_KERNEL: u32 = 10;
const CMD_URL: u32 = 11;
const CMD_RUN_FILE: u32 = 12;
const CMD_RUN_SELECTION: u32 = 13;
const CMD_RUN_EPHEMERAL: u32 = 14;
const CMD_USE_AS_KERNEL: u32 = 15;
const CMD_REPL: u32 = 16;
const CMD_CONSOLE: u32 = 17;
const CMD_SSH: u32 = 18;
const CMD_INSTALL: u32 = 19;
const CMD_DRIVEMOUNT: u32 = 20;
const CMD_LS: u32 = 21;
const CMD_UPLOAD: u32 = 22;
const CMD_DOWNLOAD: u32 = 23;
const CMD_TOGGLE_OUTPUT: u32 = 24;

#[derive(Debug, Clone)]
struct RuntimePreset {
    label: &'static str,
    hw_short: &'static str,
    flags: &'static [&'static str],
}

const RUNTIME_PRESETS: &[RuntimePreset] = &[
    RuntimePreset {
        label: "CPU — Standard Colab VM",
        hw_short: "CPU",
        flags: &[],
    },
    RuntimePreset {
        label: "CPU — High-RAM (--high-mem)",
        hw_short: "CPU-HiRAM",
        flags: &["--high-mem"],
    },
    RuntimePreset {
        label: "GPU — NVIDIA T4",
        hw_short: "T4",
        flags: &["--gpu", "T4"],
    },
    RuntimePreset {
        label: "GPU — NVIDIA T4 (High-RAM)",
        hw_short: "T4-HiRAM",
        flags: &["--gpu", "T4", "--high-mem"],
    },
    RuntimePreset {
        label: "GPU — NVIDIA L4",
        hw_short: "L4",
        flags: &["--gpu", "L4"],
    },
    RuntimePreset {
        label: "GPU — NVIDIA G4 (Blackwell)",
        hw_short: "G4",
        flags: &["--gpu", "G4"],
    },
    RuntimePreset {
        label: "GPU — NVIDIA A100",
        hw_short: "A100",
        flags: &["--gpu", "A100"],
    },
    RuntimePreset {
        label: "GPU — NVIDIA A100 (High-RAM)",
        hw_short: "A100-HiRAM",
        flags: &["--gpu", "A100", "--high-mem"],
    },
    RuntimePreset {
        label: "GPU — NVIDIA H100",
        hw_short: "H100",
        flags: &["--gpu", "H100"],
    },
    RuntimePreset {
        label: "TPU — v5e1",
        hw_short: "TPU-v5e1",
        flags: &["--tpu", "v5e1"],
    },
    RuntimePreset {
        label: "TPU — v6e1",
        hw_short: "TPU-v6e1",
        flags: &["--tpu", "v6e1"],
    },
];

const MENU_ITEMS: &[(&str, &str)] = &[
    ("Sign in to Google Colab (OAuth2 terminal)", "colab-signin"),
    (
        "Sign in via GCP Application Default Credentials",
        "colab-signin-adc",
    ),
    (
        "New Colab Runtime (CPU / GPU T4·L4·G4·A100·H100 / TPU)",
        "colab-new",
    ),
    ("Run Current File / Notebook on Colab", "colab-run-file"),
    ("Run Selection / Line on Colab", "colab-run-selection"),
    (
        "Run Ephemeral GPU/TPU Job (auto-teardown)",
        "colab-run-ephemeral",
    ),
    (
        "Use Active Colab Session as Jupyter Notebook Kernel",
        "colab-use-as-kernel",
    ),
    ("List Active Colab Sessions", "colab-sessions"),
    ("Show Colab Session Status", "colab-status"),
    ("Open Interactive Colab Python REPL", "colab-repl"),
    ("Open Colab Remote Console (TTY)", "colab-console"),
    ("Open Colab SSH Shell", "colab-ssh"),
    ("Install Python Packages on Colab", "colab-install"),
    ("Mount Google Drive on Colab", "colab-drivemount"),
    ("List Remote Files (/content)", "colab-ls"),
    ("Upload Local File to Colab", "colab-upload"),
    ("Download Remote File from Colab", "colab-download"),
    ("Authenticate VM for GCP (BigQuery/GCS)", "colab-auth-gcp"),
    ("Restart Remote Jupyter Kernel", "colab-restart-kernel"),
    ("Show Colab Browser URL", "colab-url"),
    ("Stop & Release Colab Runtime", "colab-stop"),
    ("Sign Out (colab logout)", "colab-logout"),
    ("Toggle Colab Output Panel", "colab-toggle-output"),
];

#[derive(Debug, Clone)]
enum PickerKind {
    Menu,
    NewRuntime,
    EphemeralRuntime { file_path: String },
}

#[derive(Debug, Clone)]
enum InputKind {
    NewSessionName { preset_idx: usize },
    InstallPackages,
    UploadArgs,
    DownloadArgs,
}

#[derive(Debug, Clone)]
enum PendingRun {
    Provision { session: String, hw_short: String },
    Stop { session: String },
    Generic { title: String },
}

struct State {
    active_session: Option<String>,
    active_hw: Option<String>,
    output_doc: Option<u64>,
    output_panel: Option<u64>,
    /// The output panel's last text, shown again when it is toggled open.
    last_output: Option<String>,
    pending_pickers: HashMap<i32, PickerKind>,
    pending_inputs: HashMap<i32, InputKind>,
    pending_runs: HashMap<i32, PendingRun>,
}

impl State {
    fn new() -> Self {
        Self {
            active_session: None,
            active_hw: None,
            output_doc: None,
            output_panel: None,
            last_output: None,
            pending_pickers: HashMap::new(),
            pending_inputs: HashMap::new(),
            pending_runs: HashMap::new(),
        }
    }
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::new());
}

#[unsafe(no_mangle)]
pub extern "C" fn flash_init() -> i32 {
    d::register_command("colab-menu", "Open Google Colab action menu", CMD_MENU);
    d::register_command(
        "colab-signin",
        "Sign in to Google Colab via OAuth2 in terminal",
        CMD_SIGNIN,
    );
    d::register_command(
        "colab-signin-adc",
        "Sign in to Google Colab via gcloud ADC",
        CMD_SIGNIN_ADC,
    );
    d::register_command(
        "colab-auth-gcp",
        "Authenticate active Colab VM for GCP services",
        CMD_AUTH_GCP,
    );
    d::register_command(
        "colab-logout",
        "Sign out and clear cached Google Colab credentials",
        CMD_LOGOUT,
    );
    d::register_command(
        "colab-new",
        "Provision a new Colab CPU, GPU, or TPU runtime",
        CMD_NEW,
    );
    d::register_command(
        "colab-sessions",
        "List active Google Colab sessions",
        CMD_SESSIONS,
    );
    d::register_command(
        "colab-status",
        "Show hardware and status for Colab sessions",
        CMD_STATUS,
    );
    d::register_command(
        "colab-stop",
        "Stop and release the active Colab VM",
        CMD_STOP,
    );
    d::register_command(
        "colab-restart-kernel",
        "Restart the active Colab Jupyter kernel",
        CMD_RESTART_KERNEL,
    );
    d::register_command(
        "colab-url",
        "Print browser URL for active Colab session",
        CMD_URL,
    );
    d::register_command(
        "colab-run-file",
        "Execute current .py or .ipynb file on Colab",
        CMD_RUN_FILE,
    );
    d::register_command(
        "colab-run-selection",
        "Execute selected code or current line on Colab",
        CMD_RUN_SELECTION,
    );
    d::register_command(
        "colab-run-ephemeral",
        "Run current file on a fresh GPU/TPU VM and tear down",
        CMD_RUN_EPHEMERAL,
    );
    d::register_command(
        "colab-use-as-kernel",
        "Use active Colab runtime as Jupyter notebook kernel",
        CMD_USE_AS_KERNEL,
    );
    d::register_command(
        "colab-repl",
        "Open interactive Colab Python REPL in terminal",
        CMD_REPL,
    );
    d::register_command(
        "colab-console",
        "Open raw TTY console on Colab VM",
        CMD_CONSOLE,
    );
    d::register_command("colab-ssh", "Open SSH shell to Colab VM", CMD_SSH);
    d::register_command(
        "colab-install",
        "Install Python packages on active Colab VM",
        CMD_INSTALL,
    );
    d::register_command(
        "colab-drivemount",
        "Mount Google Drive in active Colab VM",
        CMD_DRIVEMOUNT,
    );
    d::register_command("colab-ls", "List remote files on active Colab VM", CMD_LS);
    d::register_command(
        "colab-upload",
        "Upload a local file to active Colab VM",
        CMD_UPLOAD,
    );
    d::register_command(
        "colab-download",
        "Download a file from active Colab VM",
        CMD_DOWNLOAD,
    );
    d::register_command(
        "colab-toggle-output",
        "Toggle the Google Colab output panel",
        CMD_TOGGLE_OUTPUT,
    );
    // As helix-mode binds it when this plugin loads first; here for a
    // load after the keymap's (`:wasm-load colab`).
    for mode in ["normal", "extend"] {
        d::bind_key(mode, "space C", "colab-menu");
        d::flush_keys();
    }
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn flash_on_command(cb_id: u32, arg_ptr: i32, arg_len: i32) -> i32 {
    let arg = d::read_slice(arg_ptr, arg_len).trim().to_owned();
    match cb_id {
        CMD_MENU => open_menu(),
        CMD_SIGNIN => signin_oauth2(),
        CMD_SIGNIN_ADC => signin_adc(),
        CMD_AUTH_GCP => {
            let mut cmd = vec!["colab".into(), "auth".into()];
            append_session_flag(&mut cmd, &arg);
            open_colab_terminal("colab-auth", cmd);
        }
        CMD_LOGOUT => run_colab_async("colab logout", vec!["colab".into(), "logout".into()], None),
        CMD_NEW => open_runtime_picker(PickerKind::NewRuntime),
        CMD_SESSIONS => run_colab_async(
            "colab sessions",
            vec!["colab".into(), "sessions".into()],
            None,
        ),
        CMD_STATUS => {
            let mut cmd = vec!["colab".into(), "status".into()];
            append_session_flag(&mut cmd, &arg);
            run_colab_async("colab status", cmd, None);
        }
        CMD_STOP => stop_session(&arg),
        CMD_RESTART_KERNEL => {
            let mut cmd = vec!["colab".into(), "restart-kernel".into()];
            append_session_flag(&mut cmd, &arg);
            run_colab_async("colab restart-kernel", cmd, None);
        }
        CMD_URL => {
            let mut cmd = vec!["colab".into(), "url".into()];
            append_session_flag(&mut cmd, &arg);
            run_colab_async("colab url", cmd, None);
        }
        CMD_RUN_FILE => run_current_file(&arg),
        CMD_RUN_SELECTION => run_selection(&arg),
        CMD_RUN_EPHEMERAL => start_ephemeral_run(&arg),
        CMD_USE_AS_KERNEL => bind_as_jupyter_kernel(),
        CMD_REPL => {
            let mut cmd = vec!["colab".into(), "repl".into()];
            append_session_flag(&mut cmd, &arg);
            open_colab_terminal("colab-repl", cmd);
        }
        CMD_CONSOLE => {
            let mut cmd = vec!["colab".into(), "console".into()];
            append_session_flag(&mut cmd, &arg);
            open_colab_terminal("colab-console", cmd);
        }
        CMD_SSH => {
            let mut cmd = vec!["colab".into(), "ssh".into()];
            append_session_flag(&mut cmd, &arg);
            open_colab_terminal("colab-ssh", cmd);
        }
        CMD_INSTALL => {
            if !arg.is_empty() {
                run_install(&arg);
            } else {
                let t = d::ask_input("Colab install packages (space-separated): ", "");
                if t >= 0 {
                    STATE.with(|st| {
                        st.borrow_mut()
                            .pending_inputs
                            .insert(t, InputKind::InstallPackages);
                    });
                }
            }
        }
        CMD_DRIVEMOUNT => {
            let mut cmd = vec!["colab".into(), "drivemount".into()];
            append_session_flag(&mut cmd, &arg);
            run_colab_async("colab drivemount", cmd, None);
        }
        CMD_LS => {
            let mut cmd = vec!["colab".into(), "ls".into()];
            append_session_flag(&mut cmd, "");
            if !arg.is_empty() {
                cmd.push(arg);
            }
            run_colab_async("colab ls", cmd, None);
        }
        CMD_UPLOAD => {
            if !arg.is_empty() {
                run_transfer("upload", &arg);
            } else {
                let t = d::ask_input("Colab upload (<local_path> <remote_path>): ", "");
                if t >= 0 {
                    STATE.with(|st| {
                        st.borrow_mut()
                            .pending_inputs
                            .insert(t, InputKind::UploadArgs);
                    });
                }
            }
        }
        CMD_DOWNLOAD => {
            if !arg.is_empty() {
                run_transfer("download", &arg);
            } else {
                let t = d::ask_input("Colab download (<remote_path> <local_path>): ", "");
                if t >= 0 {
                    STATE.with(|st| {
                        st.borrow_mut()
                            .pending_inputs
                            .insert(t, InputKind::DownloadArgs);
                    });
                }
            }
        }
        CMD_TOGGLE_OUTPUT => toggle_output_panel(),
        _ => {}
    }
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn flash_on_pick(ticket: i32, index: i32) -> i32 {
    let kind = STATE.with(|st| st.borrow_mut().pending_pickers.remove(&ticket));
    let Some(kind) = kind else {
        return 0;
    };
    if index < 0 {
        return 0;
    }
    let idx = index as usize;
    match kind {
        PickerKind::Menu => {
            if let Some(&(_, cmd)) = MENU_ITEMS.get(idx) {
                d::run_command(cmd, "");
            }
        }
        PickerKind::NewRuntime => {
            if idx < RUNTIME_PRESETS.len() {
                let preset = &RUNTIME_PRESETS[idx];
                let t = d::ask_input(
                    &format!("Session name for {} (blank = auto): ", preset.hw_short),
                    "",
                );
                if t >= 0 {
                    STATE.with(|st| {
                        st.borrow_mut()
                            .pending_inputs
                            .insert(t, InputKind::NewSessionName { preset_idx: idx });
                    });
                }
            }
        }
        PickerKind::EphemeralRuntime { file_path } => {
            if let Some(preset) = RUNTIME_PRESETS.get(idx) {
                let mut cmd = vec!["colab".into(), "run".into()];
                for &flag in preset.flags {
                    cmd.push(flag.into());
                }
                cmd.push(file_path.clone());
                run_colab_async(
                    &format!("colab run ({}) {file_path}", preset.hw_short),
                    cmd,
                    None,
                );
            }
        }
    }
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn flash_on_input(ticket: i32, accepted: i32, ptr: i32, len: i32) -> i32 {
    let kind = STATE.with(|st| st.borrow_mut().pending_inputs.remove(&ticket));
    let Some(kind) = kind else {
        return 0;
    };
    if accepted == 0 {
        return 0;
    }
    let text = d::read_slice(ptr, len).trim().to_owned();
    match kind {
        InputKind::NewSessionName { preset_idx } => {
            if let Some(preset) = RUNTIME_PRESETS.get(preset_idx) {
                provision_runtime(preset, &text);
            }
        }
        InputKind::InstallPackages => {
            if !text.is_empty() {
                run_install(&text);
            }
        }
        InputKind::UploadArgs => {
            if !text.is_empty() {
                run_transfer("upload", &text);
            }
        }
        InputKind::DownloadArgs => {
            if !text.is_empty() {
                run_transfer("download", &text);
            }
        }
    }
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn flash_on_run(ticket: i32, ok: i32, ptr: i32, len: i32) -> i32 {
    let raw = d::read_slice(ptr, len);
    let pending = STATE.with(|st| st.borrow_mut().pending_runs.remove(&ticket));
    let Some(pending) = pending else {
        return 0;
    };
    let parsed: Result<RunProcessOutput, _> = serde_json::from_str(raw);

    let (title, success, body, ms) = match parsed {
        Ok(out) => {
            let is_ok =
                ok != 0 && out.error.is_none() && !out.timed_out && out.code.unwrap_or(0) == 0;
            let mut body = String::new();
            if !out.stdout.is_empty() {
                body.push_str(&out.stdout);
                if !body.ends_with('\n') {
                    body.push('\n');
                }
            }
            if !out.stderr.is_empty() {
                body.push_str("stderr:\n");
                body.push_str(&out.stderr);
                if !body.ends_with('\n') {
                    body.push('\n');
                }
            }
            if let Some(err) = out.error {
                body.push_str(&format!("error: {err}\n"));
                if err.contains("not found")
                    || err.contains("No such file")
                    || err.contains("may not run")
                {
                    body.push_str("\nInstall Google Colab CLI with:\n  uv tool install google-colab-cli\n  # or: pip install google-colab-cli\n");
                }
            }
            let title = match &pending {
                PendingRun::Provision { session, hw_short } => {
                    format!("colab new ({hw_short}, session: {session})")
                }
                PendingRun::Stop { session } => format!("colab stop ({session})"),
                PendingRun::Generic { title } => title.clone(),
            };
            (title, is_ok, body, out.ms)
        }
        Err(_) => (
            "colab".into(),
            false,
            "Failed to decode colab CLI output\n".into(),
            0,
        ),
    };

    match pending {
        PendingRun::Provision { session, hw_short } => {
            if success {
                let effective = if session.is_empty() {
                    "default".to_owned()
                } else {
                    session
                };
                STATE.with(|st| {
                    let mut st = st.borrow_mut();
                    st.active_session = Some(effective.clone());
                    st.active_hw = Some(hw_short.clone());
                });
                d::set_global_var("colab.active_session", &effective);
                d::set_global_var("colab.active_hw", &hw_short);
                d::notify(
                    "info",
                    &format!("Colab runtime ready: {hw_short} ({effective})"),
                );
            } else {
                d::notify(
                    "error",
                    &format!("Colab provision failed ({hw_short}) — see *colab-output*"),
                );
            }
        }
        PendingRun::Stop { session } => {
            if success {
                // Another session stopped (`:colab-stop <name>`): the
                // active one, and the notebooks' kernel on it, stay.
                let was_active = STATE.with(|st| {
                    let mut st = st.borrow_mut();
                    let active = st.active_session.as_deref().unwrap_or("default") == session;
                    if active {
                        st.active_session = None;
                        st.active_hw = None;
                    }
                    active
                });
                if was_active {
                    d::set_global_var("colab.active_session", "");
                    d::set_global_var("colab.active_hw", "");
                }
                if d::get_global_var("jupyter.backend")
                    .is_some_and(|b| b == format!("colab:{session}"))
                {
                    d::set_global_var("jupyter.backend", "python3");
                    d::set_global_var("jupyter.kernel", "python3");
                }
                d::notify("info", &format!("Stopped Google Colab runtime ({session})"));
            } else {
                d::notify("error", "Failed to stop Colab runtime — see *colab-output*");
            }
        }
        PendingRun::Generic { .. } => {
            if success {
                d::set_message(&format!("{title} completed ({ms}ms)"));
            } else {
                d::notify("error", &format!("{title} failed — see *colab-output*"));
            }
        }
    }

    show_output_panel(&title, &body, success, ms);
    0
}

fn open_menu() {
    let items: Vec<PickItem> = MENU_ITEMS
        .iter()
        .map(|&(label, cmd)| PickItem {
            text: label.to_owned(),
            detail: format!(":{cmd}"),
            preview: None,
            language: None,
        })
        .collect();
    let t = d::open_custom_picker_ticket("Google Colab", &items);
    if t >= 0 {
        STATE.with(|st| st.borrow_mut().pending_pickers.insert(t, PickerKind::Menu));
    }
}

fn open_runtime_picker(kind: PickerKind) {
    let items: Vec<PickItem> = RUNTIME_PRESETS
        .iter()
        .map(|p| PickItem {
            text: p.label.to_owned(),
            detail: if p.flags.is_empty() {
                "colab new".into()
            } else {
                format!("colab new {}", p.flags.join(" "))
            },
            preview: None,
            language: None,
        })
        .collect();
    let title = match kind {
        PickerKind::EphemeralRuntime { .. } => "Select Colab GPU/TPU for Ephemeral Run",
        _ => "Provision Google Colab Runtime (CPU / GPU / TPU)",
    };
    let t = d::open_custom_picker_ticket(title, &items);
    if t >= 0 {
        STATE.with(|st| st.borrow_mut().pending_pickers.insert(t, kind));
    }
}

fn signin_oauth2() {
    // Interactive `colab sessions` triggers the OAuth2 browser sign-in flow when not yet signed in,
    // and immediately shows active sessions once authenticated.
    open_colab_terminal("colab-signin", vec!["colab".into(), "sessions".into()]);
    d::notify(
        "info",
        "Complete Google OAuth2 sign-in in the terminal/browser (requires `google-colab-cli`)",
    );
}

fn signin_adc() {
    open_colab_terminal(
        "colab-signin-adc",
        vec![
            "gcloud".into(),
            "auth".into(),
            "application-default".into(),
            "login".into(),
            "--scopes=openid,https://www.googleapis.com/auth/cloud-platform,https://www.googleapis.com/auth/userinfo.email,https://www.googleapis.com/auth/colaboratory".into(),
        ],
    );
}

fn provision_runtime(preset: &RuntimePreset, session_name: &str) {
    let mut cmd = vec!["colab".into(), "new".into()];
    if !session_name.is_empty() {
        cmd.push("-s".into());
        cmd.push(session_name.to_owned());
    }
    for &flag in preset.flags {
        cmd.push(flag.into());
    }
    let ticket = d::run_process(&RunProcessSpec {
        cmd,
        cwd: None,
        stdin: None,
        timeout_ms: Some(120_000),
    });
    if ticket >= 0 {
        STATE.with(|st| {
            st.borrow_mut().pending_runs.insert(
                ticket,
                PendingRun::Provision {
                    session: session_name.to_owned(),
                    hw_short: preset.hw_short.to_owned(),
                },
            );
        });
        d::set_message(&format!("Provisioning Colab {} runtime…", preset.hw_short));
    } else {
        d::notify("error", "Failed to launch `colab new`");
    }
}

fn stop_session(explicit: &str) {
    let sess = resolve_session(explicit);
    let mut cmd = vec!["colab".into(), "stop".into()];
    if let Some(ref s) = sess
        && s != "default"
    {
        cmd.push("-s".into());
        cmd.push(s.clone());
    }
    let ticket = d::run_process(&RunProcessSpec {
        cmd,
        cwd: None,
        stdin: None,
        timeout_ms: Some(60_000),
    });
    if ticket >= 0 {
        STATE.with(|st| {
            st.borrow_mut().pending_runs.insert(
                ticket,
                PendingRun::Stop {
                    session: sess.unwrap_or_else(|| "default".into()),
                },
            );
        });
        d::set_message("Stopping Colab runtime…");
    }
}

fn run_current_file(explicit_session: &str) {
    let path = if let Some(p) = get_buf_path() {
        p
    } else if let Some(p) = d::get_buffer_var("jupyter.path").filter(|s| !s.is_empty()) {
        p
    } else {
        d::notify(
            "error",
            "Buffer has no file path — save it first or use :colab-run-selection",
        );
        return;
    };

    let mut cmd = vec!["colab".into(), "exec".into()];
    append_session_flag(&mut cmd, explicit_session);
    cmd.push("-f".into());
    cmd.push(path.clone());
    run_colab_async(&format!("colab exec -f {path}"), cmd, None);
}

fn run_selection(explicit_session: &str) {
    let Some(sel) = get_sel() else {
        return;
    };
    // A selection of one character is a cursor (the helix keymap's): the
    // cursor's line runs, as with none.
    let selected = if sel.end > sel.start {
        d::buffer_slice(sel.start, sel.end).unwrap_or_default()
    } else {
        String::new()
    };
    let code = if selected.chars().nth(1).is_some() {
        selected
    } else {
        d::buffer_line(sel.line).unwrap_or_default()
    };
    if code.trim().is_empty() {
        d::set_message("Nothing selected to run on Colab");
        return;
    }
    let mut cmd = vec!["colab".into(), "exec".into()];
    append_session_flag(&mut cmd, explicit_session);
    run_colab_async("colab exec (selection)", cmd, Some(code));
}

fn start_ephemeral_run(explicit_file: &str) {
    let file_path = if !explicit_file.is_empty() {
        explicit_file.to_owned()
    } else if let Some(p) = get_buf_path() {
        p
    } else {
        d::notify(
            "error",
            "Save the current Python script first to run with `colab run`",
        );
        return;
    };
    open_runtime_picker(PickerKind::EphemeralRuntime { file_path });
}

fn bind_as_jupyter_kernel() {
    let (sess, hw) = STATE.with(|st| {
        let st = st.borrow();
        (
            st.active_session
                .clone()
                .unwrap_or_else(|| "default".into()),
            st.active_hw.clone().unwrap_or_else(|| "Colab".into()),
        )
    });
    d::set_global_var("colab.active_session", &sess);
    d::set_global_var("colab.active_hw", &hw);
    d::set_global_var("jupyter.backend", &format!("colab:{sess}"));
    d::set_global_var("jupyter.kernel", &format!("Colab:{hw}"));
    d::notify(
        "info",
        &format!("Jupyter notebooks will now execute on Colab ({hw}, session: {sess})"),
    );
}

fn run_install(pkgs: &str) {
    let mut cmd = vec!["colab".into(), "install".into()];
    append_session_flag(&mut cmd, "");
    for pkg in pkgs.split_whitespace() {
        cmd.push(pkg.to_owned());
    }
    run_colab_async(&format!("colab install {pkgs}"), cmd, None);
}

fn run_transfer(subcmd: &str, args: &str) {
    let parts: Vec<&str> = args.split_whitespace().collect();
    if parts.len() < 2 {
        d::notify("error", &format!("usage: :colab-{subcmd} <src> <dst>"));
        return;
    }
    let mut cmd = vec!["colab".into(), subcmd.to_owned()];
    append_session_flag(&mut cmd, "");
    cmd.push(parts[0].to_owned());
    cmd.push(parts[1].to_owned());
    run_colab_async(
        &format!("colab {subcmd} {} {}", parts[0], parts[1]),
        cmd,
        None,
    );
}

fn resolve_session(explicit: &str) -> Option<String> {
    if !explicit.is_empty() {
        return Some(explicit.to_owned());
    }
    STATE.with(|st| st.borrow().active_session.clone())
}

fn append_session_flag(cmd: &mut Vec<String>, explicit: &str) {
    if let Some(s) = resolve_session(explicit)
        && s != "default"
        && !s.is_empty()
    {
        cmd.push("-s".into());
        cmd.push(s);
    }
}

fn run_colab_async(title: &str, cmd: Vec<String>, stdin: Option<String>) {
    let ticket = d::run_process(&RunProcessSpec {
        cmd,
        cwd: None,
        stdin,
        timeout_ms: Some(300_000),
    });
    if ticket >= 0 {
        STATE.with(|st| {
            st.borrow_mut().pending_runs.insert(
                ticket,
                PendingRun::Generic {
                    title: title.to_owned(),
                },
            );
        });
        d::set_message(&format!("Running `{title}`…"));
    } else {
        d::notify("error", &format!("Failed to start `{title}`"));
    }
}

fn open_colab_terminal(title: &str, cmd: Vec<String>) {
    let doc = d::open_terminal(&TerminalSpec {
        title: title.to_owned(),
        cmd,
        cwd: None,
        env: Vec::new(),
        show_at: "hsplit".into(),
        enter: true,
    });
    if doc < 0 {
        d::notify("error", &format!("Could not open terminal for {title}"));
    }
}

fn show_output_panel(title: &str, body: &str, success: bool, ms: u64) {
    let status = if success { "OK" } else { "ERROR" };
    let hw = STATE.with(|st| {
        st.borrow()
            .active_hw
            .clone()
            .unwrap_or_else(|| "none".into())
    });
    let text = format!(
        "Google Colab  [runtime: {hw}]  [{status} · {ms}ms]\n$ {title}\n────────────────────────────────────────────────────────\n{body}"
    );

    show_output_text(text);
}

/// Shows `text` in the output scratch, opening the panel if it is closed.
fn show_output_text(text: String) {
    STATE.with(|st| st.borrow_mut().last_output = Some(text.clone()));
    let (doc_id, panel_id) = STATE.with(|st| {
        let st = st.borrow();
        (st.output_doc, st.output_panel)
    });

    // A scratch closed since is made again.
    let doc_id = match doc_id.filter(|&id| d::set_scratch_text(id, &text)) {
        Some(id) => id,
        None => {
            let id = d::create_scratch("*colab-output*", &text);
            if id == 0 {
                return;
            }
            STATE.with(|st| st.borrow_mut().output_doc = Some(id));
            id
        }
    };

    // Closing the panel's pane closes the panel without telling us.
    let open = panel_id.is_some() && doc_shown(doc_id);
    if !open {
        let pid = d::open_panel(&PanelSpec {
            kind: "bottom".into(),
            size: 28,
            percent: true,
            collapse_below: 12,
            title: " Google Colab ".into(),
            header: " Colab CLI Output ".into(),
            footer: " :colab-toggle-output to close ".into(),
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
    match STATE.with(|st| st.borrow().last_output.clone()) {
        Some(text) => show_output_text(text),
        None => show_output_panel(
            "status",
            "(no output yet — run :colab-menu or :colab-new)\n",
            true,
            0,
        ),
    }
}

/// Whether a pane still shows scratch `doc_id`.
fn doc_shown(doc_id: u64) -> bool {
    serde_json::from_str::<Vec<serde_json::Value>>(&d::list_views_json())
        .map(|views| {
            views
                .iter()
                .any(|v| v.get("doc_id").and_then(serde_json::Value::as_u64) == Some(doc_id))
        })
        .unwrap_or(false)
}
