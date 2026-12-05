//! Terminal lifecycle: raw mode, alternate screen, bracketed paste, and the
//! kitty keyboard protocol's disambiguation flag.
//!
//! [`enter`] and [`restore`] are idempotent enough to call around a
//! suspend; [`Guard`] restores on drop (normal exit and error paths);
//! [`install_panic_hook`] restores before the default panic message, so
//! the message is readable and the shell is usable.
//!
//! Only a panic on the thread that installed the hook (the main loop's)
//! restores the terminal. A panic on another thread (a worker) leaves the
//! editor running and drawing, so the terminal stays as it is; its message
//! is held instead of written over the screen, [`worker_panicked`] says
//! one happened, and it is printed once the terminal is restored (Stage
//! 10b #7).
//!
//! # Keyboard protocol
//!
//! Without the kitty protocol an escape sequence split across reads (a
//! slow link, a loaded machine) arrives as Esc followed by literal keys,
//! which in a modal editor leaves insert mode and runs commands. With its
//! disambiguate-escape-codes flag, Esc and modified keys arrive as
//! unambiguous `CSI … u` sequences. The flag is pushed unconditionally (no
//! support query: crossterm's blocks for up to 2 s on a terminal that does
//! not answer); terminals without the protocol ignore the push, a private
//! CSI sequence. [`set_kitty_keyboard`] turns it off (the `kitty-keyboard`
//! option), and every restore path pops it if it was pushed.

use std::io::{self, Write};
use std::panic;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::thread::{self, ThreadId};

use crossterm::event::{
    DisableBracketedPaste, DisableFocusChange, EnableBracketedPaste, EnableFocusChange,
    KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use crossterm::terminal::{self, EnterAlternateScreen, LeaveAlternateScreen};
use crossterm::{execute, queue};

/// Whether [`enter`] pushes the keyboard flag.
static KITTY_WANTED: AtomicBool = AtomicBool::new(true);
/// Whether the flag is pushed now (so restore pops exactly once).
static KITTY_PUSHED: AtomicBool = AtomicBool::new(false);
/// Whether the terminal is entered (between [`enter`] and [`restore`]).
static ENTERED: AtomicBool = AtomicBool::new(false);

/// Raw mode, the alternate screen, bracketed paste, focus reporting
/// (Stage 13a-2), and (unless turned off) the keyboard flag on.
pub fn enter() -> io::Result<()> {
    terminal::enable_raw_mode()?;
    let mut out = io::stdout();
    let kitty = KITTY_WANTED.load(Ordering::Relaxed);
    write_enter(&mut out, kitty)?;
    out.flush()?;
    if kitty {
        KITTY_PUSHED.store(true, Ordering::Relaxed);
    }
    ENTERED.store(true, Ordering::Relaxed);
    Ok(())
}

/// Best-effort restore of everything [`enter`] changed, plus the cursor;
/// safe to call more than once and when [`enter`] did not run.
pub fn restore() {
    ENTERED.store(false, Ordering::Relaxed);
    let pushed = KITTY_PUSHED.swap(false, Ordering::Relaxed);
    let mut out = io::stdout();
    let _ = write_restore(&mut out, pushed);
    let _ = out.flush();
    let _ = terminal::disable_raw_mode();
}

/// Sets whether the keyboard flag is used; while the terminal is entered,
/// pushes or pops it at once (a config reload takes effect immediately).
pub fn set_kitty_keyboard(on: bool) -> io::Result<()> {
    KITTY_WANTED.store(on, Ordering::Relaxed);
    if !ENTERED.load(Ordering::Relaxed) {
        return Ok(());
    }
    switch_kitty(&KITTY_PUSHED, on, &mut io::stdout())
}

/// Pushes or pops the flag on `out` if `pushed` says it is not already in
/// that state, and records the new state only once the write went through
/// (Stage 10b): a push that failed is not popped on restore, and a pop
/// that failed is tried again there.
fn switch_kitty(pushed: &AtomicBool, on: bool, out: &mut impl Write) -> io::Result<()> {
    if on == pushed.load(Ordering::Relaxed) {
        return Ok(());
    }
    if on {
        execute!(out, push_flags())?;
    } else {
        execute!(out, PopKeyboardEnhancementFlags)?;
    }
    pushed.store(on, Ordering::Relaxed);
    Ok(())
}

fn push_flags() -> PushKeyboardEnhancementFlags {
    PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
}

/// The escapes [`enter`] writes.
fn write_enter(out: &mut impl Write, kitty: bool) -> io::Result<()> {
    queue!(
        out,
        EnterAlternateScreen,
        EnableBracketedPaste,
        EnableFocusChange
    )?;
    if kitty {
        queue!(out, push_flags())?;
    }
    Ok(())
}

/// The escapes [`restore`] writes: the keyboard flag is popped first, while
/// still on the alternate screen (kitty keeps a stack per screen).
fn write_restore(out: &mut impl Write, pushed: bool) -> io::Result<()> {
    if pushed {
        queue!(out, PopKeyboardEnhancementFlags)?;
    }
    // Focus reporting off too: here (exit, suspend, the panic hook all
    // restore) so the shell never gets `CSI I` / `CSI O` (owner, 13a).
    queue!(
        out,
        DisableFocusChange,
        DisableBracketedPaste,
        LeaveAlternateScreen,
        crossterm::cursor::SetCursorStyle::DefaultUserShape,
        crossterm::cursor::Show
    )
}

/// Restores the terminal when dropped.
pub struct Guard(());

impl Guard {
    /// [`enter`]s the terminal; if that fails partway, restores it.
    pub fn enter() -> io::Result<Guard> {
        match enter() {
            Ok(()) => Ok(Guard(())),
            Err(e) => {
                restore();
                Err(e)
            }
        }
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        restore();
        print_held_panics();
    }
}

/// The thread whose panic restores the terminal (the one that installed
/// the hook).
static MAIN: OnceLock<ThreadId> = OnceLock::new();
/// Messages of panics on other threads, not yet printed.
static HELD: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Whether a thread other than [`MAIN`] has panicked.
static WORKER_PANICKED: AtomicBool = AtomicBool::new(false);

/// Most held panic messages; later ones are counted only.
const MAX_HELD: usize = 16;

/// Chains a panic hook: on the calling thread (the main loop's) it
/// restores the terminal, prints any held messages, then the default
/// message; on any other thread it only holds the message (module docs).
pub fn install_panic_hook() {
    let _ = MAIN.set(thread::current().id());
    let default = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        if MAIN.get() == Some(&thread::current().id()) {
            restore();
            print_held_panics();
            default(info);
            return;
        }
        WORKER_PANICKED.store(true, Ordering::Relaxed);
        let current = thread::current();
        let payload = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| (*s).to_owned())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "Box<dyn Any>".to_owned());
        let location = info
            .location()
            .map_or_else(String::new, |l| format!(" at {l}"));
        let message = format!(
            "thread '{}' panicked{location}:\n{payload}",
            current.name().unwrap_or("<unnamed>")
        );
        if let Ok(mut held) = HELD.lock()
            && held.len() < MAX_HELD
        {
            held.push(message);
        }
    }));
}

/// Whether a thread other than the main loop's has panicked since the hook
/// was installed (one atomic load).
pub fn worker_panicked() -> bool {
    WORKER_PANICKED.load(Ordering::Relaxed)
}

/// Prints the held panic messages to standard error and forgets them. Call
/// it only once the terminal is restored ([`Guard`] does).
pub fn print_held_panics() {
    let held = match HELD.lock() {
        Ok(mut held) => std::mem::take(&mut *held),
        Err(_) => return,
    };
    let mut err = io::stderr().lock();
    for message in held {
        let _ = writeln!(err, "{message}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PUSH: &str = "\u{1b}[>1u";
    const POP: &str = "\u{1b}[<1u";

    fn text(f: impl FnOnce(&mut Vec<u8>) -> io::Result<()>) -> String {
        let mut out = Vec::new();
        f(&mut out).unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn enter_pushes_the_flag_only_when_wanted() {
        let on = text(|o| write_enter(o, true));
        assert!(on.contains("\u{1b}[?1049h") && on.ends_with(PUSH), "{on:?}");
        let off = text(|o| write_enter(o, false));
        assert!(!off.contains(PUSH), "{off:?}");
    }

    #[test]
    fn focus_reporting_is_enabled_on_enter_and_disabled_on_restore() {
        assert!(text(|o| write_enter(o, false)).contains("\u{1b}[?1004h"));
        for pushed in [false, true] {
            let out = text(|o| write_restore(o, pushed));
            assert!(out.contains("\u{1b}[?1004l"), "{out:?}");
        }
    }

    #[test]
    fn restore_pops_before_leaving_the_alternate_screen() {
        let on = text(|o| write_restore(o, true));
        let pop = on.find(POP).expect("popped");
        assert!(pop < on.find("\u{1b}[?1049l").unwrap(), "{on:?}");
        assert!(!text(|o| write_restore(o, false)).contains(POP));
    }

    /// A writer that refuses everything (a terminal gone).
    struct Broken;

    impl Write for Broken {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::other("gone"))
        }
        fn flush(&mut self) -> io::Result<()> {
            Err(io::Error::other("gone"))
        }
    }

    /// Stage 10b (C, latent): the flag counts as pushed only once the
    /// push was written, and as popped only once the pop was, so restore
    /// never pops a flag that was not pushed (and retries one that was).
    #[test]
    fn the_flag_state_follows_what_was_written() {
        let pushed = AtomicBool::new(false);
        assert!(switch_kitty(&pushed, true, &mut Broken).is_err());
        assert!(
            !pushed.load(Ordering::Relaxed),
            "a failed push is not pushed"
        );
        let mut out = Vec::new();
        switch_kitty(&pushed, true, &mut out).unwrap();
        assert!(pushed.load(Ordering::Relaxed));
        assert!(String::from_utf8(out).unwrap().contains(PUSH));
        assert!(switch_kitty(&pushed, false, &mut Broken).is_err());
        assert!(
            pushed.load(Ordering::Relaxed),
            "a failed pop is still pushed"
        );
        let mut out = Vec::new();
        switch_kitty(&pushed, false, &mut out).unwrap();
        assert!(!pushed.load(Ordering::Relaxed));
        assert!(String::from_utf8(out).unwrap().contains(POP));
        // Already in that state: nothing written.
        let mut out = Vec::new();
        switch_kitty(&pushed, false, &mut out).unwrap();
        assert!(out.is_empty());
    }
}
