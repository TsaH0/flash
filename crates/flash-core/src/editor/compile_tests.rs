//! Stage 11c-1 T3: `space x`, the `*compilation*` document, recompile and
//! stop (DECISIONS 092, 093). The tests answer the editor's requests by
//! hand: no process runs, and every `RunUpdate` is built here.

use std::path::PathBuf;
use std::time::Duration;

use super::test_keys::{covers, press};
use super::*;
use crate::run::{CompileJob, RunEnd, RunExit, RunId, RunUpdate};
use crate::syntax::LanguageInfo;

/// An editor with Flash's working directory `/work` and one view of `s`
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
    );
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
            "could not start sh: No such file or directory",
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
