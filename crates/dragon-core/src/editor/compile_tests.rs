//! Stage 11c-1 T3 and T4: `space x`, the `*compilation*` document,
//! recompile and stop, error lines and `] q` / `[ q` (DECISIONS 092, 093,
//! 094). The tests answer the editor's requests by hand: no process runs,
//! and every `RunUpdate` and loaded file is built here.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::test_keys::{covers, press};
use super::*;
use crate::file::{DiskState, LoadError, Loaded, SaveMethod, Saved};
use crate::run::{CompileJob, ERROR_SCAN_MAX, RunEnd, RunExit, RunId, RunUpdate};
use crate::syntax::LanguageInfo;
use crate::{LineCol, LineEnding};

/// An editor with Dragon's working directory `/work` and one view of `s`
/// at `path`, Rust registered (for the comment toggle).
fn editor_at(s: &str, path: Option<&str>) -> (Editor, ViewId) {
    let mut ed = Editor::new(80, 24);
    ed.register_language(
        LanguageInfo {
            name: "rust".into(),
            extensions: vec!["rs".into()],
            first_lines: vec![],
        },
        Owner::BUILTIN,
    )
    .unwrap();
    ed.set_working_dir(Some(PathBuf::from("/work")));
    let doc = ed.open(Text::from(s), path.map(PathBuf::from));
    let view = ed.open_view(doc).unwrap();
    (ed, view)
}

fn editor() -> (Editor, ViewId) {
    editor_at("fn main() {}\n", Some("/proj/main.rs"))
}

/// Types `s` key by key (into the prompt, when one is open).
fn typed(ed: &mut Editor, s: &str) {
    for c in s.chars() {
        ed.handle(&Event::Key(KeyEvent::plain(KeyCode::Char(c))));
    }
}

/// Runs a command line, as `:line` and Enter.
fn command(ed: &mut Editor, line: &str) {
    press(ed, ":");
    typed(ed, line);
    press(ed, "ret");
}

/// The run requests queued since the last call (other requests dropped).
fn runs(ed: &mut Editor) -> Vec<Request> {
    ed.take_requests()
        .into_iter()
        .filter(|r| matches!(r, Request::Compile(_) | Request::StopRun(_)))
        .collect()
}

/// The one compile queued since the last call.
fn one_compile(ed: &mut Editor) -> CompileJob {
    match runs(ed).as_slice() {
        [Request::Compile(job)] => job.clone(),
        other => panic!("expected one compile, got {other:?}"),
    }
}

/// `space x`, `command`, Enter: the compile it queued.
fn compile(ed: &mut Editor, command: &str) -> CompileJob {
    press(ed, "space x");
    typed(ed, command);
    press(ed, "ret");
    one_compile(ed)
}

fn output(ed: &Editor) -> String {
    let doc = ed.compilation_doc().expect("a compilation document");
    ed.document(doc).unwrap().text().to_string()
}

/// The view showing `*compilation*` on screen.
fn output_view(ed: &Editor) -> ViewId {
    let doc = ed.compilation_doc().expect("a compilation document");
    ed.tiles()
        .iter()
        .map(|&(v, _)| v)
        .find(|&v| ed.view(v).unwrap().doc() == doc)
        .expect("the output pane on screen")
}

fn text_of(ed: &Editor, v: ViewId) -> String {
    ed.view_document(v).unwrap().1.text().to_string()
}

fn update(id: RunId, text: &str) -> RunUpdate {
    RunUpdate {
        id,
        text: text.to_owned(),
        end: None,
    }
}

fn ended(id: RunId, text: &str, exit: RunExit, dropped: u64) -> RunUpdate {
    RunUpdate {
        id,
        text: text.to_owned(),
        end: Some(RunEnd {
            exit,
            elapsed: Duration::from_millis(1534),
            dropped,
        }),
    }
}

#[test]
fn space_x_prompts_and_requests_a_compile() {
    let (mut ed, v) = editor();
    press(&mut ed, "space x");
    let prompt = ed.prompt().expect("the compile prompt");
    assert_eq!(prompt.kind(), &PromptKind::Shell(ShellAction::Compile));
    assert_eq!(prompt.label(), "compile: ");
    assert_eq!(prompt.input(), "");
    typed(&mut ed, "make");
    press(&mut ed, "ret");
    let job = one_compile(&mut ed);
    assert_eq!(job.command, "make");
    assert_eq!(job.dir, PathBuf::from("/proj"));
    assert_eq!(ed.compile_running(), Some(job.id));
    // The output pane opens below; focus stays in the source pane.
    assert_eq!(ed.focus(), Some(v));
    assert_eq!(ed.tiles().len(), 2);
    let out = output_view(&ed);
    let rect = |view: ViewId| ed.tiles().iter().find(|t| t.0 == view).unwrap().1;
    assert!(rect(out).y > rect(v).y, "below the source pane");
    assert_eq!(rect(out).x, rect(v).x);
    let doc = ed.document(ed.compilation_doc().unwrap()).unwrap();
    assert_eq!(doc.name(), Some("*compilation*"));
    assert!(doc.is_read_only());
    assert_eq!(doc.path(), None);
    assert_eq!(output(&ed), "$ make  # in /proj\n");
    covers(&ed, &["normal space x"]);
}

#[test]
fn enter_on_an_empty_command_runs_nothing() {
    let (mut ed, _) = editor();
    press(&mut ed, "space x ret");
    assert!(runs(&mut ed).is_empty());
    assert!(ed.prompt().is_none());
    assert_eq!(ed.compilation_doc(), None);
}

#[test]
fn a_scratch_document_runs_in_the_working_dir() {
    let (mut ed, _) = editor_at("", None);
    assert_eq!(compile(&mut ed, "ls").dir, PathBuf::from("/work"));
    assert_eq!(output(&ed), "$ ls  # in /work\n");
    // The home directory is shown as `~`; the job keeps the full path.
    let (mut ed, _) = editor_at("", None);
    ed.set_home_dir(Some(PathBuf::from("/work")));
    assert_eq!(compile(&mut ed, "ls").dir, PathBuf::from("/work"));
    assert_eq!(output(&ed), "$ ls  # in ~\n");
    let (mut ed, _) = editor_at("", Some("/home/u/proj/a.rs"));
    ed.set_home_dir(Some(PathBuf::from("/home/u")));
    assert_eq!(compile(&mut ed, "ls").dir, PathBuf::from("/home/u/proj"));
    assert_eq!(output(&ed), "$ ls  # in ~/proj\n");
    // A path relative to the working directory runs under it.
    let (mut ed, _) = editor_at("", Some("src/a.rs"));
    assert_eq!(compile(&mut ed, "ls").dir, PathBuf::from("/work/src"));
    let (mut ed, _) = editor_at("", Some("a.rs"));
    assert_eq!(compile(&mut ed, "ls").dir, PathBuf::from("/work"));
}

#[test]
fn the_prompt_is_prefilled_with_the_last_command() {
    let (mut ed, _) = editor();
    let job = compile(&mut ed, "cargo build");
    ed.run_output(ended(job.id, "", RunExit::Code(0), 0));
    press(&mut ed, "space x");
    let prompt = ed.prompt().unwrap();
    assert_eq!(prompt.input(), "cargo build");
    assert_eq!(prompt.cursor(), "cargo build".len());
    // Edited and run: the next prompt offers the new command.
    press(&mut ed, "backspace backspace backspace backspace backspace");
    typed(&mut ed, "test");
    press(&mut ed, "ret");
    assert_eq!(one_compile(&mut ed).command, "cargo test");
}

#[test]
fn output_appends_and_the_finish_line_ends_it() {
    let cases = [
        (RunExit::Code(0), "finished in 1.5s"),
        (RunExit::Code(2), "exited with status 2 in 1.5s"),
        (RunExit::Stopped, "stopped in 1.5s"),
        (RunExit::Signal(9), "killed by signal 9 in 1.5s"),
        (
            RunExit::SpawnFailed("No such file or directory".into()),
            "could not start sh in /proj: No such file or directory",
        ),
    ];
    for (exit, finish) in cases {
        let (mut ed, _) = editor();
        let job = compile(&mut ed, "make");
        let fx = ed.run_output(update(job.id, "a.c:1: bad\npart"));
        assert!(fx.text, "the shown output changed");
        assert_eq!(output(&ed), "$ make  # in /proj\na.c:1: bad\npart");
        ed.run_output(update(job.id, "ial"));
        // Output that did not end with a newline gets one first.
        let fx = ed.run_output(ended(job.id, "", exit, 0));
        assert!(fx.message);
        assert_eq!(
            output(&ed),
            format!("$ make  # in /proj\na.c:1: bad\npartial\n{finish}\n")
        );
        assert_eq!(ed.message(), format!("make: {finish}"));
        assert_eq!(ed.compile_running(), None);
        // A finished run takes nothing more.
        ed.run_output(update(job.id, "late\n"));
        assert!(!output(&ed).contains("late"));
    }
    // Output that ended with a newline, and output cut at the cap.
    let (mut ed, _) = editor();
    let job = compile(&mut ed, "make");
    ed.run_output(update(job.id, "a\n"));
    ed.run_output(ended(job.id, "b\n", RunExit::Code(0), 42));
    assert_eq!(
        output(&ed),
        "$ make  # in /proj\na\nb\noutput cut at 16 MiB: 42 bytes not shown\nfinished in 1.5s\n"
    );
    assert_eq!(ed.message(), "make: finished in 1.5s");
}

#[test]
fn the_output_view_stays_where_it_is() {
    let (mut ed, v) = editor();
    let job = compile(&mut ed, "make");
    let out = output_view(&ed);
    let many: String = (0..100).map(|i| format!("line {i}\n")).collect();
    ed.run_output(update(job.id, &many));
    let view = ed.view(out).unwrap();
    assert_eq!(view.top(), 0);
    assert_eq!(ed.selection(out).unwrap().primary().start(), 0);
    // A cursor at the very end does not follow new output either.
    let end = ed.document(view.doc()).unwrap().text().byte_len();
    ed.set_selection(out, Selection::point(end)).unwrap();
    let top = ed.view(out).unwrap().top();
    assert!(top > 0, "scrolled to the end");
    ed.run_output(update(job.id, &many));
    assert_eq!(ed.selection(out).unwrap().primary().head(), end);
    assert_eq!(ed.view(out).unwrap().top(), top);
    assert_eq!(ed.focus(), Some(v));
}

#[test]
fn running_again_replaces_the_output() {
    let (mut ed, v) = editor();
    let first = compile(&mut ed, "make");
    let many: String = (0..100).map(|i| format!("line {i}\n")).collect();
    ed.run_output(ended(first.id, &many, RunExit::Code(1), 0));
    let out = output_view(&ed);
    let end = output(&ed).len();
    ed.set_selection(out, Selection::point(end)).unwrap();
    assert!(ed.view(out).unwrap().top() > 0);
    // The prompt offers `make` again.
    press(&mut ed, "space x ret");
    let second = one_compile(&mut ed);
    assert_ne!(second.id, first.id);
    assert_eq!(second.command, "make");
    assert_eq!(output(&ed), "$ make  # in /proj\n");
    // The pane starts at the top again.
    assert_eq!(ed.view(out).unwrap().top(), 0);
    assert_eq!(ed.selection(out).unwrap().primary().start(), 0);
    ed.run_output(update(second.id, "two\n"));
    assert_eq!(output(&ed), "$ make  # in /proj\ntwo\n");
    let doc = ed.document(ed.compilation_doc().unwrap()).unwrap();
    assert_eq!(doc.history().len(), 1);
    assert!(!doc.is_modified());
    // The same pane shows it; no second pane.
    assert_eq!(output_view(&ed), out);
    assert_eq!(ed.tiles().len(), 2);
    assert_eq!(ed.focus(), Some(v));
}

#[test]
fn the_stop_first_question_both_ways() {
    let (mut ed, _) = editor();
    let old = compile(&mut ed, "make");
    ed.run_output(update(old.id, "working\n"));
    let before = output(&ed);
    press(&mut ed, "space x ret");
    let prompt = ed.prompt().expect("the question");
    assert!(prompt.kind().is_question());
    assert_eq!(prompt.label(), "a command is running; stop it? (y/n) ");
    // No: the old run goes on.
    press(&mut ed, "n");
    assert!(ed.prompt().is_none());
    assert!(runs(&mut ed).is_empty());
    assert_eq!(ed.compile_running(), Some(old.id));
    assert_eq!(output(&ed), before);
    // Yes: stopped, then the new run.
    press(&mut ed, "space x ret y");
    let new = match runs(&mut ed).as_slice() {
        [Request::StopRun(stopped), Request::Compile(job)] => {
            assert_eq!(*stopped, old.id);
            job.clone()
        }
        other => panic!("expected a stop then a compile, got {other:?}"),
    };
    assert_ne!(new.id, old.id);
    assert_eq!(new.command, "make");
    assert_eq!(ed.compile_running(), Some(new.id));
    assert_eq!(output(&ed), "$ make  # in /proj\n");
    // A late update of the old run changes nothing.
    let fx = ed.run_output(ended(old.id, "late\n", RunExit::Stopped, 0));
    assert_eq!(fx, Effects::default());
    assert_eq!(output(&ed), "$ make  # in /proj\n");
    assert_eq!(ed.compile_running(), Some(new.id));
}

#[test]
fn recompile_reruns_without_a_prompt() {
    let (mut ed, v) = editor();
    command(&mut ed, "recompile");
    assert_eq!(ed.message(), "no command to run again");
    assert!(runs(&mut ed).is_empty());
    let first = compile(&mut ed, "make all");
    ed.run_output(ended(first.id, "", RunExit::Code(0), 0));
    // `R` in the output pane.
    let out = output_view(&ed);
    ed.set_focus(out).unwrap();
    press(&mut ed, "R");
    assert!(ed.prompt().is_none());
    let again = one_compile(&mut ed);
    assert_eq!(
        (again.command.as_str(), again.dir.as_path()),
        ("make all", first.dir.as_path())
    );
    assert_ne!(again.id, first.id);
    ed.run_output(ended(again.id, "", RunExit::Code(0), 0));
    // `:recompile` from a document elsewhere: the last run's directory.
    ed.set_focus(v).unwrap();
    let other = ed.open(Text::from("x"), Some(PathBuf::from("/elsewhere/b.rs")));
    ed.open_view(other).unwrap();
    command(&mut ed, "recompile");
    let third = one_compile(&mut ed);
    assert_eq!(third.command, "make all");
    assert_eq!(third.dir, PathBuf::from("/proj"));
    // While it runs, recompiling asks first.
    press(&mut ed, "space w w");
    assert_eq!(ed.focus(), Some(output_view(&ed)));
    press(&mut ed, "R");
    assert!(ed.prompt().is_some_and(|p| p.kind().is_question()));
}

#[test]
fn picker_in_compilation_owns_c_c() {
    let (mut ed, _) = editor();
    let job = compile(&mut ed, "make");
    ed.set_focus(output_view(&ed)).unwrap();
    press(&mut ed, "space b");
    assert!(ed.picker().is_some());
    press(&mut ed, "C-c");
    assert!(ed.picker().is_none());
    assert!(runs(&mut ed).is_empty());
    assert_eq!(ed.compile_running(), Some(job.id));
}

#[test]
fn c_c_in_the_output_pane_stops_and_elsewhere_toggles_comments() {
    let (mut ed, v) = editor();
    let job = compile(&mut ed, "make");
    let out = output_view(&ed);
    ed.set_focus(out).unwrap();
    press(&mut ed, "C-c");
    assert_eq!(runs(&mut ed), [Request::StopRun(job.id)]);
    assert_eq!(output(&ed), "$ make  # in /proj\n");
    // `:compile-stop` too.
    command(&mut ed, "compile-stop");
    assert_eq!(runs(&mut ed), [Request::StopRun(job.id)]);
    ed.run_output(ended(job.id, "", RunExit::Stopped, 0));
    press(&mut ed, "C-c");
    assert_eq!(ed.message(), "no command is running");
    assert!(runs(&mut ed).is_empty());
    // In the source pane `C-c` toggles comments, as before.
    let job = compile(&mut ed, "make");
    ed.set_focus(v).unwrap();
    press(&mut ed, "C-c");
    assert_eq!(text_of(&ed, v), "// fn main() {}\n");
    assert!(runs(&mut ed).is_empty());
    assert_eq!(ed.compile_running(), Some(job.id));
}

#[test]
fn ret_in_the_output_pane_looks_for_an_error() {
    let (mut ed, _) = editor();
    let job = compile(&mut ed, "make");
    ed.run_output(update(job.id, "plain\n"));
    let out = output_view(&ed);
    ed.set_focus(out).unwrap();
    press(&mut ed, "ret");
    assert_eq!(ed.message(), "no error on this line");
    assert!(ed.jump_labels().is_none(), "not goto-word's labels");
    assert_eq!(ed.focus(), Some(out));
}

#[test]
fn the_output_document_is_read_only() {
    let (mut ed, _) = editor();
    let job = compile(&mut ed, "make");
    ed.run_output(update(job.id, "abc\n"));
    let out = output_view(&ed);
    ed.set_focus(out).unwrap();
    let before = output(&ed);
    press(&mut ed, "i x esc");
    assert_eq!(output(&ed), before);
    assert_eq!(ed.message(), "*compilation* is read-only");
    press(&mut ed, "d");
    assert_eq!(output(&ed), before);
    assert_eq!(ed.message(), "*compilation* is read-only");
    press(&mut ed, "u");
    assert_eq!(ed.message(), "*compilation* is read-only");
    // A paste is refused the same way.
    ed.handle(&Event::Paste { text: "y".into() });
    assert_eq!(output(&ed), before);
    assert_eq!(ed.message(), "*compilation* is read-only");
}

#[test]
fn review_a_multiline_paste_into_a_shell_prompt_is_refused() {
    // The owner's reproducer: two lines pasted into `compile: ` became
    // `printf oneprintf two`, the line break dropped as in a path.
    for keys in ["space x", "|", "!"] {
        let (mut ed, _) = editor();
        press(&mut ed, keys);
        ed.handle(&Event::Paste {
            text: "printf one\r\nprintf two\n".into(),
        });
        assert_eq!(ed.prompt().unwrap().input(), "", "{keys}");
        assert_eq!(
            ed.message(),
            "a shell command is one line; the paste has 2, nothing pasted",
            "{keys}"
        );
        // One final line break, as a copied line has, is dropped.
        ed.handle(&Event::Paste {
            text: "printf one\n".into(),
        });
        assert_eq!(ed.prompt().unwrap().input(), "printf one", "{keys}");
    }
}

#[test]
fn review_saving_the_output_exports_it() {
    // The owner's reproducer: the output saved to a file, a recompile,
    // then the file reopened showed the new output (read-only, not
    // modified) instead of the log on disk. A save of the output writes
    // the file and leaves the live document without a path.
    let (mut ed, _) = editor();
    let job = compile(&mut ed, "make");
    ed.run_output(ended(job.id, "old\n", RunExit::Code(0), 0));
    let out = output_view(&ed);
    ed.set_focus(out).unwrap();
    command(&mut ed, "w /tmp/log");
    let doc = ed.compilation_doc().unwrap();
    let path = PathBuf::from("/tmp/log");
    let saved = Saved {
        target: path.clone(),
        method: SaveMethod::Atomic,
        disk: DiskState {
            size: 4,
            modified: None,
            hash: 7,
        },
        dir_synced: true,
    };
    ed.saved(doc, path.clone(), Ok(saved));
    assert_eq!(ed.document(doc).unwrap().path(), None, "no path attached");
    assert!(
        ed.message().starts_with("wrote /tmp/log"),
        "{}",
        ed.message()
    );
    command(&mut ed, "o /tmp/log");
    ed.take_requests();
    ed.opened(path.clone(), Ok(loaded("old\n")));
    let (view, shown) = ed.view_document(ed.focus().unwrap()).unwrap();
    assert_ne!(view.doc, doc, "the file, not the live output");
    assert_eq!(shown.text().to_string(), "old\n");
}

#[test]
fn closing_the_output_pane_keeps_the_run() {
    let (mut ed, v) = editor();
    let job = compile(&mut ed, "make");
    let out = output_view(&ed);
    ed.set_focus(out).unwrap();
    press(&mut ed, "space w q");
    assert!(ed.view(out).is_none());
    assert_eq!(ed.tiles().len(), 1);
    assert_eq!(ed.focus(), Some(v));
    let doc = ed.compilation_doc().expect("kept, hidden");
    assert_eq!(ed.document(doc).unwrap().views().count(), 0);
    assert_eq!(ed.compile_running(), Some(job.id));
    // Output still arrives, with nothing on screen to redraw.
    let fx = ed.run_output(update(job.id, "more\n"));
    assert!(!fx.text);
    assert_eq!(output(&ed), "$ make  # in /proj\nmore\n");
    // `space x` shows it again in a new split, after the question.
    press(&mut ed, "space x ret y");
    let new = match runs(&mut ed).as_slice() {
        [Request::StopRun(old), Request::Compile(new)] if *old == job.id => new.clone(),
        other => panic!("expected a stop then a compile, got {other:?}"),
    };
    assert_eq!(ed.compilation_doc(), Some(doc), "the same document");
    assert_eq!(ed.tiles().len(), 2);
    output_view(&ed);
    assert_eq!(ed.focus(), Some(v));
    // Quitting does not ask about `*compilation*`, running or not.
    ed.run_output(update(new.id, "x\n"));
    command(&mut ed, "quit");
    assert!(ed.prompt().is_none());
    assert!(ed.should_quit());
}

#[test]
fn closing_the_last_view_on_the_output_quits() {
    let (mut ed, v) = editor();
    compile(&mut ed, "make");
    press(&mut ed, "space w q");
    assert_eq!(ed.focus(), Some(output_view(&ed)));
    assert!(ed.view(v).is_none());
    press(&mut ed, "space w q");
    assert!(ed.should_quit());
}

#[test]
fn shell_commands_are_refused_in_a_macro() {
    let (mut ed, _) = editor();
    ed.write_register('@', vec!["<space>xmake<ret>".into()])
        .unwrap();
    press(&mut ed, "q");
    assert_eq!(ed.message(), "shell commands do not run in macros");
    assert!(runs(&mut ed).is_empty());
    assert_eq!(ed.compilation_doc(), None);
    // Recompiling is refused too.
    let job = compile(&mut ed, "make");
    ed.run_output(ended(job.id, "", RunExit::Code(0), 0));
    ed.write_register('@', vec![":recompile<ret>".into()])
        .unwrap();
    press(&mut ed, "q");
    assert_eq!(ed.message(), "shell commands do not run in macros");
    assert!(runs(&mut ed).is_empty());
}

#[test]
fn filter_results_are_ignored_until_filters_exist() {
    let (mut ed, v) = editor();
    let fx = ed.filter_done(crate::run::FilterDone {
        id: RunId(1),
        result: Ok(crate::run::FilterOutput::Texts(vec!["x".into()])),
    });
    assert_eq!(fx, Effects::default());
    assert_eq!(text_of(&ed, v), "fn main() {}\n");
}

// ---- Task 4: error lines, `ret`, `] q` and `[ q` ----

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

/// The opens queued since the last call (other requests dropped).
fn tagged_opens(ed: &mut Editor) -> Vec<(PathBuf, OpenTarget)> {
    ed.take_requests()
        .into_iter()
        .filter_map(|r| match r {
            Request::Open { path, target } => Some((path, target)),
            _ => None,
        })
        .collect()
}

/// The opens queued, without their visit tags (an untagged load is
/// never dropped; `review_a_late_load_for_an_older_run_or_visit_is_dropped`
/// checks the tags).
fn opens(ed: &mut Editor) -> Vec<(PathBuf, OpenTarget)> {
    let mut opens = tagged_opens(ed);
    for (_, target) in &mut opens {
        assert!(target.visit.is_some(), "an error's open is tagged");
        target.visit = None;
    }
    opens
}

/// The output's error markers: each one's text and decoration scope, in
/// order.
fn error_marks(ed: &Editor) -> Vec<(String, String)> {
    let doc = ed.document(ed.compilation_doc().unwrap()).unwrap();
    let ns = ed.namespace("compile").expect("the compile namespace");
    let mut out = Vec::new();
    doc.markers().for_each_in(0..=doc.text().byte_len(), |m| {
        if m.namespace == ns {
            let text = doc.text().slice(m.start..m.end).unwrap().to_string();
            let scope = m.decoration.and_then(|s| ed.scope_name(s)).unwrap_or("-");
            out.push((text, scope.to_owned()));
        }
    });
    out
}

/// The output lines carrying `ui.compile.current`.
fn current_marks(ed: &Editor) -> Vec<String> {
    error_marks(ed)
        .into_iter()
        .filter(|(_, scope)| scope == "ui.compile.current")
        .map(|(text, _)| text)
        .collect()
}

/// The output line `v`'s cursor is on (0: the command line).
fn cursor_line(ed: &Editor, v: ViewId) -> usize {
    let (_, doc) = ed.view_document(v).unwrap();
    let at = ed.cursor_position(v).unwrap();
    assert_eq!(
        doc.text()
            .line_start(doc.text().line_of_offset(at).unwrap())
            .unwrap(),
        at
    );
    doc.text().line_of_offset(at).unwrap()
}

fn path_of(ed: &Editor, v: ViewId) -> Option<PathBuf> {
    ed.view_document(v).unwrap().1.path().map(PathBuf::from)
}

fn target(origin: ViewId, line: u32, col: Option<u32>) -> OpenTarget {
    OpenTarget {
        origin: Some(origin),
        place: Place::Focused,
        at: Some(LineCol { line, col }),
        visit: None,
    }
}

/// Whether a document of `path` is open.
fn is_open(ed: &Editor, path: &Path) -> bool {
    ed.documents.iter().any(|(_, d)| d.path() == Some(path))
}

#[test]
fn review_a_late_load_for_an_older_run_or_visit_is_dropped() {
    // The owner's reproducer: an error's file was still loading when a
    // new run started; the late load still put that file in the source
    // pane. A newer visit supersedes it the same way.
    let (mut ed, v) = editor();
    let job = compile(&mut ed, "make");
    ed.run_output(ended(
        job.id,
        "a.c:3: one\nb.c:1: two\n",
        RunExit::Code(2),
        0,
    ));
    let a = PathBuf::from("/proj/a.c");
    press(&mut ed, "] q");
    let [(path, old)]: [(PathBuf, OpenTarget); 1] = tagged_opens(&mut ed)
        .try_into()
        .unwrap_or_else(|o: Vec<_>| panic!("one open: {o:?}"));
    assert_eq!(path, a);
    let job = compile(&mut ed, "make");
    ed.opened_at(a.clone(), old, Ok(loaded("l1\nl2\nl3\n")));
    assert_eq!(path_of(&ed, v), Some(PathBuf::from("/proj/main.rs")));
    assert!(!is_open(&ed, &a), "the old load is dropped");

    // `] q` twice before the first load comes back: only the second shows.
    ed.run_output(ended(
        job.id,
        "a.c:3: one\nb.c:1: two\n",
        RunExit::Code(2),
        0,
    ));
    press(&mut ed, "] q");
    press(&mut ed, "] q");
    let [(_, first), (b, second)]: [(PathBuf, OpenTarget); 2] = tagged_opens(&mut ed)
        .try_into()
        .unwrap_or_else(|o: Vec<_>| panic!("two opens: {o:?}"));
    ed.opened_at(a.clone(), first, Ok(loaded("l1\nl2\nl3\n")));
    assert!(!is_open(&ed, &a), "the first load is dropped");
    ed.opened_at(b.clone(), second, Ok(loaded("bb\n")));
    assert_eq!(path_of(&ed, ed.focus().unwrap()), Some(b));
}

#[test]
fn consecutive_errors_share_one_path() {
    // A flood naming one file line after line keeps one copy of its path.
    let (mut ed, _) = editor();
    let job = compile(&mut ed, "make");
    ed.run_output(update(job.id, "a.c:1: x\na.c:2: y\n"));
    ed.run_output(update(job.id, "a.c:3: z\nb.c:1: w\n"));
    let c = ed.compilation.as_ref().unwrap();
    let paths: Vec<&Path> = c.error_paths().collect();
    assert_eq!(
        paths,
        ["/proj/a.c", "/proj/a.c", "/proj/a.c", "/proj/b.c"].map(Path::new)
    );
    let at = |p: &Path| p.as_os_str().as_encoded_bytes().as_ptr();
    assert_eq!(at(paths[0]), at(paths[1]), "one allocation within a take");
    assert_eq!(at(paths[1]), at(paths[2]), "one allocation across takes");
}

#[test]
fn review_alternating_errors_share_their_paths() {
    // The owner's reproducer: two files named in turn made a copy of the
    // (long) joined path for every error, 74 MiB against 11 MiB for one.
    let (mut ed, _) = editor();
    let job = compile(&mut ed, "make");
    ed.run_output(update(job.id, "a.c:1: x\nb.c:1: y\na.c:2: z\nb.c:2: w\n"));
    let c = ed.compilation.as_ref().unwrap();
    let paths: Vec<&Path> = c.error_paths().collect();
    let at = |p: &Path| p.as_os_str().as_encoded_bytes().as_ptr();
    assert_eq!(at(paths[0]), at(paths[2]), "a.c, one allocation");
    assert_eq!(at(paths[1]), at(paths[3]), "b.c, one allocation");
}

#[test]
fn each_format_is_found_and_styled() {
    let (mut ed, _) = editor();
    let job = compile(&mut ed, "make");
    let fx = ed.run_output(update(
        job.id,
        "src/a.c:3:5: error: expected ';'\n\
         notes.txt:12:a matching line\n\
         error[E0425]: cannot find value `x`\n\
         \x20 --> src/main.rs:2:9\n\
         \x20 File \"tool.py\", line 4, in <module>\n\
         make: *** [all] Error 1\n",
    ));
    assert!(fx.markers);
    let error = |s: &str| (s.to_owned(), "ui.compile.error".to_owned());
    assert_eq!(
        error_marks(&ed),
        [
            error("src/a.c:3:5: error: expected ';'"),
            error("notes.txt:12:a matching line"),
            error("  --> src/main.rs:2:9"),
            error("  File \"tool.py\", line 4, in <module>"),
        ]
    );
    // A CRLF line's marker stops before its line break; the finish line
    // and the command line are never parsed.
    ed.run_output(ended(job.id, "b.c:1: x\r\n", RunExit::Code(2), 0));
    assert_eq!(error_marks(&ed).len(), 5);
    assert_eq!(error_marks(&ed)[4], error("b.c:1: x"));
    // The theme's defaults: underlined, the current error bold too.
    use crate::theme::{Attributes, Style};
    let style = |attributes| Style {
        attributes,
        ..Style::default()
    };
    let scope = ed.scope("ui.compile.error");
    assert_eq!(ed.scope_style(scope), style(Attributes::UNDERLINE));
    let scope = ed.scope("ui.compile.current");
    assert_eq!(
        ed.scope_style(scope),
        style(Attributes::BOLD | Attributes::UNDERLINE)
    );
    // A new run drops the old run's markers.
    press(&mut ed, "space x ret");
    one_compile(&mut ed);
    assert!(error_marks(&ed).is_empty());
}

#[test]
fn an_error_line_split_across_takes_is_found_once() {
    let (mut ed, v) = editor();
    let job = compile(&mut ed, "make");
    for piece in ["pla", "in\na.c:1", "2:3: bad", " news\nb.c", ":4: tail"] {
        ed.run_output(update(job.id, piece));
    }
    // `a.c:1` alone was never taken for a place.
    assert_eq!(
        error_marks(&ed),
        [(
            "a.c:12:3: bad news".to_owned(),
            "ui.compile.error".to_owned()
        )]
    );
    // The run's end closes the open line, which is parsed then.
    ed.run_output(ended(job.id, "", RunExit::Code(1), 0));
    assert_eq!(error_marks(&ed).len(), 2);
    assert_eq!(error_marks(&ed)[1].0, "b.c:4: tail");
    press(&mut ed, "] q");
    assert_eq!(
        opens(&mut ed),
        [(PathBuf::from("/proj/a.c"), target(v, 12, Some(3)))]
    );
    // A line longer than the scan: its place is found once, at the start;
    // one past the scan is not.
    let (mut ed, _) = editor();
    let job = compile(&mut ed, "make");
    let long = "x".repeat(ERROR_SCAN_MAX);
    ed.run_output(update(job.id, "c.c:5: "));
    ed.run_output(update(job.id, &long));
    ed.run_output(update(job.id, &format!("{long}\n")));
    ed.run_output(update(job.id, &" ".repeat(ERROR_SCAN_MAX)));
    ed.run_output(update(job.id, "--> d.rs:1:1\n"));
    let marks = error_marks(&ed);
    assert_eq!(marks.len(), 1);
    assert!(marks[0].0.starts_with("c.c:5: x"));
    assert_eq!(marks[0].0.len(), 7 + 2 * ERROR_SCAN_MAX);
}

#[test]
fn next_and_previous_error_across_files() {
    let (mut ed, v) = editor();
    let job = compile(&mut ed, "make");
    ed.run_output(update(
        job.id,
        "a.c:3:5: error: one\nmake: a plain line\nb.c:1:2: warning: two\na.c:7: note: three\n",
    ));
    let out = output_view(&ed);
    let (a, b) = (PathBuf::from("/proj/a.c"), PathBuf::from("/proj/b.c"));
    let a_text = "l1\nl2\nabcdefgh\nl4\nl5\nl6\nseven\n";
    // `] q` in the source pane: a.c is loaded into that pane.
    press(&mut ed, "] q");
    assert_eq!(opens(&mut ed), [(a.clone(), target(v, 3, Some(5)))]);
    assert_eq!(ed.focus(), Some(v));
    assert_eq!(cursor_line(&ed, out), 1);
    assert_eq!(current_marks(&ed), ["a.c:3:5: error: one"]);
    ed.opened_at(a.clone(), target(v, 3, Some(5)), Ok(loaded(a_text)));
    let va = ed.focus().unwrap();
    assert_eq!(path_of(&ed, va), Some(a.clone()));
    assert!(ed.tiles().iter().any(|t| t.0 == va));
    assert!(
        ed.tiles().iter().any(|t| t.0 == out),
        "the output pane stays"
    );
    assert_eq!(ed.cursor_position(va), Some(6 + 4), "line 3, column 5");
    // `] q`: b.c, from the a.c pane.
    press(&mut ed, "] q");
    assert_eq!(opens(&mut ed), [(b.clone(), target(va, 1, Some(2)))]);
    assert_eq!(cursor_line(&ed, out), 3);
    assert_eq!(current_marks(&ed), ["b.c:1:2: warning: two"]);
    ed.opened_at(b.clone(), target(va, 1, Some(2)), Ok(loaded("bb\n")));
    let vb = ed.focus().unwrap();
    assert_eq!(path_of(&ed, vb), Some(b.clone()));
    assert_eq!(ed.cursor_position(vb), Some(1));
    // `] q`: a.c again, open already: no request, the pane shows it.
    press(&mut ed, "] q");
    assert!(opens(&mut ed).is_empty());
    assert_eq!(ed.focus(), Some(va));
    assert_eq!(ed.cursor_position(va), Some(a_text.find("seven").unwrap()));
    assert_eq!(cursor_line(&ed, out), 4);
    assert_eq!(current_marks(&ed), ["a.c:7: note: three"]);
    assert_eq!(error_marks(&ed).len(), 3);
    // Past the last error nothing moves.
    press(&mut ed, "] q");
    assert_eq!(ed.message(), "no more errors");
    assert!(opens(&mut ed).is_empty());
    assert_eq!(ed.focus(), Some(va));
    assert_eq!(cursor_line(&ed, out), 4);
    assert_eq!(current_marks(&ed), ["a.c:7: note: three"]);
    // `[ q` back, in select mode too.
    press(&mut ed, "v [ q");
    assert!(opens(&mut ed).is_empty());
    assert_eq!(ed.focus(), Some(vb));
    assert_eq!(cursor_line(&ed, out), 3);
    press(&mut ed, "[ q");
    assert_eq!(ed.focus(), Some(va));
    assert_eq!(ed.cursor_position(va), Some(6 + 4));
    assert_eq!(current_marks(&ed), ["a.c:3:5: error: one"]);
    press(&mut ed, "[ q");
    assert_eq!(ed.message(), "no earlier errors");
    assert_eq!(ed.focus(), Some(va));
    assert_eq!(cursor_line(&ed, out), 1);
    press(&mut ed, "esc v ] q");
    assert_eq!(ed.focus(), Some(vb));
    assert!(opens(&mut ed).is_empty());
    // With no compilation.
    let (mut fresh, _) = editor();
    press(&mut fresh, "] q");
    assert_eq!(fresh.message(), "no compilation output");
    press(&mut fresh, "[ q");
    assert_eq!(fresh.message(), "no compilation output");
    covers(
        &ed,
        &["normal ] q", "normal [ q", "select ] q", "select [ q"],
    );
}

#[test]
fn next_error_from_the_output_pane_opens_in_the_source_pane() {
    let (mut ed, v) = editor();
    let job = compile(&mut ed, "make");
    ed.run_output(update(job.id, "a.c:1: one\nb.c:2: two\nc.c:3: three\n"));
    let out = output_view(&ed);
    ed.set_focus(out).unwrap();
    // Focus moves to the source pane, where the file opens.
    press(&mut ed, "] q");
    let a = PathBuf::from("/proj/a.c");
    assert_eq!(opens(&mut ed), [(a.clone(), target(v, 1, None))]);
    assert_eq!(ed.focus(), Some(v));
    // The user goes back to the output pane while it loads: the file
    // still opens in the source pane.
    ed.set_focus(out).unwrap();
    ed.opened_at(a.clone(), target(v, 1, None), Ok(loaded("A\n")));
    let va = ed.focus().unwrap();
    assert_eq!(path_of(&ed, va), Some(a));
    assert_eq!(ed.tiles().len(), 2);
    assert_eq!(output_view(&ed), out);
    // From the output pane again: the source pane is the a.c pane.
    ed.set_focus(out).unwrap();
    press(&mut ed, "] q");
    assert_eq!(
        opens(&mut ed),
        [(PathBuf::from("/proj/b.c"), target(va, 2, None))]
    );
    assert_eq!(ed.focus(), Some(va));
    // The output pane alone: the file opens in a split above it.
    press(&mut ed, "space w q");
    assert_eq!(ed.tiles().len(), 1);
    assert_eq!(ed.focus(), Some(out));
    press(&mut ed, "] q");
    let c = PathBuf::from("/proj/c.c");
    let above = OpenTarget {
        origin: Some(out),
        place: Place::Above,
        at: Some(LineCol { line: 3, col: None }),
        visit: None,
    };
    assert_eq!(opens(&mut ed), [(c.clone(), above)]);
    ed.opened_at(c.clone(), above, Ok(loaded("1\n2\nthree\n")));
    let vc = ed.focus().unwrap();
    assert_eq!(path_of(&ed, vc), Some(c));
    assert_eq!(ed.tiles().len(), 2);
    let rect = |view: ViewId| ed.tiles().iter().find(|t| t.0 == view).unwrap().1;
    assert!(rect(vc).y < rect(out).y, "above the output pane");
    assert_eq!(rect(vc).x, rect(out).x);
    assert_eq!(ed.cursor_position(vc), Some(4));
    // The output pane closed: `] q` shows it again, below the source pane.
    press(&mut ed, "[ q [ q");
    opens(&mut ed);
    let out = output_view(&ed);
    ed.set_focus(out).unwrap();
    press(&mut ed, "space w q");
    assert!(
        ed.tiles()
            .iter()
            .all(|t| ed.view(t.0).unwrap().doc() != ed.compilation_doc().unwrap())
    );
    let source = ed.focus().unwrap();
    press(&mut ed, "] q");
    let out = output_view(&ed);
    assert!(rect_in(&ed, out).y > rect_in(&ed, source).y);
    assert_eq!(cursor_line(&ed, out), 2);
    assert_eq!(ed.focus(), Some(source));
}

fn rect_in(ed: &Editor, view: ViewId) -> Rect {
    ed.tiles().iter().find(|t| t.0 == view).unwrap().1
}

#[test]
fn ret_on_an_error_line_opens_it() {
    let (mut ed, v) = editor();
    let job = compile(&mut ed, "make");
    ed.run_output(update(job.id, "plain\na.c:2:3: bad\nb.c:4: worse\n"));
    let out = output_view(&ed);
    ed.set_focus(out).unwrap();
    let text = output(&ed);
    // On a plain line, and on the command line.
    for line in ["plain", "$ make"] {
        let at = text.find(line).unwrap();
        ed.set_selection(out, Selection::point(at)).unwrap();
        press(&mut ed, "ret");
        assert_eq!(ed.message(), "no error on this line");
        assert!(opens(&mut ed).is_empty());
        assert_eq!(ed.focus(), Some(out));
        assert!(current_marks(&ed).is_empty());
    }
    // Anywhere on an error line.
    let at = text.find("bad").unwrap();
    ed.set_selection(out, Selection::point(at)).unwrap();
    press(&mut ed, "ret");
    assert_eq!(
        opens(&mut ed),
        [(PathBuf::from("/proj/a.c"), target(v, 2, Some(3)))]
    );
    assert_eq!(ed.focus(), Some(v));
    assert_eq!(current_marks(&ed), ["a.c:2:3: bad"]);
    assert_eq!(cursor_line(&ed, out), 2);
    // `] q` goes on from there.
    press(&mut ed, "] q");
    assert_eq!(
        opens(&mut ed),
        [(PathBuf::from("/proj/b.c"), target(v, 4, None))]
    );
}

#[test]
fn review_a_column_cut_by_the_scan_cap_is_not_read() {
    // The same through the output's line buffer, which keeps only the
    // cap's worth of a long line: the column `42` is cut, so it is left
    // out rather than read as 4.
    let (mut ed, _) = editor();
    let job = compile(&mut ed, "make");
    let head = "a.c:1:4";
    let path = "d".repeat(ERROR_SCAN_MAX - head.len());
    assert_eq!(path.len() + head.len(), ERROR_SCAN_MAX);
    ed.run_output(update(job.id, &format!("{path}{head}")));
    ed.run_output(update(job.id, "2: error\n"));
    press(&mut ed, "] q");
    let opened = opens(&mut ed);
    assert_eq!(opened.len(), 1);
    assert_eq!(opened[0].1.at, Some(LineCol { line: 1, col: None }));
}

#[test]
fn review_a_newline_in_the_run_dir_keeps_error_lines_in_place() {
    // The owner's reproducer: the header names a directory with a
    // newline, so it is two lines; the marker landed on the header and
    // `ret` on the error said "no error on this line".
    let (mut ed, v) = editor_at("x\n", Some("/pro\nj/main.rs"));
    let job = compile(&mut ed, "make");
    ed.run_output(update(job.id, "a.c:2:3: bad\n"));
    assert_eq!(
        error_marks(&ed),
        [("a.c:2:3: bad".to_owned(), "ui.compile.error".to_owned())]
    );
    let out = output_view(&ed);
    ed.set_focus(out).unwrap();
    let at = output(&ed).find("bad").unwrap();
    ed.set_selection(out, Selection::point(at)).unwrap();
    press(&mut ed, "ret");
    assert_eq!(
        opens(&mut ed),
        [(PathBuf::from("/pro\nj/a.c"), target(v, 2, Some(3)))]
    );
}

#[test]
fn review_a_line_cut_by_the_output_cap_is_not_an_error() {
    // The owner's reproducer: the kept output ended in `x.c:1` and the
    // rest was cut, so the place may have gone on (`x.c:12`). The end
    // still closes the line, but does not parse it.
    let (mut ed, _) = editor();
    let job = compile(&mut ed, "make");
    ed.run_output(ended(job.id, "x.c:1", RunExit::Code(0), 5));
    assert!(output(&ed).contains("x.c:1\noutput cut at 16 MiB"));
    assert!(error_marks(&ed).is_empty());
    press(&mut ed, "] q");
    assert!(opens(&mut ed).is_empty());
}

#[test]
fn review_a_line_number_cut_from_its_letter_is_not_read() {
    // The same through the output's line buffer: `file.c:7` fills the
    // cap and `x` comes in the next take.
    let (mut ed, _) = editor();
    let job = compile(&mut ed, "make");
    let head = "file.c:7";
    ed.run_output(update(
        job.id,
        &format!("{}{head}", "d".repeat(ERROR_SCAN_MAX - head.len())),
    ));
    ed.run_output(update(job.id, "x: error\n"));
    assert!(error_marks(&ed).is_empty());
}

#[test]
fn error_places_are_resolved_and_clamped() {
    // The run directory is not Dragon's working directory (`/work`).
    let (mut ed, v) = editor();
    let job = compile(&mut ed, "make");
    ed.run_output(update(
        job.id,
        "./a.c:999:999: past the end\n\
         /abs/b.c:2:3: absolute\n\
         a.c:2:999: past the line\n\
         e.c:2:5: an empty line\n\
         /abs/b.c:2:999: again\n\
         gone.c:1: missing\n",
    ));
    let a = PathBuf::from("/proj/a.c");
    press(&mut ed, "] q");
    assert_eq!(opens(&mut ed), [(a.clone(), target(v, 999, Some(999)))]);
    // Line 999 is the last line (not the empty one after the last line
    // break), column 999 its last character.
    ed.opened_at(
        a.clone(),
        target(v, 999, Some(999)),
        Ok(loaded("one\ntwo\nthree\n")),
    );
    let va = ed.focus().unwrap();
    assert_eq!(ed.cursor_position(va), Some(12));
    // An absolute path stays; columns count characters.
    press(&mut ed, "] q");
    let b = PathBuf::from("/abs/b.c");
    assert_eq!(opens(&mut ed), [(b.clone(), target(va, 2, Some(3)))]);
    ed.opened_at(b.clone(), target(va, 2, Some(3)), Ok(loaded("x\naé€z\n")));
    let vb = ed.focus().unwrap();
    assert_eq!(ed.cursor_position(vb), Some(5), "on the euro sign");
    // Open already: the same clamping.
    press(&mut ed, "] q");
    assert!(opens(&mut ed).is_empty());
    assert_eq!(ed.focus(), Some(va));
    assert_eq!(ed.cursor_position(va), Some(6), "the last character of two");
    // An empty line: its start.
    press(&mut ed, "] q");
    let e = PathBuf::from("/proj/e.c");
    assert_eq!(opens(&mut ed), [(e.clone(), target(va, 2, Some(5)))]);
    ed.opened_at(e, target(va, 2, Some(5)), Ok(loaded("x\n\ny\n")));
    let ve = ed.focus().unwrap();
    assert_eq!(ed.cursor_position(ve), Some(2));
    press(&mut ed, "] q");
    assert!(opens(&mut ed).is_empty());
    assert_eq!(ed.cursor_position(vb), Some(8), "the last character, z");
    // A missing file is reported and nothing opens.
    press(&mut ed, "] q");
    let gone = PathBuf::from("/proj/gone.c");
    let t = target(vb, 1, None);
    assert_eq!(opens(&mut ed), [(gone.clone(), t)]);
    let docs = ed.documents().count();
    let tiles = ed.tiles().to_vec();
    ed.opened_at(gone.clone(), t, Err(LoadError::NotFound));
    assert_eq!(ed.message(), "/proj/gone.c: no such file");
    assert_eq!(ed.documents().count(), docs);
    assert_eq!(ed.tiles(), tiles.as_slice());
    assert_eq!(ed.focus(), Some(vb));
    // Without `at` a missing file still opens as a new file.
    ed.opened_at(
        gone.clone(),
        OpenTarget::default(),
        Err(LoadError::NotFound),
    );
    assert_eq!(ed.message(), "/proj/gone.c: new file");
    assert_eq!(ed.documents().count(), docs + 1);
}

#[test]
fn an_open_file_is_found_by_its_relative_path_and_keeps_its_pane() {
    // `src/main.rs` under the working directory `/work`: the run's
    // directory is `/work/src`, and `main.rs` there is the open document.
    let (mut ed, v) = editor_at("fn main() {}\n", Some("src/main.rs"));
    let job = compile(&mut ed, "cargo build");
    assert_eq!(job.dir, PathBuf::from("/work/src"));
    ed.run_output(update(job.id, "main.rs:1:4: one\n./main.rs:1:1: two\n"));
    let views = ed.views().count();
    press(&mut ed, "] q");
    assert!(opens(&mut ed).is_empty());
    assert_eq!(ed.focus(), Some(v));
    assert_eq!(ed.cursor_position(v), Some(3));
    // The next error in the same file: the same view, no new one.
    press(&mut ed, "] q");
    assert!(opens(&mut ed).is_empty());
    assert_eq!(ed.focus(), Some(v));
    assert_eq!(ed.cursor_position(v), Some(0));
    assert_eq!(ed.views().count(), views);
}

#[test]
fn a_source_pane_closed_while_loading_is_picked_again() {
    let (mut ed, v) = editor();
    let job = compile(&mut ed, "make");
    ed.run_output(update(job.id, "a.c:2: one\n"));
    let out = output_view(&ed);
    press(&mut ed, "] q");
    let a = PathBuf::from("/proj/a.c");
    let t = target(v, 2, None);
    assert_eq!(opens(&mut ed), [(a.clone(), t)]);
    // The source pane closes before the file arrives: it opens above the
    // output pane, never in it.
    press(&mut ed, "space w q");
    assert_eq!(ed.tiles().len(), 1);
    ed.opened_at(a.clone(), t, Ok(loaded("1\ntwo\n")));
    let va = ed.focus().unwrap();
    assert_eq!(path_of(&ed, va), Some(a));
    assert_eq!(ed.tiles().len(), 2);
    assert!(rect_in(&ed, va).y < rect_in(&ed, out).y);
    assert_eq!(ed.cursor_position(va), Some(2));
}
