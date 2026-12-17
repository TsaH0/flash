//! The system clipboard for the terminal: `wl-copy`/`wl-paste` on Wayland,
//! `xclip` on X11. Without either (over SSH, say) copying uses OSC 52
//! ([`crate::osc52`]) and the clipboard cannot be read.
//!
//! Off until [`enable`]: only the program itself turns it on, so a test
//! never reads or replaces the user's clipboard.

use std::env;
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::{Arc, OnceLock, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use flash_core::ClipboardReader;

/// How long the clipboard's owner may take to answer.
const TIMEOUT: Duration = Duration::from_millis(500);

/// The most that is read.
const MAX_READ: u64 = 64 * 1024 * 1024;

/// The programs that copy and paste, with their arguments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Tools {
    copy: &'static [&'static str],
    paste: &'static [&'static str],
}

const WAYLAND: Tools = Tools {
    copy: &["wl-copy"],
    paste: &["wl-paste", "--no-newline", "--type", "text"],
};

const X11: Tools = Tools {
    copy: &["xclip", "-selection", "clipboard", "-in"],
    paste: &["xclip", "-selection", "clipboard", "-out"],
};

static TOOLS: OnceLock<Tools> = OnceLock::new();

/// Finds this session's clipboard programs and returns a reader using
/// them; `None` if there are none.
pub fn enable() -> Option<ClipboardReader> {
    let tools = find(
        |name| env::var_os(name).is_some_and(|v| !v.is_empty()),
        |program| {
            env::var_os("PATH")
                .is_some_and(|path| env::split_paths(&path).any(|d| d.join(program).is_file()))
        },
    )?;
    let tools = *TOOLS.get_or_init(|| tools);
    Some(Arc::new(move || paste(tools.paste, TIMEOUT)))
}

/// Copies `text`; `false` if there is no program for it or it failed.
pub fn write(text: &str) -> bool {
    TOOLS
        .get()
        .is_some_and(|tools| copy(tools.copy, text, TIMEOUT))
}

fn find(set: impl Fn(&str) -> bool, installed: impl Fn(&str) -> bool) -> Option<Tools> {
    let usable = |t: &Tools| installed(t.copy[0]) && installed(t.paste[0]);
    [("WAYLAND_DISPLAY", WAYLAND), ("DISPLAY", X11)]
        .into_iter()
        .find(|(var, tools)| set(var) && usable(tools))
        .map(|(_, tools)| tools)
}

fn copy(argv: &[&str], text: &str, timeout: Duration) -> bool {
    let Ok(mut child) = Command::new(argv[0])
        .args(&argv[1..])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    let Some(mut stdin) = child.stdin.take() else {
        return false;
    };
    let text = text.to_owned();
    // On a thread: a program that does not read must not hold the editor.
    thread::spawn(move || {
        let _ = stdin.write_all(text.as_bytes());
    });
    // It returns once a process of its own holds the clipboard.
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if start.elapsed() < timeout => thread::sleep(Duration::from_millis(1)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

fn paste(argv: &[&str], timeout: Duration) -> Result<String, String> {
    let mut child = Command::new(argv[0])
        .args(&argv[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("{}: {e}", argv[0]))?;
    let Some(stdout) = child.stdout.take() else {
        return Err(format!("{}: no output", argv[0]));
    };
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let read = stdout.take(MAX_READ).read_to_end(&mut bytes);
        let _ = tx.send(read.map(|_| bytes));
    });
    let answer = rx.recv_timeout(timeout);
    // Its output ended, or it took too long.
    if answer.is_err() {
        let _ = child.kill();
    }
    let _ = child.wait();
    match answer {
        // Nothing copied, or nothing as text: an empty register.
        Ok(Ok(bytes)) => {
            String::from_utf8(bytes).map_err(|_| "the system clipboard is not UTF-8".to_owned())
        }
        Ok(Err(e)) => Err(format!("{}: {e}", argv[0])),
        Err(_) => Err(format!(
            "the system clipboard did not answer within {} ms",
            timeout.as_millis()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_session_picks_the_programs() {
        let wayland = |v: &str| v == "WAYLAND_DISPLAY";
        assert_eq!(find(wayland, |_| true), Some(WAYLAND));
        assert_eq!(find(|_| true, |p| p == "xclip"), Some(X11));
        assert_eq!(find(|_| true, |_| false), None);
        assert_eq!(find(|_| false, |_| true), None);
    }

    #[test]
    fn programs_are_read_and_bounded() {
        let long = Duration::from_secs(10);
        assert_eq!(paste(&["printf", "a\\nb"], long), Ok("a\nb".to_owned()));
        assert_eq!(paste(&["false"], long), Ok(String::new()));
        assert!(paste(&["no-such-program-here"], long).is_err());
        let start = Instant::now();
        let stuck = paste(&["sleep", "30"], Duration::from_millis(50));
        assert!(stuck.unwrap_err().contains("did not answer"));
        assert!(!copy(&["sleep", "30"], "x", Duration::from_millis(50)));
        assert!(start.elapsed() < long);
        assert!(copy(&["true"], "x", long));
        assert!(!copy(&["false"], "x", long));
    }

    #[test]
    fn off_until_enabled() {
        assert!(!write("text"));
    }
}
