//! Plugin terminals (Stage 13d-2 D8): per terminal buffer, a
//! `rio-vt` emulator, a pseudo-terminal (`teletypewriter`), and its reader
//! thread (`rio_vt::performer::Machine`). The core holds only a [`TermScreen`]
//! per buffer; [`Terminals::refresh`] copies the emulator's visible grid into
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
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use compact_str::CompactString;
use dragon_core::term::{TermCell, TermScreen};
use dragon_core::theme::{Attributes, Color, Style};
use dragon_core::{DocumentId, Editor, Effects, Owner};
use rio_vt::ansi::CursorShape;
use rio_vt::config::colors::{AnsiColor, NamedColor};
use rio_vt::corcovado::channel::Sender;
use rio_vt::crosswords::grid::Dimensions;
use rio_vt::crosswords::pos::{Column, Line};
use rio_vt::crosswords::square::{ContentTag, Wide};
use rio_vt::crosswords::style::StyleFlags;
use rio_vt::crosswords::{Crosswords, CrosswordsSize, Mode, TermDamage};
use rio_vt::event::sync::FairMutex;
use rio_vt::event::{EventListener, Msg, RioEvent, WindowId, WindowSize};
use rio_vt::performer::Machine;
use rio_vt::teletypewriter;
use rustc_hash::FxHashMap;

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
    /// The program's exit code, once rio-vt read its status.
    code: Mutex<Option<i32>>,
    title: Mutex<String>,
    /// The size the PTY has, for `CSI 18t`.
    size: Mutex<(u16, u16)>,
    /// The child PID, for peeking exit status with WNOWAIT if PTY EIO beats SIGCHLD.
    pid: OnceLock<u32>,
    /// The reader thread's channel, for the program's answers.
    sender: OnceLock<Sender<Msg>>,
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
        let mut code = self.shared.code.lock().ok().and_then(|c| *c);
        if code.is_none()
            && let Some(&pid) = self.shared.pid.get()
        {
            code = peek_exit_code(pid);
        }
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

#[cfg(unix)]
fn decode_exit_status(raw: i32) -> Option<i32> {
    use std::os::unix::process::ExitStatusExt;
    std::process::ExitStatus::from_raw(raw).code()
}

#[cfg(not(unix))]
fn decode_exit_status(raw: i32) -> Option<i32> {
    Some(raw)
}

#[cfg(unix)]
fn peek_exit_code(pid: u32) -> Option<i32> {
    use rustix::process::{WaitId, WaitIdOptions, waitid};
    let pid = pid_of(pid)?;
    // On Linux, PTY master read() can return EIO microseconds before the
    // exiting child finishes transitioning to zombie. Peek with WNOWAIT so
    // rio-vt's own shutdown() still reaps it cleanly.
    let opts = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT | WaitIdOptions::NOHANG;
    for _ in 0..50 {
        match waitid(WaitId::Pid(pid), opts) {
            Ok(Some(status)) => return status.exit_status(),
            Ok(None) => std::thread::sleep(Duration::from_millis(1)),
            Err(_) => return None,
        }
    }
    None
}

#[cfg(not(unix))]
fn peek_exit_code(_pid: u32) -> Option<i32> {
    None
}

impl EventListener for Listener {
    fn send_event(&self, event: RioEvent, _id: WindowId) {
        match event {
            RioEvent::Render
            | RioEvent::RenderRoute(_)
            | RioEvent::TerminalDamaged(_)
            | RioEvent::MouseCursorDirty
            | RioEvent::CursorBlinkingChange
            | RioEvent::CursorBlinkingChangeOnRoute(_) => self.wake(),
            RioEvent::Title(_, t) => {
                if let Ok(mut title) = self.shared.title.lock() {
                    *title = t;
                }
                self.wake();
            }
            RioEvent::ResetTitle => {
                if let Ok(mut title) = self.shared.title.lock() {
                    title.clear();
                }
                self.wake();
            }
            RioEvent::PtyWrite(_, text) => self.answer(text.into_bytes()),
            RioEvent::TextAreaSizeRequest(_, format) => {
                let (cols, rows) = self.shared.size.lock().map_or((80, 24), |s| *s);
                self.answer(format(window(cols, rows)).into_bytes());
            }
            // Before the last output is read: the exit waits for `CloseTerminal`.
            RioEvent::ChildExited(_, raw) => {
                if let Ok(mut code) = self.shared.code.lock() {
                    *code = raw.and_then(decode_exit_status);
                }
            }
            // The program ended and its output was read.
            RioEvent::CloseTerminal(_) | RioEvent::Exit => self.exit(),
            _ => {}
        }
    }
}

fn window(cols: u16, rows: u16) -> WindowSize {
    WindowSize {
        rows,
        cols,
        width: cols,
        height: rows,
    }
}

/// A live terminal.
struct Entry {
    owner: Owner,
    /// Its exit's job ID, for the plugin's `on_exit`.
    id: u64,
    term: Arc<FairMutex<Crosswords<Listener>>>,
    sender: Sender<Msg>,
    /// The program's process group.
    pid: u32,
    shared: Arc<Shared>,
    size: (u16, u16),
    killed: bool,
    last_screen: Mutex<Option<TermScreen>>,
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
    live: FxHashMap<DocumentId, Entry>,
}

impl Terminals {
    /// `deliver` gets each [`TermMsg`] (from the terminals' threads).
    pub fn new(deliver: impl FnMut(TermMsg) -> bool + Send + 'static) -> Terminals {
        Terminals {
            deliver: Arc::new(Mutex::new(Box::new(deliver))),
            live: FxHashMap::default(),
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
        let mut vars: Vec<(String, String)> = Vec::with_capacity(env.len() + 2);
        vars.push(("TERM".into(), "xterm-256color".into()));
        vars.push(("COLORTERM".into(), "truecolor".into()));
        vars.extend(env);
        let program = run.program.to_string_lossy().into_owned();
        let cwd = Some(run.cwd.to_string_lossy().into_owned());
        let pty = teletypewriter::create_pty_with_spawn(
            Some(program.as_str()),
            run.args,
            &cwd,
            Some(vars),
            cols,
            rows,
            cols,
            rows,
        )
        .map_err(|e| format!("terminal: {}: {e}", run.program.display()))?;
        let pid = *pty.child.pid as u32;
        let _ = shared.pid.set(pid);
        let size = CrosswordsSize::new(usize::from(cols), usize::from(rows));
        let term = Crosswords::new(
            size,
            CursorShape::Block,
            listener.clone(),
            WindowId::from(0),
            0,
            0,
        );
        let term = Arc::new(FairMutex::new(term));
        let machine = Machine::new(Arc::clone(&term), pty, listener, WindowId::from(0), 0)
            .map_err(|e| format!("terminal: {e}"))?;
        let sender = machine.channel();
        let _ = shared.sender.set(sender.clone());
        // Detached: the thread drops the PTY (and reaps the program) when
        // it ends, never the main loop.
        drop(machine.spawn());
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
                last_screen: Mutex::new(None),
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
        e.term
            .lock()
            .resize(CrosswordsSize::new(usize::from(cols), usize::from(rows)));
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

    /// `doc`'s screen now, updating only damaged rows from `rio-vt` when possible.
    pub fn snapshot(&self, doc: DocumentId) -> Option<TermScreen> {
        let e = self.live.get(&doc)?;
        let title = e.shared.title.lock().map(|t| t.clone()).unwrap_or_default();
        let mut term = e.term.lock();
        term.damage_event_in_flight = false;
        let mut cache = e.last_screen.lock().unwrap_or_else(|p| p.into_inner());
        let cols = u16::try_from(term.grid.columns()).unwrap_or(u16::MAX);
        let rows = u16::try_from(term.grid.screen_lines()).unwrap_or(u16::MAX);
        let screen = if let Some(prev) = cache.as_mut()
            && prev.cols == cols
            && prev.rows == rows
        {
            update_screen_from_damage(&mut term, prev, title);
            prev.clone()
        } else {
            let fresh = screen_of(&term, title);
            term.reset_damage();
            *cache = Some(fresh.clone());
            fresh
        };
        Some(screen)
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
    /// Dragon is quitting: every program goes.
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
fn color(c: AnsiColor) -> (Color, bool) {
    match c {
        AnsiColor::Spec(rgb) => (Color::Rgb(rgb.r, rgb.g, rgb.b), false),
        AnsiColor::Indexed(i) if i < 16 => (Color::Ansi(i), false),
        AnsiColor::Indexed(i) => (Color::Indexed(i), false),
        AnsiColor::Named(n) => {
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

/// Writes row `y` from `term.grid` into `dst` (which must have length `cols`).
fn fill_row<T: EventListener>(term: &Crosswords<T>, y: u16, cols: u16, dst: &mut [TermCell]) {
    let grid = &term.grid;
    let row = &grid[Line(i32::from(y))];
    for x in 0..cols {
        let cell = row[Column(usize::from(x))];
        dst[usize::from(x)] = match cell.content_tag() {
            ContentTag::BgPalette => {
                let idx = cell.bg_palette_index();
                let bg = if idx < 16 {
                    Color::Ansi(idx)
                } else {
                    Color::Indexed(idx)
                };
                TermCell {
                    symbol: CompactString::const_new(" "),
                    style: Style {
                        fg: Color::Reset,
                        bg,
                        attributes: Attributes::NONE,
                    },
                    wide: false,
                }
            }
            ContentTag::BgRgb => {
                let (r, g, b) = cell.bg_rgb();
                TermCell {
                    symbol: CompactString::const_new(" "),
                    style: Style {
                        fg: Color::Reset,
                        bg: Color::Rgb(r, g, b),
                        attributes: Attributes::NONE,
                    },
                    wide: false,
                }
            }
            ContentTag::Codepoint => {
                let st = grid.style_of(&cell);
                let (fg, dim_fg) = color(st.fg);
                let (bg, _) = color(st.bg);
                let f = st.flags;
                let mut attributes = Attributes::NONE;
                if !f.is_empty() {
                    for (flag, attr) in [
                        (StyleFlags::BOLD, Attributes::BOLD),
                        (StyleFlags::DIM, Attributes::DIM),
                        (StyleFlags::ITALIC, Attributes::ITALIC),
                        (StyleFlags::ALL_UNDERLINES, Attributes::UNDERLINE),
                        (StyleFlags::INVERSE, Attributes::REVERSE),
                        (StyleFlags::STRIKEOUT, Attributes::STRIKE),
                    ] {
                        if f.intersects(flag) {
                            attributes = attributes | attr;
                        }
                    }
                }
                if dim_fg {
                    attributes = attributes | Attributes::DIM;
                }
                let wide = cell.wide();
                let zerowidth = cell
                    .extras_id()
                    .and_then(|id| grid.extras_table.get(id))
                    .and_then(|ex| (!ex.zerowidth.is_empty()).then_some(ex.zerowidth.as_slice()));
                let ch = cell.c();
                let symbol = if wide == Wide::Spacer {
                    CompactString::const_new("")
                } else if f.contains(StyleFlags::HIDDEN)
                    || wide == Wide::LeadingSpacer
                    || ch.is_control()
                    || (ch == ' ' && zerowidth.is_none())
                {
                    CompactString::const_new(" ")
                } else {
                    let mut s = CompactString::default();
                    s.push(ch);
                    for &z in zerowidth.unwrap_or_default() {
                        s.push(z);
                    }
                    s
                };
                TermCell {
                    symbol,
                    style: Style { fg, bg, attributes },
                    wide: wide == Wide::Wide,
                }
            }
        };
    }
}

/// Applies only damaged rows from `term` into `screen`, then resets damage.
fn update_screen_from_damage<T: EventListener>(
    term: &mut Crosswords<T>,
    screen: &mut TermScreen,
    title: String,
) {
    let cols = screen.cols;
    let rows = screen.rows;
    let damaged_lines: Option<Vec<u16>> = match term.damage() {
        TermDamage::Full => None,
        TermDamage::Partial(iter) => Some(
            iter.filter_map(|ld| u16::try_from(ld.line).ok().filter(|&y| y < rows))
                .collect(),
        ),
    };
    let stride = usize::from(cols);
    match damaged_lines {
        None => {
            for y in 0..rows {
                let start = usize::from(y) * stride;
                fill_row(term, y, cols, &mut screen.cells[start..start + stride]);
            }
        }
        Some(lines) => {
            for y in lines {
                let start = usize::from(y) * stride;
                fill_row(term, y, cols, &mut screen.cells[start..start + stride]);
            }
        }
    }
    term.reset_damage();
    let mode = term.mode();
    let point = term.grid.cursor.pos;
    screen.cursor = (mode.contains(Mode::SHOW_CURSOR) && point.row.0 >= 0)
        .then(|| {
            Some((
                u16::try_from(point.col.0).ok()?,
                u16::try_from(point.row.0).ok()?,
            ))
        })
        .flatten();
    screen.title = title;
    screen.bracketed_paste = mode.contains(Mode::BRACKETED_PASTE);
    screen.app_cursor = mode.contains(Mode::APP_CURSOR);
}

/// The visible grid of `term` as a screen.
pub fn screen_of<T: EventListener>(term: &Crosswords<T>, title: String) -> TermScreen {
    let grid = &term.grid;
    let cols = u16::try_from(grid.columns()).unwrap_or(u16::MAX);
    let rows = u16::try_from(grid.screen_lines()).unwrap_or(u16::MAX);
    let mut cells = Vec::with_capacity(usize::from(cols) * usize::from(rows));
    for y in 0..rows {
        let row = &grid[Line(i32::from(y))];
        for x in 0..cols {
            let cell = row[Column(usize::from(x))];
            match cell.content_tag() {
                ContentTag::BgPalette => {
                    let idx = cell.bg_palette_index();
                    let bg = if idx < 16 {
                        Color::Ansi(idx)
                    } else {
                        Color::Indexed(idx)
                    };
                    cells.push(TermCell {
                        symbol: CompactString::const_new(" "),
                        style: Style {
                            fg: Color::Reset,
                            bg,
                            attributes: Attributes::NONE,
                        },
                        wide: false,
                    });
                    continue;
                }
                ContentTag::BgRgb => {
                    let (r, g, b) = cell.bg_rgb();
                    cells.push(TermCell {
                        symbol: CompactString::const_new(" "),
                        style: Style {
                            fg: Color::Reset,
                            bg: Color::Rgb(r, g, b),
                            attributes: Attributes::NONE,
                        },
                        wide: false,
                    });
                    continue;
                }
                ContentTag::Codepoint => {}
            }
            let st = grid.style_of(&cell);
            let (fg, dim_fg) = color(st.fg);
            let (bg, _) = color(st.bg);
            let f = st.flags;
            let mut attributes = Attributes::NONE;
            if !f.is_empty() {
                for (flag, attr) in [
                    (StyleFlags::BOLD, Attributes::BOLD),
                    (StyleFlags::DIM, Attributes::DIM),
                    (StyleFlags::ITALIC, Attributes::ITALIC),
                    (StyleFlags::ALL_UNDERLINES, Attributes::UNDERLINE),
                    (StyleFlags::INVERSE, Attributes::REVERSE),
                    (StyleFlags::STRIKEOUT, Attributes::STRIKE),
                ] {
                    if f.intersects(flag) {
                        attributes = attributes | attr;
                    }
                }
            }
            if dim_fg {
                attributes = attributes | Attributes::DIM;
            }
            let wide = cell.wide();
            let zerowidth = cell
                .extras_id()
                .and_then(|id| grid.extras_table.get(id))
                .and_then(|ex| (!ex.zerowidth.is_empty()).then_some(ex.zerowidth.as_slice()));
            let ch = cell.c();
            let symbol = if wide == Wide::Spacer {
                CompactString::const_new("")
            } else if f.contains(StyleFlags::HIDDEN)
                || wide == Wide::LeadingSpacer
                || ch.is_control()
                || (ch == ' ' && zerowidth.is_none())
            {
                CompactString::const_new(" ")
            } else {
                let mut s = CompactString::default();
                s.push(ch);
                for &z in zerowidth.unwrap_or_default() {
                    s.push(z);
                }
                s
            };
            cells.push(TermCell {
                symbol,
                style: Style { fg, bg, attributes },
                wide: wide == Wide::Wide,
            });
        }
    }
    let mode = term.mode();
    let point = grid.cursor.pos;
    let cursor = (mode.contains(Mode::SHOW_CURSOR) && point.row.0 >= 0)
        .then(|| {
            Some((
                u16::try_from(point.col.0).ok()?,
                u16::try_from(point.row.0).ok()?,
            ))
        })
        .flatten();
    TermScreen {
        cols,
        rows,
        cells,
        cursor,
        title,
        bracketed_paste: mode.contains(Mode::BRACKETED_PASTE),
        app_cursor: mode.contains(Mode::APP_CURSOR),
        exited: None,
    }
}

#[cfg(test)]
#[path = "terminals_tests.rs"]
mod tests;
