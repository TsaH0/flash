//! Stage 11b-1 T2: registers, yank and paste, as Helix 25.07.1 does them
//! (`commands.rs.txt` `yank_impl`, `delete_selection_impl`, `paste_impl`,
//! `replace_with_yanked_impl`, `insert_register`; `view-register.rs.txt`).

use super::registers::RegisterError;
use super::test_keys::{covers, press};
use super::*;
use crate::{Range, Selection};
use std::sync::{Arc, Mutex};

fn editor(s: &str) -> (Editor, ViewId) {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from(s), None);
    let view = ed.open_view(doc).unwrap();
    (ed, view)
}

fn ranges(ed: &Editor, v: ViewId) -> Vec<(usize, usize)> {
    ed.selection(v)
        .unwrap()
        .ranges()
        .iter()
        .map(|r| (r.start(), r.end()))
        .collect()
}

fn text(ed: &Editor, v: ViewId) -> String {
    ed.view_document(v).unwrap().1.text().to_string()
}

fn select(ed: &mut Editor, v: ViewId, spans: &[(usize, usize)]) {
    let ranges = spans.iter().map(|&(a, h)| Range::new(a, h));
    ed.set_selection(v, Selection::new(ranges, 0).unwrap())
        .unwrap();
}

fn reg(ed: &Editor, v: ViewId, name: char) -> Result<Vec<String>, RegisterError> {
    ed.read_register(name, v)
}

fn clipboard(ed: &mut Editor) -> Vec<String> {
    ed.take_requests()
        .into_iter()
        .filter_map(|r| match r {
            Request::Clipboard { text } => Some(text),
            _ => None,
        })
        .collect()
}

#[test]
fn named_register_round_trip() {
    let (mut ed, v) = editor("ab cd ef");
    select(&mut ed, v, &[(0, 2)]);
    press(&mut ed, "\" a y");
    assert_eq!(ed.message(), "yanked 1 selection to register a");
    assert_eq!(reg(&ed, v, 'a'), Ok(vec!["ab".to_owned()]));
    assert!(
        ed.register().is_empty(),
        "the default register is untouched"
    );
    press(&mut ed, "\" a p");
    assert_eq!(text(&ed, v), "abab cd ef");
    assert_eq!(ranges(&ed, v), [(2, 4)], "the pasted text is selected");
    covers(&ed, &["normal \"", "normal y", "normal p"]);
}

/// Helix consumes the selected register at the next command, whatever
/// it is: `" a l y` yanks to the default register.
#[test]
fn the_next_command_consumes_the_register() {
    let (mut ed, v) = editor("ab cd ef");
    press(&mut ed, "\" a l y");
    assert_eq!(reg(&ed, v, 'a'), Err(RegisterError::Empty('a')));
    assert_eq!(ed.register(), ["b"]);
    covers(&ed, &["normal \"", "normal y"]);
}

#[test]
fn black_hole_discards() {
    let (mut ed, v) = editor("ab cd ef");
    press(&mut ed, "y");
    select(&mut ed, v, &[(3, 5)]);
    press(&mut ed, "\" _ d");
    assert_eq!(text(&ed, v), "ab  ef");
    assert_eq!(ed.register(), ["a"], "_ did not overwrite \"");
    assert_eq!(reg(&ed, v, '_'), Ok(vec![]));
    covers(&ed, &["normal \"", "normal d"]);
}

#[test]
fn read_only_registers_refuse_writes() {
    let (mut ed, v) = editor("ab");
    for name in ['.', '#', '%'] {
        press(&mut ed, &format!("\" {name} y"));
        assert_eq!(ed.message(), format!("register [{name}] is read-only"));
    }
    assert_eq!(text(&ed, v), "ab");
    covers(&ed, &["normal \"", "normal y"]);
}

#[test]
fn special_reads() {
    let (mut ed, v) = editor("ab cd ef");
    select(&mut ed, v, &[(0, 2), (3, 5)]);
    assert_eq!(reg(&ed, v, '.'), Ok(vec!["ab".to_owned(), "cd".to_owned()]));
    assert_eq!(reg(&ed, v, '#'), Ok(vec!["1".to_owned(), "2".to_owned()]));
    assert_eq!(reg(&ed, v, '%'), Ok(vec!["[scratch]".to_owned()]));
    assert_eq!(reg(&ed, v, '/'), Err(RegisterError::Empty('/')));
    press(&mut ed, "/ c d ret");
    assert_eq!(reg(&ed, v, '/'), Ok(vec!["cd".to_owned()]));
    assert_eq!(reg(&ed, v, '+'), Err(RegisterError::ClipboardRead('+')));
    assert_eq!(reg(&ed, v, '*'), Err(RegisterError::ClipboardRead('*')));
}

/// Writing `/` sets the search pattern, so `n` finds it (Helix's search
/// register).
#[test]
fn writing_the_search_register_sets_the_pattern() {
    let (mut ed, v) = editor("ab cd ab");
    select(&mut ed, v, &[(0, 2)]);
    press(&mut ed, "\" / y");
    assert_eq!(ed.search_pattern(), "ab");
    press(&mut ed, "n");
    assert_eq!(ranges(&ed, v), [(6, 8)]);
    covers(&ed, &["normal \"", "normal y", "normal n"]);
}

#[test]
fn clipboard_register_writes_osc52() {
    let (mut ed, v) = editor("ab cd ef");
    select(&mut ed, v, &[(0, 2), (3, 5)]);
    press(&mut ed, "space y");
    assert_eq!(clipboard(&mut ed), ["ab\ncd"]);
    assert_eq!(ed.message(), "yanked 2 selections to register +");
    press(&mut ed, "space Y");
    assert_eq!(clipboard(&mut ed), ["ab"], "the primary only");
    assert_eq!(ed.message(), "yanked primary selection to register +");
    // Without a frontend's reader, reading it says so.
    press(&mut ed, "\" + p");
    assert_eq!(
        ed.message(),
        "register [+]: this frontend cannot read the system clipboard"
    );
    assert_eq!(text(&ed, v), "ab cd ef");
    covers(
        &ed,
        &["normal space y", "normal space Y", "normal \"", "normal p"],
    );
}

/// Owner, 2026-11-21: `y` no longer writes the system clipboard.
#[test]
fn y_no_longer_writes_the_clipboard() {
    let (mut ed, _) = editor("ab");
    press(&mut ed, "y");
    assert!(clipboard(&mut ed).is_empty());
    press(&mut ed, "d");
    assert!(clipboard(&mut ed).is_empty());
    covers(&ed, &["normal y", "normal d"]);
}

/// Review Focus 4: piece i at range i, the last piece repeated; a count
/// repeats each piece.
#[test]
fn paste_follows_helix() {
    for (keys, want, sel) in [
        ("p", "xa1 xb2 xb3", vec![(1, 2), (5, 6), (9, 10)]),
        ("3 p", "xaaa1 xbbb2 xbbb3", vec![(1, 4), (7, 10), (13, 16)]),
        ("P", "ax1 bx2 bx3", vec![(0, 1), (4, 5), (8, 9)]),
    ] {
        let (mut ed, v) = editor("x1 x2 x3");
        ed.write_register('"', vec!["a".into(), "b".into()])
            .unwrap();
        select(&mut ed, v, &[(0, 1), (3, 4), (6, 7)]);
        press(&mut ed, keys);
        assert_eq!(text(&ed, v), want, "{keys}");
        assert_eq!(ranges(&ed, v), sel, "{keys}");
        match keys {
            "P" => covers(&ed, &["normal P"]),
            _ => covers(&ed, &["normal p"]),
        }
    }
}

/// A piece ending in a line ending pastes line-wise: after the line (at
/// the next line's start) or before it (at its start).
#[test]
fn paste_is_line_wise_for_whole_lines() {
    let (mut ed, v) = editor("one\ntwo");
    ed.write_register('"', vec!["x\n".into()]).unwrap();
    press(&mut ed, "p");
    assert_eq!(text(&ed, v), "one\nx\ntwo");
    assert_eq!(ranges(&ed, v), [(4, 6)]);
    let (mut ed, v) = editor("one\ntwo");
    ed.write_register('"', vec!["x\n".into()]).unwrap();
    press(&mut ed, "l P");
    assert_eq!(text(&ed, v), "x\none\ntwo");
    // On the last line without a final newline, after starts a line of
    // its own (backlog B07; Helix joins it, DECISIONS 077).
    let (mut ed, v) = editor("one\ntwo");
    ed.write_register('"', vec!["x\n".into()]).unwrap();
    press(&mut ed, "j p");
    assert_eq!(text(&ed, v), "one\ntwo\nx\n");
    assert_eq!(ranges(&ed, v), [(8, 10)], "the pasted line, not the break");
    // A CRLF document gets its own line ending.
    let (mut ed, v) = editor("a\r\nb\r\n");
    ed.write_register('"', vec!["x\n".into()]).unwrap();
    press(&mut ed, "p");
    assert_eq!(text(&ed, v), "a\r\nx\r\nb\r\n");
    covers(&ed, &["normal p"]);
}

#[test]
fn noyank_variants() {
    let (mut ed, v) = editor("ab cd ef");
    press(&mut ed, "y");
    select(&mut ed, v, &[(3, 5)]);
    press(&mut ed, "A-d");
    assert_eq!(text(&ed, v), "ab  ef");
    assert_eq!(ed.register(), ["a"]);
    select(&mut ed, v, &[(0, 2)]);
    press(&mut ed, "A-c");
    assert_eq!(text(&ed, v), "  ef");
    assert_eq!(ed.view(v).unwrap().mode(), ModeId::INSERT);
    assert_eq!(ed.register(), ["a"]);
    covers(&ed, &["normal y", "normal A-d", "normal A-c"]);
}

/// `c` on whole lines deletes them and opens a line in their place
/// (Helix's `only_whole_lines`); otherwise it enters insert mode.
#[test]
fn change_whole_lines_opens_a_line() {
    let (mut ed, v) = editor("one\ntwo\nthree");
    press(&mut ed, "x c");
    assert_eq!(text(&ed, v), "\ntwo\nthree");
    assert_eq!(ed.view(v).unwrap().mode(), ModeId::INSERT);
    assert_eq!(ed.selection(v).unwrap().primary().head(), 0);
    assert_eq!(ed.register(), ["one\n"]);
    let (mut ed2, v2) = editor("ab cd");
    select(&mut ed2, v2, &[(0, 2)]);
    press(&mut ed2, "c");
    assert_eq!(text(&ed2, v2), " cd");
    assert_eq!(ed2.view(v2).unwrap().mode(), ModeId::INSERT);
    covers(&ed, &["normal x", "normal c"]);
    covers(&ed2, &["normal c"]);
}

#[test]
fn replace_with_yanked() {
    let (mut ed, v) = editor("ab cd ef");
    ed.write_register('"', vec!["Z".into()]).unwrap();
    select(&mut ed, v, &[(0, 2), (3, 5)]);
    press(&mut ed, "R");
    assert_eq!(text(&ed, v), "Z Z ef", "the last piece repeated");
    let (mut ed2, v2) = editor("ab cd ef");
    ed2.write_register('"', vec!["1".into(), "2".into()])
        .unwrap();
    select(&mut ed2, v2, &[(0, 2), (3, 5)]);
    press(&mut ed2, "2 R");
    assert_eq!(text(&ed2, v2), "11 22 ef", "paired, each twice");
    covers(&ed, &["normal R"]);
}

#[test]
fn select_mode_commands_leave_select_mode() {
    let (mut ed, v) = editor("ab cd ef");
    system_clipboard(&mut ed, Ok("Q"));
    let mode = |ed: &Editor| ed.view(v).unwrap().mode();
    for keys in [
        "v l y",
        "v p",
        "v P",
        "v l space y",
        "v space Y",
        "v R",
        "v space p",
        "v space P",
        "v l space R",
        "v l A-d",
    ] {
        press(&mut ed, keys);
        assert_eq!(mode(&ed), ModeId::NORMAL, "{keys}");
    }
    press(&mut ed, "v A-c");
    assert_eq!(mode(&ed), ModeId::INSERT);
    press(&mut ed, "esc v \" a y");
    assert_eq!(reg(&ed, v, 'a').map(|r| r.len()), Ok(1));
    covers(
        &ed,
        &[
            "select y",
            "select p",
            "select P",
            "select space y",
            "select space Y",
            "select R",
            "select space p",
            "select space P",
            "select space R",
            "select A-d",
            "select A-c",
            "select \"",
        ],
    );
}

#[test]
fn insert_ctrl_r() {
    let (mut ed, v) = editor("ab cd ef");
    ed.write_register('a', vec!["xy".into()]).unwrap();
    press(&mut ed, "i C-r a");
    assert_eq!(text(&ed, v), "xyab cd ef");
    assert_eq!(ed.view(v).unwrap().mode(), ModeId::INSERT);
    // Esc cancels the argument and stays in insert mode.
    press(&mut ed, "C-r esc");
    assert_eq!(text(&ed, v), "xyab cd ef");
    assert_eq!(ed.view(v).unwrap().mode(), ModeId::INSERT);
    // Its own undo step.
    press(&mut ed, "z esc u");
    assert_eq!(text(&ed, v), "xyab cd ef");
    press(&mut ed, "u");
    assert_eq!(text(&ed, v), "ab cd ef");
    covers(&ed, &["insert C-r", "normal i"]);
}

/// A frontend's clipboard: what the reader gives, settable by the test
/// as another application would.
fn system_clipboard(
    ed: &mut Editor,
    contents: Result<&str, &str>,
) -> Arc<Mutex<Result<String, String>>> {
    let shared = Arc::new(Mutex::new(
        contents.map(str::to_owned).map_err(str::to_owned),
    ));
    let read = Arc::clone(&shared);
    ed.set_clipboard_reader(Some(Arc::new(move || read.lock().unwrap().clone())));
    shared
}

/// Owner, 2026-12-01: `"+p` reads the system clipboard where the frontend
/// can (the GUI), and `space p` / `space P` / `space R` are Helix's.
#[test]
fn clipboard_register_reads_through_the_frontends_reader() {
    let (mut ed, v) = editor("ab cd");
    system_clipboard(&mut ed, Ok("XY"));
    assert_eq!(reg(&ed, v, '+'), Ok(vec!["XY".to_owned()]));
    assert_eq!(reg(&ed, v, '*'), Ok(vec!["XY".to_owned()]));
    select(&mut ed, v, &[(0, 2)]);
    press(&mut ed, "\" + p");
    assert_eq!(text(&ed, v), "abXY cd");
    select(&mut ed, v, &[(0, 2)]);
    press(&mut ed, "space P");
    assert_eq!(text(&ed, v), "XYabXY cd");
    select(&mut ed, v, &[(7, 9)]);
    press(&mut ed, "space p");
    assert_eq!(text(&ed, v), "XYabXY cdXY");
    select(&mut ed, v, &[(0, 2)]);
    press(&mut ed, "space R");
    assert_eq!(text(&ed, v), "XYabXY cdXY");
    select(&mut ed, v, &[(2, 4)]);
    press(&mut ed, "space R");
    assert_eq!(text(&ed, v), "XYXYXY cdXY");
    covers(
        &ed,
        &[
            "normal space p",
            "normal space P",
            "normal space R",
            "normal \"",
            "normal p",
        ],
    );
}

/// Helix's `read_from_clipboard`: what was just yanked comes back one
/// piece per selection; anything else another program put there is one
/// piece.
#[test]
fn clipboard_keeps_the_yanked_pieces_while_it_holds_them() {
    let (mut ed, v) = editor("ab cd");
    let cb = system_clipboard(&mut ed, Ok(""));
    select(&mut ed, v, &[(0, 2), (3, 5)]);
    press(&mut ed, "space y");
    let sent = clipboard(&mut ed);
    assert_eq!(sent, ["ab\ncd"]);
    *cb.lock().unwrap() = Ok(sent[0].clone());
    assert_eq!(reg(&ed, v, '+'), Ok(vec!["ab".to_owned(), "cd".to_owned()]));
    *cb.lock().unwrap() = Ok("other".to_owned());
    assert_eq!(reg(&ed, v, '+'), Ok(vec!["other".to_owned()]));
    *cb.lock().unwrap() = Ok("ab\ncd\nef".to_owned());
    assert_eq!(reg(&ed, v, '+'), Ok(vec!["ab\ncd\nef".to_owned()]));
}

#[test]
fn clipboard_read_failures_and_emptiness_are_reported() {
    let (mut ed, v) = editor("ab");
    let cb = system_clipboard(&mut ed, Err("timed out"));
    assert_eq!(
        reg(&ed, v, '+'),
        Err(RegisterError::ClipboardFailed('+', "timed out".to_owned()))
    );
    press(&mut ed, "space p");
    assert_eq!(ed.message(), "register [+]: timed out");
    assert_eq!(text(&ed, v), "ab");
    *cb.lock().unwrap() = Ok(String::new());
    assert_eq!(reg(&ed, v, '+'), Err(RegisterError::Empty('+')));
    press(&mut ed, "space p");
    assert_eq!(ed.message(), "register [+] is empty");
    assert_eq!(text(&ed, v), "ab");
    ed.set_clipboard_reader(None);
    assert_eq!(reg(&ed, v, '+'), Err(RegisterError::ClipboardRead('+')));
}
