//! Terminal screens as data (Stage 13d-2 D6, D7): what a terminal pane
//! shows, and the bytes a key sends to its program. The emulator and the
//! pseudo-terminal live in the frontend; the core holds a snapshot per
//! terminal buffer, which the renderer draws.

use compact_str::CompactString;
use smallvec::SmallVec;

use crate::editor::{KeyCode, KeyEvent};
use crate::theme::Style;

/// One cell of a terminal screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermCell {
    /// The grapheme drawn here; empty for the second cell of a wide one.
    pub symbol: CompactString,
    pub style: Style,
    /// Two cells wide (the next cell is its continuation).
    pub wide: bool,
}

impl TermCell {
    pub fn blank() -> TermCell {
        TermCell {
            symbol: CompactString::const_new(" "),
            style: Style::default(),
            wide: false,
        }
    }
}

/// What a terminal shows, as its emulator last drew it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermScreen {
    pub cols: u16,
    pub rows: u16,
    /// Row by row, `cols × rows` cells.
    pub cells: Vec<TermCell>,
    /// Where the program's cursor is, unless it hid it.
    pub cursor: Option<(u16, u16)>,
    /// The title the program set (OSC 0/2), if any.
    pub title: String,
    /// The program asked for bracketed pastes (`CSI ?2004h`).
    pub bracketed_paste: bool,
    /// The program asked for application cursor keys (`CSI ?1h`).
    pub app_cursor: bool,
    /// The program ended, with this code if it exited.
    pub exited: Option<Option<i32>>,
}

impl TermScreen {
    /// A blank `cols × rows` screen.
    pub fn blank(cols: u16, rows: u16) -> TermScreen {
        TermScreen {
            cols,
            rows,
            cells: vec![TermCell::blank(); usize::from(cols) * usize::from(rows)],
            cursor: Some((0, 0)),
            title: String::new(),
            bracketed_paste: false,
            app_cursor: false,
            exited: None,
        }
    }

    /// The cell at column `x` of row `y`.
    pub fn cell(&self, x: u16, y: u16) -> Option<&TermCell> {
        if x >= self.cols || y >= self.rows {
            return None;
        }
        self.cells
            .get(usize::from(y) * usize::from(self.cols) + usize::from(x))
    }

    /// Row `y`'s text, trailing blanks dropped (tests, plugins).
    pub fn row_text(&self, y: u16) -> String {
        let mut s: String = (0..self.cols)
            .filter_map(|x| self.cell(x, y))
            .map(|c| c.symbol.as_str())
            .collect();
        s.truncate(s.trim_end().len());
        s
    }
}

/// Environment variables a terminal's program gets beyond Dragon's own,
/// at most.
pub const MAX_TERM_ENV: usize = 64;

/// What `ed:terminal` asks the frontend to start (Stage 13d-2 D8): a
/// program in a pseudo-terminal, shown in terminal buffer `doc`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermJob {
    pub doc: crate::editor::DocumentId,
    /// The program, its arguments and where it runs, checked as a
    /// `run:` program is (its timeout and output caps unused).
    pub run: crate::procjob::RunJob,
    /// Set after `TERM=xterm-256color` and `COLORTERM=truecolor`.
    pub env: Vec<(String, String)>,
}

/// The bytes `key` sends to a program, as xterm sends them; `app_cursor`:
/// the program asked for application cursor keys. `None` for a key with
/// no encoding.
pub fn encode_key(key: KeyEvent, app_cursor: bool) -> Option<SmallVec<[u8; 8]>> {
    let m = key.modifiers;
    let mut out: SmallVec<[u8; 8]> = SmallVec::new();
    // xterm's modifier parameter: 1 + shift + 2·alt + 4·ctrl.
    let param = 1 + u8::from(m.shift) + 2 * u8::from(m.alt) + 4 * u8::from(m.ctrl);
    let csi = |out: &mut SmallVec<[u8; 8]>, tail: &[u8]| out.extend_from_slice(tail);
    // A cursor or Home/End key: `CSI 1;m X` with modifiers, else
    // `SS3 X` (application mode) or `CSI X`.
    let cursor = |out: &mut SmallVec<[u8; 8]>, final_byte: u8| {
        if param > 1 {
            out.extend_from_slice(b"\x1b[1;");
            out.push(b'0' + param);
            out.push(final_byte);
        } else if app_cursor {
            out.extend_from_slice(&[0x1b, b'O', final_byte]);
        } else {
            out.extend_from_slice(&[0x1b, b'[', final_byte]);
        }
    };
    // `CSI n ~`, `CSI n;m ~` with modifiers.
    let tilde = |out: &mut SmallVec<[u8; 8]>, n: &[u8]| {
        out.extend_from_slice(b"\x1b[");
        out.extend_from_slice(n);
        if param > 1 {
            out.push(b';');
            out.push(b'0' + param);
        }
        out.push(b'~');
    };
    match key.code {
        KeyCode::Char(c) => {
            if m.alt {
                out.push(0x1b);
            }
            if m.ctrl {
                let b = match c.to_ascii_lowercase() {
                    l @ 'a'..='z' => l as u8 - b'a' + 1,
                    ' ' | '@' | '2' => 0,
                    '[' | '3' => 0x1b,
                    '\\' | '4' => 0x1c,
                    ']' | '5' => 0x1d,
                    '^' | '6' => 0x1e,
                    '_' | '/' | '7' => 0x1f,
                    '?' | '8' => 0x7f,
                    _ => return None,
                };
                out.push(b);
            } else {
                let mut buf = [0u8; 4];
                out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            }
        }
        KeyCode::Enter => {
            if m.alt {
                out.push(0x1b);
            }
            out.push(b'\r');
        }
        KeyCode::Tab if m.shift => csi(&mut out, b"\x1b[Z"),
        KeyCode::Tab => out.push(b'\t'),
        KeyCode::Backspace => {
            if m.alt {
                out.push(0x1b);
            }
            out.push(if m.ctrl { 0x08 } else { 0x7f });
        }
        KeyCode::Esc => out.push(0x1b),
        KeyCode::Up => cursor(&mut out, b'A'),
        KeyCode::Down => cursor(&mut out, b'B'),
        KeyCode::Right => cursor(&mut out, b'C'),
        KeyCode::Left => cursor(&mut out, b'D'),
        KeyCode::Home => cursor(&mut out, b'H'),
        KeyCode::End => cursor(&mut out, b'F'),
        KeyCode::Delete => tilde(&mut out, b"3"),
        KeyCode::PageUp => tilde(&mut out, b"5"),
        KeyCode::PageDown => tilde(&mut out, b"6"),
        KeyCode::F(n @ 1..=4) if param == 1 => {
            out.extend_from_slice(&[0x1b, b'O', b'P' + (n - 1)]);
        }
        KeyCode::F(n @ 1..=4) => {
            out.extend_from_slice(b"\x1b[1;");
            out.push(b'0' + param);
            out.push(b'P' + (n - 1));
        }
        KeyCode::F(n) => {
            let code: &[u8] = match n {
                5 => b"15",
                6 => b"17",
                7 => b"18",
                8 => b"19",
                9 => b"20",
                10 => b"21",
                11 => b"23",
                12 => b"24",
                _ => return None,
            };
            tilde(&mut out, code);
        }
    }
    Some(out)
}

/// A paste as the program should get it: between `CSI 200~` and
/// `CSI 201~` if it asked for bracketed pastes (with those markers taken
/// out of the text, so a paste cannot end the bracket early).
pub fn encode_paste(text: &str, bracketed: bool) -> Vec<u8> {
    if !bracketed {
        return text.replace("\r\n", "\r").replace('\n', "\r").into_bytes();
    }
    let clean = text.replace("\x1b[201~", "").replace("\x1b[200~", "");
    let mut out = Vec::with_capacity(clean.len() + 12);
    out.extend_from_slice(b"\x1b[200~");
    out.extend_from_slice(clean.as_bytes());
    out.extend_from_slice(b"\x1b[201~");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::Modifiers;

    fn k(code: KeyCode, m: Modifiers) -> Vec<u8> {
        encode_key(KeyEvent::new(code, m), false).unwrap().to_vec()
    }

    #[test]
    fn encode_table() {
        let n = Modifiers::NONE;
        assert_eq!(k(KeyCode::Char('a'), n), b"a");
        assert_eq!(k(KeyCode::Char('é'), n), "é".as_bytes());
        assert_eq!(k(KeyCode::Char('c'), Modifiers::CTRL), [3]);
        assert_eq!(k(KeyCode::Char('/'), Modifiers::CTRL), [0x1f]);
        assert_eq!(k(KeyCode::Char('x'), Modifiers::ALT), b"\x1bx");
        assert_eq!(k(KeyCode::Up, n), b"\x1b[A");
        assert_eq!(k(KeyCode::Left, Modifiers::CTRL), b"\x1b[1;5D");
        assert_eq!(k(KeyCode::F(1), n), b"\x1bOP");
        assert_eq!(k(KeyCode::F(5), n), b"\x1b[15~");
        assert_eq!(k(KeyCode::PageDown, Modifiers::SHIFT), b"\x1b[6;2~");
        assert_eq!(k(KeyCode::Enter, n), b"\r");
        assert_eq!(k(KeyCode::Backspace, n), [0x7f]);
        assert_eq!(k(KeyCode::Tab, Modifiers::SHIFT), b"\x1b[Z");
        assert_eq!(k(KeyCode::Esc, n), [0x1b]);
        assert_eq!(
            encode_key(KeyEvent::plain(KeyCode::Up), true)
                .unwrap()
                .to_vec(),
            b"\x1bOA",
            "application cursor keys"
        );
        assert!(encode_key(KeyEvent::plain(KeyCode::F(13)), false).is_none());
        assert!(encode_key(KeyEvent::new(KeyCode::Char('1'), Modifiers::CTRL), false).is_none());
    }

    #[test]
    fn pastes() {
        assert_eq!(encode_paste("a\nb", false), b"a\rb");
        assert_eq!(encode_paste("a\x1b[201~b", true), b"\x1b[200~ab\x1b[201~");
    }

    #[test]
    fn screens() {
        let mut s = TermScreen::blank(4, 2);
        s.cells[0].symbol = "h".into();
        s.cells[1].symbol = "i".into();
        assert_eq!(s.row_text(0), "hi");
        assert_eq!(s.row_text(1), "");
        assert!(s.cell(4, 0).is_none());
    }
}
