//! Stage 13d-2 Task 7: the terminal host on real pseudo-terminals.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use rio_vt::event::VoidListener;
use rio_vt::performer::handler::Processor;

use super::*;

struct Session {
    ed: Editor,
    terminals: Terminals,
    rx: mpsc::Receiver<TermMsg>,
    owner: Owner,
    _dir: tempfile::TempDir,
}

fn session() -> Session {
    let (tx, rx) = mpsc::channel();
    let mut ed = Editor::new(80, 24);
    let owner = ed.new_owner("t").unwrap();
    Session {
        ed,
        terminals: Terminals::new(move |m| tx.send(m).is_ok()),
        rx,
        owner,
        _dir: tempfile::tempdir().unwrap(),
    }
}

impl Session {
    /// Starts `sh -c script` at `cols × rows`.
    fn start(&mut self, script: &str, size: (u16, u16)) -> DocumentId {
        let doc = self
            .ed
            .open_terminal(self.owner, "sh", size, false)
            .unwrap();
        // Shown in a pane: only those are copied.
        self.ed.open_view(doc).unwrap();
        self.terminals
            .start(Start {
                owner: self.owner,
                id: 7,
                doc,
                run: crate::procs::Checked {
                    program: "/bin/sh".into(),
                    args: vec!["-c".into(), script.into()],
                    cwd: self._dir.path().to_owned(),
                    stdin: None,
                    timeout: Duration::from_secs(60),
                    max_output: 1 << 16,
                },
                env: vec![("DRAGON_TEST".into(), "yes".into())],
                size,
            })
            .unwrap();
        doc
    }

    /// Takes messages, refreshing the editor's screens, until `done`
    /// holds of terminal `doc`'s screen (or 5 s pass). The exit, if one
    /// came.
    fn until(
        &mut self,
        doc: DocumentId,
        done: impl Fn(&TermScreen) -> bool,
    ) -> Option<Option<i32>> {
        let start = Instant::now();
        let mut exit = None;
        loop {
            self.terminals.refresh(&mut self.ed);
            if self.ed.terminal_screen(doc).is_some_and(&done) {
                return exit;
            }
            let left = Duration::from_secs(5).saturating_sub(start.elapsed());
            assert!(
                !left.is_zero(),
                "timed out; screen:\n{}",
                rows(self.ed.terminal_screen(doc).unwrap())
            );
            match self.rx.recv_timeout(left.min(Duration::from_millis(50))) {
                Ok(TermMsg::Exit(d, code)) if d == doc => {
                    assert_eq!(
                        self.terminals.exited(&mut self.ed, doc, code),
                        Some((self.owner, 7))
                    );
                    exit = Some(code);
                }
                _ => {}
            }
        }
    }
}

fn rows(s: &TermScreen) -> String {
    (0..s.rows).map(|y| s.row_text(y) + "\n").collect()
}

#[test]
fn echo_reaches_screen() {
    let mut s = session();
    let doc = s.start(
        "printf hello; printf \"\\n$DRAGON_TEST $TERM\"; sleep 30",
        (20, 4),
    );
    s.until(doc, |sc| {
        sc.row_text(0) == "hello" && sc.row_text(1) == "yes xterm-256color"
    });
    let screen = s.ed.terminal_screen(doc).unwrap();
    assert_eq!((screen.cols, screen.rows), (20, 4));
    assert_eq!(screen.cursor, Some((18, 1)));
    s.terminals.kill(doc);
}

#[test]
fn colors_map_to_theme() {
    // The emulator alone, no PTY.
    let mut term = Crosswords::new(
        CrosswordsSize::new(10, 2),
        CursorShape::Block,
        VoidListener,
        WindowId::from(0),
        0,
        0,
    );
    let mut parser: Processor = Processor::default();
    parser.advance(
        &mut term,
        b"\x1b[31mR\x1b[0;1;4;7mB\x1b[0;38;5;200;48;2;1;2;3mX\x1b[0;91mb\x1b[0m\xe4\xb8\x80.",
    );
    let screen = screen_of(&term, String::new());
    let cell = |x| screen.cell(x, 0).unwrap().clone();
    assert_eq!(cell(0).symbol, "R");
    assert_eq!(cell(0).style.fg, Color::Ansi(1));
    assert_eq!(cell(0).style.bg, Color::Reset);
    assert_eq!(
        cell(1).style.attributes,
        Attributes::BOLD | Attributes::UNDERLINE | Attributes::REVERSE
    );
    assert_eq!(cell(2).style.fg, Color::Indexed(200));
    assert_eq!(cell(2).style.bg, Color::Rgb(1, 2, 3));
    assert_eq!(cell(3).style.fg, Color::Ansi(9));
    // A wide character and its spacer.
    assert!(cell(4).wide);
    assert_eq!(cell(4).symbol, "一");
    assert_eq!(cell(5).symbol, "");
    assert_eq!(cell(6).symbol, ".");
    assert_eq!(screen.cursor, Some((7, 0)));
    // Hidden cursor, bracketed paste, application cursor keys.
    parser.advance(&mut term, b"\x1b[?25l\x1b[?2004h\x1b[?1h");
    let screen = screen_of(&term, "t".into());
    assert_eq!(screen.cursor, None);
    assert!(screen.bracketed_paste && screen.app_cursor);
    assert_eq!(screen.title, "t");
}

#[test]
fn resize_reaches_program() {
    let mut s = session();
    let doc = s.start("read x; stty size; sleep 30", (30, 5));
    s.until(doc, |sc| sc.cols == 30);
    s.terminals.resize(doc, 40, 7);
    s.terminals.write(doc, b"\r".to_vec());
    s.until(doc, |sc| (0..sc.rows).any(|y| sc.row_text(y) == "7 40"));
    let screen = s.ed.terminal_screen(doc).unwrap();
    assert_eq!((screen.cols, screen.rows), (40, 7));
    s.terminals.kill(doc);
}

#[test]
fn pty_write_answers_cursor_query() {
    let mut s = session();
    // The answer to `CSI 6n` comes back on the program's input.
    let doc = s.start(
        "stty -icanon -echo min 6; printf '\\033[6n'; head -c 6 | od -An -c; sleep 30",
        (40, 4),
    );
    s.until(doc, |sc| rows(sc).contains("R"));
    let text = rows(s.ed.terminal_screen(doc).unwrap());
    let flat: String = text.split_whitespace().collect();
    assert_eq!(flat, "033[1;1R", "{text}");
    s.terminals.kill(doc);
}

#[test]
fn exit_is_reported_after_the_last_output() {
    let mut s = session();
    let doc = s.start("printf done; exit 3", (10, 2));
    let exit = s.until(doc, |sc| sc.exited.is_some());
    assert_eq!(exit, Some(Some(3)));
    let screen = s.ed.terminal_screen(doc).unwrap();
    assert_eq!(screen.row_text(0), "done");
    assert_eq!(screen.cursor, None);
    assert!(!s.terminals.knows(doc));
}

#[test]
fn kill_hangs_up_then_kills_what_ignores_it() {
    let mut s = session();
    let doc = s.start("trap '' HUP; echo ready; sleep 30", (20, 2));
    s.until(doc, |sc| sc.row_text(0) == "ready");
    let at = Instant::now();
    s.terminals.kill(doc);
    s.until(doc, |sc| sc.exited.is_some());
    assert!(at.elapsed() >= KILL_GRACE, "SIGKILL waits out the grace");
    // A shell that does not trap SIGHUP goes at once.
    let doc = s.start("echo ready; sleep 30", (20, 2));
    s.until(doc, |sc| sc.row_text(0) == "ready");
    let at = Instant::now();
    s.terminals.kill_owner(s.owner);
    s.until(doc, |sc| sc.exited.is_some());
    assert!(at.elapsed() < KILL_GRACE);
    assert_eq!(s.terminals.running(s.owner), 0);
}

/// Review of 13e: a terminal no pane shows is not copied when it draws;
/// it is once a pane shows it again.
#[test]
fn a_hidden_terminal_is_copied_only_once_shown() {
    let mut s = session();
    let doc = s.start("printf one; read x; printf two; sleep 30", (20, 2));
    s.until(doc, |sc| sc.row_text(0) == "one");
    // Hidden: another buffer in its pane.
    let other = s.ed.open(dragon_core::Text::from("x"), None);
    s.ed.open_view(other).unwrap();
    s.terminals.write(doc, b"\r".to_vec());
    // It drew (the emulator has "two") but no pane shows it: not copied.
    let start = Instant::now();
    while !s
        .terminals
        .snapshot(doc)
        .is_some_and(|sc| (0..sc.rows).any(|y| sc.row_text(y) == "two"))
    {
        assert!(start.elapsed() < Duration::from_secs(5), "no output");
        std::thread::sleep(Duration::from_millis(10));
    }
    s.terminals.refresh(&mut s.ed);
    assert_eq!(rows(s.ed.terminal_screen(doc).unwrap()), "one\n\n");
    // Shown again: copied, with no new output needed.
    s.ed.open_view(doc).unwrap();
    s.terminals.refresh(&mut s.ed);
    assert_eq!(rows(s.ed.terminal_screen(doc).unwrap()), "one\ntwo\n");
    s.terminals.kill(doc);
}
