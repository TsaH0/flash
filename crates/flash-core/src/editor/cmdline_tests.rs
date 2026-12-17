//! The command line's suggestions, and Tab cycling through them.

use super::*;
use crate::{Event, Text, parse_sequence};

fn editor() -> Editor {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from("abc"), Some("/w/a.txt".into()));
    ed.open_view(doc).unwrap();
    ed
}

fn press(ed: &mut Editor, keys: &str) {
    for k in parse_sequence(keys).unwrap() {
        ed.handle(&Event::Key(k));
    }
}

fn typed(ed: &mut Editor, s: &str) {
    for c in s.chars() {
        ed.handle(&Event::Key(KeyEvent::plain(KeyCode::Char(c))));
    }
}

fn input(ed: &Editor) -> String {
    ed.prompt()
        .map(|p| p.input().to_owned())
        .unwrap_or_default()
}

fn labels(ed: &Editor) -> Vec<String> {
    ed.command_suggestions()
        .0
        .into_iter()
        .map(|s| s.label)
        .collect()
}

#[test]
fn tab_cycles_through_the_suggestions_for_what_was_typed() {
    let mut ed = editor();
    press(&mut ed, ":");
    typed(&mut ed, "sp");
    let names = labels(&ed);
    assert!(names.len() >= 2, "{names:?}");
    assert_eq!(names[0], "sp", "the exact name first");
    // Each Tab takes the next suggestion for `sp`, not suggestions for the
    // text the last Tab put in.
    for (i, name) in names.iter().enumerate() {
        press(&mut ed, "tab");
        assert_eq!(input(&ed), *name, "tab {i}");
        assert_eq!(ed.command_suggestions().1, Some(i));
        assert_eq!(labels(&ed), names, "the list stays");
    }
    // Then around to the first; Shift-Tab goes back.
    press(&mut ed, "tab");
    assert_eq!(input(&ed), names[0]);
    press(&mut ed, "S-tab");
    assert_eq!(input(&ed), names[names.len() - 1]);
}

#[test]
fn shift_tab_first_takes_the_last_and_typing_ends_the_cycle() {
    let mut ed = editor();
    press(&mut ed, ":");
    typed(&mut ed, "sp");
    let names = labels(&ed);
    press(&mut ed, "S-tab");
    assert_eq!(input(&ed), names[names.len() - 1]);
    // An edit: the suggestions are for the new text, none selected.
    press(&mut ed, "backspace");
    assert_eq!(ed.command_suggestions().1, None);
    let shorter = input(&ed);
    assert_eq!(ed.prompt().unwrap().completion_query(), shorter);
}

#[test]
fn set_suggests_options_then_their_values() {
    let mut ed = editor();
    press(&mut ed, ":");
    typed(&mut ed, "set cmdline-bo");
    assert_eq!(labels(&ed), ["cmdline-border"]);
    press(&mut ed, "tab");
    assert_eq!(input(&ed), "set cmdline-border ");
    // Typing after the completion: now the option's values.
    typed(&mut ed, "h");
    assert_eq!(labels(&ed), ["heavy"]);
    press(&mut ed, "tab");
    assert_eq!(input(&ed), "set cmdline-border heavy");
    press(&mut ed, "ret");
    assert_eq!(ed.cmdline_border(), CmdlineBorder::Heavy);
    // A bool's values; an unknown option has none.
    press(&mut ed, ":");
    typed(&mut ed, "setlocal cmdline-suggestions ");
    assert_eq!(labels(&ed), ["false", "true"]);
    press(&mut ed, "esc");
    press(&mut ed, ":");
    typed(&mut ed, "set no-such-option ");
    assert!(labels(&ed).is_empty());
}

#[test]
fn line_names_are_those_the_command_line_runs() {
    let mut ed = editor();
    press(&mut ed, ":");
    typed(&mut ed, "w");
    let (list, _) = ed.command_suggestions();
    let aliases: Vec<&str> = list
        .iter()
        .filter(|s| s.kind == SuggestionKind::Alias)
        .map(|s| s.label.as_str())
        .collect();
    // `w!` is not a name the command line knows.
    assert_eq!(aliases, ["w", "wq"]);
    // `w` takes an argument (a path): completed with a space.
    assert_eq!(list[0].insert, "w ");
}

#[test]
fn suggestions_only_for_the_command_prompt_and_when_on() {
    let mut ed = editor();
    press(&mut ed, "/");
    typed(&mut ed, "s");
    assert!(labels(&ed).is_empty(), "a search prompt");
    press(&mut ed, "tab");
    assert_eq!(input(&ed), "s", "Tab does nothing there");
    press(&mut ed, "esc");
    ed.set_option_text(Scope::Global, "cmdline-suggestions", "false")
        .unwrap();
    press(&mut ed, ":");
    typed(&mut ed, "s");
    assert!(labels(&ed).is_empty());
    press(&mut ed, "tab");
    assert_eq!(input(&ed), "s");
}

#[test]
fn at_most_the_cap() {
    let mut ed = editor();
    press(&mut ed, ":");
    // An empty line suggests everything, best first, capped.
    assert_eq!(ed.command_suggestions().0.len(), SUGGESTIONS_MAX);
}

#[test]
fn there_is_one_look_the_removed_style_options_are_unknown() {
    let mut ed = editor();
    for name in ["cmdline-style", "cmdline-position", "picker-style"] {
        assert!(
            ed.set_option_text(crate::Scope::Global, name, "zed")
                .is_err(),
            "{name} is gone"
        );
    }
}
