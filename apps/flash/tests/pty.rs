//! Smoke tests in a real pseudo-terminal: `flash` runs in a new session
//! (`setsid`) with a pty as its terminal, and the tests type into the
//! master side. They check that files are saved and that the terminal is
//! restored on every exit path: quit, panic, a terminating signal, and
//! around a suspend.

#![cfg(target_os = "linux")]

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
use rustix::termios::{LocalModes, Winsize, tcgetattr, tcsetwinsize};

const TIMEOUT: Duration = Duration::from_secs(20);

struct Session {
    child: Child,
    master: File,
    slave: File,
    output: Arc<Mutex<Vec<u8>>>,
    /// When each chunk of output was read from the master side.
    arrivals: Arc<Mutex<Vec<Instant>>>,
    original: LocalModes,
    /// Set to stop the reader thread, which then closes its copy of the
    /// master side ([`Session::hang_up`]).
    stop_reading: Arc<AtomicBool>,
    reader: Option<thread::JoinHandle<()>>,
}

impl Session {
    fn start(args: &[&Path], env: &[(&str, &str)]) -> Session {
        Session::start_with(args, env, None)
    }

    /// With `throttle` (bytes, pause), the master side is read at most
    /// that many bytes at a time with a pause after each read: a slow
    /// terminal or link.
    fn start_with(
        args: &[&Path],
        env: &[(&str, &str)],
        throttle: Option<(usize, Duration)>,
    ) -> Session {
        Session::start_full(args, env, throttle, false)
    }

    /// Started in `dir`, so a relative path names a file there (and a
    /// short name fits a narrow status line).
    fn start_in(dir: &Path, args: &[&Path], env: &[(&str, &str)]) -> Session {
        Session::spawn(args, env, None, false, Some(dir))
    }

    /// With `ctty`, the pty becomes the editor's controlling terminal, as
    /// in a shell: a hang-up then also sends it `SIGHUP`.
    fn start_full(
        args: &[&Path],
        env: &[(&str, &str)],
        throttle: Option<(usize, Duration)>,
        ctty: bool,
    ) -> Session {
        Session::spawn(args, env, throttle, ctty, None)
    }

    fn spawn(
        args: &[&Path],
        env: &[(&str, &str)],
        throttle: Option<(usize, Duration)>,
        ctty: bool,
        cwd: Option<&Path>,
    ) -> Session {
        // Close-on-exec: the editor must not inherit the master side, or
        // closing it here would not hang its terminal up.
        let master =
            openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC).unwrap();
        grantpt(&master).unwrap();
        unlockpt(&master).unwrap();
        let name = ptsname(&master, Vec::new()).unwrap();
        let slave = OpenOptions::new()
            .read(true)
            .write(true)
            .open(name.to_str().unwrap())
            .unwrap();
        tcsetwinsize(
            &slave,
            Winsize {
                ws_row: 24,
                ws_col: 80,
                ws_xpixel: 0,
                ws_ypixel: 0,
            },
        )
        .unwrap();
        let original = tcgetattr(&slave).unwrap().local_modes;
        assert!(original.contains(LocalModes::ICANON | LocalModes::ECHO));
        let mut cmd = Command::new("setsid");
        if ctty {
            cmd.arg("--ctty");
        }
        cmd.arg(env!("CARGO_BIN_EXE_flash"))
            .args(args)
            .stdin(slave.try_clone().unwrap())
            .stdout(slave.try_clone().unwrap())
            .stderr(Stdio::piped())
            .env_remove("FLASH_TRACE")
            .env_remove("FLASH_LATENCY_LOG")
            // Whole frames, so a test can look for text in the output (a
            // frame that writes only what changed may skip a character
            // that did not change). The renderer's own tests check the
            // frames of changes against an emulated screen.
            .env("FLASH_RENDER", "full")
            // Hermetic: never the user's own config file.
            .env("XDG_CONFIG_HOME", "/nonexistent/flash-test-config");
        for (k, v) in env {
            cmd.env(k, v);
        }
        if let Some(dir) = cwd {
            cmd.current_dir(dir);
        }
        let child = cmd.spawn().unwrap();
        let master = File::from(master);
        let output = Arc::new(Mutex::new(Vec::new()));
        let arrivals = Arc::new(Mutex::new(Vec::new()));
        let stop_reading = Arc::new(AtomicBool::new(false));
        let reader = {
            let mut reader = master.try_clone().unwrap();
            let output = Arc::clone(&output);
            let arrivals = Arc::clone(&arrivals);
            let stop = Arc::clone(&stop_reading);
            thread::spawn(move || {
                let mut buf = [0; 4096];
                let chunk = throttle.map_or(buf.len(), |(n, _)| n.min(buf.len()));
                loop {
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    // Waits a little at a time, so a stop is seen.
                    let mut fds = [PollFd::new(&reader, PollFlags::IN)];
                    let wait = Timespec {
                        tv_sec: 0,
                        tv_nsec: 20_000_000,
                    };
                    match poll(&mut fds, Some(&wait)) {
                        Ok(0) | Err(rustix::io::Errno::INTR) => continue,
                        Ok(_) => {}
                        Err(_) => break,
                    }
                    let Ok(n) = reader.read(&mut buf[..chunk]) else {
                        break;
                    };
                    if n == 0 {
                        break;
                    }
                    arrivals.lock().unwrap().push(Instant::now());
                    output.lock().unwrap().extend_from_slice(&buf[..n]);
                    if let Some((_, pause)) = throttle {
                        thread::sleep(pause);
                    }
                }
            })
        };
        Session {
            child,
            master,
            slave,
            output,
            arrivals,
            original,
            stop_reading,
            reader: Some(reader),
        }
    }

    /// Closes every copy of the master side, as a terminal emulator that
    /// quits (or an ssh connection that drops) does: the editor's terminal
    /// hangs up. The session's own copies are swapped for `/dev/null`.
    fn hang_up(&mut self) {
        self.stop_reading.store(true, Ordering::Relaxed);
        if let Some(reader) = self.reader.take() {
            reader.join().unwrap();
        }
        let null = || {
            File::options()
                .read(true)
                .write(true)
                .open("/dev/null")
                .unwrap()
        };
        self.master = null();
        self.slave = null();
    }

    /// Waits until the editor reports a save in its echo area ("saved
    /// <path>, N bytes", never "unsaved"), instead of sleeping and hoping
    /// (Stage 10b).
    fn wait_saved(&mut self) {
        self.wait_until("the save reported", |s| {
            let t = s.text();
            t.match_indices("saved ").any(|(i, _)| !t[..i].ends_with("un"))
        });
    }

    fn modes(&self) -> LocalModes {
        tcgetattr(&self.slave).unwrap().local_modes
    }

    fn raw(&self) -> bool {
        !self.modes().contains(LocalModes::ICANON)
    }

    fn wait_until(&mut self, what: &str, mut ok: impl FnMut(&mut Session) -> bool) {
        let start = Instant::now();
        while !ok(self) {
            if start.elapsed() > TIMEOUT {
                let _ = self.child.kill();
                panic!("timed out waiting for {what}; output: {:?}", self.text());
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// Waits until the editor has put the terminal in raw mode and drawn.
    fn wait_ready(&mut self) {
        self.wait_until("raw mode", |s| {
            s.raw() && s.text().contains("\u{1b}[?1049h")
        });
    }

    fn send(&mut self, bytes: &[u8]) {
        self.master.write_all(bytes).unwrap();
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.output.lock().unwrap()).into_owned()
    }

    /// Waits for the child to exit, then for its last output (written just
    /// before exiting, e.g. by a panic hook) to reach `output`: the test
    /// keeps the slave open, so the reader never sees end of file.
    fn wait_exit(&mut self) -> ExitStatus {
        let start = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                self.drain_output();
                return status;
            }
            if start.elapsed() > TIMEOUT {
                let _ = self.child.kill();
                panic!("flash did not exit; output: {:?}", self.text());
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// Until nothing is left to read on the master and the reader has
    /// appended what it read (the length is stable over a pause), or a
    /// second has passed.
    fn drain_output(&self) {
        let start = Instant::now();
        let mut last = usize::MAX;
        while start.elapsed() < Duration::from_secs(1) {
            let pending = rustix::io::ioctl_fionread(&self.master).unwrap_or(0);
            let len = self.output.lock().unwrap().len();
            if pending == 0 && len == last {
                return;
            }
            last = len;
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn stderr(&mut self) -> String {
        let mut s = String::new();
        self.child
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut s)
            .unwrap();
        s
    }

    /// After exit: the terminal modes are what they were before, and the
    /// alternate screen, bracketed paste, and hidden cursor were undone
    /// after they were set.
    fn assert_restored(&self) {
        assert_eq!(self.modes(), self.original, "terminal modes restored");
        let out = self.text();
        let entered = out
            .find("\u{1b}[?1049h")
            .expect("entered the alternate screen");
        let left = out
            .rfind("\u{1b}[?1049l")
            .expect("left the alternate screen");
        assert!(left > entered);
        assert!(
            out.rfind("\u{1b}[?2004l")
                .expect("disabled bracketed paste")
                > entered
        );
        assert!(out.rfind("\u{1b}[?25h").expect("showed the cursor") > entered);
        assert!(
            out.rfind("\u{1b}[0 q").expect("reset the cursor shape") > entered,
            "cursor shape"
        );
        // The keyboard protocol flag, if pushed, is popped after the last
        // push and before leaving the alternate screen.
        if let Some(pushed) = out.rfind(KITTY_PUSH) {
            let popped = out.rfind(KITTY_POP).expect("popped the keyboard flag");
            assert!(pushed < popped && popped < left, "keyboard flag order");
        }
    }
}

/// A test that fails leaves no editor running (Stage 10b).
impl Drop for Session {
    fn drop(&mut self) {
        if let Ok(None) = self.child.try_wait() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

const KITTY_PUSH: &str = "\u{1b}[>1u";
const KITTY_POP: &str = "\u{1b}[<1u";

fn kill(signal: &str, pid: u32) {
    let status = Command::new("kill")
        .arg(format!("-{signal}"))
        .arg(pid.to_string())
        .status()
        .unwrap();
    assert!(status.success());
}

/// The process state letter from `/proc/<pid>/stat` ('T' when stopped).
fn state(pid: u32) -> char {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
    stat.rsplit(')')
        .next()
        .and_then(|rest| rest.trim_start().chars().next())
        .unwrap_or('?')
}

#[test]
fn mode_badge_cursor_and_typing_agree_across_escape() {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("doc.txt");
    fs::write(&doc, "abc\n").unwrap();
    let mut s = Session::start(&[&doc], &[]);
    s.wait_ready();
    s.wait_until("normal block cursor", |s| {
        let out = s.text();
        out.contains("<N>") && out.contains("\x1b[2 q")
    });
    let before = s.text().len();
    s.send(b"i");
    s.wait_until("insert bar cursor", |s| {
        let out = s.text();
        out[before..].contains("<I>") && out[before..].contains("\x1b[6 q")
    });
    let before = s.text().len();
    s.send(b"X\x1b");
    s.wait_until("normal block cursor after Escape", |s| {
        let out = s.text();
        out[before..].contains("<N>") && out[before..].contains("\x1b[2 q")
    });
    s.send(b"hl:wq\r");
    assert!(s.wait_exit().success());
    assert_eq!(fs::read_to_string(doc).unwrap(), "Xabc\n");
}

/// Writes `files` into `dir` and returns the path of the first.
fn write_files(dir: &Path, files: &[(&str, &str)]) -> std::path::PathBuf {
    for (name, text) in files {
        fs::write(dir.join(name), text).unwrap();
    }
    dir.join(files[0].0)
}

/// A plugin with a command `stamp` that inserts `Z` at the start.
const STAMP: &str = r#"local ed = ...
ed:notify("plugin says hi")
ed:command("stamp", "", function(ed)
    local v = ed:focus()
    ed:propose(v, ed:revision(v), { 0, 0, "Z" })
end)"#;

#[test]
fn an_init_script_loads_a_plugin_whose_command_runs() {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("doc.txt");
    fs::write(&doc, "abc\n").unwrap();
    let init = write_files(
        dir.path(),
        &[
            ("init.luau", r#"local ed = ... ed:load_plugin("p.luau")"#),
            ("p.luau", STAMP),
        ],
    );
    let mut s = Session::start(&[Path::new("--init"), &init, &doc], &[]);
    s.wait_ready();
    s.wait_until("the plugin's message", |s| {
        s.text().contains("plugin says hi")
    });
    s.send(b":stamp\r");
    s.send(b":wq\r");
    assert!(s.wait_exit().success());
    assert_eq!(fs::read_to_string(doc).unwrap(), "Zabc\n");
}

#[test]
fn the_collector_steps_after_frames_while_a_plugin_edits() {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("doc.txt");
    fs::write(&doc, "abc\n").unwrap();
    let init = write_files(
        dir.path(),
        &[(
            "init.luau",
            r#"local ed = ...
local ring = {}
ed:on("document,selection", function(ed, batch)
    ring[#ring % 8 + 1] = { n = #batch, r = ed:ranges(ed:focus()) }
end)
ed:notify("churning")"#,
        )],
    );
    let mut s = Session::start(&[Path::new("--init"), &init, &doc], &[]);
    s.wait_ready();
    s.wait_until("the plugin's message", |s| s.text().contains("churning"));
    let before = s.text().len();
    s.send(b"iXY\x1b");
    s.wait_until("normal mode again", |s| {
        s.text()[before..].contains("<N>")
    });
    s.send(b":wq\r");
    assert!(s.wait_exit().success());
    assert_eq!(fs::read_to_string(doc).unwrap(), "XYabc\n");
}

/// The demonstration mode (`plugins/lines.luau`), loaded by an init
/// script, moves a line in the real terminal.
#[test]
fn the_lines_mode_moves_a_line_up_in_the_terminal() {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("doc.txt");
    fs::write(&doc, "a\nbb\nccc\n").unwrap();
    let lines = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/lines.luau");
    let init = write_files(
        dir.path(),
        &[(
            "init.luau",
            &format!(
                "local ed = ... ed:load_plugin({:?})",
                lines.to_str().unwrap()
            ),
        )],
    );
    let mut s = Session::start(&[Path::new("--init"), &init, &doc], &[]);
    s.wait_ready();
    s.wait_until("lines loaded", |s| s.text().contains("loaded lines"));
    s.send(b"j l");
    s.wait_until("the lines mode", |s| s.text().contains("LINES"));
    s.send(b"K");
    s.wait_until("the move", |s| s.text().contains(":**-"));
    // Esc alone: followed at once by `:` it would read as Alt-:.
    let before = s.text().len();
    s.send(b"\x1b");
    s.wait_until("normal mode", |s| s.text()[before..].contains("<N>"));
    s.send(b":wq\r");
    assert!(s.wait_exit().success());
    assert_eq!(fs::read_to_string(doc).unwrap(), "bb\na\nccc\n");
}

#[test]
fn a_broken_init_script_is_reported_and_config_still_applies() {
    for (source, says) in [
        ("local x = ", "cannot load"),
        ("error('nope')", "nope"),
        ("while true do end", "interrupted"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let doc = dir.path().join("doc.txt");
        fs::write(&doc, "abc\n").unwrap();
        let config = write_files(
            dir.path(),
            &[
                ("config.toml", "[keys.normal]\nZ = \"insert-mode\"\n"),
                ("init.luau", source),
            ],
        );
        let init = dir.path().join("init.luau");
        let mut s = Session::start(
            &[
                Path::new("--config"),
                &config,
                Path::new("--init"),
                &init,
                &doc,
            ],
            &[],
        );
        s.wait_ready();
        s.wait_until("the init error", |s| {
            let t = s.text();
            t.contains("init:") && t.contains(says)
        });
        let before = s.text().len();
        s.send(b"Zq\x1b");
        s.wait_until("normal mode again", |s| {
            s.text()[before..].contains("<N>")
        });
        s.send(b":wq\r");
        assert!(s.wait_exit().success(), "{source}");
        assert_eq!(fs::read_to_string(&doc).unwrap(), "qabc\n", "{source}");
    }
}

#[test]
fn plugin_unload_from_the_prompt_redraws() {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("doc.txt");
    fs::write(&doc, "abc\n").unwrap();
    let init = write_files(
        dir.path(),
        &[
            ("init.luau", r#"local ed = ... ed:load_plugin("p.luau")"#),
            (
                "p.luau",
                r#"local ed = ...
ed:mode("pmode")
ed:bind("pmode", { [":"] = "command-line" })
ed:set_mode(ed:focus(), "pmode")"#,
            ),
        ],
    );
    let mut s = Session::start(&[Path::new("--init"), &init, &doc], &[]);
    s.wait_ready();
    s.wait_until("the plugin's mode", |s| s.text().contains("PMODE"));
    let before = s.text().len();
    s.send(b":plugin-unload p\r");
    s.wait_until("normal mode, redrawn", |s| {
        let t = s.text();
        t[before..].contains("<N>") && t[before..].contains("unloaded p")
    });
    s.send(b":q\r");
    assert!(s.wait_exit().success());
}

#[test]
fn plugin_reload_picks_up_an_edited_file() {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("doc.txt");
    fs::write(&doc, "abc\n").unwrap();
    let init = write_files(
        dir.path(),
        &[
            ("init.luau", r#"local ed = ... ed:load_plugin("p.luau")"#),
            ("p.luau", STAMP),
        ],
    );
    let mut s = Session::start(&[Path::new("--init"), &init, &doc], &[]);
    s.wait_ready();
    s.wait_until("the plugin's message", |s| {
        s.text().contains("plugin says hi")
    });
    fs::write(dir.path().join("p.luau"), STAMP.replace("\"Z\"", "\"W\"")).unwrap();
    // The reload's own load message is the one on screen: no frame need
    // follow it, so the check is what the reloaded command does.
    s.send(b":plugin-reload p\r:stamp\r:wq\r");
    assert!(s.wait_exit().success());
    assert_eq!(fs::read_to_string(doc).unwrap(), "Wabc\n");
}

/// `:set` of a limit applies at once, not at the next `:config-reload`
/// (owner audit 2026-11-29; a 12c deferred minor).
#[test]
fn a_plugin_limit_set_with_set_applies_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("doc.txt");
    fs::write(&doc, "abc\n").unwrap();
    let config = write_files(
        dir.path(),
        &[
            ("config.toml", "[options]\nplugin-command-ms = 5000\n"),
            (
                "init.luau",
                r#"local ed = ...
ed:command("grow", "", function(ed)
    local t = {}
    for i = 1, 200000 do t[i] = i end
    ed:notify("grown " .. #t)
end)"#,
            ),
        ],
    );
    let init = dir.path().join("init.luau");
    let mut s = Session::start(
        &[
            Path::new("--config"),
            &config,
            Path::new("--init"),
            &init,
            &doc,
        ],
        &[],
    );
    s.wait_ready();
    s.send(b":grow\r");
    s.wait_until("16 MiB holds it", |s| s.text().contains("grown 200000"));
    let before = s.text().len();
    s.send(b":set plugin-memory-mib 1\r:grow\r");
    s.wait_until("1 MiB does not", |s| {
        s.text()[before..].contains("out of memory")
    });
    s.send(b":q\r");
    assert!(s.wait_exit().success());
}

#[test]
fn plugin_limits_follow_the_options_and_a_config_reload() {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("doc.txt");
    fs::write(&doc, "abc\n").unwrap();
    // The time budget is raised so only memory can stop `grow`: in a debug
    // build its loop takes 30-50 ms, near the 50 ms default, and ran past
    // it when the suite loaded the machine.
    let config = write_files(
        dir.path(),
        &[
            ("config.toml", "[options]\nplugin-command-ms = 5000\n"),
            (
                "init.luau",
                r#"local ed = ...
ed:command("grow", "", function(ed)
    local t = {}
    for i = 1, 200000 do t[i] = i end
    ed:notify("grown " .. #t)
end)"#,
            ),
        ],
    );
    let init = dir.path().join("init.luau");
    let mut s = Session::start(
        &[
            Path::new("--config"),
            &config,
            Path::new("--init"),
            &init,
            &doc,
        ],
        &[],
    );
    s.wait_ready();
    s.send(b":grow\r");
    s.wait_until("16 MiB holds it", |s| s.text().contains("grown 200000"));
    fs::write(
        &config,
        "[options]\nplugin-command-ms = 5000\nplugin-memory-mib = 1\n",
    )
    .unwrap();
    let before = s.text().len();
    s.send(b":config-reload\r:grow\r");
    s.wait_until("1 MiB does not", |s| {
        s.text()[before..].contains("out of memory")
    });
    s.send(b":q\r");
    assert!(s.wait_exit().success());
}

#[test]
fn a_project_file_cannot_shadow_a_startup_wasm_plugin() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("helix-mode"), "not a plugin").unwrap();
    let path = dir.path().join("doc.txt");
    fs::write(&path, "abc\ndef\n").unwrap();
    let mut s = Session::start_in(dir.path(), &[&path], &[]);
    s.wait_ready();
    // Default WASM keymap: select and delete the first line.
    s.send(b"xd:wq\r");
    assert!(s.wait_exit().success(), "{}", s.stderr());
    assert_eq!(fs::read_to_string(path).unwrap(), "def\n");
    s.assert_restored();
}

#[test]
fn type_save_and_quit() {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("doc.txt");
    fs::write(&doc, "abc\n").unwrap();
    let mut s = Session::start(&[&doc], &[]);
    s.wait_ready();
    // 'i' (insert mode), 'x', Ctrl+S, Ctrl+Q (raw mode: XON/XOFF are
    // plain keys).
    // Helix keys (Stage 11b-1): C-c leaves insert mode (DECISIONS 060),
    // then :w and :q.
    s.send(b"ix\x03:w\r:q\r");
    let status = s.wait_exit();
    assert!(status.success(), "{status:?}: {}", s.stderr());
    assert_eq!(fs::read_to_string(&doc).unwrap(), "xabc\n");
    s.assert_restored();
}

/// The polled input design (the default since Stage 7c, DECISIONS 045):
/// keys typed, a resize redraws at the new size, a save on the I/O thread
/// reports back (waking the poll), and the terminal is restored.
#[test]
fn the_polled_input_loop_types_resizes_and_saves() {
    types_resizes_and_saves("main");
}

/// The same with the input thread (`FLASH_INPUT=thread`), the fallback.
#[test]
fn the_threaded_input_loop_types_resizes_and_saves() {
    types_resizes_and_saves("thread");
}

fn types_resizes_and_saves(input: &str) {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("doc.txt");
    fs::write(&doc, "abc\n").unwrap();
    let mut s = Session::start_in(
        dir.path(),
        &[Path::new("doc.txt")],
        &[("FLASH_INPUT", input)],
    );
    s.wait_ready();
    s.send(b"ix");
    s.wait_until("the typed key drawn", |s| {
        let t = unstyled(&s.text());
        t.contains(":**-") && t.contains(" L1 C2 ")
    });
    // A resize reaches crossterm through its own pipe; the signal thread
    // wakes the poll so the frame follows.
    let before = s.output.lock().unwrap().len();
    tcsetwinsize(
        &s.slave,
        Winsize {
            ws_row: 10,
            ws_col: 40,
            ws_xpixel: 0,
            ws_ypixel: 0,
        },
    )
    .unwrap();
    kill("WINCH", s.child.id());
    s.wait_until("a frame after the resize", |s| {
        s.output.lock().unwrap().len() > before
    });
    // Ctrl+S: the save runs on the I/O thread; its report must wake the
    // loop, or the quit below would ask about unsaved changes.
    s.send(b"\x03:w\r");
    s.wait_until("the save written", |_| {
        fs::read_to_string(&doc).is_ok_and(|t| t == "xabc\n")
    });
    s.wait_saved();
    s.send(b":q\r");
    let status = s.wait_exit();
    assert!(status.success(), "{status:?}: {}", s.stderr());
    s.assert_restored();
}

/// Stage 7c review R4, through the real binary: a file named on the
/// command line that does not exist yet takes the configured
/// `default-line-ending`.
#[test]
fn a_new_file_takes_the_configured_line_ending() {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("new.txt");
    let config = dir.path().join("config.toml");
    fs::write(&config, "[options]\ndefault-line-ending = \"crlf\"\n").unwrap();
    let mut s = Session::start(&[Path::new("--config"), &config, &doc], &[]);
    s.wait_ready();
    s.send(b"iX\r\x03:w\r");
    s.wait_until("the save", |_| doc.exists());
    s.wait_saved();
    s.send(b":q\r");
    let status = s.wait_exit();
    assert!(status.success(), "{status:?}: {}", s.stderr());
    assert_eq!(fs::read(&doc).unwrap(), b"X\r\n");
    s.assert_restored();
}

/// Stage 7c review R1, through the real binary: `:w other` onto an
/// existing file asks, and yes overwrites that file, not the document's
/// own.
#[test]
fn confirming_an_overwrite_writes_the_file_asked_for() {
    let dir = tempfile::tempdir().unwrap();
    let original = dir.path().join("original.txt");
    let destination = dir.path().join("destination.txt");
    fs::write(&original, "original\n").unwrap();
    fs::write(&destination, "keep destination\n").unwrap();
    let mut s = Session::start(&[&original], &[]);
    s.wait_ready();
    s.send(b"iNEW");
    s.wait_until("the typed text", |s| s.text().contains(":**-"));
    // Esc alone: followed by more bytes in one read it would be Alt.
    s.send(b"\x1b");
    s.wait_until("normal mode", |s| s.text().matches("<N>").count() >= 2);
    s.send(format!(":w {}\r", destination.display()).as_bytes());
    s.wait_until("the overwrite question", |s| {
        s.text().contains("overwrite it?")
    });
    s.send(b"y");
    s.wait_until("the destination written", |_| {
        fs::read_to_string(&destination).is_ok_and(|t| t == "NEWoriginal\n")
    });
    s.wait_saved();
    s.send(b":q\r");
    let status = s.wait_exit();
    assert!(status.success(), "{status:?}: {}", s.stderr());
    assert_eq!(fs::read_to_string(&original).unwrap(), "original\n");
    s.assert_restored();
}

/// Stage 7c follow-up review F2, through the real binary: `:wq` onto an
/// existing file asks, and declining neither writes nor quits.
#[test]
fn wq_onto_an_existing_file_asks_and_no_keeps_running() {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("doc.txt");
    let dest = dir.path().join("dest.txt");
    fs::write(&doc, "body\n").unwrap();
    fs::write(&dest, "preserve\n").unwrap();
    let mut s = Session::start(&[&doc], &[]);
    s.wait_ready();
    s.send(format!(":wq {}\r", dest.display()).as_bytes());
    s.wait_until("the overwrite question", |s| {
        s.text().contains("overwrite it?")
    });
    s.send(b"n");
    thread::sleep(Duration::from_millis(300));
    assert!(s.child.try_wait().unwrap().is_none(), "still running");
    assert_eq!(fs::read_to_string(&dest).unwrap(), "preserve\n");
    s.send(b":q\r");
    assert!(s.wait_exit().success());
    s.assert_restored();
}

/// Cancelling `:wq`'s save-as prompt cancels the quit: a later ordinary
/// save does not exit.
#[test]
fn a_cancelled_wq_does_not_quit_after_a_later_save() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("later.txt");
    let mut s = Session::start(&[], &[]);
    s.wait_ready();
    s.send(b":wq\r");
    s.wait_until("the save-as prompt", |s| s.text().contains("Write file:"));
    s.send(b"\x1b");
    s.wait_until("the prompt closed", |s| {
        s.text().matches("<N>").count() >= 2
    });
    s.send(b"ix\x03:w\r");
    s.wait_until("the save-as prompt again", |s| {
        s.text().matches("Write file:").count() >= 2
    });
    s.send(format!("{}\r", path.display()).as_bytes());
    s.wait_until("the save", |_| path.exists());
    thread::sleep(Duration::from_millis(300));
    assert!(s.child.try_wait().unwrap().is_none(), "still running");
    s.send(b":q\r");
    assert!(s.wait_exit().success());
    s.assert_restored();
}

/// Stage 8, through the real binary: `:mark` decorates the selection in
/// the default theme's `ui.mark` (underline), and `:mark-clear` removes
/// it.
#[test]
fn mark_underlines_the_selection() {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("doc.txt");
    fs::write(&doc, "abc def\n").unwrap();
    let mut s = Session::start(&[&doc], &[]);
    s.wait_ready();
    let before = s.output.lock().unwrap().len();
    s.send(b":mark\r");
    s.wait_until("the mark", |s| s.text().contains("marked 1 selection"));
    let after = String::from_utf8_lossy(&s.output.lock().unwrap()[before..]).into_owned();
    // The selection over `a` (the cursor's, in the region's background)
    // and underline (the mark).
    assert!(after.contains("\x1b[0;4;48;2;0;0;205ma"), "{after:?}");
    s.send(b":mark-clear\r");
    s.wait_until("the clear", |s| s.text().contains("cleared 1 mark"));
    s.send(b":q\r");
    assert!(s.wait_exit().success());
    s.assert_restored();
}

/// Stage 9: a Rust file is highlighted by the syntax worker without a key
/// pressed: the `n` of `fn` (the block cursor covers the `f`) is drawn
/// in the default colors' keyword color, cyan (`flash2-theme`). Typing keeps working
/// and the edit is highlighted again.
#[test]
fn rust_files_open_highlighted() {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("main.rs");
    fs::write(&doc, "fn main() {}\n").unwrap();
    let mut s = Session::start(&[&doc], &[]);
    s.wait_ready();
    let keyword =
        |s: &mut Session| String::from_utf8_lossy(&s.output.lock().unwrap()).contains(";38;2;0;255;255mn");
    s.wait_until("the keyword's color", keyword);
    let before = s.output.lock().unwrap().len();
    s.send(b"ifn x() {}\n\x1b");
    s.wait_until("the second keyword", |s| {
        String::from_utf8_lossy(&s.output.lock().unwrap()[before..]).contains(";38;2;0;255;255mfn")
    });
    s.send(b":q!\r");
    assert!(s.wait_exit().success());
    s.assert_restored();
}

#[test]
fn quitting_with_unsaved_changes_asks() {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("doc.txt");
    fs::write(&doc, "abc\n").unwrap();
    let mut s = Session::start(&[&doc], &[]);
    s.wait_ready();
    s.send(b"ix\x03:q\r");
    s.wait_until("the quit question", |s| s.text().contains("quit anyway"));
    assert!(s.child.try_wait().unwrap().is_none(), "still running");
    s.send(b"y");
    assert!(s.wait_exit().success());
    assert_eq!(fs::read_to_string(&doc).unwrap(), "abc\n", "not saved");
    s.assert_restored();
}

#[test]
#[cfg_attr(not(debug_assertions), ignore = "requires FLASH_DEBUG_PANIC")]
fn a_panic_restores_the_terminal() {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("doc.txt");
    fs::write(&doc, "abc\n").unwrap();
    let mut s = Session::start(&[&doc], &[("FLASH_DEBUG_PANIC", "1")]);
    let status = s.wait_exit();
    assert_eq!(status.code(), Some(101));
    assert!(s.stderr().contains("FLASH_DEBUG_PANIC"));
    s.assert_restored();
}

/// Stage 10b #1: when the terminal goes away (its emulator quits, an ssh
/// connection drops), the editor exits promptly instead of spinning on a
/// terminal that reads as end of file or EIO forever. As in a shell (the
/// pty is the controlling terminal, so `SIGHUP` arrives too) in both input
/// designs, and with no controlling terminal (no signal: only the hang-up
/// itself tells) in the polled one, the default. The threaded design
/// relies on the signal: its input thread is inside crossterm's read.
#[test]
fn a_terminal_that_hangs_up_ends_the_editor() {
    for (input, ctty) in [("main", true), ("thread", true), ("main", false)] {
        let dir = tempfile::tempdir().unwrap();
        let doc = dir.path().join("doc.txt");
        fs::write(&doc, "abc\n").unwrap();
        let mut s = Session::start_full(&[&doc], &[("FLASH_INPUT", input)], None, ctty);
        s.wait_ready();
        s.hang_up();
        let deadline = Instant::now() + Duration::from_secs(5);
        let exited = loop {
            if let Some(status) = s.child.try_wait().unwrap() {
                break Some(status);
            }
            if Instant::now() > deadline {
                break None;
            }
            thread::sleep(Duration::from_millis(10));
        };
        let what = format!("{input}, controlling terminal: {ctty}");
        let status = exited.unwrap_or_else(|| panic!("{what}: still running 5 s after hang-up"));
        assert!(!status.success(), "{what}: {status:?}");
        assert_eq!(fs::read_to_string(&doc).unwrap(), "abc\n", "{what}");
    }
}

/// Stage 10b #7: a panic on a background thread (a worker) leaves the
/// terminal as the editor set it: raw, on the alternate screen, nothing
/// printed over the frame. The editor keeps working and says so; the panic
/// message is printed once the terminal is restored at exit.
#[test]
#[cfg_attr(not(debug_assertions), ignore = "requires FLASH_DEBUG_WORKER_PANIC")]
fn a_worker_panic_keeps_the_terminal_and_the_editor() {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("doc.txt");
    fs::write(&doc, "abc\n").unwrap();
    let mut s = Session::start(&[&doc], &[("FLASH_DEBUG_WORKER_PANIC", "1")]);
    s.wait_ready();
    s.send(b"ix");
    s.wait_until("the typed key drawn", |s| {
        let t = unstyled(&s.text());
        t.contains(":**-") && t.contains(" L1 C2 ")
    });
    assert!(s.raw(), "still in raw mode after the worker panic");
    let out = s.text();
    assert!(
        !out.contains("FLASH_DEBUG_WORKER_PANIC"),
        "no panic message over the screen: {out:?}"
    );
    assert!(
        !out[out.find("\u{1b}[?1049h").unwrap()..].contains("\u{1b}[?1049l"),
        "never left the alternate screen"
    );
    s.wait_until("the status line says so", |s| {
        s.text().contains("background thread")
    });
    s.send(b"\x03:w\r");
    s.wait_until("saved", |_| {
        fs::read_to_string(&doc).is_ok_and(|t| t == "xabc\n")
    });
    s.wait_saved();
    s.send(b":q\r");
    let status = s.wait_exit();
    assert!(status.success(), "{status:?}");
    s.assert_restored();
    assert!(
        s.stderr().contains("FLASH_DEBUG_WORKER_PANIC"),
        "printed at exit"
    );
}

/// Stage 10b #10: a resize the editor is told about redraws the whole
/// screen even when the size ends where it was (a shrink and a grow back
/// within one batch): the terminal may have cut or reflowed what it
/// showed in between, so a frame of only the differences would leave
/// those columns blank or stale.
#[test]
fn a_resize_back_to_the_same_size_redraws_everything() {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("doc.txt");
    fs::write(&doc, "abc\n").unwrap();
    let mut s = Session::start(&[&doc], &[]);
    s.wait_ready();
    let before = s.output.lock().unwrap().len();
    // The terminal reports a resize; by the time it is read the size is
    // back where it was (24 x 80).
    kill("WINCH", s.child.id());
    s.wait_until("a full redraw after the resize", |s| {
        let out = s.output.lock().unwrap();
        String::from_utf8_lossy(&out[before..]).contains("\u{1b}[2J")
    });
    s.send(b":q\r");
    assert!(s.wait_exit().success());
}

/// Stage 10b (C): exiting while a save is still being written restores
/// the terminal first and says what it is waiting for, instead of leaving
/// the last frame frozen on screen for up to 30 s; the save still finishes.
#[test]
#[cfg_attr(not(debug_assertions), ignore = "requires FLASH_DEBUG_SLOW_SAVE_MS")]
fn exiting_during_a_slow_save_restores_the_terminal_first() {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("doc.txt");
    fs::write(&doc, "abc\n").unwrap();
    let mut s = Session::start(&[&doc], &[("FLASH_DEBUG_SLOW_SAVE_MS", "3000")]);
    s.wait_ready();
    s.send(b"ix\x03:w\r");
    s.wait_until("the save started", |s| s.text().contains("saving"));
    kill("TERM", s.child.id());
    let start = Instant::now();
    s.wait_until("the terminal restored", |s| !s.raw());
    assert!(
        start.elapsed() < Duration::from_millis(1500),
        "restored after {:?}, before the save ended",
        start.elapsed()
    );
    assert!(s.child.try_wait().unwrap().is_none(), "still saving");
    let status = s.wait_exit();
    assert_eq!(status.code(), Some(128 + 15));
    assert_eq!(
        fs::read_to_string(&doc).unwrap(),
        "xabc\n",
        "the save finished"
    );
    s.assert_restored();
    assert!(s.stderr().contains("waiting for a save"), "said so");
}

#[test]
fn sigterm_restores_the_terminal() {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("doc.txt");
    fs::write(&doc, "abc\n").unwrap();
    let mut s = Session::start(&[&doc], &[]);
    s.wait_ready();
    kill("TERM", s.child.id());
    let status = s.wait_exit();
    assert_eq!(status.code(), Some(128 + 15));
    s.assert_restored();
    assert_eq!(fs::read_to_string(&doc).unwrap(), "abc\n");
}

/// Stage 7c review R5: while the terminal stays readable (keys arriving
/// faster than the editor handles them), a signal sent down the channel
/// is still served within a bounded number of events. Both input designs.
#[test]
fn a_signal_is_served_while_keys_keep_arriving() {
    for input in ["main", "thread"] {
        let dir = tempfile::tempdir().unwrap();
        let doc = dir.path().join("doc.txt");
        fs::write(&doc, "abc\n").unwrap();
        let mut s = Session::start(&[&doc], &[("FLASH_INPUT", input)]);
        s.wait_ready();
        s.send(b"i");
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let writer = {
            let mut master = s.master.try_clone().unwrap();
            let stop = Arc::clone(&stop);
            thread::spawn(move || {
                let keys = [b'x'; 256];
                let end = Instant::now() + Duration::from_secs(30);
                while !stop.load(std::sync::atomic::Ordering::Relaxed) && Instant::now() < end {
                    if master.write_all(&keys).is_err() {
                        break;
                    }
                }
            })
        };
        // Let the input back up before the signal.
        thread::sleep(Duration::from_millis(300));
        kill("TERM", s.child.id());
        let deadline = Instant::now() + Duration::from_secs(5);
        let exited = loop {
            if let Some(status) = s.child.try_wait().unwrap() {
                break Some(status);
            }
            if Instant::now() > deadline {
                break None;
            }
            thread::sleep(Duration::from_millis(10));
        };
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        if exited.is_none() {
            let _ = s.child.kill();
            let _ = s.child.wait();
        }
        let status = exited.unwrap_or_else(|| panic!("{input}: SIGTERM not served in 5 s"));
        assert_eq!(status.code(), Some(128 + 15), "{input}");
        // The writer may be blocked on a full pty: it is not joined.
        drop(writer);
    }
}

#[test]
fn the_keyboard_flag_is_pushed_and_a_config_turns_it_off() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config.toml");
    fs::write(&config, "").unwrap();
    let mut s = Session::start(&[Path::new("--config"), &config], &[]);
    s.wait_ready();
    assert!(s.text().contains(KITTY_PUSH), "pushed by default");
    // Turned off by a reload: popped at once.
    fs::write(&config, "[options]\nkitty-keyboard = false\n").unwrap();
    s.send(b":config-reload\r");
    s.wait_until("the pop", |s| s.text().contains(KITTY_POP));
    s.send(b":q\r");
    assert!(s.wait_exit().success());
    s.assert_restored();
    assert_eq!(s.text().matches(KITTY_POP).count(), 1, "popped once");

    // Off from the start: never pushed.
    let mut s = Session::start(&[Path::new("--config"), &config], &[]);
    s.wait_ready();
    s.send(b":q\r");
    assert!(s.wait_exit().success());
    assert!(!s.text().contains(KITTY_PUSH));
    s.assert_restored();
}

/// Focus reporting (Stage 13a-2): on at start, off before exit (and
/// around a suspend, through the same restore); a focus event from the
/// terminal reaches a plugin's `focus` hook.
#[test]
fn focus_reporting_is_enabled_and_restored() {
    let dir = tempfile::tempdir().unwrap();
    let init = write_files(
        dir.path(),
        &[(
            "init.luau",
            r#"local ed = ...
            ed:on("focus", function(ed, events) ed:notify("focus " .. events[1].kind) end)"#,
        )],
    );
    let mut s = Session::start(&[Path::new("--init"), &init], &[]);
    s.wait_ready();
    let on = "\x1b[?1004h";
    let off = "\x1b[?1004l";
    assert!(s.text().contains(on), "focus reporting on");
    // The terminal's "focus lost": CSI O.
    s.send(b"\x1b[O");
    s.wait_until("the hook's message", |s| {
        s.text().contains("focus focus-lost")
    });
    s.send(b":q\r");
    assert!(s.wait_exit().success());
    let text = s.text();
    assert!(text.rfind(off) > text.rfind(on), "off after on: {text:?}");
    s.assert_restored();
}

/// The bundled explorer in the real binary (Stage 13a-2): loaded on its
/// first `space e`, its listing off the main thread, drawn full screen
/// with no frame, its title on the first row (only the current pane at
/// 80 columns), a file created through its default grant on the file
/// worker, closed with `q`.
#[test]
fn space_e_opens_the_explorer_at_the_buffers_directory() {
    let dir = tempfile::tempdir().unwrap();
    let home = fs::canonicalize(dir.path()).unwrap();
    fs::create_dir_all(home.join("d/sub")).unwrap();
    fs::write(home.join("d/f.rs"), "fn main() {}\n").unwrap();
    let file = home.join("d/f.rs");
    let home_s = home.display().to_string();
    let data = home.join("data").display().to_string();
    let mut s = Session::start(
        &[file.as_path()],
        &[("HOME", &home_s), ("XDG_DATA_HOME", &data)],
    );
    s.wait_ready();
    s.send(b" e");
    s.wait_until("the explorer's frame", |s| {
        let t = s.text();
        t.contains("Explorer") && t.contains("~/d") && t.contains("sub/") && t.contains("2/2")
    });
    let t = s.text();
    assert!(!t.contains("\u{256d}"), "no frame");
    let title = t.rfind("Explorer").unwrap();
    assert_eq!(row_at(&t, title), Some(1), "the title on the first row");
    s.send(b"a");
    s.wait_until("the create prompt", |s| s.text().contains("Create"));
    s.send(b"new.txt\r");
    s.wait_until("the new file", |_| home.join("d/new.txt").is_file());
    s.wait_until("it listed", |s| s.text().contains("new.txt"));
    s.send(b"q");
    s.send(b":q\r");
    assert!(s.wait_exit().success());
    s.assert_restored();
}

/// Git on `space g` in the real binary (Stage 13b): `git status` run on a
/// process thread through the default `run:git` grant, the status drawn
/// in its frame, a file staged with `s`.
#[test]
fn space_g_shows_the_status_and_stages() {
    let dir = tempfile::tempdir().unwrap();
    let repo = fs::canonicalize(dir.path()).unwrap();
    let git = |args: &[&str]| {
        let ok = std::process::Command::new("git")
            .args(args)
            .current_dir(&repo)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .status()
            .unwrap()
            .success();
        assert!(ok, "git {args:?}");
    };
    git(&["init", "-q", "-b", "main"]);
    fs::write(repo.join("new.txt"), "n\n").unwrap();
    let mut s = Session::start_in(&repo, &[Path::new("new.txt")], &[]);
    s.wait_ready();
    s.send(b" g");
    s.wait_until("the status", |s| {
        let t = s.text();
        t.contains("Git") && t.contains("Untracked (1)") && t.contains("?? new.txt")
    });
    s.send(b"js");
    s.wait_until("staged", |s| s.text().contains("Staged (1)"));
    let staged = std::process::Command::new("git")
        .args(["diff", "--cached", "--name-only"])
        .current_dir(&repo)
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&staged.stdout), "new.txt\n");
    s.send(b"q:q!\r");
    assert!(s.wait_exit().success());
    s.assert_restored();
}

/// The explorer's first frame on a directory of 1,000 entries (design
/// "Performance": the number measured becomes the bound): from `space e`
/// to the frame showing `1/1000`, the package's lazy load and the VM's
/// start included. Ten fresh sessions. Run on the release build:
/// `cargo test --release -p flash --test pty -- --ignored explorer_first_frame`.
#[test]
#[ignore = "a measurement; run on the release build"]
fn explorer_first_frame_latency() {
    let dir = tempfile::tempdir().unwrap();
    let home = fs::canonicalize(dir.path()).unwrap();
    fs::create_dir_all(home.join("big")).unwrap();
    for i in 0..1000 {
        fs::write(home.join(format!("big/file-{i:04}.txt")), "x").unwrap();
    }
    let home_s = home.display().to_string();
    let (mut times, mut warm) = (Vec::new(), Vec::new());
    for _ in 0..10 {
        let mut s = Session::start_in(&home.join("big"), &[], &[("HOME", &home_s)]);
        s.wait_ready();
        let sent = Instant::now();
        s.send(b" e");
        // Polled every 100 µs (`wait_until` sleeps 10 ms between looks).
        while !s.text().contains("/1000") {
            assert!(sent.elapsed() < TIMEOUT, "timed out: {:?}", s.text());
            thread::sleep(Duration::from_micros(100));
        }
        times.push(sent.elapsed().as_micros() as u64);
        // Again in the same session: the VM and the package loaded.
        s.send(b"q");
        thread::sleep(Duration::from_millis(50));
        let before = s.text().matches("/1000").count();
        let sent = Instant::now();
        s.send(b" e");
        while s.text().matches("/1000").count() == before {
            assert!(sent.elapsed() < TIMEOUT, "timed out reopening");
            thread::sleep(Duration::from_micros(100));
        }
        warm.push(sent.elapsed().as_micros() as u64);
        s.send(b"q:q!\r");
        s.wait_exit();
    }
    for (what, mut times) in [
        ("first frame (lazy load included)", times),
        ("reopened", warm),
    ] {
        times.sort_unstable();
        println!(
            "explorer {what}, 1,000 entries, 10 runs: p50 {} us, p99 {} us, max {} us",
            times[times.len() / 2],
            times[(times.len() * 99 / 100).min(times.len() - 1)],
            times[times.len() - 1]
        );
    }
}

/// Saving runs off the main loop (PLAN 2.8): keys typed right after
/// Ctrl+S on a large file are drawn before the save reports back, and
/// quitting waits for the save instead of asking.
#[test]
fn a_large_save_does_not_block_typing() {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("big.txt");
    let line = "0123456789 abcdefghij 0123456789 abcdefghij 0123456789 abcdefg\n";
    fs::write(&doc, line.repeat(1 << 19)).unwrap(); // 32 MiB
    let mut s = Session::start(&[&doc], &[]);
    s.wait_ready();
    s.send(b":w\riQQQQ");
    s.wait_until("the save", |s| s.text().contains("saved "));
    let out = s.text();
    let typed = out.find("QQQQ").expect("the typed keys were drawn");
    let saved = out.find("saved ").unwrap();
    assert!(typed < saved, "keys waited for the save");
    // Save the QQQQ, then quit at once: no "quit anyway" question.
    s.send(b"\x03:w\r:q\r");
    let status = s.wait_exit();
    assert!(status.success(), "{status:?}: {}", s.stderr());
    assert!(!s.text().contains("quit anyway"));
    assert!(fs::read_to_string(&doc).unwrap().starts_with("QQQQ0123"));
    s.assert_restored();
}

/// Search on a 1 MB file runs on the search thread (PLAN Stage 7
/// acceptance: search works on `medium` without blocking input): the
/// match at the end is selected and the status line shows its line.
#[test]
fn searching_a_large_file_finds_the_match() {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("big.txt");
    let filler = "abcdefghij klmnopqrst uvwxyz 0123456789 abcdefghij klmnopq\n";
    let lines = (1 << 20) / filler.len() + 1;
    fs::write(&doc, format!("{}needle here\n", filler.repeat(lines))).unwrap();
    let mut s = Session::start(&[&doc], &[]);
    s.wait_ready();
    s.send(b"/needle\r");
    let want = format!(" L{} C", lines + 1);
    s.wait_until("the match", |s| s.text().contains(&want));
    s.send(b":q\r");
    assert!(s.wait_exit().success(), "{}", s.stderr());
    s.assert_restored();
}

#[test]
fn ctrl_z_suspends_and_continuing_resumes() {
    let mut s = Session::start(&[], &[]);
    s.wait_ready();
    let pid = s.child.id();
    s.send(b"\x1a");
    // Stopped, with the terminal handed back in cooked mode.
    s.wait_until("stop", |s| state(pid) == 'T' && !s.raw());
    assert_eq!(s.modes(), s.original);
    let left = s.text().rfind("\u{1b}[?1049l");
    assert!(left.is_some(), "left the alternate screen before stopping");
    assert!(
        s.text().rfind(KITTY_POP).is_some_and(|p| Some(p) < left),
        "popped the keyboard flag before stopping"
    );
    kill("CONT", pid);
    s.wait_until("resume", |s| state(pid) != 'T' && s.raw());
    // Back on the alternate screen, redrawn, and still working.
    s.wait_until("redraw", |s| s.text().rfind("\u{1b}[?1049h") > left);
    s.send(b":q\r");
    assert!(s.wait_exit().success());
    s.assert_restored();
}

/// Owner audit: a terminal resized while the editor was stopped sends
/// `SIGWINCH` to the foreground job (the shell), never to the editor; on
/// continuing, the editor asks the terminal for its size again.
#[test]
fn a_resize_while_suspended_is_seen_on_resume() {
    let mut s = Session::start(&[], &[]);
    s.wait_ready();
    let pid = s.child.id();
    s.send(b"\x1a");
    s.wait_until("stop", |s| state(pid) == 'T' && !s.raw());
    tcsetwinsize(
        &s.slave,
        Winsize {
            ws_row: 10,
            ws_col: 40,
            ws_xpixel: 0,
            ws_ypixel: 0,
        },
    )
    .unwrap();
    let before = s.output.lock().unwrap().len();
    kill("CONT", pid);
    // The mode-line is drawn on the row above the echo area (the last)
    // of the new size.
    s.wait_until("a frame at the new size", |s| {
        let out = s.output.lock().unwrap();
        let t = String::from_utf8_lossy(&out[before..]);
        // The mode-line starts the row, in whatever style.
        t.match_indices("\u{1b}[9;1H")
            .any(|(i, _)| unstyled(&t[i..]).starts_with(" -UUU:---  <N>  "))
    });
    s.send(b":q\r");
    assert!(s.wait_exit().success());
    s.assert_restored();
}

/// `FLASH_TRACE` records a real terminal session, ending with the key that
/// quit, and `--replay` replays it without touching the file.
#[test]
fn a_recorded_session_replays() {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("doc.txt");
    let trace = dir.path().join("session.jsonl");
    fs::write(&doc, "abc\n").unwrap();
    let mut s = Session::start(&[&doc], &[("FLASH_TRACE", trace.to_str().unwrap())]);
    s.wait_ready();
    s.send(b"ixy\x1b[C");
    // C-c leaves insert mode (DECISIONS 060); `:q` asks (Stage 11b-1
    // removed C-q).
    s.send(b"\x03:q\r");
    s.wait_until("the quit question", |s| s.text().contains("quit anyway"));
    s.send(b"y");
    assert!(s.wait_exit().success());
    let recorded = fs::read_to_string(&trace).unwrap();
    let lines: Vec<&str> = recorded.lines().collect();
    assert_eq!(
        lines.len(),
        1 + 9,
        "header + i, x, y, Right, C-c, :, q, Enter, y: {recorded}"
    );
    assert!(lines[0].contains(r#""flash_trace":1"#));
    assert!(lines[9].contains(r#""code":{"char":"y"}"#), "{}", lines[9]);
    let out = Command::new(env!("CARGO_BIN_EXE_flash"))
        .arg("--replay")
        .arg(&trace)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains(r#""events":9"#));
    assert_eq!(fs::read_to_string(&doc).unwrap(), "abc\n");
}

/// Stage 12c: a trace records the init script's hash; `--replay` with the
/// same `--init` replays without a warning, and without it warns.
#[test]
fn a_trace_recorded_with_an_init_plugin_replays_with_it() {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("doc.txt");
    let trace = dir.path().join("session.jsonl");
    fs::write(&doc, "abc\n").unwrap();
    let init = write_files(
        dir.path(),
        &[(
            "init.luau",
            r#"local ed = ...
ed:command("stamp", "", function(ed)
    local v = ed:focus()
    ed:propose(v, ed:revision(v), { 0, 0, "Z" })
end)
ed:bind("normal", { Q = "stamp" })"#,
        )],
    );
    let mut s = Session::start(
        &[Path::new("--init"), &init, &doc],
        &[("FLASH_TRACE", trace.to_str().unwrap())],
    );
    s.wait_ready();
    s.send(b"Q:q\r");
    s.wait_until("the quit question", |s| s.text().contains("quit anyway"));
    s.send(b"y");
    assert!(s.wait_exit().success());
    let recorded = fs::read_to_string(&trace).unwrap();
    let header = recorded.lines().next().unwrap();
    assert!(header.contains(r#""init":"#), "{header}");
    let replay = |with_init: bool| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_flash"));
        cmd.arg("--replay").arg(&trace);
        if with_init {
            cmd.arg("--init").arg(&init);
        }
        cmd.output().unwrap()
    };
    let same = replay(true);
    assert!(
        same.status.success(),
        "{}",
        String::from_utf8_lossy(&same.stderr)
    );
    assert!(
        !String::from_utf8_lossy(&same.stderr).contains("warning"),
        "{}",
        String::from_utf8_lossy(&same.stderr)
    );
    let without = replay(false);
    assert!(without.status.success());
    assert!(
        String::from_utf8_lossy(&without.stderr).contains("recorded with init"),
        "{}",
        String::from_utf8_lossy(&without.stderr)
    );
    assert_eq!(fs::read_to_string(&doc).unwrap(), "abc\n");
}

/// Owner review of 12c (W3): the trace's fingerprint covers the plugins
/// the init script loaded, so a changed plugin is reported on replay.
#[test]
fn a_replay_with_a_changed_plugin_warns() {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("doc.txt");
    let trace = dir.path().join("session.jsonl");
    fs::write(&doc, "abc\n").unwrap();
    let init = write_files(
        dir.path(),
        &[
            ("init.luau", r#"local ed = ... ed:load_plugin("p.luau")"#),
            ("p.luau", STAMP),
        ],
    );
    let mut s = Session::start(
        &[Path::new("--init"), &init, &doc],
        &[("FLASH_TRACE", trace.to_str().unwrap())],
    );
    s.wait_ready();
    s.wait_until("the plugin's message", |s| {
        s.text().contains("plugin says hi")
    });
    s.send(b":q\r");
    assert!(s.wait_exit().success());
    let replay = || {
        Command::new(env!("CARGO_BIN_EXE_flash"))
            .arg("--replay")
            .arg(&trace)
            .arg("--init")
            .arg(&init)
            .output()
            .unwrap()
    };
    let same = replay();
    assert!(
        !String::from_utf8_lossy(&same.stderr).contains("warning"),
        "{}",
        String::from_utf8_lossy(&same.stderr)
    );
    fs::write(dir.path().join("p.luau"), STAMP.replace("\"Z\"", "\"W\"")).unwrap();
    let changed = replay();
    assert!(
        String::from_utf8_lossy(&changed.stderr).contains("recorded with init"),
        "the init script is the same, its plugin is not: {}",
        String::from_utf8_lossy(&changed.stderr)
    );
}

/// PLAN Stage 7: a config file binds keys at startup, and after the file
/// changes `:config-reload` applies the new bindings without a restart.
#[test]
fn a_config_file_binds_keys_and_reloads_at_runtime() {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("doc.txt");
    let config = dir.path().join("config.toml");
    fs::write(&doc, "abc\n").unwrap();
    fs::write(&config, "[keys.normal]\nQ = \"insert-text one\"\n").unwrap();
    let mut s = Session::start(&[Path::new("--config"), &config, &doc], &[]);
    s.wait_ready();
    s.wait_until("the config message", |s| {
        s.text().contains("config: loaded")
    });
    s.send(b"Q");
    fs::write(&config, "[keys.normal]\nQ = \"insert-text two\"\n").unwrap();
    s.send(b":config-reload\r");
    s.wait_until("the reload", |s| {
        s.text().matches("config: loaded").count() >= 2
    });
    s.send(b"Q:w\r:q\r");
    let status = s.wait_exit();
    assert!(status.success(), "{status:?}: {}", s.stderr());
    // Each inserted at the head of the selection, which grows to cover
    // what was inserted: the reloaded binding's text comes second.
    assert_eq!(fs::read_to_string(&doc).unwrap(), "aonetwobc\n");
    s.assert_restored();
}

/// Not a check: measures the whole interactive path (input thread,
/// channel, command, frame, write to a pty) for 500 keys typed 5 ms apart
/// into a 1 MB file, and appends the latency log line to
/// `$FLASH_PTY_LATENCY_OUT`, then a `pty-side` line: the delay from
/// writing each key to the pty to the first and the last byte after it,
/// beside the log's key p99. Run with `--ignored`. The renderer writes
/// what changed (`$FLASH_PTY_RENDER`: `full`, `rows`, or `cells`, the
/// default).
#[test]
#[ignore]
fn interactive_latency() {
    let out = std::env::var("FLASH_PTY_LATENCY_OUT").expect("set FLASH_PTY_LATENCY_OUT");
    let dir = tempfile::tempdir().unwrap();
    // `FLASH_PTY_EXT=rs`: the same text as a Rust file, highlighted by the
    // syntax worker (Stage 9).
    let ext = std::env::var("FLASH_PTY_EXT").unwrap_or_else(|_| "txt".to_owned());
    let doc = dir.path().join(format!("medium.{ext}"));
    let mut content: String = (0..25_000)
        .map(|i| format!("    let value_{i} = compute({i}, \"text\"); // note\n"))
        .collect();
    // With `FLASH_PTY_LSP` (`none` too, for the baseline): the same lines
    // as valid Rust, so a server analyses them.
    let lsp = std::env::var("FLASH_PTY_LSP").ok();
    if lsp.is_some() {
        content = format!(
            "fn compute(_: u32, _: &str) -> u32 {{\n    0\n}}\n\nfn main() {{\n{content}}}\n"
        );
    }
    fs::write(&doc, &content).unwrap();
    let render = std::env::var("FLASH_PTY_RENDER").unwrap_or_else(|_| "cells".to_owned());
    // `FLASH_PTY_LSP=none|fake|rust-analyzer` (Stage 10): the fixture as
    // valid Rust, with a language server attached (`fake` floods 100
    // diagnostics batches after each change), a completion asked every 25
    // keys and one after a pause, or none (the baseline). The server's answer times are
    // the log's second line (`"source":"lsp"`), apart from key latency.
    let config = lsp.as_deref().filter(|&l| l != "none").map(|server| {
        let (command, args): (std::path::PathBuf, &[&str]) = match server {
            "fake" => (fake_server(), &["--diagnose", "--flood", "100"]),
            "rust-analyzer" => (which("rust-analyzer").expect("rust-analyzer installed"), &[]),
            other => panic!("FLASH_PTY_LSP={other}: expected fake or rust-analyzer"),
        };
        assert_eq!(ext, "rs", "a language server needs FLASH_PTY_EXT=rs");
        fs::write(dir.path().join("Cargo.toml"), "[package]\nname = \"medium\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[[bin]]\nname = \"medium\"\npath = \"medium.rs\"\n").unwrap();
        lsp_config(dir.path(), &command, args)
    });
    // `FLASH_PTY_LINE_NUMBERS=absolute|relative` (Stage 11a): the gutter
    // on, without a language server.
    let numbers = std::env::var("FLASH_PTY_LINE_NUMBERS").ok();
    let config = match (config, numbers) {
        (config, None) => config,
        (None, Some(n)) => {
            let path = dir.path().join("numbers.toml");
            fs::write(&path, format!("[options]\nline-numbers = {n:?}\n")).unwrap();
            Some(path)
        }
        (Some(_), Some(_)) => panic!("FLASH_PTY_LINE_NUMBERS is for runs without FLASH_PTY_LSP"),
    };
    let server = lsp.as_deref().is_some_and(|l| l != "none");
    let mut args: Vec<&Path> = Vec::new();
    if let Some(config) = &config {
        args.extend([Path::new("--config"), config.as_path()]);
    }
    args.push(&doc);
    let mut s = Session::start(
        &args,
        &[("FLASH_LATENCY_LOG", &out), ("FLASH_RENDER", &render)],
    );
    s.wait_ready();
    if server {
        s.wait_until("the server", |s| s.text().contains("test: started"));
    }
    // `FLASH_PTY_SETTLE_S`: let the server index first.
    let settle = std::env::var("FLASH_PTY_SETTLE_S")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    thread::sleep(Duration::from_secs(settle));
    // `FLASH_PTY_RUN=flood|yes|hang` (Stage 11c-1): before the keys,
    // `space x` runs a command that streams output, floods it, or never
    // ends; focus stays in the source pane (DECISIONS 092, decision 6).
    let run = std::env::var("FLASH_PTY_RUN").ok();
    if let Some(run) = &run {
        assert!(!server, "FLASH_PTY_RUN is for runs without FLASH_PTY_LSP");
        let command = match run.as_str() {
            "flood" => "while :; do echo 'a.rs:1:1: flood'; done",
            // As fast as a pipe takes it: far more than one 64 KiB take
            // per frame, so the 16 MiB cap is reached and its backlog
            // drained over about 256 takes.
            "yes" => "yes 'a.rs:1:1: flood'",
            "hang" => "sleep 600",
            other => panic!("FLASH_PTY_RUN={other}: expected flood, yes or hang"),
        };
        // Typed as the keys below are, 5 ms apart: in one write, the
        // command's 40-odd keys are handled as one batch and their wait
        // for each other would be in the log as key latency.
        for &b in format!(" x{command}\r").as_bytes() {
            s.send(&[b]);
            thread::sleep(Duration::from_millis(5));
        }
        s.wait_until("the output pane", |s| unstyled(&s.text()).contains("# in"));
    }
    // Typing is measured in insert mode.
    s.send(b"i");
    let keys: &[&[u8]] = &[
        b"x", b"y", b"\x7f", b"\x1b[B", b"\x1b[C", b"z", b"\r", b"\x1b[A",
    ];
    // `FLASH_PTY_LABELS=1` (Stage 11b-2): every 25th key leaves insert
    // mode and shows jump labels (`C-c g w`); the next one cancels them
    // and types again (`C-c i`: an Esc written with the `i` reads as
    // `A-i`), so the overlay's frames are measured.
    let labels = std::env::var_os("FLASH_PTY_LABELS").is_some();
    assert!(
        !(labels && server),
        "FLASH_PTY_LABELS is for runs without FLASH_PTY_LSP"
    );
    let mut sent = Vec::with_capacity(500);
    // Flash's own CPU time over the keys and the 300 ms after them (the
    // run's processes are not counted).
    let cpu_before = cpu_ms(s.child.id());
    for i in 0..500 {
        sent.push(Instant::now());
        if server && i % 25 == 24 {
            // Ctrl+Space: a completion (the next key closes the list).
            s.send(b"\x00");
        } else if labels && i % 25 == 24 {
            s.send(b"\x03gw");
        } else if labels && i % 25 == 0 && i > 0 {
            s.send(b"\x03i");
        } else {
            s.send(keys[i % keys.len()]);
        }
        thread::sleep(Duration::from_millis(5));
    }
    if server {
        // Review: then a pause, one completion, and time for its answer
        // (`FLASH_PTY_ANSWER_S`, default 30), so the log shows whether a
        // completion is answered once typing stops, apart from the ones
        // replaced while typing.
        let answer = std::env::var("FLASH_PTY_ANSWER_S")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(30);
        thread::sleep(Duration::from_secs(1));
        s.send(b"\x00");
        thread::sleep(Duration::from_secs(answer));
        // Esc closes the list (if any) and stays in insert mode.
        s.send(b"\x1b");
        thread::sleep(Duration::from_millis(100));
    }
    // The terminal's side (Stage 11c-1, both numbers): from writing each
    // key to the first and the last byte of output after it, up to 300 ms
    // past the last key.
    let until = *sent.last().unwrap() + Duration::from_millis(300);
    while Instant::now() < until {
        thread::sleep(Duration::from_millis(10));
    }
    let cpu = cpu_ms(s.child.id()) - cpu_before;
    let arrivals: Vec<Instant> = s
        .arrivals
        .lock()
        .unwrap()
        .iter()
        .copied()
        .filter(|&a| a <= until)
        .collect();
    let (first, last) = key_delays(&sent, &arrivals);
    // Quit without saving: C-c leaves insert mode, `:q`, then confirm (the
    // output may hold only the changed cells of the question, so it is
    // not looked for).
    s.send(b"\x03:q\r");
    thread::sleep(Duration::from_millis(300));
    s.send(b"y");
    assert!(s.wait_exit().success());
    s.assert_restored();
    // After the app's own lines (written at exit): its key p99 beside the
    // terminal's, and the runner's counts: how many input events (the
    // measured keys, and `i`) were handled while the run's output waited
    // to be taken, and while a take had left a backlog (output faster
    // than one take per frame).
    let log = fs::read_to_string(&out).unwrap();
    let last_line = |source: &str| {
        let tag = format!(r#""source":"{source}""#);
        log.lines()
            .rev()
            .find(|l| l.contains(&tag))
            .unwrap_or_else(|| panic!("the app's {source} line"))
            .to_owned()
    };
    let interactive = last_line("interactive");
    let counts = last_line("run");
    let field = |line: &str, key: &str| -> u64 {
        let key = format!(r#""{key}":"#);
        let at = line.find(&key).expect(&key) + key.len();
        line[at..]
            .split(|c: char| !c.is_ascii_digit())
            .next()
            .and_then(|n| n.parse().ok())
            .expect(&key)
    };
    let mut f = OpenOptions::new().append(true).open(&out).unwrap();
    writeln!(
        f,
        r#"{{"source":"pty-side","run":"{}","render":"{render}","ext":"{ext}","log_p99_ns":{},"takes":{},"bytes_taken":{},"backlogged_takes":{},"events_while_waiting":{},"events_while_backlogged":{},"output_wait_mean_ns":{},"output_wait_max_ns":{},"cpu_ms":{cpu},"first_byte":{},"last_byte":{}}}"#,
        run.as_deref().unwrap_or("none"),
        field(&interactive, "p99_ns"),
        field(&counts, "takes"),
        field(&counts, "bytes"),
        field(&counts, "backlogged_takes"),
        field(&counts, "events_while_waiting"),
        field(&counts, "events_while_backlogged"),
        field(&counts, "output_wait_mean_ns"),
        field(&counts, "output_wait_max_ns"),
        percentiles(first),
        percentiles(last)
    )
    .unwrap();
}

/// The user and system CPU time process `pid` has used, in milliseconds
/// (`/proc/<pid>/stat`, in clock ticks of `getconf CLK_TCK`).
fn cpu_ms(pid: u32) -> u64 {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).expect("/proc/<pid>/stat");
    // Fields after the command name, which is in parentheses: utime and
    // stime are the 12th and 13th.
    let rest = &stat[stat.rfind(')').expect("(comm)") + 1..];
    let ticks: u64 = rest
        .split_whitespace()
        .skip(11)
        .take(2)
        .map(|f| f.parse::<u64>().expect("a tick count"))
        .sum();
    let out = Command::new("getconf")
        .arg("CLK_TCK")
        .output()
        .expect("getconf");
    let hz: u64 = String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse()
        .expect("CLK_TCK");
    ticks * 1000 / hz
}

/// For each key sent at `sent[i]`: when the first and the last output
/// bytes for it arrived, as delays from sending it (output arriving
/// before the next key is sent counts for this one).
fn key_delays(sent: &[Instant], arrivals: &[Instant]) -> (Vec<u64>, Vec<u64>) {
    let (mut first, mut last) = (Vec::new(), Vec::new());
    for (i, &t) in sent.iter().enumerate() {
        let until = sent.get(i + 1).copied();
        let mine: Vec<Instant> = arrivals
            .iter()
            .copied()
            .filter(|&a| a > t && until.is_none_or(|u| a <= u))
            .collect();
        if let (Some(f), Some(l)) = (mine.first(), mine.last()) {
            first.push((*f - t).as_nanos() as u64);
            last.push((*l - t).as_nanos() as u64);
        }
    }
    (first, last)
}

fn percentiles(mut v: Vec<u64>) -> String {
    if v.is_empty() {
        return "{}".to_owned();
    }
    v.sort_unstable();
    let p = |q: f64| v[((v.len() as f64 * q) as usize).min(v.len() - 1)];
    format!(
        r#"{{"n":{},"p50_ns":{},"p95_ns":{},"p99_ns":{},"max_ns":{}}}"#,
        v.len(),
        p(0.5),
        p(0.95),
        p(0.99),
        v[v.len() - 1]
    )
}

/// Not a check: the input path and the output strategies measured from
/// the terminal's side (DECISIONS 044, 045). For each input design
/// (`FLASH_INPUT` thread or main) and strategy, 400 keys 5 ms apart into a
/// 1 MB file; the delay from writing a key to the pty to the first and
/// the last byte of its frame arriving. Then the same on a slow link (the
/// master read 256 bytes per millisecond, about 256 KB/s) with keys 20 ms
/// apart. Appends one JSON line per run to `$FLASH_PTY_LATENCY_OUT`. Run
/// with `--ignored`.
#[test]
#[ignore]
fn input_and_output_paths() {
    let out = std::env::var("FLASH_PTY_LATENCY_OUT").expect("set FLASH_PTY_LATENCY_OUT");
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("medium.txt");
    let content: String = (0..25_000)
        .map(|i| format!("    let value_{i} = compute({i}, \"text\"); // note\n"))
        .collect();
    fs::write(&doc, &content).unwrap();
    let keys: &[&[u8]] = &[
        b"x", b"y", b"\x7f", b"\x1b[B", b"\x1b[C", b"z", b"\r", b"\x1b[A",
    ];
    // (input design, strategy, throttle, ms between keys)
    type Run = (&'static str, &'static str, Option<(usize, Duration)>, u64);
    let runs: &[Run] = &[
        ("thread", "cells", None, 5),
        ("main", "cells", None, 5),
        ("thread", "full", None, 5),
        ("main", "full", None, 5),
        ("thread", "full", Some((256, Duration::from_millis(1))), 20),
        ("thread", "rows", Some((256, Duration::from_millis(1))), 20),
        ("thread", "cells", Some((256, Duration::from_millis(1))), 20),
    ];
    let mut lines = Vec::new();
    for &(input, render, throttle, gap) in runs {
        let mut s = Session::start_with(
            &[&doc],
            &[("FLASH_INPUT", input), ("FLASH_RENDER", render)],
            throttle,
        );
        s.wait_ready();
        s.send(b"i");
        thread::sleep(Duration::from_millis(300));
        let mut sent = Vec::new();
        for i in 0..400 {
            sent.push(Instant::now());
            s.send(keys[i % keys.len()]);
            thread::sleep(Duration::from_millis(gap));
        }
        thread::sleep(Duration::from_millis(300));
        let arrivals = s.arrivals.lock().unwrap().clone();
        let bytes = s.output.lock().unwrap().len();
        s.send(b"\x03:q\r");
        thread::sleep(Duration::from_millis(300));
        s.send(b"y");
        assert!(s.wait_exit().success());
        let (first, last) = key_delays(&sent, &arrivals);
        lines.push(format!(
            r#"{{"source":"pty-side","input":"{input}","render":"{render}","throttle":{},"gap_ms":{gap},"bytes":{bytes},"first_byte":{},"last_byte":{}}}"#,
            throttle.is_some(),
            percentiles(first),
            percentiles(last)
        ));
    }
    let mut f = OpenOptions::new()
        .create(true)
        .append(true)
        .open(out)
        .unwrap();
    for l in lines {
        writeln!(f, "{l}").unwrap();
    }
}

// ---- Stage 10: language servers ----

/// The scripted fake server (a `flash-lsp` binary), built if needed: it
/// is another package's binary, so cargo does not build it for these
/// tests by itself.
fn fake_server() -> std::path::PathBuf {
    let exe = Path::new(env!("CARGO_BIN_EXE_flash"));
    let fake = exe.with_file_name("flash-fake-lsp");
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
    let mut build = Command::new(cargo);
    build.args(["build", "-q", "-p", "flash-lsp", "--bin", "flash-fake-lsp"]);
    if !cfg!(debug_assertions) {
        build.arg("--release");
    }
    let status = build.status().expect("cargo runs");
    assert!(status.success() && fake.exists(), "{}", fake.display());
    fake
}

/// A config turning `lsp` on with `command args` as the Rust server.
fn lsp_config(dir: &Path, command: &Path, args: &[&str]) -> std::path::PathBuf {
    let config = dir.join("config.toml");
    let args: Vec<String> = args.iter().map(|a| format!("{a:?}")).collect();
    fs::write(
        &config,
        format!(
            "[options]\nlsp = true\n[language-server.test]\ncommand = {:?}\nargs = [{}]\n[languages.rust]\nlanguage-servers = [\"test\"]\n",
            command.display().to_string(),
            args.join(", ")
        ),
    )
    .unwrap();
    config
}

/// A server flooding diagnostics (1,000 batches after each change) does
/// not hold up typing: every key is drawn within a bound, and the newest
/// batch is the one shown.
#[test]
fn a_server_flooding_diagnostics_does_not_hold_up_typing() {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("a.rs");
    fs::write(&doc, "BAD\n").unwrap();
    let config = lsp_config(
        dir.path(),
        &fake_server(),
        &["--diagnose", "--flood", "1000"],
    );
    let mut s = Session::start(&[Path::new("--config"), &config, &doc], &[]);
    s.wait_ready();
    s.wait_until("the server", |s| s.text().contains("test: started"));
    // On the diagnostic: its message, once a key has cleared the last one.
    // The flood's batches each replace the last (latest wins): the one
    // installed is the newest.
    s.send(b"lh");
    s.wait_until("the newest batch", |s| {
        s.text().contains("warning: flood 999")
    });
    // Typing during the flood: each key drawn (the typed text so far,
    // before `BAD` on the first line) within a bound.
    s.send(b"i");
    let mut typed = String::new();
    for c in 'a'..='z' {
        let before = s.text().len();
        let start = Instant::now();
        s.send(c.to_string().as_bytes());
        typed.push(c);
        let line = format!("{typed}BAD");
        s.wait_until("the key", |s| unstyled(&s.text()[before..]).contains(&line));
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "key {c} took {:?}",
            start.elapsed()
        );
    }
    // Esc, then (as its own read, or it is Alt+:) the quit.
    let before = s.text().len();
    s.send(b"\x1b");
    s.wait_until("normal mode", |s| s.text()[before..].contains("<N>"));
    s.send(b":q!\r");
    let status = s.wait_exit();
    assert!(status.success(), "{status:?}: {}", s.stderr());
    s.assert_restored();
}

/// Stage 11c-2: `space s` asks the server, lists its symbols, and picking
/// one selects its name; `g r` lists the references.
#[test]
fn space_s_and_g_r_use_the_server() {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("a.rs");
    fs::write(&doc, "fn alpha() {}\nfn beta() { alpha(); alpha(); }\n").unwrap();
    let config = lsp_config(dir.path(), &fake_server(), &[]);
    let mut s = Session::start_in(
        dir.path(),
        &[Path::new("--config"), &config, Path::new("a.rs")],
        &[],
    );
    s.wait_ready();
    s.wait_until("the server", |s| s.text().contains("test: started"));
    let before = s.text().len();
    s.send(b" s");
    s.wait_until("the symbols", |s| {
        let after = unstyled(&s.text()[before..]);
        after.contains("alpha") && after.contains("beta") && after.contains("2/2")
    });
    // `beta`, then `i` inserts at the selection's start: before `beta`.
    s.send(b"beta\r");
    let before = s.text().len();
    s.wait_until("the picker closed", |s| {
        s.text()[before..].contains("<N>") || s.text().ends_with("<N>")
    });
    s.send(b"iX\x03");
    s.wait_until("inserted before beta", |s| {
        unstyled(&s.text()).contains("fn Xbeta")
    });
    // `g r` on `alpha` (first line): its declaration and two calls.
    let before = s.text().len();
    s.send(b"ggfagr");
    s.wait_until("the references", |s| {
        let after = unstyled(&s.text()[before..]);
        after.contains("a.rs:1") && after.contains("a.rs:2") && after.contains("3/3")
    });
    // Esc on its own read (with `:` it would be Alt+:).
    let before = s.text().len();
    s.send(b"\x1b");
    s.wait_until("the picker closed", |s| {
        s.text()[before..].contains("<N>")
    });
    s.send(b":q!\r");
    let status = s.wait_exit();
    assert!(status.success(), "{status:?}: {}", s.stderr());
    s.assert_restored();
}

/// Quitting with a server that never answers `shutdown` and ignores
/// `exit` still exits promptly (the server is killed), terminal restored.
#[test]
fn quitting_with_a_hung_server_exits_promptly() {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("a.rs");
    fs::write(&doc, "fn main() {}\n").unwrap();
    let config = lsp_config(dir.path(), &fake_server(), &["--ignore-shutdown"]);
    let mut s = Session::start(&[Path::new("--config"), &config, &doc], &[]);
    s.wait_ready();
    s.wait_until("the server", |s| s.text().contains("test: started"));
    let start = Instant::now();
    s.send(b":q!\r");
    let status = s.wait_exit();
    assert!(status.success(), "{status:?}: {}", s.stderr());
    assert!(
        start.elapsed() < Duration::from_secs(4),
        "{:?}",
        start.elapsed()
    );
    s.assert_restored();
}

/// The real rust-analyzer (skipped when it is not installed): a crate
/// with a type error shows the diagnostic on the status line; hover and
/// go to definition answer.
#[test]
fn rust_analyzer_diagnostics_hover_and_definition() {
    let Ok(ra) = which("rust-analyzer") else {
        eprintln!("skipped: rust-analyzer is not installed");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname = \"smoke\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::create_dir(dir.path().join("src")).unwrap();
    let doc = dir.path().join("src/main.rs");
    fs::write(
        &doc,
        "fn helper() -> u8 {\n    1\n}\n\nfn main() {\n    let x: u8 = \"s\";\n    let _ = (x, helper());\n}\n",
    )
    .unwrap();
    let config = lsp_config(dir.path(), &ra, &[]);
    let mut s = Session::start(&[Path::new("--config"), &config, &doc], &[]);
    s.wait_ready();
    let long = Duration::from_secs(120);
    let wait = |s: &mut Session, what: &str, ok: &dyn Fn(&str) -> bool, retry: &[u8]| {
        let start = Instant::now();
        let mut last = Instant::now();
        loop {
            if ok(&s.text()) {
                return;
            }
            if start.elapsed() > long {
                let _ = s.child.kill();
                panic!("timed out waiting for {what}; output: {:?}", s.text());
            }
            if !retry.is_empty() && last.elapsed() > Duration::from_secs(2) {
                s.send(retry);
                last = Instant::now();
            }
            thread::sleep(Duration::from_millis(50));
        }
    };
    wait(&mut s, "the server", &|t| t.contains("test: started"), b"");
    // Line 6, column 17: the string literal. Moving clears the message.
    s.send(b"5j16l");
    wait(
        &mut s,
        "the type error",
        &|t| t.contains("mismatched types") || t.contains("expected u8"),
        b"lh",
    );
    // Line 7, column 17: `helper`. Its hover names the crate (`smoke`),
    // which nothing else on screen does; its definition is at line 1,
    // column 4.
    s.send(b"j");
    let before = s.text().len();
    wait(
        &mut s,
        "hover",
        &move |t| unstyled(&t[before..]).contains("smoke"),
        b" k",
    );
    let before = s.text().len();
    wait(
        &mut s,
        "the definition",
        &move |t| unstyled(&t[before..]).contains(" L1 C4 "),
        b"gd",
    );
    // Completion after a pause: a new line in `main` (line 8), `matc`,
    // then Ctrl+Space. `match` is nowhere in the crate, so seeing it means
    // the list is up; Tab accepts it, and the saved file has it.
    s.send(b"6jo    let _y = matc");
    s.wait_until("the typed line", |s| {
        unstyled(&s.text()).contains("let _y = matc")
    });
    thread::sleep(Duration::from_millis(1000));
    let before = s.text().len();
    wait(
        &mut s,
        "completion",
        &move |t| unstyled(&t[before..]).contains("match"),
        b"\x00",
    );
    s.send(b"\t\x03:w\r");
    s.wait_until("the save", |s| s.text().contains("saved "));
    let saved = fs::read_to_string(&doc).unwrap();
    assert!(saved.contains("    let _y = match"), "{saved}");
    // C-c already left insert mode for the save (Stage 11b-1).
    s.send(b":q!\r");
    let status = s.wait_exit();
    assert!(status.success(), "{status:?}: {}", s.stderr());
    s.assert_restored();
}

/// Review: completion after a pause, through the app with the fake
/// server: the list shows, Tab accepts the selected item, the saved file
/// has it, and one undo removes it.
#[test]
fn completion_after_a_pause_is_shown_and_accepted() {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("a.rs");
    fs::write(&doc, "fn main() {}\n").unwrap();
    let config = lsp_config(dir.path(), &fake_server(), &[]);
    let mut s = Session::start(&[Path::new("--config"), &config, &doc], &[]);
    s.wait_ready();
    s.wait_until("the server", |s| s.text().contains("test: started"));
    s.send(b"Ozz");
    s.wait_until("the typed text", |s| unstyled(&s.text()).contains("zz"));
    thread::sleep(Duration::from_millis(300));
    let before = s.text().len();
    s.send(b"\x00");
    s.wait_until("the list", |s| {
        let t = unstyled(&s.text()[before..]);
        t.contains("alpha") && t.contains("beta")
    });
    // Down to `beta` (its edit replaces `zz` with `beta_value`), accept,
    // save.
    s.send(b"\x1b[B\t\x03:w\r");
    s.wait_until("the save", |s| s.text().contains("saved "));
    assert_eq!(
        fs::read_to_string(&doc).unwrap(),
        "beta_value\nfn main() {}\n"
    );
    // C-c already left insert mode for the save (Stage 11b-1).
    s.send(b":q!\r");
    let status = s.wait_exit();
    assert!(status.success(), "{status:?}: {}", s.stderr());
    s.assert_restored();
}

/// Automatic completion (owner request): with `auto-completion = true`
/// the list shows after a typing pause with no key pressed for it, and
/// Tab accepts it as for Ctrl+Space.
#[test]
fn auto_completion_shows_the_list_after_a_pause() {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("a.rs");
    fs::write(&doc, "fn main() {}\n").unwrap();
    let config = lsp_config(dir.path(), &fake_server(), &[]);
    let text = fs::read_to_string(&config)
        .unwrap()
        .replace("lsp = true\n", "lsp = true\nauto-completion = true\n");
    fs::write(&config, text).unwrap();
    let mut s = Session::start(&[Path::new("--config"), &config, &doc], &[]);
    s.wait_ready();
    s.wait_until("the server", |s| s.text().contains("test: started"));
    let before = s.text().len();
    s.send(b"Ozz");
    s.wait_until("the list, unasked", |s| {
        let t = unstyled(&s.text()[before..]);
        t.contains("alpha") && t.contains("beta")
    });
    s.send(b"\x1b[B\t\x03:w\r");
    s.wait_until("the save", |s| s.text().contains("saved "));
    assert_eq!(
        fs::read_to_string(&doc).unwrap(),
        "beta_value\nfn main() {}\n"
    );
    s.send(b":q!\r");
    let status = s.wait_exit();
    assert!(status.success(), "{status:?}: {}", s.stderr());
    s.assert_restored();
}

// ---- Stage 11c-1: the runner ----

/// `space x` from normal mode with `command`, then waits for the output
/// pane's first line (`$ command  # in dir`; `# in` is drawn nowhere
/// else).
fn compile(s: &mut Session, command: &str) {
    s.send(format!(" x{command}\r").as_bytes());
    s.wait_until("the output pane", |s| unstyled(&s.text()).contains("# in"));
}

/// The number the command printed after `pid ` (the command itself,
/// drawn too, shows `pid $$`).
fn printed_pid(s: &mut Session) -> u32 {
    let mut pid = None;
    s.wait_until("the printed pid", |s| {
        let t = unstyled(&s.text());
        pid = t.match_indices("pid ").find_map(|(i, m)| {
            let digits: String = t[i + m.len()..]
                .chars()
                .take_while(char::is_ascii_digit)
                .collect();
            digits.parse().ok()
        });
        pid.is_some()
    });
    pid.unwrap()
}

/// Whether `pid` is a live process named `comm` (not a zombie).
fn runs(pid: u32, comm: &str) -> bool {
    fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|c| c.trim_end() == comm)
        && !matches!(state(pid), 'Z' | '?')
}

/// A run's process, killed when dropped if it still runs: a test that
/// fails leaves no `sleep 600` or `yes` behind.
struct Stray(u32, &'static str);

impl Drop for Stray {
    fn drop(&mut self) {
        if runs(self.0, self.1) {
            let _ = Command::new("kill")
                .args(["-KILL", &self.0.to_string()])
                .status();
        }
    }
}

/// Types `a` to `z` in insert mode before `rest` (the line's text), each
/// key drawn within 2 s, as in
/// `a_server_flooding_diagnostics_does_not_hold_up_typing`; then `esc`.
fn type_the_alphabet(s: &mut Session, rest: &str) {
    s.send(b"i");
    let mut typed = String::new();
    for c in 'a'..='z' {
        let before = s.text().len();
        let start = Instant::now();
        s.send(c.to_string().as_bytes());
        typed.push(c);
        let line = format!("{typed}{rest}");
        s.wait_until("the key", |s| unstyled(&s.text()[before..]).contains(&line));
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "key {c} took {:?}",
            start.elapsed()
        );
    }
    // Esc alone: with the next bytes in one read it would be Alt.
    let before = s.text().len();
    s.send(b"\x1b");
    s.wait_until("normal mode", |s| s.text()[before..].contains("<N>"));
}

/// The last whole frame in `text` (a synchronized update), unstyled.
fn last_frame(text: &str) -> String {
    let Some(end) = text.rfind("\x1b[?2026l") else {
        return String::new();
    };
    let start = text[..end].rfind("\x1b[?2026h").unwrap_or(0);
    unstyled(&text[start..end])
}

/// Whether each of `words` is in `frame`, in this order.
fn in_order(frame: &str, words: &[&str]) -> bool {
    let at: Vec<Option<usize>> = words.iter().map(|w| frame.find(w)).collect();
    at.iter().all(Option::is_some) && at.windows(2).all(|w| w[0] < w[1])
}

/// `space x`: the output and the finish line in the pane below, the exit
/// status and the time; `] q` then opens the error's file (relative to
/// the run's directory) on its line in the source pane.
#[test]
fn space_x_shows_output_and_the_finish_line() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("doc.txt"), "abc\n").unwrap();
    fs::write(dir.path().join("x.txt"), "first\nsecond\nthird\n").unwrap();
    let mut s = Session::start_in(dir.path(), &[Path::new("doc.txt")], &[]);
    s.wait_ready();
    // The error line is printed, not typed: it is drawn only as output.
    compile(&mut s, r"printf 'x.txt:%d:1: bad\n' 2; exit 2");
    s.wait_until("the output and the finish line", |s| {
        let t = unstyled(&s.text());
        t.contains("x.txt:2:1: bad") && t.contains("exited with status 2 in ")
    });
    let before = s.text().len();
    s.send(b"]q");
    s.wait_until("x.txt on line 2", |s| {
        let t = unstyled(&s.text()[before..]);
        t.contains("x.txt") && t.contains(" L2 C1 ") && t.contains("second")
    });
    s.send(b":q\r");
    let status = s.wait_exit();
    assert!(status.success(), "{status:?}: {}", s.stderr());
    s.assert_restored();
}

/// A command that never ends (`sleep 600`) holds nothing up: each key is
/// drawn within the bound; `:q!` exits at once, the sleep is killed and
/// the terminal restored.
#[test]
fn a_hung_command_keeps_typing_responsive() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("doc.txt"), "abc\n").unwrap();
    let mut s = Session::start_in(dir.path(), &[Path::new("doc.txt")], &[]);
    s.wait_ready();
    // The shell prints its pid, then becomes the sleep.
    compile(&mut s, "echo pid $$; exec sleep 600");
    let pid = printed_pid(&mut s);
    let _stray = Stray(pid, "sleep");
    s.wait_until("the sleep", |_| runs(pid, "sleep"));
    type_the_alphabet(&mut s, "abc");
    let start = Instant::now();
    s.send(b":q!\r");
    let status = s.wait_exit();
    assert!(status.success(), "{status:?}: {}", s.stderr());
    assert!(
        start.elapsed() < Duration::from_secs(4),
        "{:?}",
        start.elapsed()
    );
    s.wait_until("the sleep gone", |_| !runs(pid, "sleep"));
    s.assert_restored();
}

/// A command flooding output (`yes`) holds nothing up: it writes far more
/// than the 64 KiB a frame takes, so the main loop can still be taking
/// its output (frame after frame, without a new wake) while the keys
/// arrive. Each key is drawn within the bound. Stopped from the pane
/// (`C-c`), the end shows the note that the output was cut at 16 MiB.
/// The app's latency log shows that the real main loop never had more
/// than one runner wake queued (the one-wake bound).
#[test]
fn a_flooding_command_keeps_typing_responsive() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("doc.txt"), "abc\n").unwrap();
    let log = dir.path().join("latency.jsonl");
    let mut s = Session::start_in(
        dir.path(),
        &[Path::new("doc.txt")],
        &[("FLASH_LATENCY_LOG", log.to_str().unwrap())],
    );
    s.wait_ready();
    compile(&mut s, "echo pid $$; exec yes 'a.c:1:1: flood'");
    let pid = printed_pid(&mut s);
    let _stray = Stray(pid, "yes");
    type_the_alphabet(&mut s, "abc");
    assert!(runs(pid, "yes"), "still flooding after the keys");
    // Into the pane below (`C-w j`), and `C-c` stops the run there.
    let before = s.text().len();
    s.send(b"\x17j");
    s.wait_until("the pane focused", |s| {
        unstyled(&s.text()[before..]).contains("*compilation*")
    });
    s.send(b"\x03");
    s.wait_until("the stop", |s| {
        unstyled(&s.text()[before..]).contains("stopped in ")
    });
    assert!(!runs(pid, "yes"), "yes stopped");
    // The view stays at the top (Emacs's default): `g e` shows the end,
    // the note above the finish line.
    let before = s.text().len();
    s.send(b"ge");
    s.wait_until("the cut note", |s| {
        unstyled(&s.text()[before..]).contains("output cut at 16 MiB: ")
    });
    s.send(b":q!\r");
    let status = s.wait_exit();
    assert!(status.success(), "{status:?}: {}", s.stderr());
    s.assert_restored();
    let log = fs::read_to_string(&log).unwrap();
    let run = log
        .lines()
        .find(|l| l.contains(r#""source":"run""#))
        .unwrap_or_else(|| panic!("no run line in {log:?}"));
    assert!(
        run.contains(r#""most_wakes_queued":1,"#),
        "one wake was queued, never two: {run}"
    );
}

/// A command that writes to Flash's terminal (`/dev/tty`, as a password
/// prompt does) puts text on the screen that is in no pane. When the run
/// ends, the next frame clears the screen and draws everything again.
#[test]
fn a_run_that_wrote_to_the_terminal_is_cleared_when_it_ends() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("doc.txt"), "abc\n").unwrap();
    // The pty must be the editor's controlling terminal for `/dev/tty`.
    let mut s = Session::spawn(&[Path::new("doc.txt")], &[], None, true, Some(dir.path()));
    s.wait_ready();
    // The command waits for `go`, so its write comes after the frame that
    // shows the output pane (which clears the screen itself: a resize).
    compile(
        &mut s,
        "while [ ! -e go ]; do sleep 0.01; done; printf STRAY >/dev/tty",
    );
    let before = s.text().len();
    fs::write(dir.path().join("go"), "").unwrap();
    s.wait_until("the finish line", |s| {
        unstyled(&s.text()[before..]).contains("finished in ")
    });
    // The child wrote before it exited, so before the frame of the end,
    // which has arrived and clears the screen first.
    let text = s.text();
    let stray = before + text[before..].find("STRAY").expect("STRAY written");
    assert!(
        text[stray..].contains("\x1b[2J"),
        "no clear after STRAY: {:?}",
        &text[stray..]
    );
    s.send(b":q!\r");
    let status = s.wait_exit();
    assert!(status.success(), "{status:?}: {}", s.stderr());
    s.assert_restored();
}

/// `% | sort`: the selection is replaced with the command's output; one
/// `u` puts the text back.
#[test]
fn a_pipe_filter_replaces_the_selection() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("fruit.txt"), "cherry\nbanana\napple\n").unwrap();
    let mut s = Session::start_in(dir.path(), &[Path::new("fruit.txt")], &[]);
    s.wait_ready();
    s.send(b"%|sort\r");
    s.wait_until("the sorted text", |s| {
        let f = last_frame(&s.text());
        in_order(&f, &["apple", "banana", "cherry"]) && f.contains(":**-")
    });
    s.send(b"u");
    s.wait_until("the text back", |s| {
        let f = last_frame(&s.text());
        in_order(&f, &["cherry", "banana", "apple"]) && !f.contains(":**-")
    });
    s.send(b":q\r");
    let status = s.wait_exit();
    assert!(status.success(), "{status:?}: {}", s.stderr());
    s.assert_restored();
}

/// Stage 11c-2: the buffer picker through the real binary. The query and
/// `ret` arrive in one write, before the picker worker has answered: the
/// accept waits for the match and opens `a.txt`, so the edit after it
/// lands there.
#[test]
fn a_picker_accept_typed_ahead_of_its_match_opens_the_item() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a.txt"), "alpha\n").unwrap();
    fs::write(dir.path().join("b.txt"), "beta\n").unwrap();
    let mut s = Session::start_in(dir.path(), &[Path::new("a.txt")], &[]);
    s.wait_ready();
    s.send(b":o b.txt\r");
    s.wait_until("b.txt open", |s| unstyled(&s.text()).contains("beta"));
    let before = s.output.lock().unwrap().len();
    s.send(b" ba\r");
    s.wait_until("the picker open, then closed", |s| {
        let after = unstyled(&String::from_utf8_lossy(
            &s.output.lock().unwrap()[before..],
        ));
        after.contains("PICKER") && after.contains("<N>")
    });
    s.send(b"ix\x03:w\r");
    let a = dir.path().join("a.txt");
    s.wait_until("a.txt saved", |_| {
        fs::read_to_string(&a).is_ok_and(|t| t == "xalpha\n")
    });
    assert_eq!(
        fs::read_to_string(dir.path().join("b.txt")).unwrap(),
        "beta\n"
    );
    s.wait_saved();
    s.send(b":q\r");
    let status = s.wait_exit();
    assert!(status.success(), "{status:?}: {}", s.stderr());
    s.assert_restored();
}

/// Stage 11c-2: `space f` walks from the workspace root (the directory
/// with `.git`, above the working directory), skips what `.gitignore`
/// lists, previews the current file, and opens the one picked.
#[test]
fn space_f_walks_the_workspace_and_opens_a_file() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join(".git")).unwrap();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join(".gitignore"), "skipped.txt\n").unwrap();
    fs::write(root.join("skipped.txt"), "no\n").unwrap();
    fs::write(root.join("top.txt"), "top line\n").unwrap();
    fs::write(root.join("src/main.txt"), "main line\n").unwrap();
    let mut s = Session::start_in(&root.join("src"), &[Path::new("main.txt")], &[]);
    s.wait_ready();
    s.wait_until("main.txt shown", |s| {
        unstyled(&s.text()).contains("main line")
    });
    let before = s.output.lock().unwrap().len();
    s.send(b" f");
    s.wait_until("the walk listed and the preview read", |s| {
        let after = unstyled(&String::from_utf8_lossy(
            &s.output.lock().unwrap()[before..],
        ));
        after.contains("src/main.txt") && after.contains("top.txt") && after.contains("2/2")
    });
    let after = unstyled(&String::from_utf8_lossy(
        &s.output.lock().unwrap()[before..],
    ));
    assert!(!after.contains("skipped"), "{after:?}");
    // The preview shows `top line` too: wait for the picker to close.
    let before = s.output.lock().unwrap().len();
    s.send(b"top\r");
    s.wait_until("top.txt open, the picker closed", |s| {
        let after = unstyled(&String::from_utf8_lossy(
            &s.output.lock().unwrap()[before..],
        ));
        after.contains("<N>") && after.contains("top.txt")
    });
    s.send(b"ix\x03:w\r");
    let top = root.join("top.txt");
    s.wait_until("top.txt saved", |_| {
        fs::read_to_string(&top).is_ok_and(|t| t == "xtop line\n")
    });
    s.wait_saved();
    s.send(b":q\r");
    let status = s.wait_exit();
    assert!(status.success(), "{status:?}: {}", s.stderr());
    s.assert_restored();
}

/// Owner review: `space f needle ret` typed while the walk still scans.
/// The first results have no row (0/0); the accept waits for the row the
/// walk lists last instead of being spent on them.
#[test]
fn an_accept_typed_during_a_walk_opens_the_file_listed_later() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for d in 0..20 {
        let sub = root.join(format!("d{d:02}"));
        fs::create_dir(&sub).unwrap();
        for f in 0..1000 {
            fs::File::create(sub.join(format!("f{f:04}"))).unwrap();
        }
    }
    fs::create_dir(root.join("zz")).unwrap();
    fs::write(root.join("zz/needle.txt"), "found it\n").unwrap();
    fs::write(root.join("start.txt"), "start\n").unwrap();
    let mut s = Session::start_in(root, &[Path::new("start.txt")], &[]);
    s.wait_ready();
    s.wait_until("start.txt shown", |s| unstyled(&s.text()).contains("start"));
    let before = s.output.lock().unwrap().len();
    s.send(b" fneedle\r");
    s.wait_until("needle.txt open, the picker closed", |s| {
        let after = unstyled(&String::from_utf8_lossy(
            &s.output.lock().unwrap()[before..],
        ));
        after.contains("<N>") && after.contains("needle.txt")
    });
    s.send(b":q\r");
    let status = s.wait_exit();
    assert!(status.success(), "{status:?}: {}", s.stderr());
    s.assert_restored();
}

/// Stage 11c-2: `space /` searches the working directory 275 ms after
/// the query last changed; picking a result opens its file with the whole
/// line selected, so `d` deletes the line.
#[test]
fn space_slash_searches_and_selects_the_line() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("start.txt"), "start\n").unwrap();
    fs::write(root.join("other.txt"), "keep\nthe Needle line\nkeep too\n").unwrap();
    let mut s = Session::start_in(root, &[Path::new("start.txt")], &[]);
    s.wait_ready();
    s.wait_until("start.txt shown", |s| unstyled(&s.text()).contains("start"));
    let before = s.text().len();
    // Smart case: a lowercase query finds `Needle`.
    s.send(b" /needle");
    s.wait_until("the result", |s| {
        let after = unstyled(&s.text()[before..]);
        after.contains("other.txt:2") && after.contains("1/1")
    });
    let before = s.text().len();
    s.send(b"\r");
    s.wait_until("other.txt open, the picker closed", |s| {
        let after = unstyled(&s.text()[before..]);
        after.contains("<N>") && after.contains("other.txt")
    });
    s.send(b"d:w\r");
    let other = root.join("other.txt");
    s.wait_until("the line deleted and saved", |_| {
        fs::read_to_string(&other).is_ok_and(|t| t == "keep\nkeep too\n")
    });
    s.wait_saved();
    s.send(b":q\r");
    let status = s.wait_exit();
    assert!(status.success(), "{status:?}: {}", s.stderr());
    s.assert_restored();
}

/// Stage 11c-2's gate: `space f` on a 100,000-file tree, the query typed
/// a key at a time while the walk streams. Returns the latency log and
/// what the screen showed after the keys.
fn pick_in_a_big_tree() -> String {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for d in 0..100 {
        let sub = root.join(format!("d{d:03}"));
        fs::create_dir(&sub).unwrap();
        for f in 0..1000 {
            fs::File::create(sub.join(format!("f{f:04}.rs"))).unwrap();
        }
    }
    fs::create_dir(root.join("zz")).unwrap();
    fs::write(root.join("zz/zq7pick_target.rs"), "fn target() {}\n").unwrap();
    fs::write(root.join("start.txt"), "start\n").unwrap();
    let log = root.join("latency.jsonl");
    let mut s = Session::start_in(
        root,
        &[Path::new("start.txt")],
        &[("FLASH_LATENCY_LOG", log.to_str().unwrap())],
    );
    s.wait_ready();
    s.wait_until("start.txt shown", |s| unstyled(&s.text()).contains("start"));
    let before = s.text().len();
    s.send(b" f");
    // A key at a time, while the walk still lists.
    for c in "zq7pick".bytes() {
        std::thread::sleep(Duration::from_millis(5));
        s.send(&[c]);
    }
    s.wait_until("the walk done, the target first", |s| {
        let after = unstyled(&s.text()[before..]);
        after.contains("1/100002") && after.contains("zq7pick_target.rs")
    });
    let screen = last_frame(&s.text()[before..]);
    let before = s.text().len();
    s.send(b"\x1b");
    s.wait_until("the picker closed", |s| {
        s.text()[before..].contains("<N>")
    });
    s.send(b":q!\r");
    let status = s.wait_exit();
    assert!(status.success(), "{status:?}: {}", s.stderr());
    s.assert_restored();
    let log = fs::read_to_string(&log).unwrap();
    format!("{log}\n--- screen ---\n{screen}")
}

/// The number after `"key":` in the log line holding `source`.
fn log_field(log: &str, source: &str, key: &str) -> u64 {
    let line = log
        .lines()
        .find(|l| l.contains(&format!(r#""source":"{source}""#)))
        .unwrap_or_else(|| panic!("no {source} line in {log}"));
    let at = line.find(&format!(r#""{key}":"#)).unwrap() + key.len() + 3;
    line[at..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>()
        .parse()
        .unwrap()
}

#[test]
fn a_100k_file_tree_is_listed_without_blocking_input() {
    let out = pick_in_a_big_tree();
    let screen = out.split("--- screen ---").nth(1).unwrap();
    // The typed query in the minibuffer, and the target as the first row
    // of the list under it (the mode-line above names the previewed one).
    let query = screen.find("Find file: zq7pick").expect(screen);
    let list = &screen[query + "Find file: zq7pick".len()..];
    let first = list.find("zq7pick_target.rs").expect("the target row");
    assert!(!list[..first].contains(".rs"), "the target is the first row");
    // Each key's latency (read to flush), from the app's own log: under
    // 2 ms at p99 in a release build; a debug build is held to 10 ms.
    // The total's p99 (`p99_ns` at the top level, before the stages).
    let p99 = log_field(&out, "interactive", "p99_ns");
    let bound = if cfg!(debug_assertions) {
        10_000_000
    } else {
        2_000_000
    };
    assert!(p99 < bound, "key p99 {p99} ns");
}

#[test]
fn queued_picker_messages_stay_within_bound() {
    let out = pick_in_a_big_tree();
    // The walk's 100,002 items took many frames, yet at most one picker
    // wake was ever queued.
    assert!(log_field(&out, "picker", "items") >= 100_002, "{out}");
    assert!(log_field(&out, "picker", "takes") >= 13, "{out}");
    assert_eq!(log_field(&out, "picker", "most_wakes_queued"), 1, "{out}");
}

/// `text` without its CSI escape sequences (styles split drawn text).
fn unstyled(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            // Parameters and intermediates, then one final byte.
            for c in chars.by_ref() {
                if ('\x40'..='\x7e').contains(&c) {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// The row (1-based) the last cursor move before byte `at` of `text`
/// went to (`ESC [ row ; col H`).
fn row_at(text: &str, at: usize) -> Option<u32> {
    let mut end = at;
    // Back over style escapes to the last cursor move.
    while let Some(start) = text[..end].rfind("\u{1b}[") {
        let params = &text[start + 2..at];
        let digits = params.find(|c: char| !c.is_ascii_digit() && c != ';');
        if let Some(i) = digits
            && params[i..].starts_with('H')
            && let Some((row, _)) = params[..i].split_once(';')
        {
            return row.parse().ok();
        }
        end = start;
    }
    None
}

/// `name` on `PATH`.
fn which(name: &str) -> Result<std::path::PathBuf, ()> {
    let path = std::env::var_os("PATH").ok_or(())?;
    std::env::split_paths(&path)
        .map(|d| d.join(name))
        .find(|p| p.is_file())
        .ok_or(())
}

/// Stage 14: the agent plugin through the real main loop: its dock, its
/// prompt, a fake Claude Code's streamed turn, and the edited file's
/// buffer reloaded.
#[test]
fn the_agent_runs_a_turn_in_the_real_editor() {
    let dir = tempfile::tempdir().unwrap();
    let t = fs::canonicalize(dir.path()).unwrap();
    let doc = t.join("a.txt");
    fs::write(&doc, "one\n").unwrap();
    let fake = t.join("fake-claude");
    fs::write(
        &fake,
        format!(
            r#"#!/bin/sh
while IFS= read -r line; do
  echo '{{"type":"system","subtype":"init","session_id":"s-1","model":"fake"}}'
  echo '{{"type":"assistant","message":{{"id":"m1","content":[{{"type":"text","text":"Editing now."}}]}}}}'
  printf 'two\n' > "{doc}"
  echo '{{"type":"assistant","message":{{"id":"m2","content":[{{"type":"tool_use","id":"t1","name":"Edit","input":{{"file_path":"{doc}"}}}}]}}}}'
  echo '{{"type":"user","message":{{"content":[{{"type":"tool_result","tool_use_id":"t1","content":"ok"}}]}}}}'
  echo '{{"type":"result","subtype":"success","is_error":false,"result":"x","total_cost_usd":0.5,"num_turns":3}}'
done
"#,
            doc = doc.display()
        ),
    )
    .unwrap();
    Command::new("chmod")
        .args(["+x", &fake.display().to_string()])
        .status()
        .unwrap();
    let config = write_files(
        &t,
        &[(
            "config.toml",
            &format!(
                "[plugins]\nenabled = [\"agent\"]\n[plugins.agent]\nallow = [\"run:{}\", \"fs.read:{}\"]\n",
                fake.display(),
                t.display()
            ),
        )],
    );
    let mut s = Session::start_in(&t, &[Path::new("--config"), &config, &doc], &[]);
    s.wait_ready();
    s.send(b" a");
    // The dock's own title, not the status line's buffer name: that one
    // is shortened when the config message (with the temporary
    // directory's path, of any length) fills the line.
    s.wait_until("the dock", |s| s.text().contains("C-c stop"));
    s.send(format!(":set agent-program {}\r", fake.display()).as_bytes());
    s.send(b"i");
    s.wait_until("the prompt", |s| s.text().contains("ask:"));
    s.send(b"fix it\r");
    s.wait_until("the turn", |s| s.text().contains("3 turns"));
    s.wait_until("the reload", |s| s.text().contains("reloaded"));
    let out = s.text();
    assert!(
        out.contains("Editing now.") && out.contains("Edit "),
        "{out:?}"
    );
    // agent-files signed the changed line (its status segment shows when
    // the file's view has the focus).
    s.wait_until("the sign", |s| s.text().contains("▎"));
    // The first :q! closes the focused dock, the second the editor.
    s.send(b"\x1b:q!\r:q!\r");
    assert!(s.wait_exit().success());
}

/// `:cd` (owner 2026-12-02): a file opened before keeps its place, a
/// relative path opened after is found in the new directory.
#[test]
fn cd_keeps_open_files_and_opens_new_ones_from_the_new_directory() {
    let dir = tempfile::tempdir().unwrap();
    let top = fs::canonicalize(dir.path()).unwrap();
    fs::create_dir(top.join("sub")).unwrap();
    fs::write(top.join("a.txt"), "abc\n").unwrap();
    let mut s = Session::start_in(&top, &[Path::new("a.txt")], &[]);
    s.wait_ready();
    // The save is asked right after the change, before it is done.
    s.send(b":cd sub\rix\x03:w\r");
    s.wait_until("the save", |s| s.text().matches("saved").count() >= 1);
    s.send(b":o new.txt\r");
    s.wait_until("the new file", |s| s.text().contains("new file"));
    s.send(b"in\x03:w\r");
    s.wait_until("the second save", |s| {
        s.text().matches("saved").count() >= 2
    });
    s.send(b":q\r");
    let status = s.wait_exit();
    assert!(status.success(), "{status:?}: {}", s.stderr());
    assert_eq!(fs::read_to_string(top.join("a.txt")).unwrap(), "xabc\n");
    assert!(!top.join("sub/a.txt").exists());
    assert_eq!(fs::read_to_string(top.join("sub/new.txt")).unwrap(), "n");
    assert!(!top.join("new.txt").exists());
    s.assert_restored();
}

/// `:cd` suggestions are there for a Tab typed straight after the name
/// (keys in one burst, as a fast typist or a paste sends them).
#[test]
fn cd_completes_a_directory_typed_in_one_burst() {
    let dir = tempfile::tempdir().unwrap();
    let top = fs::canonicalize(dir.path()).unwrap();
    fs::create_dir_all(top.join("src/deep")).unwrap();
    fs::create_dir(top.join("docs")).unwrap();
    fs::write(top.join("a.txt"), "abc\n").unwrap();
    let mut s = Session::start_in(&top, &[Path::new("a.txt")], &[]);
    s.wait_ready();
    s.send(b":cd sr\t\t\r:o n.txt\r");
    s.wait_until("the new file", |s| s.text().contains("new file"));
    s.send(b"in\x03:w\r");
    s.wait_until("the save", |s| s.text().contains("saved"));
    assert!(!s.text().contains("No such file"), "{:?}", s.text());
    assert_eq!(fs::read_to_string(top.join("src/deep/n.txt")).unwrap(), "n");
}
