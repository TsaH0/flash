//! Renderer tests against a minimal terminal emulator.

use std::num::NonZeroU8;
use std::path::PathBuf;

use flash_core::{Editor, Event, KeyCode, KeyEvent, Modifiers, Range, Selection, Text};

use super::Renderer;
use crate::emit::Strategy;
use flash_core::width::grapheme_width;

/// What a terminal shows: characters (`'\0'` for the right half of a
/// wide character), reverse-video and underline flags, and the cursor.
/// Frames are applied in turn, as a terminal would see them, so a frame
/// that writes only what changed is checked against the screen it
/// changes.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Screen {
    cells: Vec<Vec<char>>,
    reversed: Vec<Vec<bool>>,
    underlined: Vec<Vec<bool>>,
    cursor: Option<(usize, usize)>,
    /// The last DECSCUSR cursor style (2 block, 4 underline, 6 bar).
    cursor_style: Option<usize>,
    term: Term,
}

/// Cells, reverse and underline flags, and the cursor.
type Shows<'a> = (
    &'a [Vec<char>],
    &'a [Vec<bool>],
    &'a [Vec<bool>],
    Option<(usize, usize)>,
);

/// The emulated terminal's state between frames.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Term {
    w: usize,
    h: usize,
    x: usize,
    y: usize,
    rev: bool,
    under: bool,
    shown: bool,
    per_char: bool,
}

impl Screen {
    /// A blank terminal. With `per_char`, one that does not join
    /// clusters: every char takes its own width (a char that would wrap
    /// past the right edge fails the test).
    fn new(w: usize, h: usize, per_char: bool) -> Screen {
        Screen {
            cells: vec![vec![' '; w]; h],
            reversed: vec![vec![false; w]; h],
            underlined: vec![vec![false; w]; h],
            cursor: None,
            cursor_style: None,
            term: Term {
                w,
                h,
                x: 0,
                y: 0,
                rev: false,
                under: false,
                shown: false,
                per_char,
            },
        }
    }

    /// A terminal that measures grapheme clusters as `unicode-width`
    /// does (as the renderer assumes), after one frame.
    fn of(bytes: &[u8], w: usize, h: usize) -> Screen {
        Screen::emulate(bytes, w, h, false)
    }

    fn emulate(bytes: &[u8], w: usize, h: usize, per_char: bool) -> Screen {
        let mut s = Screen::new(w, h, per_char);
        s.apply(bytes);
        s
    }

    /// What the screen shows (not how the terminal got there).
    fn shows(&self) -> Shows<'_> {
        (&self.cells, &self.reversed, &self.underlined, self.cursor)
    }

    /// Interprets a frame: CUP, EL, ED, SGR (attributes, colors skipped),
    /// cursor show/hide and style, synchronized update.
    fn apply(&mut self, bytes: &[u8]) {
        let s = std::str::from_utf8(bytes).expect("frames are UTF-8");
        let (w, h, per_char) = (self.term.w, self.term.h, self.term.per_char);
        let mut prev: Option<char> = None;
        let mut chars = s.chars().peekable();
        while let Some(c) = chars.next() {
            let t = &mut self.term;
            if c == '\u{1b}' {
                prev = None;
                assert_eq!(chars.next(), Some('['), "only CSI escapes in frames");
                let mut params = String::new();
                let final_byte = loop {
                    let c = chars.next().expect("unterminated CSI");
                    if c.is_ascii_alphabetic() {
                        break c;
                    }
                    params.push(c);
                };
                let nums: Vec<usize> = params
                    .trim_start_matches('?')
                    .split(';')
                    .filter_map(|p| p.parse().ok())
                    .collect();
                match final_byte {
                    'H' => {
                        t.y = nums.first().copied().unwrap_or(1) - 1;
                        t.x = nums.get(1).copied().unwrap_or(1) - 1;
                    }
                    'K' => {
                        for i in t.x..w {
                            self.cells[t.y][i] = ' ';
                            self.reversed[t.y][i] = false;
                            self.underlined[t.y][i] = false;
                        }
                    }
                    'J' => {
                        self.cells = vec![vec![' '; w]; h];
                        self.reversed = vec![vec![false; w]; h];
                        self.underlined = vec![vec![false; w]; h];
                    }
                    'm' => {
                        let nums = if nums.is_empty() { vec![0] } else { nums };
                        let mut i = 0;
                        while i < nums.len() {
                            match nums[i] {
                                0 => {
                                    t.rev = false;
                                    t.under = false;
                                }
                                27 => t.rev = false,
                                7 => t.rev = true,
                                4 => t.under = true,
                                24 => t.under = false,
                                // Extended colors: skip their arguments.
                                38 | 48 if nums.get(i + 1) == Some(&5) => i += 2,
                                38 | 48 if nums.get(i + 1) == Some(&2) => i += 4,
                                _ => {}
                            }
                            i += 1;
                        }
                    }
                    'q' if params.ends_with(' ') => {
                        self.cursor_style = params.trim_end().parse().ok();
                    }
                    'h' if params == "?25" => t.shown = true,
                    'l' if params == "?25" => t.shown = false,
                    'h' | 'l' => {}
                    other => panic!("unexpected CSI {params}{other}"),
                }
                continue;
            }
            assert!(!c.is_control(), "raw control {c:?} in a frame");
            // A cluster-aware terminal joins a char into the previous cell
            // when it continues a cluster (ZWJ, emoji after ZWJ, a second
            // regional indicator, variation selectors, combining marks).
            let mut buf = [0; 4];
            let mut cw = grapheme_width(c.encode_utf8(&mut buf), 0, NonZeroU8::MIN);
            if !per_char && joins(prev, c) {
                cw = 0;
            }
            prev = Some(c);
            if cw == 0 {
                continue;
            }
            // A real terminal would wrap this char to the next row (and
            // scroll at the bottom right): the renderer must never let a
            // cluster's per-char width cross the right edge.
            assert!(
                !(per_char && t.x + cw > w),
                "{c:?} would autowrap at column {}, row {}",
                t.x,
                t.y
            );
            assert!(
                t.x + cw <= w,
                "{c:?} drawn past the right edge at {}, row {} of {h}: {:?}",
                t.x,
                t.y,
                self.cells[t.y].iter().collect::<String>()
            );
            let (x, y) = (t.x, t.y);
            self.cells[y][x] = c;
            self.reversed[y][x] = t.rev;
            self.underlined[y][x] = t.under;
            if cw == 2 {
                self.cells[y][x + 1] = '\0';
                self.reversed[y][x + 1] = t.rev;
                self.underlined[y][x + 1] = t.under;
            }
            t.x += cw;
        }
        self.cursor = self.term.shown.then_some((self.term.x, self.term.y));
    }

    fn row(&self, y: usize) -> String {
        self.cells[y]
            .iter()
            .filter(|&&c| c != '\0')
            .collect::<String>()
            .trim_end()
            .to_owned()
    }
}

/// Whether `c` continues the cluster `prev` ended (enough for the test
/// pieces: ZWJ sequences and regional-indicator pairs).
fn joins(prev: Option<char>, c: char) -> bool {
    let ri = |c: char| ('\u{1F1E6}'..='\u{1F1FF}').contains(&c);
    match prev {
        Some('\u{200D}') => true,
        Some(p) if ri(p) && ri(c) => true,
        _ => c == '\u{200D}',
    }
}

fn plain(code: KeyCode) -> Event {
    Event::Key(KeyEvent::plain(code))
}

/// An editor showing `s`, in insert mode with a cursor at 0: these cases
/// draw the point cursor (normal mode's block has its own test).
fn editor_with(s: &str, width: u16, height: u16) -> Editor {
    let mut ed = Editor::new(width, height);
    // The defaults bind no key to the open prompt; these cases draw that
    // prompt, so a test config binds it.
    ed.load_config("test", Some("[keys.insert]\n\"C-o\" = \"open\"\n"));
    assert_eq!(ed.config_errors(), []);
    ed.notify("");
    let doc = ed.open(Text::from(s), None);
    let view = ed.open_view(doc).unwrap();
    ed.set_mode(view, flash_core::ModeId::INSERT);
    ed.set_selection(view, Selection::point(0)).unwrap();
    ed
}

fn frame(ed: &Editor) -> Vec<u8> {
    Renderer::new().frame(ed, 1234).to_vec()
}

fn screen(ed: &Editor) -> Screen {
    let (w, h) = ed.screen();
    Screen::of(&frame(ed), usize::from(w), usize::from(h))
}

#[test]
fn draws_lines_status_and_cursor() {
    let mut ed = editor_with("hello\nworld", 40, 4);
    ed.handle(&plain(KeyCode::Down));
    ed.handle(&plain(KeyCode::End));
    let s = screen(&ed);
    assert_eq!(s.row(0), "hello");
    assert_eq!(s.row(1), "world");
    assert_eq!(s.row(2), "");
    assert!(
        s.row(3).starts_with("INSERT  [scratch]  2:6"),
        "{}",
        s.row(3)
    );
    assert!(!s.row(3).contains("µs"), "no latency unless asked for");
    assert_eq!(s.cursor_style, Some(6), "a bar in insert mode");
    assert!(s.reversed[3][0], "status line is reversed");
    assert_eq!(s.cursor, Some((5, 1)));
    let bytes = frame(&ed);
    assert!(bytes.starts_with(b"\x1b[?2026h"), "synchronized update");
    assert!(bytes.ends_with(b"\x1b[?2026l"));
}

/// A recording macro's register shows after the mode.
#[test]
fn status_shows_a_recording_macro() {
    let mut ed = Editor::new(60, 3);
    let doc = ed.open(Text::from("ab"), None);
    ed.open_view(doc).unwrap();
    ed.handle(&plain(KeyCode::Char('Q')));
    assert!(
        screen(&ed).row(2).starts_with("NORMAL [@]  "),
        "{}",
        screen(&ed).row(2)
    );
    ed.handle(&plain(KeyCode::Char('Q')));
    assert!(
        screen(&ed).row(2).starts_with("NORMAL  "),
        "{}",
        screen(&ed).row(2)
    );
}

#[test]
fn status_shows_path_modified_cursors_and_message() {
    let mut ed = Editor::new(70, 3);
    let doc = ed.open(Text::from("ab"), Some(PathBuf::from("dir/a.txt")));
    let view = ed.open_view(doc).unwrap();
    ed.set_mode(view, flash_core::ModeId::INSERT);
    ed.set_selection(view, Selection::point(0)).unwrap();
    ed.handle(&plain(KeyCode::Char('x')));
    ed.set_selection(
        view,
        Selection::new([Range::point(0), Range::point(2)], 0).unwrap(),
    )
    .unwrap();
    // `copy` with nothing selected (in insert mode Ctrl+C now leaves the
    // mode).
    ed.run_named(
        "copy",
        &flash_core::Context {
            view: None,
            count: None,
            arg: None,
        },
    );
    let status = screen(&ed).row(2);
    assert!(
        status.starts_with("INSERT  dir/a.txt [+]  2 cursors  1:1"),
        "{status}"
    );
    assert!(status.ends_with("nothing selected"), "{status}");
}

#[test]
fn replaces_control_characters_and_drops_bidi_overrides() {
    let ed = editor_with("a\u{1b}[2Jb\u{7}c\u{202E}d", 80, 3);
    let bytes = frame(&ed);
    // Only the renderer's own clear of a first frame.
    let clears = |b: &[u8]| b.windows(4).filter(|w| *w == b"\x1b[2J").count();
    assert_eq!(clears(&bytes), 1);
    assert!(!bytes.contains(&0x07));
    let s = Screen::of(&bytes, 80, 3);
    assert_eq!(s.row(0), "a\u{fffd}[2Jb\u{fffd}cd");
    let mut ed = Editor::new(80, 3);
    let doc = ed.open(
        Text::from("x"),
        Some(PathBuf::from("evil\u{1b}[2J\u{202E}")),
    );
    ed.open_view(doc).unwrap();
    let bytes = frame(&ed);
    assert_eq!(clears(&bytes), 1);
    assert!(!String::from_utf8_lossy(&bytes).contains('\u{202E}'));
}

#[test]
fn tabs_expand_to_the_tab_width() {
    let mut ed = editor_with("\tx\n12\ty", 20, 3);
    assert_eq!(screen(&ed).row(0), "    x");
    assert_eq!(screen(&ed).row(1), "12  y");
    ed.set_tab_width(NonZeroU8::new(8).unwrap());
    assert_eq!(screen(&ed).row(0), "        x");
    assert_eq!(screen(&ed).row(1), "12      y");
}

#[test]
fn horizontal_scroll_and_wide_characters_at_the_edges() {
    // 10 columns; the line is 0123456789 then a wide 漢 then abc.
    let mut ed = editor_with("0123456789漢abc", 10, 2);
    // Without scrolling, 漢 does not fit (columns 10-11): not drawn.
    let s = screen(&ed);
    assert_eq!(s.row(0), "0123456789");
    assert_eq!(s.cursor, Some((0, 0)));
    // End: the cursor (column 15) is shown; left = 6, so 漢 is at 4-5.
    ed.handle(&plain(KeyCode::End));
    let s = screen(&ed);
    assert_eq!(ed.view(ed.focus().unwrap()).unwrap().left(), 6);
    assert_eq!(s.row(0), "6789漢abc");
    assert_eq!(s.cursor, Some((9, 0)));
    // The left edge cutting 漢 in half: a longer line, cursor moved to
    // column 20, so left = 11 (the right half of 漢 at columns 10-11).
    let mut ed = editor_with("0123456789漢abcdefghijklmnop", 10, 2);
    for _ in 0..19 {
        ed.handle(&plain(KeyCode::Right));
    }
    assert_eq!(ed.view(ed.focus().unwrap()).unwrap().left(), 11);
    let s = screen(&ed);
    assert_eq!(s.row(0), " abcdefghi");
    assert!(!s.cells[0].contains(&'漢'));
    assert_eq!(s.cursor, Some((9, 0)));
}

#[test]
fn columns_after_a_disputed_cluster_are_right_on_any_terminal() {
    // The family is 2 cells for unicode-width, 6 on a terminal that does
    // not join ZWJ sequences; "x" belongs at column 3 either way.
    let ed = editor_with("c\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}x", 20, 2);
    let bytes = frame(&ed);
    for per_char in [false, true] {
        let s = Screen::emulate(&bytes, 20, 2, per_char);
        assert_eq!(s.cells[0][3], 'x', "per_char {per_char}: {:?}", s.cells[0]);
    }
    // A plain wide character needs no repositioning.
    let ed = editor_with("漢x", 20, 2);
    let n = frame(&ed).windows(2).filter(|w| w == b"\x1b[").count();
    let m = frame(&editor_with("ab", 20, 2))
        .windows(2)
        .filter(|w| w == b"\x1b[")
        .count();
    assert_eq!(n, m);
}

#[test]
fn the_layout_cache_matches_walking_from_the_line_start() {
    // Long lines with wide characters, combining marks, and tabs,
    // scrolled to many positions.
    let line = "ab漢e\u{301}cd😀xyz\u{1F1FA}\u{1F1F8}".repeat(30);
    for text in [
        line.clone(),
        format!("{line}\t{line}"),
        format!("x\n{line}\ny"),
    ] {
        let mut ed = editor_with(&text, 17, 4);
        for i in 0..400 {
            let key = if i % 97 < 60 {
                KeyCode::Right
            } else {
                KeyCode::Left
            };
            ed.handle(&plain_key(key));
            let cached = Renderer::new().frame(&ed, 0).to_vec();
            let mut plain = Renderer::new();
            plain.use_layout = false;
            assert_eq!(plain.frame(&ed, 0), &cached[..], "step {i}");
        }
    }
    // The cache is used: a long line starts drawing near the left column,
    // not at the line start.
    let mut ed = editor_with(&"a".repeat(5000), 10, 2);
    ed.handle(&plain_key(KeyCode::End));
    let (view, doc) = ed.view_document(ed.focus().unwrap()).unwrap();
    assert_eq!(view.cursor().unwrap().column, 5000);
    let (offset, column) = view.layout().start_before(doc, 0, view.left());
    assert_eq!(offset, column);
    assert!(
        column > 0 && view.left() - column <= 1100,
        "{column} for {}",
        view.left()
    );
}

fn soft_wrapped(s: &str, width: u16, height: u16) -> Editor {
    let mut ed = editor_with(s, width, height);
    ed.set_option(
        flash_core::Scope::Global,
        flash_core::OptionId::SOFT_WRAP,
        flash_core::OptionValue::Bool(true),
    )
    .unwrap();
    ed
}

#[test]
fn soft_wrap_draws_rows_and_the_cursor_on_its_row() {
    let mut ed = soft_wrapped("hello world foo\nbar", 11, 5);
    let s = screen(&ed);
    assert_eq!(s.row(0).trim_end(), "hello");
    assert_eq!(s.row(1).trim_end(), "world foo");
    assert_eq!(s.row(2).trim_end(), "bar");
    assert_eq!(s.cursor, Some((0, 0)));
    // The cursor on "foo" is on the second row.
    for _ in 0..12 {
        ed.handle(&plain_key(KeyCode::Right));
    }
    assert_eq!(screen(&ed).cursor, Some((6, 1)));
    // Down goes to the next logical line.
    ed.handle(&plain_key(KeyCode::Down));
    assert_eq!(screen(&ed).cursor, Some((3, 2)));
    let view = ed.view(ed.focus().unwrap()).unwrap();
    assert_eq!(view.left(), 0);
}

#[test]
fn soft_wrap_scrolls_by_rows_inside_a_long_line() {
    // One line of 50 rows in a 3-row view: the cursor at its end shows
    // the last rows of the line.
    let line = "abcdefghij".repeat(50);
    let mut ed = soft_wrapped(&line, 10, 4);
    ed.handle(&plain_key(KeyCode::End));
    let view = ed.view(ed.focus().unwrap()).unwrap();
    assert_eq!((view.top(), view.top_row()), (0, 48));
    let s = screen(&ed);
    assert_eq!(s.row(0), "abcdefghij");
    assert_eq!(s.row(1), "abcdefghij");
    // The cursor cell after the full last row is on an empty row.
    assert_eq!(s.row(2).trim_end(), "");
    assert_eq!(s.cursor, Some((0, 2)));
    ed.handle(&plain_key(KeyCode::Home));
    let view = ed.view(ed.focus().unwrap()).unwrap();
    assert_eq!((view.top(), view.top_row()), (0, 0));
}

#[test]
fn search_matches_are_underlined_until_cleared() {
    let mut ed = editor_with("foo bar foo\nxfoo", 20, 4);
    // Normal mode, as typed.
    ed.handle(&plain_key(KeyCode::Esc));
    for c in "/foo".chars() {
        ed.handle(&plain_key(KeyCode::Char(c)));
    }
    ed.handle(&plain_key(KeyCode::Enter));
    let s = screen(&ed);
    let under = |y: usize| -> String {
        (0..20)
            .map(|x| if s.underlined[y][x] { 'u' } else { '.' })
            .collect()
    };
    assert_eq!(under(0), "uuu.....uuu.........");
    assert_eq!(under(1), ".uuu................");
    ed.run_named(
        "search-clear",
        &flash_core::Context {
            view: None,
            count: None,
            arg: None,
        },
    );
    let s = screen(&ed);
    assert!(s.underlined.iter().flatten().all(|&u| !u));
}

#[test]
fn the_latency_is_on_the_status_line_when_asked_for() {
    let mut ed = editor_with("x", 40, 3);
    ed.set_option(
        flash_core::Scope::Global,
        flash_core::OptionId::STATUS_LATENCY,
        flash_core::OptionValue::Bool(true),
    )
    .unwrap();
    assert!(
        screen(&ed).row(2).contains("  1 µs"),
        "{}",
        screen(&ed).row(2)
    );
}

/// A cursor move rewrites the status line's position and moves the
/// cursor: tens of bytes, not a screen.
#[test]
fn small_changes_write_few_bytes() {
    let text: String = (0..30)
        .map(|i| format!("line {i} of some text\n"))
        .collect();
    let mut ed = editor_with(&text, 80, 24);
    let mut r = Renderer::new();
    let first = r.frame(&ed, 0).len();
    assert!(first > 500, "the first frame is whole: {first}");
    ed.handle(&plain_key(KeyCode::Right));
    let moved = r.frame(&ed, 0).len();
    assert!(moved < 64, "a cursor move wrote {moved} bytes");
    ed.handle(&plain_key(KeyCode::Char('x')));
    let typed = r.frame(&ed, 0).len();
    assert!(typed < 120, "a character typed wrote {typed} bytes");
    // Nothing changed: nothing written.
    assert_eq!(r.frame(&ed, 0).len(), 0);
    assert_eq!(r.stats().cells, 0);
    // After invalidating, everything again.
    r.invalidate();
    assert!(r.frame(&ed, 0).len() > 500);
}

/// Split views are drawn in their tiles with a separator, the cursor in
/// the focused one.
#[test]
fn split_views_are_composed() {
    let mut ed = editor_with("left\ntext", 21, 7);
    let cx = flash_core::Context {
        view: None,
        count: None,
        arg: None,
    };
    ed.run_named("vsplit", &cx);
    let s = screen(&ed);
    assert_eq!(s.cells[0][10], '│');
    assert_eq!(s.row(0), "left      │left");
    assert_eq!(s.cursor, Some((11, 0)), "in the focused (right) view");
    ed.run_named("split", &cx);
    let s = screen(&ed);
    // The right half split again: a separator row naming its document.
    assert!(s.row(3).contains("│─ [scratc"), "{:?}", s.row(3));
    assert_eq!(s.cursor, Some((11, 4)));
    ed.run_named("only", &cx);
    let s = screen(&ed);
    assert_eq!(s.row(0), "left");
}

/// A theme's colors reach the terminal.
#[test]
fn theme_colors_are_written() {
    let mut ed = editor_with("abc", 20, 3);
    ed.load_config(
        "test",
        Some("[theme]\n\"ui.statusline\" = { fg = \"red\", bg = \"#102030\", modifiers = [\"bold\"] }\n"),
    );
    assert_eq!(ed.config_errors(), []);
    let bytes = frame(&ed);
    let s = String::from_utf8_lossy(&bytes);
    assert!(s.contains("\x1b[0;1;31;48;2;16;32;48m"), "{s:?}");
    let screen = Screen::of(&bytes, 20, 3);
    assert!(!screen.reversed[2][12], "the user's style replaces reverse");
}

fn plain_key(code: KeyCode) -> Event {
    plain(code)
}

#[test]
fn a_wide_character_cut_by_the_right_edge_is_spaces() {
    let ed = editor_with("a漢", 2, 3);
    let s = screen(&ed);
    assert_eq!(s.row(0), "a");
    assert!(!s.cells[0].contains(&'漢'));
}

#[test]
fn configured_thin_normal_cursor_preserves_the_rest_of_the_selection() {
    let mut ed = Editor::new(20, 3);
    let doc = ed.open(Text::from("abcd"), None);
    let v = ed.open_view(doc).unwrap();
    set(&mut ed, "line-numbers", "off");
    set(&mut ed, "cursor-shape-normal", "underline");
    ed.set_selection(v, Selection::single(Range::new(0, 3)))
        .unwrap();
    let s = screen(&ed);
    assert_eq!(s.cursor, Some((2, 0)));
    assert_eq!(s.reversed[0][..3], [true, true, false]);
}

#[test]
fn entering_insert_does_not_paint_a_block_under_the_beam() {
    let mut ed = Editor::new(20, 3);
    let doc = ed.open(Text::from(" abc"), None);
    ed.open_view(doc).unwrap();
    set(&mut ed, "line-numbers", "off");
    ed.handle(&plain(KeyCode::Char('i')));
    let s = screen(&ed);
    assert_eq!(s.cursor, Some((0, 0)));
    assert!(!s.reversed[0][0], "selection masks the insert beam");
}

#[test]
fn selections_and_secondary_cursors_are_reversed() {
    let mut ed = editor_with("abcdef\nxy", 20, 4);
    let view = ed.focus().unwrap();
    let sel = Selection::new([Range::new(1, 3), Range::point(5), Range::point(9)], 0).unwrap();
    ed.set_selection(view, sel).unwrap();
    let s = screen(&ed);
    let rev: Vec<bool> = s.reversed[0][..7].to_vec();
    assert_eq!(rev, [false, true, true, false, false, true, false]);
    // A secondary cursor at the end of line 2 is a reversed space.
    assert!(s.reversed[1][2]);
    assert_eq!(s.cursor, Some((3, 0)), "primary head");
}

#[test]
fn the_prompt_replaces_the_status_line_and_scrolls() {
    let mut ed = editor_with("text", 12, 3);
    ed.handle(&Event::Key(KeyEvent::new(
        KeyCode::Char('o'),
        Modifiers::CTRL,
    )));
    for c in "abc".chars() {
        ed.handle(&plain(KeyCode::Char(c)));
    }
    let s = screen(&ed);
    assert_eq!(s.row(2), "open: abc");
    assert!(!s.reversed[2][0]);
    assert_eq!(s.cursor, Some((9, 2)));
    // Longer than the screen: the tail with the cursor is shown.
    for c in "defghijk".chars() {
        ed.handle(&plain(KeyCode::Char(c)));
    }
    let s = screen(&ed);
    assert_eq!(s.row(2), "abcdefghijk");
    assert_eq!(s.cursor, Some((11, 2)));
    assert_eq!(s.row(0), "text");
}

/// While the prompt is open, what the editor says (a pattern that does not
/// compile, an origin lost to the revision log) is drawn after the input,
/// which keeps the cursor.
#[test]
fn the_prompt_shows_the_editors_message() {
    let mut ed = Editor::new(60, 3);
    let doc = ed.open(Text::from("text"), None);
    ed.open_view(doc).unwrap();
    for k in [KeyCode::Char('/'), KeyCode::Char('['), KeyCode::Enter] {
        ed.handle(&plain(k));
    }
    assert!(ed.prompt().is_some(), "a bad pattern keeps the prompt");
    assert!(!ed.message().is_empty());
    let s = screen(&ed);
    let row = s.row(2);
    assert!(row.starts_with("/["), "{row:?}");
    let shown = &ed.message()[..ed.message().len().min(20)];
    assert!(row.contains(shown), "{row:?} lacks {shown:?}");
    assert_eq!(s.cursor, Some((2, 2)), "the cursor stays in the input");
    // Too narrow for the message: the input wins.
    let mut ed = Editor::new(6, 3);
    let doc = ed.open(Text::from("text"), None);
    ed.open_view(doc).unwrap();
    for k in [KeyCode::Char('/'), KeyCode::Char('['), KeyCode::Enter] {
        ed.handle(&plain(k));
    }
    let s = screen(&ed);
    assert!(s.row(2).starts_with("/["), "{:?}", s.row(2));
    assert_eq!(s.cursor, Some((2, 2)));
}

/// The lost-origin message, said while typing a pattern.
#[test]
fn the_prompt_shows_a_lost_origin() {
    use flash_core::document::{Document, RevisionLog};
    use flash_core::{ChangeSet, Transaction};
    use std::num::NonZeroUsize;
    let mut ed = Editor::new(100, 3);
    let log = RevisionLog::with_limits(NonZeroUsize::new(1).unwrap(), usize::MAX);
    let v = ed.open_document(Document::new(Text::from("abc needle"), None).with_log(log));
    for c in "/ne".chars() {
        ed.handle(&plain(KeyCode::Char(c)));
    }
    let doc = ed.view(v).unwrap().doc();
    let other = ed.open_view(doc).unwrap();
    ed.set_focus(v).unwrap();
    for s in ["X", "Y"] {
        let len = ed.document(doc).unwrap().text().byte_len();
        let changes = ChangeSet::from_edits(len, [(0..0, s)]).unwrap();
        ed.commit(other, Transaction::new(changes, None)).unwrap();
    }
    ed.handle(&plain(KeyCode::Char('e')));
    assert!(
        ed.message().contains("changed too much"),
        "{}",
        ed.message()
    );
    let s = screen(&ed);
    let row = s.row(2);
    assert!(row.starts_with("/nee"), "{row:?}");
    assert!(row.contains("changed too much"), "{row:?}");
    assert_eq!(s.cursor, Some((4, 2)));
}

#[test]
fn without_focus_the_screen_is_cleared() {
    let mut ed = editor_with("hello", 20, 5);
    let view = ed.focus().unwrap();
    ed.close_view(view).unwrap();
    let s = screen(&ed);
    assert_eq!(s.row(0), "");
    assert_eq!(s.cursor, None);
}

#[test]
fn scrolls_to_the_primary_cursor() {
    let text: String = (0..100).map(|i| format!("line{i}\n")).collect();
    let mut ed = editor_with(&text, 40, 10);
    ed.handle(&Event::Key(KeyEvent::new(KeyCode::End, Modifiers::CTRL)));
    let s = screen(&ed);
    assert_eq!(s.row(7), "line99");
    assert_eq!(s.cursor, Some((0, 8)));
}

#[test]
fn survives_tiny_terminals() {
    for s in ["", "abc", "漢字\tx"] {
        for (w, h) in [(0, 0), (1, 1), (2, 1), (1, 5), (0, 5), (5, 0)] {
            let mut ed = editor_with(s, 80, 24);
            ed.handle(&Event::Resize {
                width: w,
                height: h,
            });
            Screen::of(&frame(&ed), w.into(), h.into());
            ed.handle(&plain(KeyCode::Char('z')));
            ed.handle(&plain(KeyCode::End));
            Screen::of(&frame(&ed), w.into(), h.into());
            ed.handle(&Event::Key(KeyEvent::new(
                KeyCode::Char('o'),
                Modifiers::CTRL,
            )));
            ed.handle(&plain(KeyCode::Char('漢')));
            Screen::of(&frame(&ed), w.into(), h.into());
        }
    }
}

/// A hostile trace can resize to 65535×65535: rendering stays bounded
/// (one cursor move and clear per row, nothing per empty cell).
#[test]
fn survives_a_huge_screen() {
    let mut ed = editor_with("abc\n漢字", 80, 24);
    ed.handle(&Event::Resize {
        width: u16::MAX,
        height: u16::MAX,
    });
    ed.handle(&Event::Key(KeyEvent::new(KeyCode::End, Modifiers::CTRL)));
    let start = std::time::Instant::now();
    let bytes = frame(&ed);
    assert!(bytes.len() < 2 << 20, "{} bytes", bytes.len());
    assert!(start.elapsed() < std::time::Duration::from_secs(2));
}

/// Random keys, pastes, and resizes over Unicode-heavy texts, rendered
/// after every event through the emulator: never panics, never draws past
/// the right edge, and no raw control character reaches the output.
#[test]
fn random_events_render_cleanly() {
    const PIECES: &[&str] = &[
        "a",
        "xyz ",
        "\n",
        "\r\n",
        "\r",
        "\t",
        "é",
        "e\u{301}",
        "老虎",
        "😀",
        "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}",
        "\u{1F1FA}\u{1F1F8}",
        "\u{7}",
        "\u{1b}[31m",
        "\u{202E}",
        "\u{200B}",
    ];
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n) as usize
    };
    let codes = [
        KeyCode::Left,
        KeyCode::Right,
        KeyCode::Up,
        KeyCode::Down,
        KeyCode::Home,
        KeyCode::End,
        KeyCode::PageUp,
        KeyCode::PageDown,
        KeyCode::Backspace,
        KeyCode::Delete,
        KeyCode::Enter,
        KeyCode::Tab,
        KeyCode::Esc,
        KeyCode::Char('x'),
        KeyCode::Char('o'),
        KeyCode::Char('c'),
        KeyCode::Char('v'),
        KeyCode::Char('é'),
        KeyCode::Char('漢'),
        KeyCode::Char('\u{301}'),
    ];
    let mods = [
        Modifiers::NONE,
        Modifiers::SHIFT,
        Modifiers::CTRL,
        Modifiers::ALT,
    ];
    for run in 0..150 {
        let text: String = (0..next(40))
            .map(|_| PIECES[next(PIECES.len() as u64)])
            .collect();
        let mut ed = editor_with(&text, 1 + next(30) as u16, 1 + next(8) as u16);
        if next(2) == 0 {
            ed.set_option(
                flash_core::Scope::Global,
                flash_core::OptionId::SOFT_WRAP,
                flash_core::OptionValue::Bool(true),
            )
            .unwrap();
        }
        let mut renderer = Renderer::new();
        // Every strategy keeps the screen right.
        renderer.set_strategy([Strategy::Cells, Strategy::Rows, Strategy::Full][run % 3]);
        if next(3) == 0 {
            ed.run_named(
                if next(2) == 0 { "split" } else { "vsplit" },
                &flash_core::Context {
                    view: None,
                    count: None,
                    arg: None,
                },
            );
        }
        let (w0, h0) = ed.screen();
        let mut screen = Screen::new(w0.into(), h0.into(), false);
        for _ in 0..100 {
            let event = match next(20) {
                0 => Event::Paste {
                    text: PIECES[next(PIECES.len() as u64)].to_owned(),
                },
                1 => Event::Resize {
                    width: next(12) as u16,
                    height: next(5) as u16,
                },
                _ => Event::Key(KeyEvent::new(
                    codes[next(codes.len() as u64)],
                    mods[next(mods.len() as u64)],
                )),
            };
            ed.handle(&event);
            ed.take_requests();
            let (w, h) = ed.screen();
            if (usize::from(w), usize::from(h)) != (screen.term.w, screen.term.h) {
                // A resize: the terminal is a new size (the renderer
                // writes a whole frame).
                screen = Screen::new(w.into(), h.into(), false);
            }
            let bytes = renderer.frame(&ed, 0).to_vec();
            screen.apply(&bytes);
            // What the changes left on screen is what a whole frame, laid
            // out without the cache, shows.
            let mut plain_renderer = Renderer::new();
            plain_renderer.use_layout = false;
            let full = Screen::of(plain_renderer.frame(&ed, 0), w.into(), h.into());
            if full.shows() != screen.shows() {
                let f = ed.focus().unwrap();
                let (v, d) = ed.view_document(f).unwrap();
                for y in 0..full.cells.len() {
                    eprintln!(
                        "{y}: full {:?} {:?} | diffed {:?} {:?}",
                        full.cells[y].iter().collect::<String>(),
                        full.reversed[y]
                            .iter()
                            .map(|&r| if r { 'r' } else { '.' })
                            .collect::<String>(),
                        screen.cells[y].iter().collect::<String>(),
                        screen.reversed[y]
                            .iter()
                            .map(|&r| if r { 'r' } else { '.' })
                            .collect::<String>(),
                    );
                }
                eprintln!(
                    "cursor full {:?} diffed {:?}; strategy {}; frame {:?}",
                    full.cursor,
                    screen.cursor,
                    run % 3,
                    String::from_utf8_lossy(&bytes)
                );
                panic!(
                    "after {event:?}: text {:?} sel {:?} left {} top {} size {:?} cursor {:?}",
                    d.text().to_string(),
                    d.selection(f),
                    v.left(),
                    v.top(),
                    v.size(),
                    v.cursor()
                );
            }
        }
    }
}

/// Normal mode: the cursor cell is the block's grapheme (not the head
/// after it), the status line names the mode and the keys typed so far,
/// and the cursor is a block; the prompt's is a bar.
#[test]
fn normal_mode_draws_the_block_and_shows_the_mode() {
    let mut ed = Editor::new(40, 3);
    let doc = ed.open(Text::from("ab漢cd\nxy"), None);
    ed.open_view(doc).unwrap();
    let s = screen(&ed);
    assert_eq!(s.cursor, Some((0, 0)));
    assert!(s.reversed[0][0] && !s.reversed[0][1], "the block is drawn");
    assert!(
        s.row(2).starts_with("NORMAL  [scratch]  1:1"),
        "{}",
        s.row(2)
    );
    assert_eq!(s.cursor_style, Some(2), "a steady block");
    for c in ['l', 'l'] {
        ed.handle(&plain(KeyCode::Char(c)));
    }
    let s = screen(&ed);
    assert_eq!(s.cursor, Some((2, 0)), "on 漢, not after it");
    assert!(
        s.row(2).starts_with("NORMAL  [scratch]  1:3"),
        "{}",
        s.row(2)
    );
    ed.handle(&plain(KeyCode::Char('2')));
    ed.handle(&plain(KeyCode::Char('g')));
    assert!(
        screen(&ed).row(2).starts_with("NORMAL 2 g  "),
        "{}",
        screen(&ed).row(2)
    );
    ed.handle(&plain(KeyCode::Esc));
    ed.handle(&plain(KeyCode::Char(':')));
    let s = screen(&ed);
    assert_eq!(s.row(2), ":");
    assert_eq!(s.cursor_style, Some(6), "the prompt's bar");
}

fn search(ed: &mut Editor, pattern: &str) {
    ed.handle(&plain_key(KeyCode::Esc));
    ed.handle(&plain_key(KeyCode::Char('/')));
    for c in pattern.chars() {
        ed.handle(&plain_key(KeyCode::Char(c)));
    }
    ed.handle(&plain_key(KeyCode::Enter));
}

fn underlined(s: &Screen, y: usize, w: usize) -> String {
    (0..w)
        .map(|x| if s.underlined[y][x] { 'u' } else { '.' })
        .collect()
}

/// Highlighting sees the whole text, as search does: `^foo` does not match
/// after a newline, `\bfoo` not inside a word, `foo\b` not before a letter
/// past the right edge.
#[test]
fn highlighting_keeps_the_whole_text_as_context() {
    let mut ed = editor_with("x\nfoo\n", 20, 4);
    search(&mut ed, "^foo");
    let s = screen(&ed);
    assert_eq!(underlined(&s, 1, 20), "....................");

    let mut ed = editor_with("afoo foo", 20, 3);
    search(&mut ed, r"\bfoo");
    assert_eq!(underlined(&screen(&ed), 0, 20), ".....uuu............");

    // The view is 5 wide: "abfoo" shows, the "x" after it does not.
    let mut ed = editor_with("abfoox\nabfoo", 5, 4);
    search(&mut ed, r"foo\b");
    ed.handle(&plain_key(KeyCode::Char('g')));
    ed.handle(&plain_key(KeyCode::Char('g')));
    let s = screen(&ed);
    assert_eq!(underlined(&s, 0, 5), ".....");
    assert_eq!(underlined(&s, 1, 5), "..uuu");
}

/// A match is highlighted where it shows even when it starts before the
/// left edge of a horizontally scrolled long line.
#[test]
fn highlighting_on_a_scrolled_long_line() {
    let line = format!("{}needle{}", "x".repeat(5000), "y".repeat(5000));
    let mut ed = editor_with(&line, 20, 3);
    search(&mut ed, "needle");
    let s = screen(&ed);
    let row = underlined(&s, 0, 20);
    assert_eq!(row.matches('u').count(), 6, "{row}");
}

/// An unchanged frame reuses the last frame's matches: no search runs
/// (every frame searched up to 64 KiB per line).
#[test]
fn unchanged_frames_do_not_search_again() {
    let mut ed = editor_with("foo bar foo\nxfoo", 20, 4);
    search(&mut ed, "foo");
    let mut r = Renderer::new();
    r.frame(&ed, 0);
    assert!(r.highlight_bytes() > 0);
    r.frame(&ed, 0);
    assert_eq!(r.highlight_bytes(), 0, "cached");
    // A new pattern searches again.
    search(&mut ed, "bar");
    r.frame(&ed, 0);
    assert!(r.highlight_bytes() > 0);
    // So does an edit.
    ed.handle(&plain_key(KeyCode::Char('i')));
    ed.handle(&plain_key(KeyCode::Char('Q')));
    r.frame(&ed, 0);
    assert!(r.highlight_bytes() > 0);
    let s = Screen::of(
        &{
            let mut fresh = Renderer::new();
            fresh.frame(&ed, 0).to_vec()
        },
        20,
        4,
    );
    assert!(s.underlined.iter().flatten().any(|&u| u));
}

/// The bytes searched for highlights follow what is visible, not the
/// lines' lengths: 24 lines of 70,000 `a` under `.` search about a
/// screen's worth, not 24 × 64 KiB.
#[test]
fn highlight_work_is_bounded_by_the_visible_text() {
    let text = format!("{}\n", "a".repeat(70_000)).repeat(24);
    let mut ed = editor_with(&text, 80, 24);
    search(&mut ed, ".");
    let mut r = Renderer::new();
    r.frame(&ed, 0);
    let searched = r.highlight_bytes();
    assert!(searched > 0);
    assert!(searched <= 23 * 4096, "{searched} bytes searched");
}

/// A match crossing a wrapped row break is underlined on both rows (a
/// 7b limitation: each row searched only itself).
#[test]
fn a_match_across_a_wrapped_row_break_is_underlined() {
    let mut ed = soft_wrapped("aaaaaaaneedle bb", 10, 4);
    search(&mut ed, "needle");
    let s = screen(&ed);
    let rows = format!("{}|{}", underlined(&s, 0, 10), underlined(&s, 1, 10));
    assert_eq!(rows.matches('u').count(), 6, "{rows}");
}

/// Regression: a match over a line break (`one\ntwo`) was selected whole
/// but underlined on its first line only: the second line's window looked
/// back no further than its own line's start.
#[test]
fn a_match_over_a_line_break_is_underlined_on_both_lines() {
    let mut ed = editor_with("one\ntwo\n", 10, 4);
    search(&mut ed, r"one\ntwo");
    let s = screen(&ed);
    assert_eq!(underlined(&s, 0, 10), "uuu.......");
    assert_eq!(underlined(&s, 1, 10), "uuu.......");
}

/// The cells of row `y` outside `skip`, as a per-char or cluster-aware
/// terminal shows them.
fn outside(s: &Screen, y: usize, skip: std::ops::Range<usize>) -> Vec<(usize, char)> {
    s.cells[y]
        .iter()
        .copied()
        .enumerate()
        .filter(|(x, _)| !skip.contains(x))
        .collect()
}

/// Regression: a cluster terminals disagree on, written into unchanged
/// neighbours by a cell-diff frame. A terminal that draws it per char (4
/// cells, not 2) overdraws the next two cells; the frame must repaint them,
/// so the screen matches a fresh full frame outside the cluster on either
/// kind of terminal.
#[test]
fn an_incremental_frame_repairs_what_a_disputed_cluster_overdraws() {
    use crate::emit::Emitter;
    use crate::grid::Grid;
    use flash_core::theme::Style;
    let style = Style::default();
    let mut prev = Grid::new(10, 2);
    for (x, c) in "abcd|RIGHT".chars().enumerate() {
        prev.put(x as u16, 0, 10, c.encode_utf8(&mut [0; 4]), 1, style, false);
    }
    let mut next = prev.clone();
    let family = "\u{1F469}\u{200D}\u{1F4BB}";
    next.put_disputed(2, 0, 10, family, 2, style, 2);
    for strategy in [Strategy::Full, Strategy::Rows, Strategy::Cells] {
        for per_char in [false, true] {
            let mut emitter = Emitter::default();
            let mut first = Vec::new();
            emitter.frame(&mut first, None, &prev, None, strategy);
            let mut second = Vec::new();
            emitter.frame(&mut second, Some(&prev), &next, None, strategy);
            let mut incremental = Screen::new(10, 2, per_char);
            incremental.apply(&first);
            incremental.apply(&second);
            let mut fresh = Vec::new();
            Emitter::default().frame(&mut fresh, None, &next, None, strategy);
            let fresh = Screen::emulate(&fresh, 10, 2, per_char);
            // A fresh frame repaints what the cluster overdraws: only
            // the cluster's own cells may differ.
            assert_eq!(
                outside(&incremental, 0, 2..4),
                outside(&fresh, 0, 2..4),
                "{strategy:?}, per_char {per_char}"
            );
        }
    }
    // The repaired neighbours: every cell from the cluster's end to the
    // end of its overdraw is written again.
    let mut emitter = Emitter::default();
    let mut out = Vec::new();
    emitter.frame(&mut out, None, &prev, None, Strategy::Cells);
    out.clear();
    emitter.frame(&mut out, Some(&prev), &next, None, Strategy::Cells);
    let s = String::from_utf8(out).unwrap();
    assert!(s.contains("|R"), "{s:?}");
}

/// A disputed cluster whose per-char width would cross the screen's right
/// edge is drawn as U+FFFD: a terminal that draws it per char would
/// otherwise wrap it onto the next row (or scroll at the bottom right),
/// which no later cursor move repairs.
#[test]
fn a_disputed_cluster_never_wraps_at_the_right_edge() {
    let family = "\u{1F469}\u{200D}\u{1F4BB}";
    for width in [4u16, 6] {
        let ed = editor_with(&format!("ab{family}"), width, 3);
        let bytes = frame(&ed);
        let per_char = Screen::emulate(&bytes, usize::from(width), 3, true);
        let aware = Screen::emulate(&bytes, usize::from(width), 3, false);
        if width == 4 {
            assert_eq!(per_char.cells[0][2], '\u{fffd}', "{:?}", per_char.cells[0]);
            assert_eq!(aware.cells[0][2], '\u{fffd}');
        } else {
            // Room for all 4 per-char cells (2 + 4): drawn as itself.
            assert_eq!(aware.cells[0][2], '\u{1F469}');
        }
    }
}

/// The same across a split's separator: an edit in the left pane next to
/// the separator leaves the separator and the right pane intact on a
/// per-char terminal, frame after frame.
#[test]
fn a_disputed_cluster_beside_a_separator_leaves_it_intact() {
    let family = "\u{1F469}\u{200D}\u{1F4BB}";
    let mut ed = editor_with("abcdefgh", 21, 3);
    let cx = flash_core::Context {
        view: None,
        count: None,
        arg: None,
    };
    ed.run_named("vsplit", &cx);
    // Focus the left pane and type the cluster at its last two columns.
    ed.run_named("next-tile", &cx);
    ed.set_selection(ed.focus().unwrap(), Selection::point(8))
        .unwrap();
    let mut renderer = Renderer::new();
    let mut screen = Screen::new(21, 3, true);
    screen.apply(renderer.frame(&ed, 0));
    ed.handle(&Event::Paste {
        text: family.to_owned(),
    });
    screen.apply(renderer.frame(&ed, 0));
    let fresh = Screen::emulate(Renderer::new().frame(&ed, 0), 21, 3, true);
    assert_eq!(fresh.cells[0][10], '│');
    assert_eq!(outside(&screen, 0, 8..10), outside(&fresh, 0, 8..10));
}

/// Regression: a cluster whose per-char width is far beyond what a cell can
/// record (402 cells for 201 joined people) is still judged by its true
/// width: on a 300-column screen it is drawn as U+FFFD, in the text and in
/// the prompt.
#[test]
fn a_very_long_cluster_is_judged_by_its_true_width() {
    let cluster = format!("\u{1F469}{}", "\u{200D}\u{1F469}".repeat(200));
    let ed = editor_with(&cluster, 300, 3);
    let bytes = frame(&ed);
    assert!(
        !String::from_utf8_lossy(&bytes).contains(&cluster),
        "the raw cluster was written"
    );
    let s = Screen::emulate(&bytes, 300, 3, true);
    assert_eq!(s.cells[0][0], '\u{fffd}');
    // The prompt draws text the same way.
    let mut ed = editor_with("", 300, 3);
    ed.handle(&Event::Key(KeyEvent::new(
        KeyCode::Char('o'),
        Modifiers::CTRL,
    )));
    ed.handle(&Event::Paste {
        text: cluster.clone(),
    });
    let bytes = frame(&ed);
    assert!(!String::from_utf8_lossy(&bytes).contains(&cluster));
    Screen::emulate(&bytes, 300, 3, true);
}

/// The boundary of what a cell records: a spill of 255 is kept (and
/// repainted), 256 is drawn as U+FFFD whatever room there is.
#[test]
fn spill_beyond_a_cell_falls_back() {
    use crate::grid::Grid;
    use flash_core::theme::Style;
    let mut g = Grid::new(1000, 1);
    g.put_disputed(
        0,
        0,
        1000,
        "\u{1F469}\u{200D}\u{1F4BB}",
        2,
        Style::default(),
        255,
    );
    assert_eq!(g.cell(0, 0).spill, 255);
    assert_eq!(g.cell(0, 0).symbol, "\u{1F469}\u{200D}\u{1F4BB}");
    g.put_disputed(
        10,
        0,
        1000,
        "\u{1F469}\u{200D}\u{1F4BB}",
        2,
        Style::default(),
        256,
    );
    assert_eq!(g.cell(10, 0).symbol, "\u{fffd}");
    assert_eq!(g.cell(10, 0).spill, 0);
}

/// Decorate `start..end` of the focused view's document in `scope` (a
/// namespace for the tests).
fn decorate(
    ed: &mut Editor,
    start: usize,
    end: usize,
    scope: &str,
) -> flash_core::marker::MarkerId {
    use flash_core::marker::MarkerSpec;
    let doc = ed.view(ed.focus().unwrap()).unwrap().doc();
    let ns = ed
        .register_namespace("test", flash_core::Owner::CONFIG)
        .unwrap();
    let decoration = Some(ed.scope(scope));
    ed.add_marker(
        doc,
        MarkerSpec {
            decoration,
            ..MarkerSpec::new(start, end, ns, flash_core::Owner::CONFIG)
        },
    )
    .unwrap()
}

fn themed(s: &str, w: u16, h: u16) -> Editor {
    let mut ed = editor_with(s, w, h);
    ed.load_config(
        "test",
        Some("[theme]\n\"diagnostic.error\" = \"underline\"\n\"diagnostic.hint\" = \"reverse\"\n"),
    );
    assert_eq!(ed.config_errors(), []);
    ed
}

/// A decorated marker's range is drawn in its scope's style, and follows
/// edits; an undecorated or unstyled one changes nothing.
#[test]
fn decorations_are_drawn_in_their_scope_style() {
    let mut ed = themed("hello world", 20, 3);
    decorate(&mut ed, 6, 11, "diagnostic.error");
    decorate(&mut ed, 0, 2, "no.such.scope");
    let s = screen(&ed);
    assert_eq!(underlined(&s, 0, 14), "......uuuuu...");
    // Typing at the start moves it.
    ed.handle(&plain(KeyCode::Char('>')));
    let s = screen(&ed);
    assert_eq!(s.row(0), ">hello world");
    assert_eq!(underlined(&s, 0, 14), ".......uuuuu..");
}

/// Overlapping decorations combine; the selection and search highlight
/// draw over them.
#[test]
fn decorations_combine_under_selection_and_search() {
    let mut ed = themed("abcdefgh", 20, 3);
    decorate(&mut ed, 1, 5, "diagnostic.error");
    decorate(&mut ed, 3, 7, "diagnostic.hint");
    let rev = |s: &Screen| -> String {
        (0..9)
            .map(|x| if s.reversed[0][x] { 'r' } else { '.' })
            .collect()
    };
    let s = screen(&ed);
    assert_eq!(underlined(&s, 0, 9), ".uuuu....");
    assert_eq!(rev(&s), "...rrrr..", "the hint");
    // A selection over 0..2 keeps the error's underline under its own
    // reverse video.
    let view = ed.focus().unwrap();
    ed.set_selection(view, Selection::single(Range::new(0, 2)))
        .unwrap();
    let s = screen(&ed);
    assert_eq!(rev(&s), "rr.rrrr..");
    assert_eq!(underlined(&s, 0, 9), ".uuuu....");
    // A search match draws over a decoration too (underline on 6..8).
    search(&mut ed, "gh");
    let s = screen(&ed);
    assert_eq!(underlined(&s, 0, 9), ".uuuu.uu.");
}

/// On a horizontally scrolled long line and on wrapped rows, the right
/// cells are decorated.
#[test]
fn decorations_on_scrolled_and_wrapped_lines() {
    let line = "x".repeat(100);
    let mut ed = themed(&line, 10, 3);
    decorate(&mut ed, 52, 55, "diagnostic.error");
    let view = ed.focus().unwrap();
    ed.set_selection(view, Selection::point(55)).unwrap();
    let left = ed.view(view).unwrap().left();
    let s = screen(&ed);
    let want: String = (0..10)
        .map(|x| {
            if (52..55).contains(&(left + x)) {
                'u'
            } else {
                '.'
            }
        })
        .collect();
    assert_eq!(underlined(&s, 0, 10), want, "left {left}");
    // Wrapped: row 5 holds bytes 50..60.
    let mut ed = themed(&line, 10, 12);
    ed.set_option(
        flash_core::Scope::Global,
        flash_core::OptionId::SOFT_WRAP,
        flash_core::OptionValue::Bool(true),
    )
    .unwrap();
    decorate(&mut ed, 58, 62, "diagnostic.error");
    let s = screen(&ed);
    assert_eq!(underlined(&s, 5, 10), "........uu");
    assert_eq!(underlined(&s, 6, 10), "uu........");
}

/// Review: a decoration is drawn over every grapheme its bytes touch. A
/// marker on only the combining accent of "e\u{301}" (bytes 1..3, char
/// boundaries; e.g. a diagnostic on that code point) is drawn nowhere: each
/// grapheme takes the decorations covering its first byte, so a marker
/// starting inside a cluster is skipped, while one ending inside it (0..1)
/// is drawn.
#[test]
fn a_decoration_starting_inside_a_cluster_is_drawn() {
    let mut ed = themed("e\u{301}x", 20, 3);
    decorate(&mut ed, 0, 1, "diagnostic.hint");
    decorate(&mut ed, 1, 3, "diagnostic.error");
    let s = screen(&ed);
    assert!(
        s.reversed[0][0],
        "the marker ending inside the cluster draws"
    );
    assert_eq!(
        underlined(&s, 0, 3),
        "u..",
        "the marker on bytes 1..3 (inside the first cluster) is not drawn"
    );
}

/// Regression: an empty decoration (a language server's point diagnostic,
/// "expected `;`") was drawn nowhere. It is drawn over the grapheme at its
/// position, or at a line's end over the one before it; on an empty line
/// there is nothing to draw it on.
#[test]
fn an_empty_decoration_is_drawn_on_a_grapheme() {
    let mut ed = themed("ab;\n\ncd", 20, 4);
    decorate(&mut ed, 1, 1, "diagnostic.error");
    decorate(&mut ed, 3, 3, "diagnostic.error");
    decorate(&mut ed, 4, 4, "diagnostic.error");
    decorate(&mut ed, 7, 7, "diagnostic.error");
    let s = screen(&ed);
    assert_eq!(underlined(&s, 0, 4), ".uu.", "mid-line and at the line end");
    assert_eq!(underlined(&s, 1, 4), "....", "an empty line");
    assert_eq!(underlined(&s, 2, 4), ".u..", "at the text's end");
    // Drawn before its line end, it still combines with a decoration
    // starting at that line end.
    let mut ed = themed("abc\nde", 20, 4);
    decorate(&mut ed, 3, 5, "diagnostic.hint");
    decorate(&mut ed, 3, 3, "diagnostic.error");
    let s = screen(&ed);
    assert_eq!(underlined(&s, 0, 4), "..u.");
    assert!(s.reversed[1][0] && !s.reversed[1][1]);
}

/// Decorations follow the theme: a reloaded style is drawn at once.
#[test]
fn decorations_follow_theme_reloads() {
    let mut ed = themed("abc", 20, 3);
    decorate(&mut ed, 0, 3, "diagnostic.error");
    assert_eq!(underlined(&screen(&ed), 0, 3), "uuu");
    ed.load_config("test", Some("[theme]\n\"diagnostic.error\" = {}\n"));
    assert_eq!(underlined(&screen(&ed), 0, 3), "...");
}

/// The decorations a frame collects follow what is visible, not the line's
/// length: a 200,000-byte line with a marker every 10 bytes, drawn 20
/// columns wide, collects the few markers on screen (every marker to the
/// end of the line, every frame).
#[test]
fn decoration_work_is_bounded_by_the_visible_text() {
    use flash_core::marker::MarkerSpec;
    let line = "x".repeat(200_000);
    let mut ed = themed(&line, 20, 3);
    let doc = ed.view(ed.focus().unwrap()).unwrap().doc();
    let ns = ed
        .register_namespace("test", flash_core::Owner::CONFIG)
        .unwrap();
    let decoration = Some(ed.scope("diagnostic.error"));
    let specs = (0..20_000).map(|i| MarkerSpec {
        decoration,
        ..MarkerSpec::new(i * 10, i * 10 + 3, ns, flash_core::Owner::CONFIG)
    });
    ed.add_markers(doc, specs).unwrap();
    let mut r = Renderer::new();
    r.frame(&ed, 0);
    assert_eq!(underlined(&screen(&ed), 0, 20), "uuu.......uuu.......");
    assert!(r.decorations() <= 4, "{} decorations", r.decorations());
    // Scrolled to the middle of the line: still only what shows.
    let view = ed.focus().unwrap();
    ed.set_selection(view, Selection::point(100_005)).unwrap();
    r.frame(&ed, 0);
    let s = screen(&ed);
    let left = ed.view(view).unwrap().left();
    let want: String = (0..20)
        .map(|x| if (left + x) % 10 < 3 { 'u' } else { '.' })
        .collect();
    assert_eq!(underlined(&s, 0, 20), want, "left {left}");
    assert!(r.decorations() <= 64, "{} decorations", r.decorations());
}

/// An editor with a Rust document whose `fn` keywords are highlighted
/// (installed by hand, as the worker would), keywords underlined by the
/// theme.
fn highlighted(s: &str, w: u16, h: u16) -> Editor {
    use flash_core::syntax::{LanguageInfo, Span, SyntaxDone};
    let mut ed = Editor::new(w, h);
    ed.load_config(
        "test",
        Some("[theme]\n\"syntax.keyword\" = \"underline\"\n\"diagnostic.hint\" = \"reverse\"\n"),
    );
    ed.register_language(
        LanguageInfo {
            name: "rust".into(),
            extensions: vec!["rs".into()],
            first_lines: vec![],
        },
        flash_core::Owner::BUILTIN,
    )
    .unwrap();
    let doc = ed.open(Text::from(s), Some("a.rs".into()));
    ed.open_view(doc).unwrap();
    let job = ed
        .take_requests()
        .into_iter()
        .find_map(|r| match r {
            flash_core::Request::Syntax(job) => Some(job),
            _ => None,
        })
        .unwrap();
    let spans = s
        .match_indices("fn")
        .map(|(i, _)| Span {
            start: i,
            end: i + 2,
            capture: 0,
        })
        .collect();
    let fx = ed.syntax_done(SyntaxDone {
        doc,
        job: job.job,
        revision: job.revision,
        language: job.language,
        windows: job.windows,
        spans,
        captures: std::sync::Arc::from(vec!["keyword".to_owned()]),
        error: None,
        objects: None,
    });
    assert!(fx.syntax);
    ed
}

/// Highlights are drawn in their scope's style, under decorations, the
/// search highlight and the selection.
#[test]
fn syntax_spans_are_drawn_under_decorations() {
    let mut ed = highlighted("fn a() {}\nfn b() {}\n", 20, 4);
    let s = screen(&ed);
    assert_eq!(underlined(&s, 0, 10), "uu........");
    assert_eq!(underlined(&s, 1, 10), "uu........");
    // A decoration over 1..3 reverses on top; the underline stays (the
    // cursor, itself reversed, is moved off the first line).
    let view = ed.focus().unwrap();
    ed.set_selection(view, Selection::point(15)).unwrap();
    decorate(&mut ed, 1, 3, "diagnostic.hint");
    let s = screen(&ed);
    let rev: String = (0..10)
        .map(|x| if s.reversed[0][x] { 'r' } else { '.' })
        .collect();
    assert_eq!(rev, ".rr.......");
    assert_eq!(underlined(&s, 0, 10), "uu........");
}

/// An edit keeps the highlights it did not touch, shifted, until the
/// next result: typing before `fn` moves its underline.
#[test]
fn edited_lines_keep_provisional_styles() {
    let mut ed = highlighted("fn a() {}\n", 20, 3);
    let view = ed.focus().unwrap();
    ed.handle(&plain_key(KeyCode::Char('i')));
    ed.set_selection(view, Selection::point(0)).unwrap();
    ed.handle(&plain_key(KeyCode::Char(' ')));
    ed.handle(&plain_key(KeyCode::Char(' ')));
    let s = screen(&ed);
    assert_eq!(s.row(0), "  fn a() {}");
    assert_eq!(underlined(&s, 0, 10), "..uu......");
}

/// Highlights are drawn on a horizontally scrolled line and on wrapped
/// rows.
#[test]
fn syntax_spans_on_scrolled_and_wrapped_lines() {
    let line = format!("{}fn{}\n", "x".repeat(50), "y".repeat(50));
    let mut ed = highlighted(&line, 10, 3);
    let view = ed.focus().unwrap();
    ed.set_selection(view, Selection::point(52)).unwrap();
    let left = ed.view(view).unwrap().left();
    let s = screen(&ed);
    let want: String = (0..10)
        .map(|x| {
            if (50..52).contains(&(left + x)) {
                'u'
            } else {
                '.'
            }
        })
        .collect();
    assert_eq!(underlined(&s, 0, 10), want, "left {left}");
    let mut ed = highlighted(&line, 10, 14);
    ed.set_option(
        flash_core::Scope::Global,
        flash_core::OptionId::SOFT_WRAP,
        flash_core::OptionValue::Bool(true),
    )
    .unwrap();
    let s = screen(&ed);
    assert_eq!(underlined(&s, 5, 10), "uu........");
}

/// With no message to show, the status line shows the diagnostic under the
/// cursor.
#[test]
fn the_status_line_shows_the_diagnostic_at_the_cursor() {
    use flash_core::lsp::{Diagnostic, Diagnostics, Severity};
    use flash_core::syntax::LanguageInfo;
    let mut ed = Editor::new(80, 3);
    ed.register_language(
        LanguageInfo {
            name: "rust".into(),
            extensions: vec!["rs".into()],
            first_lines: vec![],
        },
        flash_core::Owner::BUILTIN,
    )
    .unwrap();
    ed.load_config("test", Some("[options]\nlsp = true\n"));
    let doc = ed.open(Text::from("let a = b;\n"), Some("a.rs".into()));
    let view = ed.open_view(doc).unwrap();
    ed.take_requests();
    ed.lsp_attached(doc, 1);
    let revision = ed.document(doc).unwrap().revision();
    ed.lsp_diagnostics(Diagnostics {
        doc,
        session: 1,
        attachment: ed.document(doc).unwrap().lsp_attachment().unwrap(),
        revision,
        items: vec![Diagnostic {
            start: 8,
            end: 9,
            severity: Severity::Error,
            message: "cannot find value `b`".into(),
        }],
        dropped: 0,
    });
    // A motion clears the config's message, so the diagnostic shows.
    for _ in 0..8 {
        ed.handle(&Event::Key(KeyEvent::plain(KeyCode::Right)));
    }
    assert_eq!(ed.cursor_position(view), Some(8));
    let status = screen(&ed).row(2);
    assert!(status.ends_with("error: cannot find value `b`"), "{status}");
    // Another message takes precedence.
    ed.notify("saved");
    let status = screen(&ed).row(2);
    assert!(
        status.ends_with("saved") && !status.contains("cannot find"),
        "{status}"
    );
    ed.handle(&Event::Key(KeyEvent::plain(KeyCode::Left)));
    let status = screen(&ed).row(2);
    assert!(!status.contains("cannot find"), "{status}");
    // With `echo-area`: the echo area (the last row) shows it, as it
    // shows messages, and the status line above it does not.
    ed.set_option_text(flash_core::Scope::Global, "echo-area", "true")
        .unwrap();
    ed.handle(&Event::Key(KeyEvent::plain(KeyCode::Right)));
    let s = screen(&ed);
    assert_eq!(s.row(2), "error: cannot find value `b`");
    assert!(!s.row(1).contains("cannot find"), "{:?}", s.row(1));
    ed.notify("saved");
    assert_eq!(screen(&ed).row(2), "saved");
}

/// An editor with `text` open as `a.rs`, attached to language server
/// session 1, its cursor at `at`.
fn lsp_editor(text: &str, width: u16, height: u16, at: usize) -> (Editor, flash_core::ViewId) {
    use flash_core::syntax::LanguageInfo;
    let mut ed = Editor::new(width, height);
    ed.register_language(
        LanguageInfo {
            name: "rust".into(),
            extensions: vec!["rs".into()],
            first_lines: vec![],
        },
        flash_core::Owner::BUILTIN,
    )
    .unwrap();
    // No sign column (an attached server keeps one): the columns below
    // are the text's.
    ed.load_config(
        "test",
        Some("[options]\nlsp = true\nsign-column = \"no\"\n"),
    );
    let doc = ed.open(Text::from(text), Some("a.rs".into()));
    let view = ed.open_view(doc).unwrap();
    ed.take_requests();
    ed.lsp_attached(doc, 1);
    ed.set_selection(view, Selection::point(at)).unwrap();
    (ed, view)
}

/// Asks `command` at the cursor and answers it with `body`.
fn answer(ed: &mut Editor, command: &str, body: flash_core::lsp::ReplyBody) {
    ed.run_named(
        command,
        &flash_core::Context {
            view: None,
            count: None,
            arg: None,
        },
    );
    let call = ed
        .take_requests()
        .into_iter()
        .find_map(|r| match r {
            flash_core::Request::LspCall(c) => Some(c),
            _ => None,
        })
        .expect("a call");
    ed.lsp_reply(flash_core::lsp::Reply {
        id: call.id,
        session: 1,
        doc: call.doc,
        revision: call.revision,
        body,
    });
    assert!(ed.popup().is_some());
}

#[test]
fn hover_is_drawn_below_the_cursor_in_a_rounded_box() {
    let (mut ed, _) = lsp_editor("let a = 1;\nx\n", 30, 6, 4);
    answer(
        &mut ed,
        "hover",
        flash_core::lsp::ReplyBody::Hover(Some("a: i32\nlocal".into())),
    );
    let s = screen(&ed);
    assert_eq!(s.cursor, Some((4, 0)), "the cursor stays in the text");
    // At column 4, from row 1: the border round the text, a space each
    // side of the longest line; over the text below the cursor.
    assert_eq!(s.row(1), "x   ╭────────╮");
    assert_eq!(&s.row(2)[4..], "│ a: i32 │");
    assert_eq!(&s.row(3)[4..], "│ local  │");
    assert_eq!(&s.row(4)[4..], "╰────────╯", "two lines only");
    assert!((4..14).all(|x| !s.reversed[2][x]), "no item is selected");
    // The next key dismisses it.
    ed.handle(&plain(KeyCode::Esc));
    let s = screen(&ed);
    assert_eq!(s.row(1), "x");
    assert_eq!(s.row(2), "");
}

#[test]
fn the_popup_stays_inside_the_screen() {
    // The cursor on the last text row, near the right edge: the box goes
    // above it and moves left.
    let text = "\n\n\n\n0123456789012345678x\n";
    let (mut ed, _) = lsp_editor(text, 20, 6, 4 + 19);
    answer(
        &mut ed,
        "hover",
        flash_core::lsp::ReplyBody::Hover(Some("abcdefgh".into())),
    );
    let s = screen(&ed);
    assert_eq!(s.cursor, Some((19, 4)));
    assert_eq!(s.row(1), format!("{}╭──────────╮", " ".repeat(8)));
    assert_eq!(s.row(2), format!("{}│ abcdefgh │", " ".repeat(8)));
    assert_eq!(s.row(3), format!("{}╰──────────╯", " ".repeat(8)));
    assert_eq!(
        s.row(4),
        "0123456789012345678x",
        "not over the cursor's row"
    );
    // Wider than the screen: cut at its edge, border included.
    answer(
        &mut ed,
        "hover",
        flash_core::lsp::ReplyBody::Hover(Some("x".repeat(40))),
    );
    let s = screen(&ed);
    assert_eq!(s.row(1), format!("╭{}╮", "─".repeat(18)));
    assert_eq!(s.row(2), format!("│ {} │", "x".repeat(16)));
}

/// With no room for a border and a line (fewer than three rows on either
/// side of the cursor), the popup is drawn without one.
#[test]
fn a_popup_without_room_for_a_border_is_drawn_without_one() {
    let (mut ed, _) = lsp_editor("a\nb\n", 20, 3, 0);
    answer(
        &mut ed,
        "hover",
        flash_core::lsp::ReplyBody::Hover(Some("info\nmore".into())),
    );
    let s = screen(&ed);
    assert_eq!(s.row(1), " info", "one line, on the one row below");
    assert!(!s.row(0).contains('╭') && !s.row(1).contains('│'));
}

#[test]
fn completion_cursor_shape_only_applies_while_list_is_open() {
    use flash_core::lsp::{CompletionItem, ReplyBody};
    let (mut ed, v) = lsp_editor("", 20, 5, 0);
    ed.set_mode(v, flash_core::ModeId::INSERT);
    set(&mut ed, "cursor-shape-completion", "underline");
    let item = CompletionItem {
        label: "abc".into(),
        filter: "abc".into(),
        insert: "abc".into(),
        replace: None,
        additional: vec![],
        kind: None,
        detail: None,
        label_detail: None,
        label_description: None,
        resolve_data: None,
        resolved: true,
    };
    answer(&mut ed, "complete", ReplyBody::Completion(vec![item]));
    assert_eq!(ed.cursor_shape(Some(v)), flash_core::CursorShape::Underline);
    ed.handle(&plain(KeyCode::Esc));
    assert_eq!(ed.cursor_shape(Some(v)), flash_core::CursorShape::Bar);
}

#[test]
fn the_completion_list_keeps_its_selected_item_in_view() {
    use flash_core::lsp::{CompletionItem, ReplyBody};
    let (mut ed, view) = lsp_editor("\n", 30, 14, 0);
    ed.set_mode(view, flash_core::ModeId::INSERT);
    let items = (0..12)
        .map(|i| CompletionItem {
            label: format!("item{i:02}"),
            filter: format!("item{i:02}"),
            insert: format!("item{i:02}"),
            replace: None,
            additional: vec![],
            kind: None,
            detail: None,
            label_detail: None,
            label_description: None,
            resolve_data: None,
            resolved: true,
        })
        .collect();
    answer(&mut ed, "complete", ReplyBody::Completion(items));
    let s = screen(&ed);
    assert_eq!(s.row(1), "╭────────╮");
    assert_eq!(s.row(2), "│ item00 │");
    assert_eq!(s.row(11), "│ item09 │");
    assert_eq!(s.row(12), "╰────────╯", "ten items at most");
    // The selected item is reversed inside the border; the border is not.
    assert!((1..9).all(|x| s.reversed[2][x]), "the selected item");
    assert!(!s.reversed[2][0] && !s.reversed[2][9], "the border");
    assert!(!s.reversed[3][1]);
    for _ in 0..11 {
        ed.handle(&Event::Key(KeyEvent::new(
            KeyCode::Char('n'),
            Modifiers::CTRL,
        )));
    }
    let s = screen(&ed);
    assert_eq!(s.row(11), "│ item11 │", "scrolled to the selected item");
    assert_eq!(s.row(2), "│ item02 │");
    assert!(s.reversed[11][1] && !s.reversed[10][1]);
}

#[test]
fn completion_popup_shows_helix_style_kind_and_import_detail() {
    use flash_core::lsp::{CompletionItem, ReplyBody};
    let (mut ed, view) = lsp_editor("\n", 60, 10, 0);
    ed.set_mode(view, flash_core::ModeId::INSERT);
    let items = vec![
        CompletionItem {
            label: "HashMap".into(),
            filter: "HashMap".into(),
            insert: "HashMap".into(),
            replace: None,
            additional: vec![],
            kind: Some(22), // struct
            detail: None,
            label_detail: Some(" (use std::collections::HashMap)".into()),
            label_description: None,
            resolve_data: None,
            resolved: true,
        },
        CompletionItem {
            label: "parse".into(),
            filter: "parse".into(),
            insert: "parse".into(),
            replace: None,
            additional: vec![],
            kind: Some(3), // function
            detail: Some("fn(&str) -> Result<T>".into()),
            label_detail: None,
            label_description: None,
            resolve_data: None,
            resolved: true,
        },
    ];
    answer(&mut ed, "complete", ReplyBody::Completion(items));
    let s = screen(&ed);
    assert!(s.row(2).contains("HashMap"), "row: {}", s.row(2));
    assert!(s.row(2).contains("struct"), "row: {}", s.row(2));
    assert!(
        s.row(2).contains("use std::collections::HashMap"),
        "row: {}",
        s.row(2)
    );
    assert!(s.row(3).contains("parse"), "row: {}", s.row(3));
    assert!(s.row(3).contains("function"), "row: {}", s.row(3));
    assert!(
        s.row(3).contains("fn(&str) -> Result<T>"),
        "row: {}",
        s.row(3)
    );
}

/// In normal mode a secondary cursor is drawn on its cursor grapheme, as
/// the primary is: the selection's last grapheme for a forward range, the
/// first for a backward one. It was drawn one cell past a forward range,
/// and not at all inside a backward one. In insert mode it stays at the
/// head.
#[test]
fn secondary_cursors_are_drawn_on_their_cursor_grapheme() {
    let mut ed = Editor::new(20, 3);
    ed.load_config(
        "t.toml",
        Some("[theme]\n\"ui.cursor\" = \"underline\"\n\"ui.selection\" = \"reverse\"\n"),
    );
    let doc = ed.open(Text::from("abc def ghi"), None);
    let view = ed.open_view(doc).unwrap();
    // Primary 0..1; a forward one-grapheme range on `d`; a backward
    // two-grapheme range over `gh` with its head on `g`.
    let sel = Selection::new([Range::new(0, 1), Range::new(4, 5), Range::new(10, 8)], 0).unwrap();
    ed.set_selection(view, sel.clone()).unwrap();
    let s = screen(&ed);
    let under: Vec<usize> = (0..11).filter(|&x| s.underlined[0][x]).collect();
    assert_eq!(under, [4, 8], "on `d` and on `g`");
    assert!(
        s.reversed[0][9],
        "the rest of the backward range is selected"
    );
    // Insert mode: at the head (after a forward range, on a backward
    // range's first grapheme).
    ed.set_mode(view, flash_core::ModeId::INSERT);
    ed.set_selection(view, sel).unwrap();
    let s = screen(&ed);
    let under: Vec<usize> = (0..11).filter(|&x| s.underlined[0][x]).collect();
    assert_eq!(under, [5, 8]);
}

/// A search match that starts before the bytes a line's drawing starts from
/// (a layout mark inside the match, or a wrapped row scrolled off) is still
/// found, so its visible part is underlined.
#[test]
fn a_match_starting_before_the_window_is_found() {
    use super::highlight::{Highlights, Window};
    let line = format!("{}abcdefghij{}\n", "x".repeat(3000), "y".repeat(2000));
    let text = Text::from(line.as_str());
    let mut ed = Editor::new(20, 5);
    let doc = ed.open(text.clone(), None);
    let matcher = flash_core::search::Matcher::new("abcdefghij").unwrap();
    let mut highlights = Highlights::default();
    highlights.begin(Some(&matcher));
    let tab = NonZeroU8::new(4).unwrap();
    // Drawing starts at byte 3004 (column 3004), inside the match at
    // 3000..3010, and shows columns 3005..3025.
    let window = Window::Line {
        from: 3004,
        column: 3004,
        end: line.len() - 1,
        left: 3005,
        width: 20,
        tab,
    };
    let found = highlights.matches(
        Some(&matcher),
        &text,
        doc,
        flash_core::Revision::ZERO,
        window,
    );
    assert_eq!(found, vec![3000..3010]);
    // Wrapped rows from 3004 on: the same.
    let rows = Window::Rows {
        start: 3004,
        end: 3024,
    };
    let found = highlights.matches(Some(&matcher), &text, doc, flash_core::Revision::ZERO, rows);
    assert_eq!(found, vec![3000..3010]);
    highlights.end();
}

// ---- line numbers ----

fn set(ed: &mut Editor, name: &str, value: &str) {
    ed.set_option_text(flash_core::Scope::Global, name, value)
        .unwrap();
}

/// `lines` lines of "a", with `line-numbers` and a reversed selected style.
fn numbered(lines: usize, width: u16, height: u16, numbers: &str) -> Editor {
    let mut ed = editor_with(&"a\n".repeat(lines), width, height);
    ed.load_config(
        "test",
        Some("[theme]\n\"ui.linenr.selected\" = \"reverse\"\n"),
    );
    assert_eq!(ed.config_errors(), []);
    set(&mut ed, "line-numbers", numbers);
    ed
}

fn focus(ed: &Editor) -> flash_core::ViewId {
    ed.focus().unwrap()
}

#[test]
fn draws_absolute_and_relative_gutters() {
    let mut ed = numbered(120, 40, 10, "absolute");
    let s = screen(&ed);
    assert_eq!(s.row(0), "  1 a");
    assert_eq!(s.row(1), "  2 a");
    assert!(s.reversed[0][2], "the cursor's line in ui.linenr.selected");
    assert!(!s.reversed[1][2]);
    let v = focus(&ed);
    ed.set_selection(v, Selection::point(6)).unwrap();
    set(&mut ed, "line-numbers", "relative");
    let s = screen(&ed);
    assert_eq!(s.row(3), "  4 a", "the cursor's own number");
    assert!(s.reversed[3][2]);
    assert_eq!(s.row(1), "  2 a", "two lines above");
    assert_eq!(s.row(5), "  2 a", "two lines below");
}

#[test]
fn wrapped_continuation_rows_have_a_blank_gutter() {
    let text = format!("{}\nb\nc\n", "z".repeat(30));
    for numbers in ["absolute", "relative"] {
        let mut ed = editor_with(&text, 20, 8);
        set(&mut ed, "soft-wrap", "true");
        set(&mut ed, "line-numbers", numbers);
        let v = focus(&ed);
        // The cursor two file lines below the wrapped line.
        ed.set_selection(v, Selection::point(33)).unwrap();
        let s = screen(&ed);
        let first = if numbers == "absolute" { "1" } else { "2" };
        assert_eq!(s.row(0), format!("{first} {}", "z".repeat(18)), "{numbers}");
        assert_eq!(
            s.row(1),
            format!("  {}", "z".repeat(12)),
            "{numbers}: continuation"
        );
        assert_eq!(s.row(3), "3 c", "{numbers}: the cursor's line");
    }
}

/// Review Focus 4.
#[test]
fn an_empty_document_shows_1_in_a_2_column_gutter() {
    let mut ed = editor_with("", 20, 4);
    set(&mut ed, "line-numbers", "absolute");
    assert_eq!(ed.geometry(focus(&ed)).unwrap().gutter, 2);
    let s = screen(&ed);
    assert_eq!(s.row(0), "1");
    assert_eq!(s.row(1), "");
    assert_eq!(s.cursor, Some((2, 0)));
}

#[test]
fn the_terminal_cursor_is_offset_by_the_gutter() {
    let mut ed = editor_with(&format!("{}\n", "y".repeat(60)), 20, 4);
    set(&mut ed, "line-numbers", "absolute");
    let v = focus(&ed);
    ed.set_selection(v, Selection::point(40)).unwrap();
    let s = screen(&ed);
    let g = ed.geometry(v).unwrap();
    let left = ed.view(v).unwrap().left();
    assert_eq!(s.cursor, Some((usize::from(g.gutter) + 40 - left, 0)));
    assert!(s.row(0).starts_with("1 "), "{}", s.row(0));
}

#[test]
fn a_hidden_gutter_draws_text_from_the_left_edge() {
    let ed = numbered(999, 11, 4, "absolute");
    assert_eq!(ed.geometry(focus(&ed)).unwrap().gutter, 0);
    assert_eq!(screen(&ed).row(0), "a");
}

/// Regression: in a 10-column pane with absolute numbers (gutter 2, text 8)
/// and wrap off, the cursor on `日` of `1234567日` (columns 7-8) used to show
/// a blank: the view scrolled to its first column only, and a grapheme cut
/// by the edge is blanks. The view now scrolls one column so all of it is
/// drawn under the cursor.
#[test]
fn a_wide_grapheme_under_the_cursor_at_the_gutters_edge_is_drawn() {
    let mut ed = editor_with("1234567日", 10, 3);
    set(&mut ed, "line-numbers", "absolute");
    let v = focus(&ed);
    assert_eq!(ed.geometry(v).unwrap().gutter, 2);
    ed.set_selection(v, Selection::point(7)).unwrap();
    let s = screen(&ed);
    assert_eq!(ed.view(v).unwrap().left(), 1);
    assert_eq!(s.row(0), "1 234567日");
    assert_eq!(s.cursor, Some((2 + 7 - 1, 0)));
}

/// A key waiting for its argument (`f`, `r`) shows on the status line like
/// a pending sequence, and goes when the argument comes.
#[test]
fn a_pending_argument_shows_on_the_status_line() {
    let mut ed = Editor::new(40, 3);
    let doc = ed.open(Text::from("one two"), None);
    ed.open_view(doc).unwrap();
    ed.handle(&plain(KeyCode::Char('2')));
    ed.handle(&plain(KeyCode::Char('f')));
    assert!(
        screen(&ed).row(2).starts_with("NORMAL f  "),
        "{}",
        screen(&ed).row(2)
    );
    ed.handle(&plain(KeyCode::Char('o')));
    assert!(
        screen(&ed).row(2).starts_with("NORMAL  "),
        "{}",
        screen(&ed).row(2)
    );
}

/// `g w` from the start of `s` in normal mode.
fn labelled(s: &str, width: u16, height: u16, setup: impl FnOnce(&mut Editor)) -> Editor {
    let mut ed = editor_with(s, width, height);
    let v = ed.focus().unwrap();
    ed.set_mode(v, flash_core::ModeId::NORMAL);
    ed.set_selection(v, Selection::single(Range::new(0, 1)))
        .unwrap();
    setup(&mut ed);
    for c in ['g', 'w'] {
        ed.handle(&plain(KeyCode::Char(c)));
    }
    assert!(ed.jump_labels().is_some());
    ed
}

/// ADR-010: a labeled find's letters, one over each further match.
#[test]
fn find_labels_are_drawn_over_their_matches() {
    let mut ed = editor_with("a.b.c.d", 30, 3);
    let v = ed.focus().unwrap();
    ed.set_mode(v, flash_core::ModeId::NORMAL);
    ed.set_selection(v, Selection::single(Range::new(0, 1)))
        .unwrap();
    let owner = ed.new_owner("finds").unwrap();
    ed.bind_keys(
        owner,
        flash_core::ModeId::NORMAL,
        &[("f", "find-next-char-labeled")],
    )
    .unwrap();
    for c in ['f', '.'] {
        ed.handle(&plain(KeyCode::Char(c)));
    }
    assert_eq!(screen(&ed).row(0), "a.bscgd");
}

/// Review Focus 4: the labels' letters over their targets' first two
/// graphemes, in the labelled pane only.
#[test]
fn jump_labels_are_drawn_over_their_targets() {
    let ed = labelled("aa bb cc", 30, 3, |_| {});
    assert_eq!(screen(&ed).row(0), "aa aa ab");
    // With a gutter.
    let ed = labelled("aa bb cc", 30, 3, |ed| set(ed, "line-numbers", "absolute"));
    assert_eq!(screen(&ed).row(0), "1 aa aa ab");
    // Soft wrap: on the wrapped row too.
    let ed = labelled("aaaa bbbb cccc", 10, 4, |ed| {
        ed.set_option(
            flash_core::Scope::Global,
            flash_core::OptionId::SOFT_WRAP,
            flash_core::OptionValue::Bool(true),
        )
        .unwrap();
    });
    let s = screen(&ed);
    assert_eq!(s.row(0), "aaaa aabb");
    assert_eq!(s.row(1), "abcc");
    // A wide grapheme: its letter in the first cell, a blank in the
    // second.
    let ed = labelled("bb 漢字", 30, 3, |_| {});
    assert_eq!(screen(&ed).row(0), "bb a a");
    // Another pane of the document shows its text.
    let ed = labelled("aa bb cc", 30, 6, |ed| {
        let doc = ed.view(ed.focus().unwrap()).unwrap().doc();
        let first = ed.focus().unwrap();
        ed.open_view(doc).unwrap();
        ed.handle(&Event::Key(KeyEvent::new(
            KeyCode::Char('w'),
            Modifiers::CTRL,
        )));
        ed.handle(&plain(KeyCode::Char('s')));
        ed.set_focus(first).unwrap();
        ed.set_selection(first, Selection::single(Range::new(0, 1)))
            .unwrap();
    });
    let s = screen(&ed);
    let rows: Vec<String> = (0..5).map(|y| s.row(y)).collect();
    assert_eq!(
        rows.iter().filter(|r| r.as_str() == "aa aa ab").count(),
        1,
        "one pane labelled: {rows:?}"
    );
    assert!(rows.iter().any(|r| r == "aa bb cc"), "{rows:?}");
}

/// A document without a path shows its own name (`*compilation*`) where the
/// path would be, on the status and separator lines.
#[test]
fn a_named_document_shows_its_name() {
    let mut ed = Editor::new(40, 10);
    ed.set_working_dir(Some(PathBuf::from("/work")));
    let doc = ed.open(Text::from("x"), None);
    ed.open_view(doc).unwrap();
    for key in [plain(KeyCode::Char(' ')), plain(KeyCode::Char('x'))] {
        ed.handle(&key);
    }
    for c in "ls".chars() {
        ed.handle(&plain(KeyCode::Char(c)));
    }
    ed.handle(&plain(KeyCode::Enter));
    let s = screen(&ed);
    assert!(
        s.row(9).contains("[scratch]"),
        "focus stays: {:?}",
        s.row(9)
    );
    assert!(
        s.row(4).starts_with("─ [scratch] ───"),
        "the separator names the pane above: {:?}",
        s.row(4)
    );
    assert_eq!(s.row(5), "$ ls  # in /work", "the output pane below");
    // Focus the output pane: the status line names it.
    for key in [
        plain(KeyCode::Char(' ')),
        plain(KeyCode::Char('w')),
        plain(KeyCode::Char('w')),
    ] {
        ed.handle(&key);
    }
    let s = screen(&ed);
    assert!(
        s.row(9).starts_with("NORMAL  *compilation*"),
        "{:?}",
        s.row(9)
    );
}

// ---- the picker ----

/// Presses `keys` (the keymap's notation).
fn keys(ed: &mut Editor, keys: &str) {
    for k in flash_core::parse_sequence(keys).unwrap() {
        ed.handle(&Event::Key(k));
    }
}

/// Answers the picker's match jobs as the worker would, with every item
/// in order and its label's first byte highlighted.
fn answer_picker(ed: &mut Editor) {
    for r in ed.take_requests() {
        if let flash_core::Request::PickerMatch(job) = r {
            answer_job(ed, &job);
        }
    }
}

/// Answers `job` with every item in order, its label's first byte
/// highlighted.
fn answer_job(ed: &mut Editor, job: &flash_core::picker::MatchJob) {
    use flash_core::picker::{MatchDone, PickerRow};
    let covered: usize = job.items.iter().map(|c| c.len()).sum();
    ed.picker_matched(MatchDone {
        picker: job.picker,
        query_generation: job.query_generation,
        items_generation: job.items_generation,
        covered,
        rows: (0..covered as u32)
            .map(|item| PickerRow {
                item,
                highlights: vec![0],
            })
            .collect(),
        matched: covered,
    });
}

/// `w` × `h`, three files at `/w/{a,b,c}.rs`, the buffer picker open and
/// answered; picker matches underlined so a test can see them.
fn picker_editor(w: u16, h: u16) -> Editor {
    let mut ed = Editor::new(w, h);
    ed.load_config(
        "test",
        Some("[theme]\n\"ui.picker.match\" = \"underline\"\n"),
    );
    assert_eq!(ed.config_errors(), []);
    ed.set_working_dir(Some(PathBuf::from("/w")));
    for name in ["c", "b", "a"] {
        let doc = ed.open(
            Text::from(format!("{name} text\nsecond {name}\n").as_str()),
            Some(PathBuf::from(format!("/w/{name}.rs"))),
        );
        ed.open_view(doc).unwrap();
    }
    keys(&mut ed, "space b");
    answer_picker(&mut ed);
    ed
}

#[test]
fn the_picker_draws_query_count_rows_and_preview() {
    let mut ed = picker_editor(80, 24);
    keys(&mut ed, "x");
    answer_picker(&mut ed);
    let s = screen(&ed);
    // The box is inset by one cell; the query and the count on its first row.
    assert_eq!(s.cells[1][1], '╭');
    assert_eq!(s.cells[1][78], '╮');
    let query = s.row(2);
    assert!(query.starts_with(" │> x"), "{query:?}");
    assert!(query.trim_end().ends_with("3/3 │"), "{query:?}");
    assert_eq!(s.cursor, Some((5, 2)), "after the typed query");
    // The picker's name in the top border; the previewed item's on the
    // rule over the preview (relative to the working directory).
    assert!(s.row(3).contains(" RESULTS "));
    let top: String = s.cells[1][1..].iter().collect();
    assert!(top.starts_with("╭─ Buffers ──"), "{top:?}");
    assert!(s.row(3).contains("┬─ a.rs ──"), "{:?}", s.row(3));
    // The rows, the current one marked and reversed, a match underlined
    // (the marker too: it is drawn in the match's style).
    let first = s.row(4);
    assert!(first.starts_with(" │▸ a.rs"), "{first:?}");
    assert!(s.row(5).starts_with(" │  b.rs"), "{:?}", s.row(5));
    assert!(s.reversed[4][5], "the current row");
    assert!(!s.reversed[5][5]);
    assert!(s.underlined[5][4], "the match");
    assert!(!s.underlined[5][5]);
    assert!(s.underlined[4][2] && !s.underlined[5][2], "the marker");
    // The preview: the current item's text, beside a separator.
    assert_eq!(s.cells[4][39], '│');
    let right: String = s.cells[4][41..60].iter().collect();
    assert!(right.starts_with("a text"), "{right:?}");
}

#[test]
fn the_jumplist_preview_highlights_the_selected_jump_line() {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from("one\ntwo\nthree\n"), Some("j.rs".into()));
    let view = ed.open_view(doc).unwrap();
    for at in [8, 4] {
        ed.set_selection(view, Selection::point(at)).unwrap();
        keys(&mut ed, "g g");
    }
    keys(&mut ed, "space j");
    answer_picker(&mut ed);

    // Highlight the whole preview row, including the space after the text.
    let s = screen(&ed);
    assert!(s.row(4).contains("j.rs:2"));
    assert!(s.reversed[5][41..78].iter().all(|&cell| cell));
    assert!(!s.reversed[6][41]);

    keys(&mut ed, "down");
    let s = screen(&ed);
    assert!(s.row(5).contains("j.rs:3"));
    assert!(s.row(6).contains("three"));
    assert!(s.reversed[6][41..78].iter().all(|&cell| cell));
    assert!(!s.reversed[5][41]);
}

#[test]
fn reopened_jump_preview_follows_edits_and_the_block_cursor() {
    use flash_core::{ChangeSet, Transaction};
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from("one\ntwo\nthree\n"), Some("j.rs".into()));
    let view = ed.open_view(doc).unwrap();
    // Forward selection including the newline: its block cursor is on line two.
    ed.set_selection(view, Selection::single(Range::new(4, 8)))
        .unwrap();
    keys(&mut ed, "g g space j");
    answer_picker(&mut ed);
    assert!(screen(&ed).row(4).contains("j.rs:2"));
    assert!(screen(&ed).reversed[5][41]);
    keys(&mut ed, "esc");
    ed.commit(
        view,
        Transaction::new(ChangeSet::from_edits(14, [(0..0, "new\n")]).unwrap(), None),
    )
    .unwrap();
    keys(&mut ed, "space '");
    answer_picker(&mut ed);
    let s = screen(&ed);
    assert!(s.row(6).contains("two"));
    assert!(s.reversed[6][41]);
    assert!(!s.reversed[5][41]);
    keys(&mut ed, "ret");
    assert_eq!(ed.cursor_position(view), Some(11));
}

#[test]
fn yank_flashes_the_copied_ranges_until_the_deadline() {
    use flash_core::Timestamp;
    let mut ed = Editor::new(40, 5);
    let doc = ed.open(Text::from("one two\n"), None);
    let view = ed.open_view(doc).unwrap();
    ed.set_selection(
        view,
        Selection::new(vec![Range::new(0, 3), Range::new(4, 7)], 0).unwrap(),
    )
    .unwrap();
    let before = screen(&ed);
    assert!(!before.underlined[0][..7].iter().any(|&cell| cell));

    let now = Timestamp::from_nanos(1_000_000_000);
    let yank = plain(KeyCode::Char('y'));
    assert!(ed.handle_at(&yank, now).needs_redraw());
    let s = screen(&ed);
    assert_eq!(
        &s.underlined[0][..7],
        &[true, true, true, false, true, true, true]
    );
    assert_eq!(s.cells[0], before.cells[0]);

    // It fades out smoothly. Held at full strength, then eased out, redrawn
    // about every frame until it is gone.
    assert_eq!(ed.yank_strength(view), 1.0);
    let mut at = now;
    let mut strengths = vec![];
    let mut frames = 0;
    while let Some(due) = ed.deadline() {
        assert!(due > at, "the flash schedules its own redraws");
        frames += 1;
        assert!(frames < 100, "it ends");
        let gap = due.as_nanos() - at.as_nanos();
        if at.as_nanos() - now.as_nanos() >= 120_000_000 {
            assert!(gap <= 17_000_000, "a frame at most every 16 ms: {gap}");
        }
        at = due;
        assert!(ed.tick_at(due).needs_redraw());
        let strength = ed.yank_strength(view);
        // Modifiers (this theme's flash) show until half way.
        assert_eq!(screen(&ed).underlined[0][0], strength >= 0.5);
        strengths.push(strength);
    }
    assert!(frames >= 10, "smooth: {frames} frames");
    assert!(
        strengths.windows(2).all(|w| w[1] <= w[0]),
        "it only fades: {strengths:?}"
    );
    assert_eq!(*strengths.last().unwrap(), 0.0);
    let total = at.as_nanos() - now.as_nanos();
    assert!((300_000_000..=500_000_000).contains(&total), "{total}");
    assert_eq!(screen(&ed).underlined[0], before.underlined[0]);

    // The primary-only clipboard command flashes just the copied range.
    keys(&mut ed, "space Y");
    let s = screen(&ed);
    assert_eq!(
        &s.underlined[0][..7],
        &[true, true, true, false, false, false, false]
    );
}

/// `cursor-word`: after the pause, the cursor word's other whole-word
/// occurrences take `ui.cursor-word`; the one under the cursor and longer
/// words containing it do not.
#[test]
fn the_cursor_words_other_occurrences_are_drawn_after_the_pause() {
    use flash_core::Timestamp;
    let mut ed = Editor::new(40, 4);
    ed.load_config(
        "test",
        Some("[theme]\n\"ui.cursor-word\" = \"underline\"\n\"ui.search\" = {}\n"),
    );
    let doc = ed.open(Text::from("foo x\nfoobar foo\n"), None);
    let view = ed.open_view(doc).unwrap();
    ed.set_selection(view, Selection::point(0)).unwrap();
    let now = Timestamp::from_nanos(1_000_000_000);
    // `l` then `h`: back on the first `foo`, and the pause starts.
    ed.handle_at(&plain(KeyCode::Char('l')), now);
    ed.handle_at(&plain(KeyCode::Char('h')), now);
    let none = [false; 10];
    assert_eq!(
        &screen(&ed).underlined[1][..10],
        &none,
        "not before the pause"
    );
    let due = ed.deadline().unwrap();
    assert!(ed.tick_at(due).needs_redraw());
    let s = screen(&ed);
    assert_eq!(
        &s.underlined[0][..5],
        &[true, true, true, false, false],
        "highlights the current word under the cursor as well"
    );
    assert_eq!(
        &s.underlined[1][..10],
        &[
            false, false, false, false, false, false, false, true, true, true
        ],
        "`foo` on line 2, not `foobar`"
    );
    // A move hides them in the same frame.
    ed.handle_at(&plain(KeyCode::Char('j')), due);
    assert_eq!(&screen(&ed).underlined[1][..10], &none);
}

/// An open document's preview is drawn in its syntax highlights, as its
/// view is.
#[test]
fn the_preview_of_an_open_document_is_highlighted() {
    let mut ed = highlighted("fn a() {}\nlet b = 1;\n", 80, 24);
    keys(&mut ed, "space b");
    answer_picker(&mut ed);
    let s = screen(&ed);
    // The preview is the box's right part; the view behind it is hidden.
    let (y, x) = (0..24)
        .find_map(|y| {
            let row: String = s.cells[y].iter().collect();
            let x = row
                .char_indices()
                .skip(40)
                .find(|&(i, _)| row[i..].starts_with("fn a()"));
            x.map(|(i, _)| (y, row[..i].chars().count()))
        })
        .expect("the preview shows the document");
    assert_eq!(
        &s.underlined[y][x..x + 4],
        &[true, true, false, false],
        "`fn` only"
    );
}

#[test]
fn the_preview_needs_a_box_72_wide() {
    for (w, shown) in [(73, false), (74, true)] {
        let s = screen(&picker_editor(w, 24));
        assert_eq!(s.row(4).contains("a text"), shown, "{w} columns");
    }
}

#[test]
fn the_preview_hides_below_72_columns_and_with_c_t() {
    let s = screen(&picker_editor(70, 24));
    assert!(!s.row(4).contains('│') || s.row(4).matches('│').count() == 2);
    assert!(!s.row(4).contains("a text"));
    let mut ed = picker_editor(80, 24);
    keys(&mut ed, "C-t");
    let s = screen(&ed);
    assert_eq!(s.row(4).matches('│').count(), 2, "{:?}", s.row(4));
    assert!(!s.row(4).contains("a text"));
    keys(&mut ed, "C-t");
    assert!(screen(&ed).row(4).contains("a text"));
}

#[test]
fn the_picker_draws_in_a_tiny_terminal() {
    let s = screen(&picker_editor(20, 4));
    assert!((0..4).any(|y| s.row(y).contains("> ")), "{:?}", s.cells);
    for (w, h) in [(1, 1), (2, 2), (5, 3), (3, 8)] {
        let _ = screen(&picker_editor(w, h));
    }
}

#[test]
fn a_resize_relays_out_the_picker() {
    let mut ed = picker_editor(80, 24);
    ed.handle(&Event::Resize {
        width: 100,
        height: 30,
    });
    let s = screen(&ed);
    assert_eq!(s.cells[1][98], '╮');
    assert!(s.row(2).trim_end().ends_with("3/3 │"));
}

/// A files picker at 80 × 24 with `a.txt` and `b.bin` listed and both
/// answered (the worker's part played here).
fn files_picker() -> Editor {
    use flash_core::picker::{PickTarget, PickerItem};
    let mut ed = Editor::new(80, 24);
    ed.set_working_dir(Some(PathBuf::from("/w")));
    keys(&mut ed, "space f");
    let walk = take_walk(&mut ed);
    let items = ["a.txt", "b.bin"]
        .into_iter()
        .map(|name| PickerItem {
            label: name.into(),
            detail: String::new(),
            target: PickTarget::Path(PathBuf::from(format!("/w/{name}"))),
        })
        .collect();
    ed.picker_items(walk.picker, walk.source, items);
    answer_picker(&mut ed);
    ed
}

/// The walk the open files picker asked for; its match jobs answered.
fn take_walk(ed: &mut Editor) -> flash_core::picker::WalkJob {
    let mut walk = None;
    for r in ed.take_requests() {
        match r {
            flash_core::Request::PickerWalk(job) => walk = Some(job),
            flash_core::Request::PickerMatch(job) => answer_job(ed, &job),
            _ => {}
        }
    }
    walk.expect("a walk")
}

fn previewed(ed: &mut Editor, path: &str, preview: flash_core::picker::Preview) {
    let picker = ed.picker().unwrap().id();
    ed.picker_preview(flash_core::picker::PreviewDone {
        syntax: None,
        item: None,
        picker,
        path: PathBuf::from(path),
        preview,
    });
}

#[test]
fn file_preview_uses_global_tab_stops() {
    let mut ed = files_picker();
    set(&mut ed, "tab-width", "8");
    previewed(
        &mut ed,
        "/w/a.txt",
        flash_core::picker::Preview::Text(Text::from("\tx")),
    );
    assert_eq!(screen(&ed).cells[4][41 + 8], 'x');
}

/// A file not open is previewed in its highlights (as the picker worker
/// made them), drawn in the theme's syntax scopes.
#[test]
fn file_preview_is_drawn_in_its_highlights() {
    use flash_core::picker::{Preview, PreviewDone, PreviewSyntax};
    use flash_core::syntax::Span;
    let mut ed = files_picker();
    ed.load_config(
        "test",
        Some("[theme]\n\"syntax.keyword\" = \"underline\"\n"),
    );
    let picker = ed.picker().unwrap().id();
    ed.picker_preview(PreviewDone {
        picker,
        path: PathBuf::from("/w/a.txt"),
        preview: Preview::Text(Text::from("fn a fn")),
        syntax: Some(PreviewSyntax {
            language: "rust".into(),
            captures: std::sync::Arc::from(vec!["keyword".to_owned()]),
            spans: vec![
                Span {
                    start: 0,
                    end: 2,
                    capture: 0,
                },
                Span {
                    start: 5,
                    end: 7,
                    capture: 0,
                },
            ],
        }),
        item: None,
    });
    let s = screen(&ed);
    assert_eq!(s.cells[4][41..48], ['f', 'n', ' ', 'a', ' ', 'f', 'n']);
    assert_eq!(
        s.underlined[4][41..48],
        [true, true, false, false, false, true, true]
    );
}

#[test]
fn buffer_preview_centers_the_block_cursor_not_its_selection_end() {
    let mut ed = Editor::new(80, 24);
    let text = (0..30).map(|n| format!("L{n:02}\n")).collect::<String>();
    let doc = ed.open(Text::from(text), Some("lines.rs".into()));
    let v = ed.open_view(doc).unwrap();
    ed.set_selection(v, Selection::single(Range::new(48, 52)))
        .unwrap();
    keys(&mut ed, "space b");
    answer_picker(&mut ed);
    assert_eq!(screen(&ed).cells[4 + 8][41..44], ['L', '1', '2']);
}

#[test]
fn buffer_preview_uses_the_open_views_tab_stops() {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from("\tx"), Some("tabs.rs".into()));
    let v = ed.open_view(doc).unwrap();
    ed.set_option_text(flash_core::Scope::View(v), "tab-width", "2")
        .unwrap();
    keys(&mut ed, "space b");
    answer_picker(&mut ed);
    assert_eq!(screen(&ed).cells[4][41 + 2], 'x');
}

#[test]
fn a_file_preview_draws_its_text_and_a_placeholder_otherwise() {
    use flash_core::picker::Preview;
    let mut ed = files_picker();
    // Not read yet: an empty preview.
    assert!(!screen(&ed).row(4).contains("first"));
    previewed(
        &mut ed,
        "/w/a.txt",
        Preview::Text(Text::from("first\n\tsecond\n")),
    );
    let s = screen(&ed);
    let right = |y: usize| s.cells[y][41..77].iter().collect::<String>();
    assert!(right(4).starts_with("first"), "{:?}", right(4));
    assert!(
        right(5).starts_with("    second"),
        "tabs expanded: {:?}",
        right(5)
    );
    keys(&mut ed, "down");
    previewed(&mut ed, "/w/b.bin", Preview::Binary);
    let s = screen(&ed);
    // Centered in the preview's rows (4..21) and columns (41..78).
    let mid: String = s.cells[12][41..78].iter().collect();
    assert_eq!(mid.trim(), "<Binary file>");
    assert!(mid.starts_with("            <Binary"), "{mid:?}");
}

#[test]
fn a_cut_listing_says_so() {
    use flash_core::picker::{PICKER_ITEMS_MAX, PickTarget, PickerItem};
    let mut ed = Editor::new(80, 24);
    keys(&mut ed, "space f");
    let walk = take_walk(&mut ed);
    let item = PickerItem {
        label: "x".into(),
        detail: String::new(),
        target: PickTarget::Command("noop".into()),
    };
    ed.picker_items(walk.picker, walk.source, vec![item; PICKER_ITEMS_MAX + 1]);
    assert!(ed.picker().unwrap().cut());
    let s = screen(&ed);
    assert!(s.row(2).contains("listing stopped"), "{:?}", s.row(2));
}

// ---- the picker's and status line's look ----

/// A files picker at 80 × 24 listing `items` (labels and targets), its
/// match answered.
fn listing_picker(items: Vec<flash_core::picker::PickerItem>) -> Editor {
    let mut ed = Editor::new(80, 24);
    ed.set_working_dir(Some(PathBuf::from("/w")));
    keys(&mut ed, "space f");
    let walk = take_walk(&mut ed);
    ed.picker_items(walk.picker, walk.source, items);
    answer_picker(&mut ed);
    ed
}

#[test]
fn a_place_in_a_file_previews_with_its_line_highlighted() {
    use flash_core::LineCol;
    use flash_core::picker::{PickTarget, PickerItem, Preview};
    let mut ed = listing_picker(vec![PickerItem {
        label: "f.rs:2".into(),
        detail: "two".into(),
        target: PickTarget::Place {
            path: PathBuf::from("/w/f.rs"),
            open: None,
            range: 0..0,
            line_col: Some(LineCol { line: 2, col: None }),
        },
    }]);
    previewed(
        &mut ed,
        "/w/f.rs",
        Preview::Text(Text::from("one\ntwo\nthree\n")),
    );
    let s = screen(&ed);
    let y = (4..22)
        .find(|&y| s.cells[y][41..44].iter().collect::<String>() == "two")
        .expect("the target line shown");
    assert!(
        s.reversed[y][41..78].iter().all(|&c| c),
        "the line highlighted"
    );
    assert!(!s.reversed[y - 1][41], "only the target line");
    assert!(s.row(3).contains("┬─ f.rs ──"), "{:?}", s.row(3));
}

/// A language server place on `line`..`end_line` (bytes `open` in an open
/// document, if given).
fn lsp_place(
    path: &str,
    open: Option<(flash_core::DocumentId, flash_core::Revision, usize, usize)>,
    (line, character): (u32, u32),
    (end_line, end_character): (u32, u32),
) -> flash_core::lsp::Location {
    flash_core::lsp::Location {
        path: PathBuf::from(path),
        open: open.map(|(d, r, start, _)| (d, r, start)),
        line,
        character,
        utf16: false,
        end: Some(flash_core::lsp::LocationEnd {
            line: end_line,
            character: end_character,
            offset: open.map(|(.., end)| end),
        }),
    }
}

/// The preview's text on screen row `y` (from column 41).
fn preview_text(s: &Screen, y: usize) -> String {
    s.cells[y][41..].iter().collect()
}

/// The preview rows whose text starts with each of `want`.
fn preview_rows(s: &Screen, want: &[&str]) -> Vec<usize> {
    want.iter()
        .map(|w| {
            (4..22)
                .find(|&y| preview_text(s, y).starts_with(w))
                .unwrap_or_else(|| panic!("{w:?} shown"))
        })
        .collect()
}

/// `space s`: a symbol's preview highlights all of it, a function's every
/// line, in a file not open; a line its range only ends at the start of is
/// not.
#[test]
fn a_symbol_in_a_file_previews_with_all_its_lines_highlighted() {
    use flash_core::picker::{PickTarget, PickerItem, Preview};
    let name = lsp_place("/w/f.rs", None, (1, 3), (1, 4));
    let whole = lsp_place("/w/f.rs", None, (1, 0), (4, 0));
    let mut ed = listing_picker(vec![PickerItem {
        label: "f".into(),
        detail: "function".into(),
        target: PickTarget::Lsp(name, Some(Box::new(whole))),
    }]);
    let text = "zero\nfn f() {\n    x\n}\nafter\n";
    previewed(&mut ed, "/w/f.rs", Preview::Text(Text::from(text)));
    let s = screen(&ed);
    let rows = preview_rows(&s, &["zero", "fn f() {", "    x", "}", "after"]);
    let lit = |y: usize| s.reversed[y][41..78].iter().all(|&c| c);
    assert!(!s.reversed[rows[0]][41], "the line above is not");
    assert!(rows[1..4].iter().all(|&y| lit(y)), "all of `f`");
    assert!(!s.reversed[rows[4]][41], "the end's line is not");
}

/// In an open document, a symbol taller than the preview shows from its
/// first line, every row highlighted.
#[test]
fn a_long_symbol_in_an_open_document_previews_from_its_first_line() {
    use flash_core::picker::{PickTarget, PickerItem};
    let mut ed = Editor::new(80, 24);
    ed.set_working_dir(Some(PathBuf::from("/w")));
    let mut text = String::from("before\nfn long() {\n");
    for i in 0..40 {
        text.push_str(&format!("    s{i}\n"));
    }
    text.push_str("}\n");
    let len = text.len();
    let doc = ed.open(Text::from(text.as_str()), Some("/w/l.rs".into()));
    ed.open_view(doc).unwrap();
    let rev = ed.document(doc).unwrap().revision();
    let name = lsp_place("/w/l.rs", Some((doc, rev, 10, 14)), (1, 3), (1, 7));
    let whole = lsp_place("/w/l.rs", Some((doc, rev, 7, len - 1)), (1, 0), (42, 1));
    keys(&mut ed, "space f");
    let walk = take_walk(&mut ed);
    let item = PickerItem {
        label: "long".into(),
        detail: "function".into(),
        target: PickTarget::Lsp(name, Some(Box::new(whole))),
    };
    ed.picker_items(walk.picker, walk.source, vec![item]);
    answer_picker(&mut ed);
    let s = screen(&ed);
    let top = preview_rows(&s, &["fn long() {"])[0];
    assert_eq!(top, 4, "the first line at the top");
    let body: Vec<usize> = (top + 1..22)
        .filter(|&y| preview_text(&s, y).starts_with("    s"))
        .collect();
    assert!(body.len() >= 15, "the preview is filled with it: {body:?}");
    for y in std::iter::once(top).chain(body) {
        assert!(s.reversed[y][41..78].iter().all(|&c| c), "row {y}");
    }
}

#[test]
fn no_matches_and_a_listing_walk_say_so_in_the_list() {
    use flash_core::picker::{PickTarget, PickerItem};
    let mut ed = Editor::new(80, 24);
    keys(&mut ed, "space f");
    let walk = take_walk(&mut ed);
    let s = screen(&ed);
    assert!(s.row(12).contains("Searching…"), "{:?}", s.row(12));
    let item = PickerItem {
        label: "a.txt".into(),
        detail: String::new(),
        target: PickTarget::Path(PathBuf::from("/w/a.txt")),
    };
    ed.picker_items(walk.picker, walk.source, vec![item]);
    ed.picker_listed(walk.picker, walk.source);
    answer_picker(&mut ed);
    assert!(!screen(&ed).row(12).contains("Searching"));
    // A query nothing matches: the worker answers with no rows.
    keys(&mut ed, "z");
    for r in ed.take_requests() {
        if let flash_core::Request::PickerMatch(job) = r {
            ed.picker_matched(flash_core::picker::MatchDone {
                picker: job.picker,
                query_generation: job.query_generation,
                items_generation: job.items_generation,
                covered: 1,
                rows: Vec::new(),
                matched: 0,
            });
        }
    }
    let s = screen(&ed);
    assert!(s.row(12).contains("No matches"), "{:?}", s.row(12));
}

#[test]
fn a_long_list_draws_a_scroll_thumb_on_its_edge() {
    use flash_core::picker::{PickTarget, PickerItem};
    let items = (0..100)
        .map(|i| PickerItem {
            label: format!("f{i:03}"),
            detail: String::new(),
            target: PickTarget::Command("noop".into()),
        })
        .collect();
    let mut ed = listing_picker(items);
    let thumb =
        |s: &Screen| -> Vec<usize> { (4..21).filter(|&y| s.cells[y][39] == '┃').collect() };
    let at_top = thumb(&screen(&ed));
    assert!(!at_top.is_empty() && at_top[0] == 4, "{at_top:?}");
    assert!(at_top.len() < 17, "shorter than the page: {at_top:?}");
    // Up from the first row wraps to the last.
    keys(&mut ed, "up");
    let at_end = thumb(&screen(&ed));
    assert_eq!(*at_end.last().unwrap(), 20, "at the last page: {at_end:?}");
    // A list that fits has none.
    let s = screen(&picker_editor(80, 24));
    assert!(!(4..22).any(|y| s.cells[y][39] == '┃'));
}

/// The plain status line: one row in the status line's style: the mode, the
/// document, the cursors, the position, then the message.
#[test]
fn the_status_line_is_one_plain_row_with_the_position_before_the_message() {
    let mut ed = Editor::new(60, 3);
    let doc = ed.open(Text::from("ab\ncd"), Some(PathBuf::from("/w/a.txt")));
    let view = ed.open_view(doc).unwrap();
    ed.set_selection(
        view,
        Selection::new([Range::new(0, 1), Range::new(3, 4)], 1).unwrap(),
    )
    .unwrap();
    ed.notify("saved");
    let status = screen(&ed).row(2);
    assert_eq!(status.trim_end(), "NORMAL  /w/a.txt  2 cursors  2:1  saved");
    let bytes = frame(&ed);
    let s = String::from_utf8_lossy(&bytes);
    assert!(!s.contains(" NORMAL "), "no badge: {s:?}");
}

/// The one-row status line draws no mode badge, so a mode's
/// `ui.statusline.<mode>` is refused, not silently ignored.
#[test]
fn mode_badge_scopes_are_refused() {
    let mut ed = Editor::new(30, 3);
    ed.load_config(
        "test",
        Some(
            "[theme]\n\"ui.statusline.normal\" = \"bold\"\n\"ui.statusline.insert\" = \"bold\"\n\"ui.statusline.select\" = \"bold\"\n\"ui.statusline.mymode\" = \"bold\"\n\"ui.statusline\" = \"bold\"\n",
        ),
    );
    let errors: Vec<&str> = ed
        .config_errors()
        .iter()
        .map(|e| e.entry.as_str())
        .collect();
    assert_eq!(
        errors,
        [
            "theme.\"ui.statusline.insert\"",
            "theme.\"ui.statusline.mymode\"",
            "theme.\"ui.statusline.normal\"",
            "theme.\"ui.statusline.select\"",
        ],
        "only the status line's own scope is kept"
    );
}

#[test]
fn a_path_under_the_working_directory_is_shown_relative() {
    let mut ed = Editor::new(50, 3);
    ed.set_working_dir(Some(PathBuf::from("/w")));
    let doc = ed.open(Text::from("x"), Some(PathBuf::from("/w/src/a.rs")));
    ed.open_view(doc).unwrap();
    assert!(screen(&ed).row(2).starts_with("NORMAL  src/a.rs"));
}

// ---- panels and cursor-line ----

fn scratch(ed: &mut Editor, owner: flash_core::Owner, text: &str) -> flash_core::DocumentId {
    ed.open_scratch(
        owner,
        flash_core::ScratchSpec {
            name: "pane".into(),
            text: Text::from(text),
            language: None,
            read_only: true,
            listed: false,
        },
    )
    .unwrap()
}

#[test]
fn a_float_panel_draws_one_frame_with_hairlines() {
    let mut ed = editor_with(&"tile\n".repeat(20), 60, 12);
    let p = ed.new_owner("p").unwrap();
    let left = scratch(&mut ed, p, "left\n");
    let right = scratch(&mut ed, p, "right\n");
    let pane = |doc| flash_core::PaneSpec {
        doc,
        width: None,
        primary: false,
    };
    ed.open_panel(
        p,
        flash_core::PanelSpec {
            kind: flash_core::PanelKind::Float { collapse_below: 0 },
            title: "X".into(),
            header: "~/a".into(),
            footer: "[q] Close".into(),
            panes: vec![pane(left), pane(right)],
        },
        Some(0),
    )
    .unwrap();
    let s = screen(&ed);
    // Frame {2, 1, 56, 9}; inner width 54: panes of 27 and 26 around a
    // hairline at column 30.
    assert!(s.row(1).contains("╭─ X ─ ~/a "), "{:?}", s.row(1));
    assert!(s.row(1).contains('┬'));
    assert_eq!(s.cells[2][30], '│');
    assert!(
        s.row(2).contains("left") && s.row(2).contains("right"),
        "{:?}",
        s.row(2)
    );
    assert!(
        !s.row(2).contains("tile"),
        "the tile under the frame is covered"
    );
    assert!(s.row(9).contains("[q] Close"), "{:?}", s.row(9));
    assert!(s.row(9).starts_with("tile") || s.row(9).contains('╰'));
    assert!(
        s.row(0).starts_with("tile"),
        "above the frame, the tile shows"
    );
}

#[test]
fn cursor_line_draws_the_cursor_row() {
    let mut ed = editor_with("one\ntwo\nthree\n", 20, 5);
    ed.load_config(
        "test",
        Some("[keys.insert]\n\"C-o\" = \"open\"\n[options]\ncursor-line = true\n[theme]\n\"ui.cursor-line\" = \"reverse\"\n"),
    );
    assert_eq!(ed.config_errors(), []);
    let view = ed.focus().unwrap();
    ed.set_selection(view, Selection::point(4)).unwrap();
    let s = screen(&ed);
    assert!(
        s.reversed[1].iter().all(|&r| r),
        "the whole row: {:?}",
        s.reversed[1]
    );
    assert!(!s.reversed[0].iter().any(|&r| r), "not the others");
}

// ---- signs, line backgrounds, end-of-line text ----

fn decorate_lines(ed: &mut Editor, items: Vec<(usize, flash_core::marker::Decor)>) {
    let ns = ed
        .register_namespace("test-decor", flash_core::Owner::CONFIG)
        .unwrap();
    let doc = ed.view(ed.focus().unwrap()).unwrap().doc();
    ed.decorate_lines(doc, ns, flash_core::Owner::CONFIG, items)
        .unwrap();
}

fn sign(ed: &mut Editor, ch: char) -> flash_core::marker::Decor {
    flash_core::marker::Decor {
        sign: Some(flash_core::marker::Sign {
            ch,
            scope: ed.scope("ui.sign.added"),
        }),
        ..Default::default()
    }
}

#[test]
fn signs_take_a_column_while_the_document_has_them() {
    let mut ed = editor_with("one\ntwo\nthree\n", 30, 5);
    assert_eq!(screen(&ed).row(0), "one", "no column without signs");
    let mut d = sign(&mut ed, '+');
    d.text = Some(("note".into(), ed.scope("ui.virtual-text")));
    decorate_lines(&mut ed, vec![(1, d)]);
    let s = screen(&ed);
    assert_eq!(s.row(0), "  one");
    assert_eq!(s.row(1), "+ two note");
    assert_eq!(s.row(2), "  three");
    // The text width shrank by the column.
    let v = ed.focus().unwrap();
    assert_eq!(ed.geometry(v).unwrap().text_width, 28);
    // Beside line numbers: the signs, then the numbers.
    ed.set_option_text(flash_core::Scope::Global, "line-numbers", "absolute")
        .unwrap();
    assert_eq!(screen(&ed).row(1), "+ 2 two note");
    ed.set_option_text(flash_core::Scope::Global, "line-numbers", "off")
        .unwrap();
    // `sign-column = no` hides it; `yes` shows it with no signs.
    ed.set_option_text(flash_core::Scope::Global, "sign-column", "no")
        .unwrap();
    assert_eq!(screen(&ed).row(1), "two note");
    let mut plain = editor_with("one\n", 30, 3);
    plain
        .set_option_text(flash_core::Scope::Global, "sign-column", "yes")
        .unwrap();
    assert_eq!(screen(&plain).row(0), "  one");
}

#[test]
fn a_sign_follows_its_line_and_end_of_line_text_is_cut_at_the_edge() {
    let mut ed = editor_with("ab\ncd\n", 12, 4);
    let mut d = sign(&mut ed, '~');
    d.text = Some(("a long note".into(), ed.scope("ui.virtual-text")));
    decorate_lines(&mut ed, vec![(1, d)]);
    assert_eq!(screen(&ed).row(1), "~ cd a long", "cut at the view's edge");
    // A line inserted above: the sign moves down with its line.
    let v = ed.focus().unwrap();
    ed.set_selection(v, Selection::point(0)).unwrap();
    for k in flash_core::parse_sequence("x ret").unwrap() {
        ed.handle(&Event::Key(k));
    }
    let s = screen(&ed);
    assert_eq!(s.row(2), "~ cd a long", "{:?}", s.row(2));
}

#[test]
fn a_line_scope_draws_the_rows_background() {
    let mut ed = editor_with("one\ntwo\n", 20, 4);
    ed.load_config(
        "test",
        Some("[theme]\n\"ui.line.highlight\" = { bg = \"196\" }\n"),
    );
    assert_eq!(ed.config_errors(), []);
    let scope = ed.scope("ui.line.highlight");
    decorate_lines(
        &mut ed,
        vec![(
            1,
            flash_core::marker::Decor {
                line_scope: Some(scope),
                ..Default::default()
            },
        )],
    );
    let out = String::from_utf8_lossy(&frame(&ed)).into_owned();
    assert!(out.contains("48;5;196"), "the background is drawn");
}

/// The lines of a block: a background on its header, and where it is, for a
/// frontend that frames it.
#[test]
fn a_block_has_a_header_and_its_place_on_the_grid() {
    let mut ed = editor_with("top\nname\none\ntwo\nend\n", 30, 8);
    ed.load_config(
        "test",
        Some("[theme]\n\"ui.block.header\" = { bg = \"196\" }\n"),
    );
    let ns = ed
        .register_namespace("test-block", flash_core::Owner::CONFIG)
        .unwrap();
    let scope = ed.scope("ui.block.header");
    let view = ed.focus().unwrap();
    let doc = ed.view(view).unwrap().doc();
    let spec = flash_core::marker::MarkerSpec::new(4, 17, ns, flash_core::Owner::CONFIG);
    let ids = ed.add_markers(doc, [spec]).unwrap();
    ed.set_blocks(doc, &ids, scope);

    let mut renderer = Renderer::new();
    let (grid, _) = renderer.compose_grid(&ed, 0, true).unwrap();
    let block = grid.blocks[0];
    assert_eq!(grid.blocks.len(), 1);
    assert_eq!((block.y, block.height, block.header), (1, 3, 1));
    assert!(block.ends);
    let red = flash_core::theme::Color::Indexed(196);
    let bg = |grid: &crate::grid::Grid, y| grid.cell(block.x + block.width - 1, y).style.bg;
    assert_eq!(
        [bg(grid, 1), bg(grid, 2)],
        [red, flash_core::theme::Color::Reset]
    );

    // Regression: on a page with a background of its own, only the cells
    // past the text had the header's.
    let page = "[theme]\n\"ui.block.header\" = { bg = \"196\" }\n\"ui.text\" = { bg = \"17\" }\n";
    ed.load_config("test", Some(page));
    let (grid, _) = renderer.compose_grid(&ed, 0, true).unwrap();
    for x in block.x..block.x + block.width {
        assert_eq!(grid.cell(x, 1).style.bg, red, "column {x}");
    }

    // Framed by the frontend, the header is its to draw.
    renderer.set_frames(true);
    let (grid, _) = renderer.compose_grid(&ed, 0, true).unwrap();
    assert_eq!(grid.blocks[0].style.bg, red);
    assert_ne!(bg(grid, 1), red);
}

/// Scrolled past its header, or longer than the view, a block is open there.
#[test]
fn a_block_partly_on_screen_is_open_at_the_edge() {
    let lines: String = (0..40).map(|i| format!("{i}\n")).collect();
    let mut ed = editor_with(&lines, 30, 8);
    let ns = ed
        .register_namespace("test-block", flash_core::Owner::CONFIG)
        .unwrap();
    let scope = ed.scope("ui.block.header");
    let view = ed.focus().unwrap();
    let doc = ed.view(view).unwrap().doc();
    let spec = flash_core::marker::MarkerSpec::new(0, lines.len(), ns, flash_core::Owner::CONFIG);
    let ids = ed.add_markers(doc, [spec]).unwrap();
    ed.set_blocks(doc, &ids, scope);
    let mut renderer = Renderer::new();
    let shape = |renderer: &mut Renderer, ed: &Editor| {
        let (grid, _) = renderer.compose_grid(ed, 0, true).unwrap();
        (grid.blocks[0].header, grid.blocks[0].ends)
    };
    assert_eq!(shape(&mut renderer, &ed), (1, false));
    ed.set_selection(view, Selection::point(50)).unwrap();
    assert_eq!(shape(&mut renderer, &ed), (0, false));
    ed.set_selection(view, Selection::point(lines.len() - 1))
        .unwrap();
    assert_eq!(shape(&mut renderer, &ed), (0, true));
}

// ---- toasts ----

#[test]
fn toasts_stack_bottom_right_above_the_status_line() {
    let mut ed = editor_with("one\ntwo\nthree\nfour\n", 20, 6);
    ed.toast(flash_core::Owner::CONFIG, "first", None, None, None)
        .unwrap();
    ed.toast(flash_core::Owner::CONFIG, "second", None, None, None)
        .unwrap();
    let s = screen(&ed);
    assert_eq!(s.row(3), "four          first", "{:?}", s.row(3));
    assert_eq!(s.row(4), "             second");
    // One wider than the screen is cut to it.
    ed.toast(flash_core::Owner::CONFIG, &"x".repeat(40), None, None, None)
        .unwrap();
    assert_eq!(screen(&ed).row(4), format!(" {}", "x".repeat(19)));
}

// ---- status-line segments ----

#[test]
fn segments_follow_the_position_and_give_way_to_the_message() {
    let mut ed = editor_with("one\n", 40, 3);
    let p = ed.new_owner("p").unwrap();
    ed.add_segment("a", p, |_, _| Some("AAAA".into())).unwrap();
    ed.add_segment("b", p, |_, _| Some("BBBB".into())).unwrap();
    ed.flush_events();
    let bottom = screen(&ed).row(2).to_owned();
    assert!(bottom.ends_with("1:1  AAAA  BBBB"), "{bottom:?}");
    // A message that needs the room: the segments go from the right.
    ed.notify("x".repeat(8));
    let bottom = screen(&ed).row(2).to_owned();
    assert!(bottom.ends_with("1:1  AAAA  xxxxxxxx"), "{bottom:?}");
}

// ---- a plugin's picker ----

#[test]
fn a_plugin_picker_shows_its_title() {
    let mut ed = editor_with("one\n", 40, 10);
    let p = ed.new_owner("p").unwrap();
    let items = vec![flash_core::PickSpec {
        language: None,
        text: "apple".into(),
        ..Default::default()
    }];
    ed.ask_plugin_pick(p, 1, "Fruit", items);
    let s = screen(&ed);
    assert!(s.row(1).contains("Fruit"), "{:?}", s.row(1));
}

// ---- terminal panes ----

fn terminal_editor(width: u16, height: u16) -> (Editor, flash_core::DocumentId) {
    let mut ed = Editor::new(width, height);
    let owner = ed.new_owner("t").unwrap();
    let doc = ed
        .open_terminal(owner, "term", (width, height - 1), false)
        .unwrap();
    let view = ed.open_view(doc).unwrap();
    ed.terminal_enter(view);
    (ed, doc)
}

fn term_screen(rows: &[&str], cols: u16) -> flash_core::term::TermScreen {
    let mut s = flash_core::term::TermScreen::blank(cols, rows.len() as u16);
    for (y, row) in rows.iter().enumerate() {
        for (x, c) in row.chars().enumerate() {
            s.cells[y * usize::from(cols) + x].symbol = c.to_string().into();
        }
    }
    s
}

#[test]
fn render_terminal_cells_and_cursor() {
    let (mut ed, doc) = terminal_editor(20, 4);
    let mut t = term_screen(&["$ ls", "a.txt  b.txt", "$"], 20);
    t.cells[0].style.attributes = flash_core::theme::Attributes::REVERSE;
    t.cursor = Some((2, 2));
    ed.set_terminal_screen(doc, t);
    let s = screen(&ed);
    assert_eq!(s.row(0), "$ ls");
    assert_eq!(s.row(1), "a.txt  b.txt");
    assert_eq!(s.row(2), "$");
    assert!(s.reversed[0][0], "the cell's own style");
    assert!(!s.reversed[0][1]);
    assert_eq!(s.cursor, Some((2, 2)), "the program's cursor");
}

#[test]
fn render_terminal_clips_to_the_pane() {
    let (mut ed, doc) = terminal_editor(6, 3);
    // A screen bigger than the pane (before the program is resized).
    let mut t = term_screen(&["abcdefghij", "klmnopqrst", "uvwxyz"], 10);
    t.cursor = Some((8, 0));
    ed.set_terminal_screen(doc, t);
    let s = screen(&ed);
    assert_eq!(s.row(0), "abcdef");
    assert_eq!(s.row(1), "klmnop");
    assert_ne!(
        s.cursor,
        Some((8, 0)),
        "a cursor outside the pane is not drawn there"
    );
}

/// The command line has one look, as Helix's: the prompt on the bottom
/// row, its suggestions in a bordered menu right above it. Tab past the
/// rows shown scrolls the menu so the selected one stays in view.
#[test]
fn the_command_line_is_the_bottom_row_with_a_menu_above() {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from("abc"), None);
    ed.open_view(doc).unwrap();
    ed.handle(&plain(KeyCode::Char(':')));
    let s = screen(&ed);
    assert!(s.row(23).starts_with(':'), "{:?}", s.row(23));
    assert_eq!(s.cursor, Some((1, 23)));
    assert_eq!(s.row(0), "abc", "the text stays in view above the menu");
    // Eight rows between the menu's borders, its bottom one on row 22.
    assert_eq!(s.cells[22][0], '╰', "{:?}", s.row(22));
    assert_eq!(s.cells[13][0], '╭', "{:?}", s.row(13));
    // Twelve Tabs: the twelfth suggestion is selected, past the 8 rows,
    // and is the menu's last row.
    for _ in 0..12 {
        ed.handle(&plain(KeyCode::Tab));
    }
    let (list, selected) = ed.command_suggestions();
    assert_eq!(selected, Some(11));
    let s = screen(&ed);
    assert!(s.row(21).contains(&list[11].label), "{:?}", s.row(21));
    assert!(s.row(14).contains(&list[4].label), "{:?}", s.row(14));

    // Search uses the same bottom row; with suggestions off, no menu.
    keys(&mut ed, "esc / s");
    assert!(screen(&ed).row(23).starts_with("/s"));
    keys(&mut ed, "esc : s");
    ed.set_option_text(flash_core::Scope::Global, "cmdline-suggestions", "false")
        .unwrap();
    let s = screen(&ed);
    assert!((0..23).all(|y| !s.row(y).contains('╭')), "no menu");
    assert_eq!(s.cursor, Some((2, 23)));
}

/// `cmdline-border none` drops the menu's border, not its rows.
#[test]
fn a_borderless_menu_keeps_its_rows_above_the_prompt() {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from("abc"), None);
    ed.open_view(doc).unwrap();
    ed.set_option_text(flash_core::Scope::Global, "cmdline-border", "none")
        .unwrap();
    keys(&mut ed, ": s");
    let (list, _) = ed.command_suggestions();
    let s = screen(&ed);
    let shown = list.len().min(8);
    assert!(s.row(22 - shown + 1).contains(&list[0].label));
    assert!((0..23).all(|y| !s.row(y).contains('╭')));
}

/// End-of-line text on a soft-wrapped line sits one cell after the last
/// row's text, measured from that row's start: tabs expand at their
/// logical column and wide characters take two cells.
#[test]
fn end_of_line_text_follows_the_last_wrapped_row() {
    let mut ed = soft_wrapped("abcdefghij\t日z\n", 12, 4);
    ed.set_option_text(flash_core::Scope::Global, "sign-column", "yes")
        .unwrap();
    let mut d = sign(&mut ed, '+');
    d.text = Some(("n".into(), ed.scope("ui.virtual-text")));
    decorate_lines(&mut ed, vec![(0, d)]);
    let s = screen(&ed);
    // Ten columns of text: the first row is `abcdefghij`; the tab (at
    // logical column 10, to the stop at 12: two cells) starts the second.
    assert_eq!(s.row(0), "+ abcdefghij", "{:?}", s.row(0));
    assert_eq!(s.row(1), "    日z n", "{:?}", s.row(1));
}

/// The command line's suggestion descriptions start in one column for
/// the rows shown, whatever each name's length.
#[test]
fn suggestion_descriptions_line_up() {
    let mut ed = Editor::new(100, 24);
    let doc = ed.open(Text::from("abc"), None);
    ed.open_view(doc).unwrap();
    ed.handle(&plain(KeyCode::Char(':')));
    ed.handle(&plain(KeyCode::Char('s')));
    let (list, _) = ed.command_suggestions();
    let s = screen(&ed);
    let mut columns = Vec::new();
    let mut lengths = Vec::new();
    for sug in list.iter().filter(|s| !s.doc.is_empty()).take(4) {
        let Some(row) = (0..23).map(|y| s.row(y)).find(|r| r.contains(&sug.label)) else {
            continue;
        };
        let doc_head: String = sug.doc.chars().take(6).collect();
        let at = row.find(&doc_head).unwrap_or_else(|| panic!("{row:?}"));
        columns.push(row[..at].chars().count());
        lengths.push(sug.label.chars().count());
    }
    assert!(columns.len() >= 2, "{list:?}");
    assert!(
        lengths.windows(2).any(|w| w[0] != w[1]),
        "names of different lengths: {lengths:?}"
    );
    assert!(columns.windows(2).all(|w| w[0] == w[1]), "{columns:?}");
}

/// In a narrow command line a name longer than the shared column is cut
/// (ending in `…`) so its description still starts in that column.
#[test]
fn a_long_suggestion_name_is_cut_to_the_description_column() {
    let mut ed = Editor::new(30, 24);
    let doc = ed.open(Text::from("abc"), None);
    ed.open_view(doc).unwrap();
    for k in flash_core::parse_sequence(": s e t space c m d").unwrap() {
        ed.handle(&Event::Key(k));
    }
    let (list, _) = ed.command_suggestions();
    let s = screen(&ed);
    let rows: Vec<String> = (0..23)
        .map(|y| s.row(y))
        .filter(|r| r.contains("cmdline"))
        .collect();
    assert!(rows.iter().any(|r| r.contains('…')), "{rows:#?}\n{list:?}");
    let mut columns = Vec::new();
    for sug in list.iter().filter(|s| !s.doc.is_empty()) {
        let head: String = sug.doc.chars().take(5).collect();
        if let Some(row) = rows.iter().find(|r| r.contains(&head)) {
            columns.push(row[..row.find(&head).unwrap()].chars().count());
        }
    }
    assert!(columns.len() >= 2, "{rows:#?}");
    assert!(
        columns.windows(2).all(|w| w[0] == w[1]),
        "{columns:?}\n{rows:#?}"
    );
}

#[test]
fn inline_diagnostics_render_next_to_lines_like_helix() {
    use flash_core::lsp::{Diagnostic, Diagnostics, Severity};
    use flash_core::syntax::LanguageInfo;
    let mut ed = Editor::new(80, 4);
    ed.register_language(
        LanguageInfo {
            name: "rust".into(),
            extensions: vec!["rs".into()],
            first_lines: vec![],
        },
        flash_core::Owner::BUILTIN,
    )
    .unwrap();
    ed.load_config("test", Some("[options]\nlsp = true\n"));
    let doc = ed.open(Text::from("let a = b;\nlet c = 1;\n"), Some("a.rs".into()));
    ed.open_view(doc).unwrap();
    ed.take_requests();
    ed.lsp_attached(doc, 1);
    let revision = ed.document(doc).unwrap().revision();
    ed.lsp_diagnostics(Diagnostics {
        doc,
        session: 1,
        attachment: ed.document(doc).unwrap().lsp_attachment().unwrap(),
        revision,
        items: vec![Diagnostic {
            start: 8,
            end: 9,
            severity: Severity::Error,
            message: "cannot find value `b`".into(),
        }],
        dropped: 0,
    });
    let row0 = screen(&ed).row(0).to_owned();
    assert!(
        row0.contains("cannot find value `b`"),
        "expected inline diagnostic next to line 0, got {row0:?}"
    );
    ed.toggle_inline_diagnostics();
    let row0_off = screen(&ed).row(0).to_owned();
    assert!(
        !row0_off.contains("cannot find value `b`"),
        "expected inline diagnostic hidden after toggle, got {row0_off:?}"
    );
}

// ---- The Flash 2.0 look's host capabilities ----

/// `echo-area`: the views lose a row, the status line moves up one, and
/// the last row is the echo area: the editor's message, or the prompt.
#[test]
fn the_echo_area_has_the_last_row_under_the_status_line() {
    let mut ed = editor_with("one\ntwo\nthree\nfour\nfive", 40, 6);
    ed.set_option_text(flash_core::Scope::Global, "echo-area", "true")
        .unwrap();
    assert_eq!(ed.bottom_rows(), 2);
    ed.notify("hello there");
    let s = screen(&ed);
    assert_eq!(s.row(3), "four", "four text rows");
    assert!(s.reversed[4][0], "the status line on row 4: {:?}", s.row(4));
    assert!(
        !s.row(4).contains("hello"),
        "the message is in the echo area only, not the status line: {:?}",
        s.row(4)
    );
    assert_eq!(s.row(5), "hello there");
    // The prompt takes the echo area; the status line stays.
    ed.handle(&Event::Key(KeyEvent::new(
        KeyCode::Char('o'),
        Modifiers::CTRL,
    )));
    let s = screen(&ed);
    assert!(s.reversed[4][0], "{:?}", s.row(4));
    assert!(!s.reversed[5][0]);
    assert_eq!(s.cursor.map(|(_, y)| y), Some(5));
    // Off again: one row under the views.
    ed.set_option_text(flash_core::Scope::Global, "echo-area", "false")
        .unwrap();
    assert_eq!(ed.bottom_rows(), 1);
}

/// With the echo area on, the message goes there only: a plugin's status
/// line is not handed it too (it would show twice).
#[test]
fn the_echo_area_keeps_the_message_from_a_plugin_status_line() {
    let mut ed = editor_with("one\ntwo\nthree", 40, 6);
    let owner = ed.new_owner("look").unwrap();
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let log = seen.clone();
    ed.set_statusline_provider(owner, move |ctx| {
        log.borrow_mut().push(ctx.message.clone());
        None
    })
    .unwrap();
    ed.notify("hello there");
    screen(&ed);
    assert_eq!(
        seen.borrow().last().map(String::as_str),
        Some("hello there")
    );
    ed.set_option_text(flash_core::Scope::Global, "echo-area", "true")
        .unwrap();
    let s = screen(&ed);
    assert_eq!(seen.borrow().last().map(String::as_str), Some(""));
    assert_eq!(s.row(5), "hello there");
}

#[test]
fn minibuffer_clips_oversized_markers_and_skips_hidden_status() {
    let mut ed = picker_editor(40, 12);
    let owner = ed.new_owner("look").unwrap();
    let calls = std::rc::Rc::new(std::cell::Cell::new(0));
    let seen = calls.clone();
    ed.set_statusline_provider(owner, move |_| {
        seen.set(seen.get() + 1);
        None
    })
    .unwrap();
    let mut look = flash_core::PickerAppearance {
        layout: Some("minibuffer".into()),
        rows: Some(3),
        marker: Some("*".repeat(65536)),
        ..Default::default()
    };
    ed.set_picker_appearance(owner, Some(look.clone())).unwrap();
    let s = screen(&ed);
    assert_eq!(s.row(9), "*".repeat(40));
    assert_eq!(calls.get(), 0, "preview replaces the status line");
    look.preview = Some("none".into());
    ed.set_picker_appearance(owner, Some(look)).unwrap();
    assert_eq!(screen(&ed).row(9), "*".repeat(40));
    assert_eq!(calls.get(), 1, "without a preview the status is visible");
}

/// A plugin's minibuffer look: the query (count first, then the
/// prompt for the picker's title) and its rows at the bottom, the
/// current row highlighted without a marker, the preview above the
/// status line, which names the previewed item.
#[test]
fn a_minibuffer_picker_lists_rows_under_its_prompt_and_previews_above() {
    let mut ed = picker_editor(80, 24);
    let owner = ed.new_owner("look").unwrap();
    ed.set_picker_appearance(
        owner,
        Some(flash_core::PickerAppearance {
            layout: Some("minibuffer".into()),
            prompts: [("Buffers".to_owned(), "Switch to buffer: ".to_owned())].into(),
            marker: Some(String::new()),
            count: Some("left".into()),
            rows: Some(5),
            ..Default::default()
        }),
    )
    .unwrap();
    keys(&mut ed, "x");
    answer_picker(&mut ed);
    let s = screen(&ed);
    // Five rows under the query: the query on row 18.
    assert_eq!(s.row(18), "3/3     Switch to buffer: x");
    assert_eq!(s.cursor, Some((27, 18)));
    assert_eq!(s.row(19), "a.rs");
    assert_eq!(s.row(20), "b.rs");
    assert!(s.reversed[19][2], "the current row");
    assert!(!s.reversed[20][2]);
    // The status line names the preview; the preview fills the rows above.
    assert!(s.row(17).contains("a.rs"), "{:?}", s.row(17));
    assert!(s.reversed[17][0]);
    assert!(s.row(0).starts_with("a text"), "{:?}", s.row(0));
    // Pages are the minibuffer's rows.
    assert_eq!(
        ed.picker_frame_for_grid(80, 24).map(|f| f.list_rows()),
        Some(5)
    );
    // Its owner unloads: the default box again.
    ed.remove_owner(owner);
    assert!(ed.picker_appearance().is_none());
    assert_eq!(screen(&ed).cells[1][1], '╭');
}

/// A cmdline provider's minibuffer layout: the prompt with its prefix
/// above its suggestions, which are rows to the bottom of the screen,
/// and the status line right above the prompt.
#[test]
fn a_minibuffer_command_line_lists_suggestions_under_the_prompt() {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from("abc"), None);
    ed.open_view(doc).unwrap();
    let owner = ed.new_owner("look").unwrap();
    ed.set_cmdline_provider(owner, |kind, _| {
        Some(flash_core::CmdlineAppearance {
            prefix: (kind == "command").then(|| "M-x ".to_owned()),
            layout: Some("minibuffer".into()),
            max_suggestions: Some(4),
            ..Default::default()
        })
    })
    .unwrap();
    keys(&mut ed, ": s");
    let (list, _) = ed.command_suggestions();
    assert!(list.len() >= 4, "{list:?}");
    let s = screen(&ed);
    assert_eq!(s.row(19), "M-x s");
    assert_eq!(s.cursor, Some((5, 19)));
    assert!(s.reversed[18][0], "the status line above: {:?}", s.row(18));
    assert!(s.row(20).starts_with(&list[0].label), "{:?}", s.row(20));
    assert!(s.row(23).starts_with(&list[3].label), "{:?}", s.row(23));
    assert!((0..24).all(|y| !s.row(y).contains('╭')), "no menu");
}

/// A full panel takes the whole text area without a frame: its title
/// and header on the first row, its footer on the last, its panes
/// between, side by side with hairlines.
#[test]
fn a_full_panel_covers_the_text_area_without_a_frame() {
    let mut ed = editor_with(&"tile\n".repeat(20), 60, 12);
    let p = ed.new_owner("p").unwrap();
    let left = scratch(&mut ed, p, "left\n");
    let right = scratch(&mut ed, p, "right\n");
    let pane = |doc, width| flash_core::PaneSpec {
        doc,
        width,
        primary: false,
    };
    ed.open_panel(
        p,
        flash_core::PanelSpec {
            kind: flash_core::PanelKind::Full { collapse_below: 0 },
            title: "Files".into(),
            header: "~/a".into(),
            footer: "3/9".into(),
            panes: vec![
                pane(left, Some(flash_core::Size::Cells(20))),
                pane(right, None),
            ],
        },
        Some(0),
    )
    .unwrap();
    let s = screen(&ed);
    assert_eq!(s.row(0), " Files  ~/a");
    assert!(s.row(1).starts_with("left"), "{:?}", s.row(1));
    assert_eq!(s.cells[1][20], '│');
    assert!(s.row(1).contains("right"));
    assert!(
        (0..11).all(|y| !s.row(y).contains("tile")),
        "the tiles are covered"
    );
    assert_eq!(s.row(10), " 3/9");
    assert!(s.reversed[11][0], "the status line stays");
}
