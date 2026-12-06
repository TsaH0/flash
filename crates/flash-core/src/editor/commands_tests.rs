//! Stage 6 editor behaviour: requests, prompt, files, register, views.

use std::path::{Path, PathBuf};

use super::*;
use crate::file::{DiskState, LoadError, Loaded, SaveError, SaveMethod, Saved};
use crate::{Range, Selection, Text};

fn key(code: KeyCode, modifiers: Modifiers) -> Event {
    Event::Key(KeyEvent::new(code, modifiers))
}

fn plain(code: KeyCode) -> Event {
    key(code, Modifiers::NONE)
}

fn ctrl(c: char) -> Event {
    key(KeyCode::Char(c), Modifiers::CTRL)
}

fn alt(c: char) -> Event {
    key(KeyCode::Char(c), Modifiers::ALT)
}

fn typed(ed: &mut Editor, s: &str) {
    for c in s.chars() {
        ed.handle(&plain(KeyCode::Char(c)));
    }
}

fn editor_with(s: &str, path: Option<&str>) -> (Editor, DocumentId, ViewId) {
    let mut ed = Editor::new(40, 10);
    super::tests::legacy_keys(&mut ed);
    let doc = ed.open(Text::from(s), path.map(PathBuf::from));
    let view = ed.open_view(doc).unwrap();
    super::tests::insert_mode(&mut ed, view);
    (ed, doc, view)
}

fn text(ed: &Editor, doc: DocumentId) -> String {
    ed.document(doc).unwrap().text().to_string()
}

fn ok_saved(size: u64) -> Result<Saved, SaveError> {
    Ok(Saved {
        target: PathBuf::from("/abs/a.txt"),
        method: SaveMethod::Atomic,
        disk: DiskState {
            size,
            modified: None,
            hash: 7,
        },
        dir_synced: true,
    })
}

fn loaded(s: &str) -> Loaded {
    Loaded {
        text: Text::from(s),
        bom: false,
        lone_crs: crate::lsp::lone_crs(&Text::from(s), 0..s.len()),
        crs: s.matches('\r').count(),
        line_ending: LineEnding::Lf,
        disk: DiskState {
            size: s.len() as u64,
            modified: None,
            hash: 1,
        },
    }
}

#[test]
fn save_requests_and_records_the_result() {
    let (mut ed, doc, _) = editor_with("abc", Some("a.txt"));
    typed(&mut ed, "x");
    assert!(ed.document(doc).unwrap().is_modified());
    let fx = cmd(&mut ed, "save");
    assert!(fx.requests);
    let requests = ed.take_requests();
    assert_eq!(
        requests,
        [Request::Save {
            doc,
            path: PathBuf::from("a.txt"),
            force: false
        }]
    );
    assert!(ed.take_requests().is_empty());
    let fx = ed.saved(doc, PathBuf::from("a.txt"), ok_saved(4));
    assert!(fx.needs_redraw());
    let d = ed.document(doc).unwrap();
    assert!(!d.is_modified());
    assert_eq!(d.disk().unwrap().size, 4);
    assert!(ed.message().starts_with("saved a.txt"), "{}", ed.message());
    // Typing right after the save (inside the group pause) is a change.
    typed(&mut ed, "y");
    assert!(ed.document(doc).unwrap().is_modified());
    // Undo back to the saved text: unmodified again.
    ed.handle(&alt('z'));
    assert!(!ed.document(doc).unwrap().is_modified());
    assert_eq!(text(&ed, doc), "xabc");
}

/// A save runs off the main thread: what it wrote is the snapshot taken
/// when it started. Typing while it runs must not count as saved, even
/// typing that would have joined the open undo group.
#[test]
fn a_save_marks_its_snapshot_not_later_typing() {
    let (mut ed, doc, _) = editor_with("abc", Some("a.txt"));
    typed(&mut ed, "x");
    let snap = ed.save_snapshot(doc).unwrap();
    assert_eq!(snap.text.to_string(), "xabc");
    assert!(!snap.bom);
    assert_eq!(snap.own, None, "never on disk");
    // Typed within the group pause while the save runs.
    typed(&mut ed, "y");
    assert_eq!(text(&ed, doc), "xyabc");
    ed.saved_node(doc, PathBuf::from("a.txt"), snap.node, ok_saved(4));
    assert!(
        ed.document(doc).unwrap().is_modified(),
        "the y typed during the save is not on disk"
    );
    // Undoing the y returns to exactly what was saved.
    ed.handle(&alt('z'));
    assert_eq!(text(&ed, doc), "xabc");
    assert!(!ed.document(doc).unwrap().is_modified());
    // The snapshot carries the document's own file and its disk state,
    // for whichever path is saved to: the I/O thread decides whether that
    // path names the same file (file::save_document).
    let snap = ed.save_snapshot(doc).unwrap();
    let own = snap.own.as_ref().map(|(p, d)| (p.clone(), d.size));
    assert_eq!(own, Some((PathBuf::from("a.txt"), 4)));
    let other = ed.save_snapshot(doc).unwrap();
    assert_eq!(other.own.map(|(p, _)| p), Some(PathBuf::from("a.txt")));
    let gone = ed.open(Text::from(""), None);
    ed.close_document(gone).unwrap();
    assert!(ed.save_snapshot(gone).is_none());
}

/// Save then quit at once: the save is still running, but it writes
/// exactly the current text, so quit waits for it instead of asking.
#[test]
fn quit_waits_for_a_save_of_the_current_text() {
    let (mut ed, doc, _) = editor_with("abc", Some("a.txt"));
    typed(&mut ed, "x");
    let snap = ed.save_snapshot(doc).unwrap();
    ed.handle(&ctrl('q'));
    assert!(ed.prompt().is_none(), "no question");
    assert!(!ed.should_quit(), "not before the save is done");
    assert!(ed.message().contains("waiting"), "{}", ed.message());
    ed.saved_node(doc, PathBuf::from("a.txt"), snap.node, ok_saved(4));
    assert!(ed.should_quit());

    // A failed save cancels the quit and says why.
    let (mut ed, doc, _) = editor_with("abc", Some("a.txt"));
    typed(&mut ed, "x");
    let snap = ed.save_snapshot(doc).unwrap();
    ed.handle(&ctrl('q'));
    let err = SaveError::Io {
        phase: crate::file::Phase::CreateTemp,
        kind: std::io::ErrorKind::PermissionDenied,
        message: "denied".into(),
    };
    ed.saved_node(doc, PathBuf::from("a.txt"), snap.node, Err(err));
    assert!(!ed.should_quit());
    assert!(ed.message().contains("denied"));
    // Typing after the save started: the save no longer covers it, ask.
    let snap = ed.save_snapshot(doc).unwrap();
    typed(&mut ed, "y");
    ed.handle(&ctrl('q'));
    assert!(ed.prompt().is_some());
    ed.handle(&plain(KeyCode::Esc));
    ed.saved_node(doc, PathBuf::from("a.txt"), snap.node, ok_saved(5));
    assert!(!ed.should_quit());
}

#[test]
fn in_place_saves_and_errors_are_reported() {
    let (mut ed, doc, _) = editor_with("", Some("a.txt"));
    let mut saved = ok_saved(0).unwrap();
    saved.method = SaveMethod::InPlaceHardLinks(3);
    saved.dir_synced = false;
    ed.saved(doc, PathBuf::from("a.txt"), Ok(saved));
    assert!(ed.message().contains("in place"), "{}", ed.message());
    assert!(ed.message().contains("3 hard links"));
    assert!(ed.message().contains("directory"));
    typed(&mut ed, "x");
    let err = SaveError::Io {
        phase: crate::file::Phase::CreateTemp,
        kind: std::io::ErrorKind::PermissionDenied,
        message: "denied".into(),
    };
    ed.saved(doc, PathBuf::from("a.txt"), Err(err));
    assert!(ed.message().contains("denied"));
    assert!(
        ed.document(doc).unwrap().is_modified(),
        "a failed save keeps it modified"
    );
    // A result for a closed document is ignored.
    let other = ed.open(Text::from(""), None);
    ed.close_document(other).unwrap();
    assert_eq!(
        ed.saved(other, PathBuf::from("b"), ok_saved(0)),
        Effects::default()
    );
}

#[test]
fn save_without_a_path_asks_for_one() {
    let (mut ed, doc, view) = editor_with("body", None);
    let fx = cmd(&mut ed, "save");
    assert!(fx.prompt && !fx.requests);
    let prompt = ed.prompt().unwrap();
    assert_eq!(prompt.kind(), &PromptKind::SaveAs(doc));
    assert_eq!(prompt.label(), "save as: ");
    typed(&mut ed, "newx");
    ed.handle(&plain(KeyCode::Backspace));
    typed(&mut ed, ".txt");
    assert_eq!(ed.prompt().unwrap().input(), "new.txt");
    assert_eq!(
        text(&ed, doc),
        "body",
        "prompt keys never reach the document"
    );
    assert_eq!(ed.selection(view), Some(&Selection::point(0)));
    let fx = ed.handle(&plain(KeyCode::Enter));
    assert!(fx.prompt && fx.requests);
    assert!(ed.prompt().is_none());
    assert_eq!(
        ed.take_requests(),
        [Request::Save {
            doc,
            path: PathBuf::from("new.txt"),
            force: false
        }]
    );
    ed.saved(doc, PathBuf::from("new.txt"), ok_saved(4));
    assert_eq!(
        ed.document(doc).unwrap().path(),
        Some(std::path::Path::new("new.txt"))
    );
    // An empty answer saves nothing.
    let (mut ed, _, _) = editor_with("", None);
    cmd(&mut ed, "save");
    ed.handle(&plain(KeyCode::Enter));
    assert!(ed.take_requests().is_empty());
    assert!(ed.prompt().is_none());
}

#[test]
fn prompt_line_editing() {
    let (mut ed, _, _) = editor_with("", None);
    ed.handle(&ctrl('o'));
    typed(&mut ed, "abé");
    ed.handle(&plain(KeyCode::Left));
    ed.handle(&plain(KeyCode::Left));
    typed(&mut ed, "X");
    assert_eq!(ed.prompt().unwrap().input(), "aXbé");
    assert_eq!(ed.prompt().unwrap().cursor(), 2);
    ed.handle(&plain(KeyCode::Delete));
    ed.handle(&plain(KeyCode::Home));
    ed.handle(&plain(KeyCode::Delete));
    ed.handle(&plain(KeyCode::End));
    ed.handle(&plain(KeyCode::Backspace));
    ed.handle(&plain(KeyCode::Right));
    assert_eq!(ed.prompt().unwrap().input(), "X");
    // A paste drops control characters (no newline in a file name).
    ed.handle(&Event::Paste {
        text: "y\nz\u{1b}".to_owned(),
    });
    assert_eq!(ed.prompt().unwrap().input(), "Xyz");
    // Unbound keys do nothing; Esc cancels.
    ed.handle(&plain(KeyCode::F(5)));
    ed.handle(&plain(KeyCode::Esc));
    assert!(ed.prompt().is_none());
    assert!(ed.take_requests().is_empty());
}

#[test]
fn a_conflict_asks_before_overwriting() {
    let (mut ed, doc, _) = editor_with("abc", Some("a.txt"));
    typed(&mut ed, "x");
    cmd(&mut ed, "save");
    let path = PathBuf::from("a.txt");
    ed.take_requests();
    let fx = ed.saved(doc, path.clone(), Err(SaveError::Conflict));
    assert!(fx.prompt);
    let prompt = ed.prompt().unwrap();
    assert_eq!(
        prompt.kind(),
        &PromptKind::Overwrite {
            doc,
            path: path.clone()
        }
    );
    assert!(prompt.label().contains("changed on disk"));
    // Other letters are ignored; 'n' declines.
    typed(&mut ed, "q");
    assert!(ed.prompt().is_some());
    typed(&mut ed, "n");
    assert!(ed.prompt().is_none());
    assert!(ed.take_requests().is_empty());
    assert!(ed.document(doc).unwrap().is_modified());
    // Again, and 'y' forces.
    ed.saved(doc, path.clone(), Err(SaveError::Conflict));
    typed(&mut ed, "y");
    assert_eq!(
        ed.take_requests(),
        [Request::Save {
            doc,
            path,
            force: true
        }]
    );
}

#[test]
fn overwrite_confirmation_saves_to_the_path_that_conflicted() {
    // Save-as onto another existing file: 'y' forces that file, not the
    // document's own.
    let (mut ed, doc, _) = editor_with("abc", Some("original.txt"));
    typed(&mut ed, "x");
    let other = PathBuf::from("destination.txt");
    ed.saved(doc, other.clone(), Err(SaveError::Conflict));
    assert_eq!(
        ed.prompt().unwrap().kind(),
        &PromptKind::Overwrite {
            doc,
            path: other.clone()
        }
    );
    typed(&mut ed, "y");
    assert_eq!(
        ed.take_requests(),
        [Request::Save {
            doc,
            path: other,
            force: true
        }]
    );
}

#[test]
fn overwrite_confirmation_saves_a_scratch_document() {
    let (mut ed, doc, _) = editor_with("abc", None);
    let path = PathBuf::from("existing.txt");
    ed.saved(doc, path.clone(), Err(SaveError::Conflict));
    typed(&mut ed, "y");
    assert_eq!(
        ed.take_requests(),
        [Request::Save {
            doc,
            path,
            force: true
        }]
    );
}

#[test]
fn a_snapshot_conflict_confirms_the_snapshot_path() {
    // The asynchronous path: a snapshot to another file, a conflict
    // reported later for that node, then confirmation.
    let (mut ed, doc, _) = editor_with("abc", Some("a.txt"));
    let other = PathBuf::from("b.txt");
    let snap = ed.save_snapshot(doc).unwrap();
    typed(&mut ed, "z");
    ed.saved_node(doc, other.clone(), snap.node, Err(SaveError::Conflict));
    typed(&mut ed, "n");
    assert!(ed.take_requests().is_empty(), "declined: nothing saved");
    ed.saved_node(doc, other.clone(), snap.node, Err(SaveError::Conflict));
    typed(&mut ed, "y");
    assert_eq!(
        ed.take_requests(),
        [Request::Save {
            doc,
            path: other,
            force: true
        }]
    );
}

#[test]
fn quit_asks_when_anything_is_modified() {
    let (mut ed, _, _) = editor_with("abc", None);
    assert!(ed.handle(&ctrl('q')).quit, "nothing modified: quits");

    let (mut ed, _, _) = editor_with("abc", None);
    typed(&mut ed, "x");
    let fx = ed.handle(&ctrl('q'));
    assert!(!fx.quit && fx.prompt);
    assert_eq!(ed.prompt().unwrap().kind(), &PromptKind::Quit);
    assert!(ed.prompt().unwrap().label().contains("1 document with"));
    ed.handle(&plain(KeyCode::Esc));
    assert!(!ed.should_quit());
    ed.handle(&ctrl('q'));
    assert!(ed.handle(&ctrl('q')).quit, "Ctrl+Q again confirms");
    assert!(ed.should_quit());

    let (mut ed, _, _) = editor_with("abc", None);
    typed(&mut ed, "x");
    ed.handle(&ctrl('q'));
    assert!(ed.handle(&plain(KeyCode::Char('y'))).quit);
}

#[test]
fn open_requests_and_results() {
    let (mut ed, first, _) = editor_with("one", Some("one.txt"));
    ed.handle(&ctrl('o'));
    assert_eq!(ed.prompt().unwrap().kind(), &PromptKind::Open);
    typed(&mut ed, "two.txt");
    ed.handle(&plain(KeyCode::Enter));
    let path = PathBuf::from("two.txt");
    assert_eq!(
        ed.take_requests(),
        [Request::Open {
            path: path.clone(),
            target: OpenTarget::default()
        }]
    );
    let fx = ed.opened(path.clone(), Ok(loaded("two\n")));
    assert!(fx.needs_redraw());
    let focus = ed.focus().unwrap();
    let (_, doc) = ed.view_document(focus).unwrap();
    assert_eq!(doc.text().to_string(), "two\n");
    assert_eq!(doc.path(), Some(path.as_path()));
    assert!(!doc.is_modified());
    assert!(doc.disk().is_some());
    assert_eq!(ed.documents().count(), 2);
    // A missing file opens as a new empty document.
    ed.opened(PathBuf::from("new.txt"), Err(LoadError::NotFound));
    assert!(ed.message().contains("new file"));
    let (_, doc) = ed.view_document(ed.focus().unwrap()).unwrap();
    assert!(doc.disk().is_none());
    assert_eq!(doc.text().byte_len(), 0);
    // Errors open nothing.
    ed.opened(
        PathBuf::from("bin"),
        Err(LoadError::InvalidUtf8 { offset: 3 }),
    );
    assert!(ed.message().contains("UTF-8"));
    assert_eq!(ed.documents().count(), 3);
    assert_eq!(text(&ed, first), "one");
}

#[test]
fn closing_views_and_the_last_view() {
    let (mut ed, doc, a) = editor_with("abc", None);
    let b = ed.open_view(doc).unwrap();
    super::tests::insert_mode(&mut ed, b);
    typed(&mut ed, "x");
    // Another view remains: no question.
    cmd(&mut ed, "close-view");
    assert!(ed.view(b).is_none());
    assert_eq!(ed.focus(), Some(a));
    // The last view of a modified document asks.
    cmd(&mut ed, "close-view");
    assert_eq!(ed.prompt().unwrap().kind(), &PromptKind::CloseView(a));
    ed.handle(&plain(KeyCode::Char('n')));
    assert!(ed.view(a).is_some());
    cmd(&mut ed, "close-view");
    let fx = ed.handle(&plain(KeyCode::Char('y')));
    assert!(fx.quit, "closing the last view quits");
    assert!(ed.document(doc).is_none(), "its document is closed");

    // An unmodified last view of one document closes without asking, and
    // focus moves to the other document.
    let (mut ed, one, _) = editor_with("one", None);
    ed.opened(PathBuf::from("two"), Ok(loaded("two")));
    cmd(&mut ed, "close-view");
    assert!(ed.prompt().is_none());
    assert_eq!(ed.documents().count(), 1);
    assert_eq!(ed.view_document(ed.focus().unwrap()).unwrap().0.doc(), one);
}

#[test]
fn copy_cut_and_paste_with_several_cursors() {
    let (mut ed, doc, view) = editor_with("ab cd ef", None);
    let sel = Selection::new([Range::new(0, 2), Range::new(3, 5)], 0).unwrap();
    ed.set_selection(view, sel).unwrap();
    // Ctrl+C copies in normal mode (in insert mode it leaves the mode:
    // DECISIONS 060).
    ed.set_mode(view, ModeId::NORMAL);
    let fx = cmd(&mut ed, "copy");
    ed.set_mode(view, ModeId::INSERT);
    assert!(fx.message);
    assert_eq!(ed.register(), ["ab", "cd"]);
    // A yank no longer writes the system clipboard (owner, 2026-11-21:
    // `space y` does; Stage 11b-1 T2).
    assert!(ed.take_requests().is_empty());
    assert_eq!(ed.message(), "yanked 2 selections to register \"");
    // Same number of ranges: piece i goes to range i.
    let sel = Selection::new([Range::point(8), Range::point(0)], 0).unwrap();
    ed.set_selection(view, sel).unwrap();
    cmd(&mut ed, "paste");
    assert_eq!(text(&ed, doc), "abab cd efcd");
    // Different number: piece i at range i, the last piece repeated for
    // further ranges (Helix's paste; Stage 11b-1 T2), so one range gets
    // the first piece.
    ed.set_selection(view, Selection::point(0)).unwrap();
    cmd(&mut ed, "paste");
    assert_eq!(text(&ed, doc), "ababab cd efcd");
    // Cut deletes and fills the register; each paste is one undo step.
    ed.set_selection(view, Selection::single(Range::new(0, 2)))
        .unwrap();
    cmd(&mut ed, "cut");
    assert_eq!(ed.register(), ["ab"]);
    assert_eq!(text(&ed, doc), "abab cd efcd");
    ed.handle(&alt('z'));
    assert_eq!(text(&ed, doc), "ababab cd efcd");
    ed.handle(&alt('z'));
    assert_eq!(text(&ed, doc), "abab cd efcd");
}

#[test]
fn copy_with_nothing_selected_and_paste_with_nothing_copied() {
    let (mut ed, doc, _) = editor_with("abc", None);
    cmd(&mut ed, "paste");
    assert_eq!(ed.message(), "register [\"] is empty");
    ed.command_line("copy");
    assert_eq!(ed.message(), "nothing selected");
    assert!(ed.register().is_empty());
    assert!(ed.take_requests().is_empty());
    assert_eq!(text(&ed, doc), "abc");
}

#[test]
fn ctrl_z_suspends_and_alt_keys_undo() {
    let (mut ed, doc, _) = editor_with("", None);
    typed(&mut ed, "ab");
    // C-z suspends from normal mode (Helix; insert C-z was removed,
    // owner 2026-11-21).
    ed.handle(&plain(KeyCode::Esc));
    let fx = ed.handle(&ctrl('z'));
    assert!(fx.requests && !fx.text);
    assert_eq!(ed.take_requests(), [Request::Suspend]);
    assert_eq!(text(&ed, doc), "ab");
    ed.handle(&alt('z'));
    assert_eq!(text(&ed, doc), "");
    ed.handle(&alt('y'));
    assert_eq!(text(&ed, doc), "ab");
}

#[test]
fn page_keys_and_view_cycling() {
    let s: String = (0..100).map(|i| format!("{i}\n")).collect();
    let (mut ed, doc, a) = editor_with(&s, None);
    // 40×10 screen: 9 text rows.
    ed.handle(&plain(KeyCode::PageDown));
    let text_now = ed.document(doc).unwrap().text().clone();
    let line = |ed: &Editor, v| {
        text_now
            .line_of_offset(ed.selection(v).unwrap().primary().head())
            .unwrap()
    };
    assert_eq!(line(&ed, a), 9);
    // Helix's page up (Stage 11b-1 T3): the view goes back a page and the
    // cursor only moves to stay in it, to its last row.
    ed.handle(&plain(KeyCode::PageUp));
    assert_eq!(line(&ed, a), 8);
    let b = ed.open_view(doc).unwrap();
    assert_eq!(ed.focus(), Some(b));
    ed.handle(&key(KeyCode::PageDown, Modifiers::CTRL));
    assert_eq!(ed.focus(), Some(a));
    ed.handle(&key(KeyCode::PageUp, Modifiers::CTRL));
    assert_eq!(ed.focus(), Some(b));
    ed.close_view(b).unwrap();
    assert_eq!(
        ed.handle(&key(KeyCode::PageDown, Modifiers::CTRL)),
        Effects::default(),
        "one view: nothing to cycle"
    );
}

#[test]
fn horizontal_scroll_follows_the_cursor() {
    let long = format!("{}\nshort", "x".repeat(100));
    let (mut ed, _, view) = editor_with(&long, None);
    // 40 columns of text.
    let fx = ed.handle(&plain(KeyCode::End));
    assert!(fx.scroll);
    assert_eq!(ed.view(view).unwrap().left(), 100 + 1 - 40);
    ed.handle(&plain(KeyCode::Home));
    assert_eq!(ed.view(view).unwrap().left(), 0);
    // Tabs count by the tab width.
    let (mut ed, _, view) = editor_with("\t\t\t\t\t\t\tx", None);
    ed.handle(&plain(KeyCode::End));
    assert_eq!(ed.view(view).unwrap().left(), 0, "29 columns fit");
    ed.set_tab_width(std::num::NonZeroU8::new(8).unwrap());
    assert_eq!(ed.tab_width().get(), 8);
    assert_eq!(ed.view(view).unwrap().left(), 57 + 1 - 40);
}

#[test]
fn paste_needs_one_piece_per_range() {
    let text = Text::from("ab");
    let sel = Selection::new([Range::point(0), Range::point(1)], 0).unwrap();
    assert_eq!(
        Transaction::paste(&text, &sel, &["x"]),
        Err(TransactionError::PieceCount {
            pieces: 1,
            ranges: 2
        })
    );
    let txn = Transaction::paste(&text, &sel, &["x", "yz"]).unwrap();
    assert_eq!(
        txn.selection(),
        Some(&Selection::new([Range::point(1), Range::point(4)], 0).unwrap())
    );
}

#[test]
fn commit_time_is_measured() {
    let (mut ed, _, _) = editor_with("", None);
    assert_eq!(ed.last_commit_ns(), 0);
    typed(&mut ed, "x");
    assert!(ed.last_commit_ns() > 0);
}

fn crlf_editor() -> Editor {
    let mut ed = Editor::new(40, 10);
    ed.set_option_text(Scope::Global, "default-line-ending", "crlf")
        .unwrap();
    ed
}

/// Stage 7c review R4: every new empty document takes the
/// `default-line-ending` option, however it is created.
#[test]
fn a_missing_file_opened_later_takes_the_default_line_ending() {
    let mut ed = crlf_editor();
    ed.opened(PathBuf::from("new.txt"), Err(LoadError::NotFound));
    let view = ed.focus().unwrap();
    let (_, doc) = ed.view_document(view).unwrap();
    assert_eq!(doc.line_ending(), LineEnding::Crlf);
    assert_eq!(doc.path(), Some(std::path::Path::new("new.txt")));
}

#[test]
fn new_documents_take_the_default_line_ending() {
    for (setting, ending) in [("lf", LineEnding::Lf), ("crlf", LineEnding::Crlf)] {
        let mut ed = Editor::new(40, 10);
        ed.set_option_text(Scope::Global, "default-line-ending", setting)
            .unwrap();
        for path in [None, Some(PathBuf::from("missing.txt"))] {
            let doc = ed.new_document(path.clone());
            assert_eq!(doc.line_ending(), ending, "{setting} {path:?}");
            assert_eq!(doc.path(), path.as_deref());
            assert!(doc.text().is_empty());
        }
    }
}

/// A loaded file keeps the line ending it has, whatever the default.
#[test]
fn a_loaded_file_keeps_its_line_ending() {
    for (ending, default) in [(LineEnding::Lf, "crlf"), (LineEnding::Crlf, "lf")] {
        let mut ed = Editor::new(40, 10);
        ed.set_option_text(Scope::Global, "default-line-ending", default)
            .unwrap();
        let mut l = loaded("a\nb\n");
        l.line_ending = ending;
        ed.opened(PathBuf::from("x.txt"), Ok(l));
        let (_, doc) = ed.view_document(ed.focus().unwrap()).unwrap();
        assert_eq!(doc.line_ending(), ending);
    }
}

fn io_error() -> Result<Saved, SaveError> {
    Err(SaveError::Io {
        phase: crate::file::Phase::CreateTemp,
        kind: std::io::ErrorKind::PermissionDenied,
        message: "denied".into(),
    })
}

/// The request `:wq` (or a save) queued: its path.
fn saved_path(ed: &mut Editor) -> PathBuf {
    match ed.take_requests().as_slice() {
        [Request::Save { path, .. }] => path.clone(),
        other => panic!("{other:?}"),
    }
}

/// Stage 7c follow-up review F2: `:wq` quits only once the save it asked
/// for succeeded. A conflict on an unmodified document asks; no cancels
/// the quit, yes saves and then quits.
#[test]
fn wq_onto_an_existing_file_asks_before_quitting() {
    let (mut ed, doc, _) = editor_with("body\n", Some("a.txt"));
    ed.command_line("wq dest.txt");
    let path = saved_path(&mut ed);
    ed.saved(doc, path.clone(), Err(SaveError::Conflict));
    assert!(!ed.should_quit(), "a conflict is not a save");
    assert!(ed.prompt().is_some());
    typed(&mut ed, "n");
    assert!(!ed.should_quit());
    // The declined quit does not wait for a later save.
    ed.saved(doc, path.clone(), ok_saved(5));
    assert!(!ed.should_quit(), "the :wq was cancelled");
    // Again, and yes: the forced save, then the quit.
    ed.command_line("wq dest.txt");
    let path = saved_path(&mut ed);
    ed.saved(doc, path.clone(), Err(SaveError::Conflict));
    typed(&mut ed, "y");
    let forced = saved_path(&mut ed);
    assert!(!ed.should_quit());
    ed.saved(doc, forced, ok_saved(5));
    assert!(ed.should_quit());
}

/// A failed save cancels `:wq`, even on an unmodified document.
#[test]
fn wq_does_not_quit_after_a_failed_save() {
    let (mut ed, doc, _) = editor_with("body\n", Some("a.txt"));
    ed.command_line("wq");
    let path = saved_path(&mut ed);
    ed.saved(doc, path.clone(), io_error());
    assert!(!ed.should_quit());
    assert!(ed.message().contains("denied"));
    ed.saved(doc, path, ok_saved(5));
    assert!(!ed.should_quit(), "a later save does not inherit it");
}

/// Esc on `:wq`'s save-as prompt cancels the quit too.
#[test]
fn cancelling_wq_save_as_cancels_the_quit() {
    let (mut ed, doc, _) = editor_with("", None);
    ed.command_line("wq");
    assert_eq!(ed.prompt().unwrap().kind(), &PromptKind::SaveAs(doc));
    ed.handle(&plain(KeyCode::Esc));
    typed(&mut ed, "x");
    ed.saved(doc, PathBuf::from("later.txt"), ok_saved(1));
    assert!(!ed.should_quit());
}

/// The ordinary case, and another document's save completing first.
#[test]
fn wq_quits_after_its_own_save_succeeds() {
    let (mut ed, doc, _) = editor_with("abc", Some("a.txt"));
    let other = ed.open(Text::from("other"), Some(PathBuf::from("o.txt")));
    typed(&mut ed, "x");
    ed.command_line("wq");
    let path = saved_path(&mut ed);
    ed.saved(other, PathBuf::from("o.txt"), ok_saved(5));
    assert!(!ed.should_quit(), "not the save :wq asked for");
    ed.saved(doc, path, ok_saved(4));
    assert!(ed.should_quit());
}

/// Owner review 4: `:wq second.txt` while `:w first.txt` was still
/// saving quit when first.txt's save finished, so second.txt was never
/// written. A frontend runs one save of a document at a time and reports
/// them in order, so `:wq` waits for the saves asked before it.
#[test]
fn review_wq_does_not_quit_on_an_earlier_save() {
    let (mut ed, doc, _) = editor_with("abc", Some("a.txt"));
    ed.command_line("w first.txt");
    let first = saved_path(&mut ed);
    ed.command_line("wq second.txt");
    let second = saved_path(&mut ed);
    ed.saved(doc, first, ok_saved(3));
    assert!(!ed.should_quit(), "first.txt's save is not :wq's");
    ed.saved(doc, second, ok_saved(3));
    assert!(ed.should_quit());

    // The same path: the earlier save wrote older text.
    let (mut ed, doc, _) = editor_with("abc", Some("a.txt"));
    ed.command_line("w");
    let older = saved_path(&mut ed);
    typed(&mut ed, "x");
    ed.command_line("wq");
    let newer = saved_path(&mut ed);
    ed.saved(doc, older, ok_saved(3));
    assert!(!ed.should_quit(), "the older text's save is not :wq's");
    ed.saved(doc, newer, ok_saved(4));
    assert!(ed.should_quit());
}

/// Owner review 6: `:wq keep.txt` hit a conflict and asked to overwrite;
/// a `:w other.txt` queued after it then succeeded and Flash quit, with
/// keep.txt unwritten and the question unanswered. While the question is
/// open no save quits; yes waits for the forced save.
#[test]
fn review_wq_waits_for_its_overwrite_answer() {
    let (mut ed, doc, _) = editor_with("body\n", Some("a.txt"));
    ed.command_line("wq keep.txt");
    let keep = saved_path(&mut ed);
    ed.command_line("w other.txt");
    let other = saved_path(&mut ed);
    ed.saved(doc, keep, Err(SaveError::Conflict));
    assert!(matches!(
        ed.prompt().map(Prompt::kind),
        Some(PromptKind::Overwrite { .. })
    ));
    ed.saved(doc, other, ok_saved(5));
    assert!(!ed.should_quit(), "other.txt's save is not the answer");
    typed(&mut ed, "y");
    let forced = saved_path(&mut ed);
    assert!(!ed.should_quit());
    ed.saved(doc, forced, ok_saved(5));
    assert!(ed.should_quit());
}

/// Owner audit: a `:wq` waiting on a document that is then closed stayed
/// armed, and that document's owed saves stayed counted. Closing it
/// cancels both.
#[test]
fn review_closing_a_document_cancels_its_wq() {
    let (mut ed, doc, _) = editor_with("abc", Some("a.txt"));
    ed.command_line("wq");
    saved_path(&mut ed);
    assert!(ed.quit_after.is_some());
    ed.close_document(doc).unwrap();
    assert!(ed.quit_after.is_none(), "{:?}", ed.quit_after);
    assert_eq!(ed.saves_owed.get(doc), None);
    assert!(!ed.should_quit());
}

/// Typing while `:wq`'s save runs: the saved text is not the current
/// one, so quitting asks instead of dropping the edit.
#[test]
fn wq_asks_when_the_document_changed_during_the_save() {
    let (mut ed, doc, _) = editor_with("abc", Some("a.txt"));
    typed(&mut ed, "x");
    ed.command_line("wq");
    let path = saved_path(&mut ed);
    let snap = ed.save_snapshot(doc).unwrap();
    typed(&mut ed, "y");
    ed.saved_node(doc, path, snap.node, ok_saved(4));
    assert!(!ed.should_quit());
    assert_eq!(ed.prompt().unwrap().kind(), &PromptKind::Quit);
}

/// A quit waiting for a save in progress: a conflict declined cancels it
/// as well.
#[test]
fn a_quit_waiting_for_a_save_is_cancelled_by_a_declined_overwrite() {
    let (mut ed, doc, _) = editor_with("abc", Some("a.txt"));
    typed(&mut ed, "x");
    let path = PathBuf::from("a.txt");
    let snap = ed.save_snapshot(doc).unwrap();
    ed.handle(&ctrl('q'));
    assert!(!ed.should_quit(), "waits for the save");
    ed.saved_node(doc, path.clone(), snap.node, Err(SaveError::Conflict));
    typed(&mut ed, "n");
    ed.saved(doc, path, ok_saved(4));
    assert!(!ed.should_quit());
}

/// Stage 10b #5: a save conflict that arrives while a `/` search prompt
/// is open closes that prompt through its close path (the selection from
/// before the search comes back, its state is cleared) before asking.
#[test]
fn a_conflict_closes_an_open_search_prompt_first() {
    let (mut ed, doc, view) = editor_with("one two one", Some("a.txt"));
    typed(&mut ed, "x");
    cmd(&mut ed, "save");
    ed.take_requests();
    ed.handle(&plain(KeyCode::Esc));
    let before = ed.selection(view).unwrap().clone();
    ed.handle(&plain(KeyCode::Char('/')));
    typed(&mut ed, "two");
    assert_ne!(ed.selection(view).unwrap(), &before, "the search moved it");
    ed.saved(doc, PathBuf::from("a.txt"), Err(SaveError::Conflict));
    assert!(matches!(
        ed.prompt().unwrap().kind(),
        PromptKind::Overwrite { .. }
    ));
    assert_eq!(ed.selection(view).unwrap(), &before, "search cancelled");
    typed(&mut ed, "n");
    assert!(ed.prompt().is_none());
    assert_eq!(ed.selection(view).unwrap(), &before);
    // The pattern typed into the cancelled prompt is not kept.
    typed(&mut ed, "n");
    assert_eq!(ed.message(), "no search pattern");
    assert_eq!(ed.selection(view).unwrap(), &before);
}

/// Stage 10b #5: `:wq` on a scratch document asks for a path; a conflict
/// from another document's save replaces that question. The abandoned
/// `:wq` must not quit the editor when that document is saved later.
#[test]
fn a_conflict_replacing_a_save_as_prompt_drops_its_quit() {
    let (mut ed, a, _) = editor_with("abc", Some("a.txt"));
    typed(&mut ed, "x");
    cmd(&mut ed, "save");
    ed.take_requests();
    let b = ed.open(Text::from("scratch"), None);
    let vb = ed.open_view(b).unwrap();
    ed.set_focus(vb).unwrap();
    ed.command_line("wq");
    assert_eq!(ed.prompt().unwrap().kind(), &PromptKind::SaveAs(b));
    ed.saved(a, PathBuf::from("a.txt"), Err(SaveError::Conflict));
    assert!(matches!(
        ed.prompt().unwrap().kind(),
        PromptKind::Overwrite { doc, .. } if *doc == a
    ));
    typed(&mut ed, "n");
    // Later, b is saved some other way: the editor keeps running, and
    // does not ask to quit either (`a` is still modified).
    let fx = ed.saved(b, PathBuf::from("/abs/b.txt"), ok_saved(7));
    assert!(!fx.quit && !ed.should_quit());
    assert_eq!(ed.prompt().map(Prompt::kind), None, "no quit question");
}

/// Two conflicts of the same save in a row keep the one question (and
/// the `:wq` waiting on it).
#[test]
fn a_repeated_conflict_keeps_its_question() {
    let (mut ed, doc, _) = editor_with("abc", Some("a.txt"));
    typed(&mut ed, "x");
    ed.command_line("wq");
    ed.take_requests();
    let path = PathBuf::from("a.txt");
    ed.saved(doc, path.clone(), Err(SaveError::Conflict));
    ed.saved(doc, path.clone(), Err(SaveError::Conflict));
    typed(&mut ed, "y");
    assert_eq!(
        ed.take_requests(),
        [Request::Save {
            doc,
            path: path.clone(),
            force: true
        }]
    );
    assert!(ed.saved(doc, path, ok_saved(4)).quit, "the :wq still quits");
}

/// Stage 10b #6: two saves in flight at once each hold their own mark.
/// The first to finish does not clear the second's, so a quit still
/// waits for the save of the current text instead of asking.
#[test]
fn overlapping_saves_keep_each_others_saving_mark() {
    let (mut ed, doc, _) = editor_with("abc", Some("a.txt"));
    let path = PathBuf::from("a.txt");
    typed(&mut ed, "x");
    let first = ed.save_snapshot(doc).unwrap();
    typed(&mut ed, "y");
    let second = ed.save_snapshot(doc).unwrap();
    assert_ne!(first.node, second.node);
    ed.saved_node(doc, path.clone(), first.node, ok_saved(4));
    let d = ed.document(doc).unwrap();
    assert!(d.is_modified(), "only the older text is on disk");
    assert!(
        d.is_being_saved(),
        "the second save is still writing the head"
    );
    ed.handle(&ctrl('q'));
    assert!(ed.prompt().is_none(), "no question: the save covers it");
    assert!(!ed.should_quit());
    ed.saved_node(doc, path.clone(), second.node, ok_saved(5));
    assert!(!ed.document(doc).unwrap().is_being_saved());
    assert!(ed.should_quit());
    // Two saves of the same node: the mark stays until both finish.
    let (mut ed, doc, _) = editor_with("abc", Some("a.txt"));
    typed(&mut ed, "x");
    let a = ed.save_snapshot(doc).unwrap();
    let b = ed.save_snapshot(doc).unwrap();
    assert_eq!(a.node, b.node);
    ed.saved_node(doc, path.clone(), a.node, Err(SaveError::Conflict));
    assert!(
        ed.document(doc).unwrap().is_being_saved(),
        "b still writing"
    );
    ed.handle(&plain(KeyCode::Esc));
    ed.saved_node(doc, path, b.node, ok_saved(4));
    assert!(!ed.document(doc).unwrap().is_being_saved());
}

/// Stage 10b #13: cut says what it cut, as copy says what it copied (the
/// delete after it cleared the message).
#[test]
fn cut_reports_what_it_cut() {
    let (mut ed, doc, view) = editor_with("abc def", None);
    ed.set_selection(view, Selection::new([Range::new(0, 3)], 0).unwrap())
        .unwrap();
    ed.run_named("copy", &crate::Context::default());
    assert_eq!(ed.message(), "yanked 1 selection to register \"");
    let fx = ed.run_named("cut", &crate::Context::default());
    assert_eq!(text(&ed, doc), " def");
    assert_eq!(ed.message(), "cut 1 selection to register \"");
    assert!(fx.message);
}

/// Runs command `name` as a key bound to it would, effects included
/// (Stage 11b-1: the CUA keys these tests used are Helix's now).
fn cmd(ed: &mut Editor, name: &str) -> Effects {
    let mut fx = ed.run_named(name, &crate::Context::default());
    fx.requests |= !ed.requests.is_empty();
    fx
}

#[test]
fn quit_ignores_read_only_documents() {
    let (mut ed, doc, _) = editor_with("abc", None);
    typed(&mut ed, "x");
    ed.documents[doc].set_read_only(true);
    assert!(ed.documents[doc].is_modified());
    let fx = ed.handle(&ctrl('q'));
    assert!(fx.quit && !fx.prompt, "a read-only document never asks");
}

#[test]
fn plugin_commands_queue_requests_with_the_acting_owner() {
    let mut ed = Editor::new(40, 10);
    let arg = |a| Context {
        arg: Some(a),
        ..Context::default()
    };
    ed.run_named("plugin-load", &arg("a/b.luau"));
    let p = ed.new_owner("p").unwrap();
    ed.acting_as(p, |ed| ed.run_named("plugin-unload", &arg("lines")));
    ed.run_named("plugin-reload", &arg("lines"));
    ed.run_named("plugin-list", &Context::default());
    assert_eq!(
        ed.take_requests(),
        vec![
            Request::Plugin {
                by: Owner::BUILTIN,
                op: PluginOp::Load {
                    path: PathBuf::from("a/b.luau")
                }
            },
            Request::Plugin {
                by: p,
                op: PluginOp::Unload {
                    name: "lines".into()
                }
            },
            Request::Plugin {
                by: Owner::BUILTIN,
                op: PluginOp::Reload {
                    name: "lines".into()
                }
            },
            Request::Plugin {
                by: Owner::BUILTIN,
                op: PluginOp::List
            },
        ]
    );
    for (name, what) in [
        ("plugin-load", "a plugin file"),
        ("plugin-unload", "a plugin name"),
        ("plugin-reload", "a plugin name"),
    ] {
        ed.run_named(name, &Context::default());
        assert_eq!(ed.message(), format!("{name}: {what}"));
    }
    assert_eq!(ed.take_requests(), vec![]);
}

/// A plugin that claimed a document's saves writes them: every save of
/// it writes the plugin's text (a notebook's JSON for its cells), never
/// the buffer's own, and without a BOM.
#[test]
fn a_claimed_document_saves_what_its_plugin_gives() {
    let (mut ed, doc, _) = editor_with("# %% [code]\nx = 1\n", Some("a.ipynb"));
    let owner = ed.new_owner("wasm:jupyter").unwrap();
    ed.claim_saves(doc, owner, |ed, doc| {
        let cells = ed.document(doc).unwrap().text().to_string();
        Ok(format!("{{\"cells\": {:?}}}", cells))
    })
    .unwrap();
    assert!(ed.saves_claimed(doc));
    let snap = ed.begin_save(doc, Path::new("a.ipynb")).unwrap().unwrap();
    assert_eq!(snap.text.to_string(), "{\"cells\": \"# %% [code]\\nx = 1\\n\"}");
    assert!(!snap.bom);
    // The synchronous save asks for the same text.
    let text = ed.save_text(doc).unwrap().unwrap().unwrap();
    assert_eq!(text.to_string(), snap.text.to_string());
    // Unclaimed again, a save writes the buffer.
    ed.release_saves(doc, owner);
    assert!(ed.save_text(doc).unwrap().unwrap().is_none());
}

/// A plugin's refusal fails the save, writing nothing, and so cancels a
/// `:wq` (the buffer is not marked saved).
#[test]
fn a_claimed_save_the_plugin_refuses_fails_and_keeps_the_editor_open() {
    let (mut ed, doc, _) = editor_with("cells\n", Some("a.ipynb"));
    typed(&mut ed, "x");
    let owner = ed.new_owner("wasm:jupyter").unwrap();
    ed.claim_saves(doc, owner, |_, _| Err("bad notebook".into())).unwrap();
    ed.command_line("wq");
    let path = saved_path(&mut ed);
    assert!(ed.begin_save(doc, &path).unwrap().is_err());
    assert!(!ed.should_quit());
    assert!(ed.document(doc).unwrap().is_modified());
    assert!(ed.message().contains("bad notebook"), "{}", ed.message());
}

/// Only the claiming owner releases its claim, and removing the owner
/// ends it; a closed document's claim goes with it.
#[test]
fn save_claims_end_with_their_owner_and_document() {
    let (mut ed, doc, _) = editor_with("abc", Some("a.ipynb"));
    let owner = ed.new_owner("wasm:jupyter").unwrap();
    let other = ed.new_owner("wasm:other").unwrap();
    ed.claim_saves(doc, owner, |_, _| Ok("{}".into())).unwrap();
    ed.release_saves(doc, other);
    assert!(ed.saves_claimed(doc), "another owner cannot release it");
    ed.remove_owner(owner);
    assert!(!ed.saves_claimed(doc));
    assert!(
        ed.claim_saves(doc, owner, |_, _| Ok("{}".into())).is_err(),
        "a removed owner claims nothing"
    );
    ed.claim_saves(doc, other, |_, _| Ok("{}".into())).unwrap();
    ed.close_document(doc).unwrap();
    assert!(!ed.saves_claimed(doc));
    assert!(ed.save_text(doc).is_none());
}
