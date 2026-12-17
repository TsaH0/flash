//! `flash [--tab-width N] [file]`: the terminal editor. `flash --replay
//! <trace>`: replays a recorded session without a terminal and prints its
//! latency.
//!
//! Keys are whatever the active keymap plugin binds (`helix-mode` by
//! default).
//!
//! Main loop: the loop blocks in one `poll` over the terminal and a wake
//! pipe; the signal, search, I/O and shell runner threads send down one
//! channel and wake it. It takes one message, drains what is already queued
//! (up to a time budget), carries out the editor's requests, then renders
//! once.
//!
//! Environment:
//! - `FLASH_INPUT=thread`: read keys on an input thread that sends them
//!   down the channel instead.
//! - `FLASH_RENDER=full|rows|cells`: how frames are written (default
//!   `cells`).
//! - `FLASH_LATENCY_LOG=<file>`: on exit, append one JSON line with the
//!   per-event latency (event read → frame flushed) and its stages (frame
//!   stages per frame), over the most recent `MAX_SAMPLES` events, then the
//!   language servers' answer times and the runner's counts
//!   (`"source":"run"`). Without it no per-event history is kept.
//! - `--init <file>`: the Luau init script (default
//!   `$XDG_CONFIG_HOME/flash/init.luau`, else `~/.config/flash/init.luau`),
//!   run after the config and the first document as plugin `init`; it loads
//!   other plugins with `ed:load_plugin`. A script that fails is reported
//!   on the status line, and editing goes on. While a plugin is loaded, its
//!   VM runs one incremental collection step after each frame is written.
//! - `FLASH_TRACE=<file>`: record the session's input as a trace
//!   (`flash_core::trace`), replayable with `--replay`. The trace contains
//!   everything typed or pasted; the document is referenced by path,
//!   length, and hash, not copied.

/// A line on standard error that never panics: after the terminal hangs
/// up, standard error may be gone, and a failed `eprintln!` panics.
macro_rules! warn {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr(), $($arg)*);
    }};
}

mod event_loop;
mod replay_trace;
mod session;

use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io::Write;
use std::num::NonZeroU8;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::{env, io};

use flash_app::requests::Settings;
use flash_term::Strategy;
use replay_trace::replay;
use session::{Exit, run};

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

const USAGE: &str = "usage: flash [--config <file>] [--init <file>] [--tab-width N] [file]\n       \
                     flash --replay <trace> [--config <file>] [--init <file>]\n       \
                     flash --export-plugins\n       flash --help\n\n\
                     --init <file>     the Luau init script (default: init.luau beside config.toml)\n\
                     --export-plugins  write the built-in plugins to ~/.config/flash/plugins\n                  \
                     to edit (a plugin already there is kept); they run from there,\n                  \
                     and the WASM plugins' sources to ~/.config/flash/wasm-src\n                  \
                     (build one with its build.sh to replace the built-in copy)";

fn main() -> ExitCode {
    let args: Vec<OsString> = env::args_os().skip(1).collect();
    let result = match parse(&args) {
        Ok(Command::Help) => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Ok(Command::ExportPlugins) => return export_plugins(),
        Ok(Command::Replay {
            trace,
            config,
            init,
        }) => replay(&trace, config, init.as_deref()).map(|()| Exit::Quit),
        Ok(Command::Edit {
            path,
            tab_width,
            config,
            init,
        }) => run(
            path.as_deref(),
            &Settings {
                config: Settings::config_path(config),
                tab_width,
                init: flash_app::plugins::init_path(init),
            },
        ),
        Err(message) => {
            warn!("flash: {message}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(Exit::Quit) => ExitCode::SUCCESS,
        Ok(Exit::Signal(sig)) => ExitCode::from(128u8.saturating_add(sig as u8)),
        Err(message) => {
            warn!("flash: {message}");
            ExitCode::FAILURE
        }
    }
}

enum Command {
    Help,
    ExportPlugins,
    Replay {
        trace: PathBuf,
        config: Option<PathBuf>,
        init: Option<PathBuf>,
    },
    Edit {
        path: Option<PathBuf>,
        tab_width: Option<NonZeroU8>,
        config: Option<PathBuf>,
        init: Option<PathBuf>,
    },
}

fn parse(args: &[OsString]) -> Result<Command, String> {
    let mut path = None;
    let mut tab_width = None;
    let mut config = None;
    let mut replay = None;
    let mut init = None;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.to_str() {
            Some("--help" | "-h") => return Ok(Command::Help),
            Some("--export-plugins") if args.len() == 1 => return Ok(Command::ExportPlugins),
            Some("--export-plugins") => {
                return Err("--export-plugins takes nothing else".to_owned());
            }
            Some("--replay") => {
                let trace = it.next().ok_or("--replay needs a trace file")?;
                replay = Some(PathBuf::from(trace));
            }
            Some("--init") => {
                let file = it.next().ok_or("--init needs a file")?;
                init = Some(PathBuf::from(file));
            }
            Some("--config") => {
                let file = it.next().ok_or("--config needs a file")?;
                config = Some(PathBuf::from(file));
            }
            Some("--tab-width") => {
                let n = it.next().and_then(|n| n.to_str()?.parse::<u8>().ok());
                tab_width = Some(
                    n.and_then(NonZeroU8::new)
                        .ok_or("--tab-width needs a number from 1 to 255")?,
                );
            }
            Some(flag) if flag.starts_with("--") => return Err(format!("unknown option {flag}")),
            _ if path.is_none() => path = Some(PathBuf::from(arg)),
            _ => return Err("only one file can be opened from the command line".to_owned()),
        }
    }
    match replay {
        Some(_) if path.is_some() || tab_width.is_some() => {
            Err("--replay takes only a trace file (and --config, --init)".to_owned())
        }
        Some(trace) => Ok(Command::Replay {
            trace,
            config,
            init,
        }),
        None => Ok(Command::Edit {
            path,
            tab_width,
            config,
            init,
        }),
    }
}

/// `--export-plugins`: the built-in Luau plugins written to the plugin
/// folder for editing, and the WASM plugins' sources to `wasm-src` beside
/// it (ADR-009).
fn export_plugins() -> ExitCode {
    let (Some(luau), Some(wasm)) = (
        flash_app::plugins::plugin_dir(),
        flash_app::wasm_sources::wasm_src_dir(),
    ) else {
        warn!("flash: no plugin folder: neither XDG_CONFIG_HOME nor HOME is set");
        return ExitCode::FAILURE;
    };
    type Export = fn(&Path) -> io::Result<Vec<(String, bool)>>;
    let exports: [(&Path, Export); 2] = [
        (&luau, flash_app::bundled::export),
        (&wasm, flash_app::wasm_sources::export),
    ];
    for (root, export) in exports {
        match export(root) {
            Ok(done) => {
                for (name, wrote) in done {
                    let dir = root.join(&name);
                    if wrote {
                        println!("wrote {}", dir.display());
                    } else {
                        println!("kept  {} (already there)", dir.display());
                    }
                }
            }
            Err(e) => {
                warn!("flash: {}: {e}", root.display());
                return ExitCode::FAILURE;
            }
        }
    }
    println!(
        "WASM plugins: edit {0}/<plugin>/src/lib.rs, then {0}/build.sh <plugin>",
        wasm.display()
    );
    ExitCode::SUCCESS
}

/// The renderer's strategy: `FLASH_RENDER=full|rows|cells` (for
/// measurements; default cells).
fn strategy_from_env() -> Strategy {
    env::var("FLASH_RENDER")
        .ok()
        .and_then(|s| Strategy::parse(&s))
        .unwrap_or_default()
}

fn append_line(path: &Path, line: &str) -> io::Result<()> {
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    writeln!(file, "{line}")
}
