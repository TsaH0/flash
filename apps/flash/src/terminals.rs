//! Plugin terminals (Stage 13d-2 D8): per terminal buffer, an
//! `alacritty_terminal` emulator, a pseudo-terminal and its reader thread
//! (alacritty's `EventLoop`). The core holds only a [`TermScreen`] per
//! buffer; [`Terminals::refresh`] copies the emulator's visible grid into
//! it, once a frame, for the terminals that drew since.
//!
//! - **Wakes:** the reader thread asks the main loop to look at most once
//!   between two refreshes ([`TermMsg::Wakeup`]); the program's answers
//!   to queries (`CSI 6n`, …) go straight back to its PTY.
//! - **Exit:** [`TermMsg::Exit`] once the program ended and its last
//!   output was read; the main loop takes the entry ([`Terminals::exited`])
//!   and runs the plugin's `on_exit`.
//! - **Kill** (the buffer closed, `ed:terminal_kill`, an unload): SIGHUP
//!   to the program's process group, SIGKILL after [`KILL_GRACE`] if it is
//!   still there. The exit is reported as any other.
//! - **Not here** *(13d calls)*: scrollback (none is kept), the mouse,
//!   the clipboard (OSC 52), colour queries (OSC 4/10/11).

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, EventLoopSender, Msg};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::tty;
use alacritty_terminal::vte::ansi::{Color as AColor, NamedColor};
use compact_str::CompactString;
use flash_core::term::{TermCell, TermScreen};
use flash_core::theme::{Attributes, Color, Style};
use flash_core::{DocumentId, Editor, Effects, Owner};

/// How long a killed program has after SIGHUP before SIGKILL.
pub const KILL_GRACE: Duration = Duration::from_secs(1);

/// What a terminal's threads tell the main loop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TermMsg {
    /// The terminal drew: refresh before the next frame.
    Wakeup(DocumentId),
    /// The program ended, with this exit code if it exited.
    Exit(DocumentId, Option<i32>),
}

type Deliver = Arc<Mutex<Box<dyn FnMut(TermMsg) -> bool + Send>>>;

/// What a terminal's reader thread and the main loop share.
#[derive(Default)]
struct Shared {
    /// Drew since the last refresh (a wake is queued).
    dirty: AtomicBool,
    /// The exit was reported.
    exited: AtomicBool,
    /// The program's exit code, once alacritty read its status.
    code: Mutex<Option<i32>>,
    title: Mutex<String>,
    /// The size the PTY has, for `CSI 18t`.
    size: Mutex<(u16, u16)>,
    /// The reader thread's channel, for the program's answers.
    sender: OnceLock<EventLoopSender>,
}

/// The emulator's events, on the reader thread.
#[derive(Clone)]
struct Listener {
    doc: DocumentId,
    deliver: Deliver,
    shared: Arc<Shared>,
}

impl Listener {
    fn send(&self, msg: TermMsg) {
        if let Ok(mut d) = self.deliver.lock() {
            d(msg);
        }
    }

    fn wake(&self) {
        if !self.shared.dirty.swap(true, Ordering::AcqRel) {
            self.send(TermMsg::Wakeup(self.doc));
        }
    }

    fn exit(&self) {
        let code = self.shared.code.lock().ok().and_then(|c| *c);
        if !self.shared.exited.swap(true, Ordering::AcqRel) {
            // The last screen first.
            self.shared.dirty.store(true, Ordering::Release);
            self.send(TermMsg::Exit(self.doc, code));
        }
    }

    fn answer(&self, bytes: Vec<u8>) {
        if let Some(sender) = self.shared.sender.get() {
            let _ = sender.send(Msg::Input(Cow::Owned(bytes)));
        }
    }
}

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        match event {
            Event::Wakeup | Event::MouseCursorDirty | Event::CursorBlinkingChange => self.wake(),
            Event::Title(t) => {
                if let Ok(mut title) = self.shared.title.lock() {
                    *title = t;
                }
                self.wake();
            }
            Event::ResetTitle => {
                if let Ok(mut title) = self.shared.title.lock() {
                    title.clear();
                }
                self.wake();
            }
            Event::PtyWrite(text) => self.answer(text.into_bytes()),
            Event::TextAreaSizeRequest(format) => {
                let (cols, rows) = self.shared.size.lock().map_or((80, 24), |s| *s);
                self.answer(format(window(cols, rows)).into_bytes());
            }
            // Before the last output is read: the exit waits for `Exit`.
            Event::ChildExit(status) => {
                if let Ok(mut code) = self.shared.code.lock() {
                    *code = status.code();
                }
            }
            // The program ended and its output was read.
            Event::Exit => self.exit(),
            Event::Bell
            | Event::ClipboardStore(..)
            | Event::ClipboardLoad(..)
            | Event::ColorRequest(..) => {}
        }
    }
}

/// A grid size, for `Term::new` and `Term::resize`.
struct Size {
    cols: usize,
    rows: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }

    fn screen_lines(&self) -> usize {
        self.rows
    }

    fn columns(&self) -> usize {
        self.cols
    }
}

fn window(cols: u16, rows: u16) -> WindowSize {
    WindowSize {
        num_lines: rows,
        num_cols: cols,
        cell_width: 1,
        cell_height: 1,
    }
}

/// A live terminal.
struct Entry {
    owner: Owner,
    /// Its exit's job ID, for the plugin's `on_exit`.
    id: u64,
    term: Arc<FairMutex<Term<Listener>>>,
    sender: EventLoopSender,
    /// The program's process group.
    pid: u32,
    shared: Arc<Shared>,
    size: (u16, u16),
    killed: bool,
}

/// A terminal to start: the checked program and its environment.
pub struct Start {
    pub owner: Owner,
    pub id: u64,
    pub doc: DocumentId,
    pub run: crate::procs::Checked,
    pub env: Vec<(String, String)>,
    pub size: (u16, u16),
}

/// Every plugin terminal, by its buffer.
pub struct Terminals {
    deliver: Deliver,
    live: HashMap<DocumentId, Entry>,
}

impl Terminals {
    /// `deliver` gets each [`TermMsg`] (from the terminals' threads).
    pub fn new(deliver: impl FnMut(TermMsg) -> bool + Send + 'static) -> Terminals {
        Terminals {
            deliver: Arc::new(Mutex::new(Box::new(deliver))),
            live: HashMap::new(),
        }
    }

    /// Starts `start.run` in a new PTY for `start.doc`.
    pub fn start(&mut self, start: Start) -> Result<(), String> {
        let Start {
            owner,
            id,
            doc,
            run,
            env,
            size: (cols, rows),
        } = start;
        let (cols, rows) = (cols.max(2), rows.max(1));
        let shared = Arc::new(Shared {
            size: Mutex::new((cols, rows)),
            ..Shared::default()
        });
        let listener = Listener {
            doc,
            deliver: Arc::clone(&self.deliver),
            shared: Arc::clone(&shared),
        };
        let mut vars: HashMap<String, String> = HashMap::new();
        vars.insert("TERM".into(), "xterm-256color".into());
        vars.insert("COLORTERM".into(), "truecolor".into());
        vars.extend(env);
        let options = tty::Options {
            shell: Some(tty::Shell::new(
                run.program.to_string_lossy().into_owned(),
                run.args,
            )),
            working_directory: Some(run.cwd),
            drain_on_exit: true,
            env: vars,
        };
        let pty = tty::new(&options, window(cols, rows), 0)
            .map_err(|e| format!("terminal: {}: {e}", run.program.display()))?;
        let pid = pty.child().id();
        let config = Config {
            scrolling_history: 0,
            ..Config::default()
        };
        let term = Term::new(
            config,
            &Size {
                cols: usize::from(cols),
                rows: usize::from(rows),
            },
            listener.clone(),
        );
        let term = Arc::new(FairMutex::new(term));
        let event_loop = EventLoop::new(Arc::clone(&term), listener, pty, true, false)
            .map_err(|e| format!("terminal: {e}"))?;
        let sender = event_loop.channel();
        let _ = shared.sender.set(sender.clone());
        // Detached: the thread drops the PTY (and reaps the program) when
        // it ends, never the main loop.
        drop(event_loop.spawn());
        self.live.insert(
            doc,
            Entry {
                owner,
                id,
                term,
                sender,
                pid,
                shared,
                size: (cols, rows),
                killed: false,
            },
        );
        Ok(())
    }

    /// Whether `doc`'s program runs (it has not been reported ended).
    pub fn knows(&self, doc: DocumentId) -> bool {
        self.live.contains_key(&doc)
    }

    /// Bytes for `doc`'s program.
    pub fn write(&self, doc: DocumentId, bytes: Vec<u8>) {
        if let Some(e) = self.live.get(&doc)
            && !bytes.is_empty()
        {
            let _ = e.sender.send(Msg::Input(Cow::Owned(bytes)));
        }
    }

    /// Sizes `doc`'s PTY and emulator to `cols × rows`, if that changes it.
    pub fn resize(&mut self, doc: DocumentId, cols: u16, rows: u16) {
        let (cols, rows) = (cols.max(2), rows.max(1));
        let Some(e) = self.live.get_mut(&doc) else {
            return;
        };
        if e.size == (cols, rows) {
            return;
        }
        e.size = (cols, rows);
        if let Ok(mut s) = e.shared.size.lock() {
            *s = (cols, rows);
        }
        e.term.lock().resize(Size {
            cols: usize::from(cols),
            rows: usize::from(rows),
        });
        let _ = e.sender.send(Msg::Resize(window(cols, rows)));
        if !e.shared.dirty.swap(true, Ordering::AcqRel)
            && let Ok(mut d) = self.deliver.lock()
        {
            d(TermMsg::Wakeup(doc));
        }
    }

    /// Sizes every terminal to the panes showing it.
    pub fn sync_sizes(&mut self, sizes: &[(DocumentId, u16, u16)]) {
        for &(doc, cols, rows) in sizes {
            self.resize(doc, cols, rows);
        }
    }

    /// Ends `doc`'s program: SIGHUP to its group, SIGKILL after
    /// [`KILL_GRACE`] unless it exited. Its exit is reported as usual.
    pub fn kill(&mut self, doc: DocumentId) {
        if let Some(e) = self.live.get_mut(&doc)
            && !e.killed
        {
            e.killed = true;
            hang_up(e.pid, Arc::clone(&e.shared));
        }
    }

    /// Kills every terminal of `owner` (it unloaded).
    pub fn kill_owner(&mut self, owner: Owner) {
        let theirs: Vec<DocumentId> = self
            .live
            .iter()
            .filter(|(_, e)| e.owner == owner)
            .map(|(&d, _)| d)
            .collect();
        for doc in theirs {
            self.kill(doc);
        }
    }

    /// Live terminals of `owner`.
    pub fn running(&self, owner: Owner) -> usize {
        self.live.values().filter(|e| e.owner == owner).count()
    }

    /// `doc`'s screen now.
    pub fn snapshot(&self, doc: DocumentId) -> Option<TermScreen> {
        let e = self.live.get(&doc)?;
        let title = e.shared.title.lock().map(|t| t.clone()).unwrap_or_default();
        let term = e.term.lock();
        Some(screen_of(&term, title))
    }

    /// Copies the screens of the terminals that drew since the last call,
    /// and that a pane shows, into the editor. A hidden one stays dirty
    /// (and sends no more wakes) until a pane shows it again: its grid is
    /// not copied for nothing (review of 13e).
    pub fn refresh(&self, editor: &mut Editor) -> Effects {
        if self.live.is_empty()
            || !self
                .live
                .values()
                .any(|e| e.shared.dirty.load(Ordering::Acquire))
        {
            return Effects::default();
        }
        let shown: Vec<DocumentId> = editor
            .terminal_sizes()
            .into_iter()
            .map(|(d, _, _)| d)
            .collect();
        let mut fx = Effects::default();
        for (&doc, e) in &self.live {
            if shown.contains(&doc)
                && e.shared.dirty.swap(false, Ordering::AcqRel)
                && let Some(screen) = self.snapshot(doc)
            {
                fx = fx.or(editor.set_terminal_screen(doc, screen));
            }
        }
        fx
    }

    /// `doc`'s program ended: its last screen goes to the editor, marked
    /// ended, and its entry goes. The owner and job ID, for `on_exit`.
    pub fn exited(
        &mut self,
        editor: &mut Editor,
        doc: DocumentId,
        code: Option<i32>,
    ) -> Option<(Owner, u64)> {
        let mut screen = self.snapshot(doc)?;
        let e = self.live.remove(&doc)?;
        screen.exited = Some(code);
        screen.cursor = None;
        editor.set_terminal_screen(doc, screen);
        Some((e.owner, e.id))
    }
}

impl Drop for Terminals {
    /// Flash is quitting: every program goes.
    fn drop(&mut self) {
        for e in self.live.values() {
            if let Some(group) = pid_of(e.pid) {
                let _ = rustix::process::kill_process_group(group, rustix::process::Signal::HUP);
            }
            let _ = e.sender.send(Msg::Shutdown);
        }
    }
}

fn pid_of(pid: u32) -> Option<rustix::process::Pid> {
    let raw = i32::try_from(pid).ok().filter(|&p| p > 1)?;
    rustix::process::Pid::from_raw(raw)
}

/// SIGHUP to `pid`'s group now, SIGKILL after [`KILL_GRACE`] unless its
/// exit was reported meanwhile.
fn hang_up(pid: u32, shared: Arc<Shared>) {
    use rustix::process::{Signal, kill_process_group};
    let Some(group) = pid_of(pid) else {
        return;
    };
    let _ = kill_process_group(group, Signal::HUP);
    std::thread::spawn(move || {
        std::thread::sleep(KILL_GRACE);
        if !shared.exited.load(Ordering::Acquire) {
            let _ = kill_process_group(group, Signal::KILL);
        }
    });
}

/// An emulator colour as a theme colour: the 16 named ones (and their
/// dim forms) as ANSI, the default foreground and background as the
/// pane's own.
fn color(c: AColor) -> (Color, bool) {
    match c {
        AColor::Spec(rgb) => (Color::Rgb(rgb.r, rgb.g, rgb.b), false),
        AColor::Indexed(i) if i < 16 => (Color::Ansi(i), false),
        AColor::Indexed(i) => (Color::Indexed(i), false),
        AColor::Named(n) => {
            let i = n as usize;
            let dim = NamedColor::DimBlack as usize;
            if i < 16 {
                (Color::Ansi(i as u8), false)
            } else if (dim..dim + 8).contains(&i) {
                (Color::Ansi((i - dim) as u8), true)
            } else {
                (Color::Reset, n == NamedColor::DimForeground)
            }
        }
    }
}

/// The visible grid of `term` as a screen.
pub fn screen_of<T>(term: &Term<T>, title: String) -> TermScreen {
    let grid = term.grid();
    let cols = u16::try_from(grid.columns()).unwrap_or(u16::MAX);
    let rows = u16::try_from(grid.screen_lines()).unwrap_or(u16::MAX);
    let mut cells = Vec::with_capacity(usize::from(cols) * usize::from(rows));
    for y in 0..rows {
        let row = &grid[Line(i32::from(y))];
        for x in 0..cols {
            let cell = &row[Column(usize::from(x))];
            let (fg, dim_fg) = color(cell.fg);
            let (bg, _) = color(cell.bg);
            let f = cell.flags;
            let mut attributes = Attributes::NONE;
            if !f.is_empty() {
                for (flag, attr) in [
                    (Flags::BOLD, Attributes::BOLD),
                    (Flags::DIM, Attributes::DIM),
                    (Flags::ITALIC, Attributes::ITALIC),
                    (Flags::ALL_UNDERLINES, Attributes::UNDERLINE),
                    (Flags::INVERSE, Attributes::REVERSE),
                    (Flags::STRIKEOUT, Attributes::STRIKE),
                ] {
                    if f.intersects(flag) {
                        attributes = attributes | attr;
                    }
                }
            }
            if dim_fg {
                attributes = attributes | Attributes::DIM;
            }
            let symbol = if f.contains(Flags::WIDE_CHAR_SPACER) {
                CompactString::const_new("")
            } else if f.intersects(Flags::HIDDEN | Flags::LEADING_WIDE_CHAR_SPACER)
                || cell.c.is_control()
                || (cell.c == ' ' && cell.zerowidth().is_none())
            {
                CompactString::const_new(" ")
            } else {
                let mut s = CompactString::default();
                s.push(cell.c);
                for &z in cell.zerowidth().unwrap_or_default() {
                    s.push(z);
                }
                s
            };
            cells.push(TermCell {
                symbol,
                style: Style { fg, bg, attributes },
                wide: f.contains(Flags::WIDE_CHAR),
            });
        }
    }
    let mode = *term.mode();
    let point = grid.cursor.point;
    let cursor = (mode.contains(TermMode::SHOW_CURSOR) && point.line.0 >= 0)
        .then(|| {
            Some((
                u16::try_from(point.column.0).ok()?,
                u16::try_from(point.line.0).ok()?,
            ))
        })
        .flatten();
    TermScreen {
        cols,
        rows,
        cells,
        cursor,
        title,
        bracketed_paste: mode.contains(TermMode::BRACKETED_PASTE),
        app_cursor: mode.contains(TermMode::APP_CURSOR),
        exited: None,
    }
}

#[cfg(test)]
#[path = "terminals_tests.rs"]
mod tests;
