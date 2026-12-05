//! Command overrides (Stage 12c T1, DECISIONS 138).

use super::*;
use crate::{Event, Range, Selection, Text, parse_sequence};

fn editor(text: &str) -> (Editor, ViewId) {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from(text), None);
    let view = ed.open_view(doc).unwrap();
    ed.set_selection(view, Selection::single(Range::new(0, 1)))
        .unwrap();
    (ed, view)
}

fn press(ed: &mut Editor, keys: &str) {
    for k in parse_sequence(keys).unwrap() {
        ed.handle(&Event::Key(k));
    }
}

fn text(ed: &Editor, v: ViewId) -> String {
    ed.view_document(v).unwrap().1.text().to_string()
}

/// A body that says `word` and does nothing else.
fn says(word: &'static str) -> impl Fn(&mut Editor, &Context<'_>) -> Effects + 'static {
    move |ed: &mut Editor, _: &Context<'_>| ed.notify(word)
}

#[test]
fn an_override_runs_where_the_command_is_bound() {
    let (mut ed, v) = editor("abc");
    let p = ed.new_owner("p").unwrap();
    ed.override_command("delete-selection", p, "", says("p"))
        .unwrap();
    press(&mut ed, "d");
    assert_eq!(ed.message(), "p");
    assert_eq!(text(&ed, v), "abc", "the override does not delete");
}

#[test]
fn removing_an_override_restores_the_command_beneath() {
    let (mut ed, v) = editor("abc");
    let p = ed.new_owner("p").unwrap();
    ed.override_command("delete-selection", p, "", says("p"))
        .unwrap();
    ed.remove_owner(p);
    ed.notify("");
    press(&mut ed, "d");
    assert_eq!(text(&ed, v), "bc");
    assert_eq!(
        ed.message(),
        "cut 1 selection to register \"",
        "the native one ran"
    );
}

#[test]
fn overrides_stack_and_one_removed_from_the_middle_is_spliced_out() {
    let (mut ed, _) = editor("abc");
    let [a, b, c] = ["a", "b", "c"].map(|n| ed.new_owner(n).unwrap());
    ed.override_command("delete-selection", a, "", says("a"))
        .unwrap();
    ed.override_command("delete-selection", b, "", says("b"))
        .unwrap();
    ed.override_command("delete-selection", c, "", says("c"))
        .unwrap();
    ed.remove_owner(b);
    press(&mut ed, "d");
    assert_eq!(ed.message(), "c");
    ed.remove_owner(c);
    press(&mut ed, "d");
    assert_eq!(ed.message(), "a");
}

#[test]
fn run_beneath_runs_what_the_owners_override_hides() {
    let (mut ed, v) = editor("abc");
    let a = ed.new_owner("a").unwrap();
    ed.override_command("delete-selection", a, "", move |ed, cx| {
        let fx = ed.run_beneath(a, "delete-selection", cx);
        fx.or(ed.notify("a"))
    })
    .unwrap();
    press(&mut ed, "d");
    assert_eq!(text(&ed, v), "bc");
    assert_eq!(ed.message(), "a");
}

#[test]
fn run_beneath_without_an_override_says_so() {
    let (mut ed, v) = editor("abc");
    let p = ed.new_owner("p").unwrap();
    ed.run_beneath(p, "delete-selection", &Context::default());
    assert_eq!(
        ed.message(),
        "owner p does not override \"delete-selection\""
    );
    assert_eq!(text(&ed, v), "abc");
}

#[test]
fn overriding_an_unknown_command_is_refused() {
    let (mut ed, _) = editor("abc");
    let p = ed.new_owner("p").unwrap();
    assert_eq!(
        ed.override_command("nope", p, "", says("p")).map(drop),
        Err(CommandError::NothingToOverride("nope".into()))
    );
    assert_eq!(
        CommandError::NothingToOverride("x".into()).to_string(),
        "no command \"x\" to override"
    );
}

#[test]
fn an_owner_cannot_override_its_own_command() {
    let (mut ed, _) = editor("abc");
    let p = ed.new_owner("p").unwrap();
    ed.register_command("mine", p, "", says("1")).unwrap();
    assert_eq!(
        ed.override_command("mine", p, "", says("2")).map(drop),
        Err(CommandError::Duplicate("mine".into()))
    );
}

#[test]
fn the_palette_lists_an_overridden_name_once() {
    let (mut ed, _) = editor("abc");
    let p = ed.new_owner("p").unwrap();
    ed.override_command("delete-selection", p, "mine", says("p"))
        .unwrap();
    let listed: Vec<_> = ed
        .commands()
        .iter()
        .filter(|c| c.name == "delete-selection")
        .map(|c| (c.owner, c.doc.to_owned()))
        .collect();
    assert_eq!(listed, vec![(p, "mine".to_owned())]);
    assert_eq!(
        ed.commands()
            .info(ed.commands().id("delete-selection").unwrap())
            .unwrap()
            .owner,
        p
    );
}

#[test]
fn a_retired_owner_cannot_override() {
    let (mut ed, _) = editor("abc");
    let p = ed.new_owner("p").unwrap();
    ed.remove_owner(p);
    assert_eq!(
        ed.override_command("delete-selection", p, "", says("p"))
            .map(drop),
        Err(CommandError::Retired(p))
    );
}

#[test]
fn a_thousand_override_cycles_keep_the_registry_bounded() {
    let (mut ed, v) = editor("abc");
    let first = ed.new_owner("p0").unwrap();
    ed.override_command("delete-selection", first, "", says("p"))
        .unwrap();
    ed.remove_owner(first);
    let capacity = ed.commands.capacity();
    for i in 0..1000 {
        let p = ed.new_owner(&format!("p{i}")).unwrap();
        ed.override_command("delete-selection", p, "", says("p"))
            .unwrap();
        ed.remove_owner(p);
    }
    assert_eq!(ed.commands.capacity(), capacity);
    press(&mut ed, "d");
    assert_eq!(text(&ed, v), "bc", "the built-in is back on top");
}

#[test]
fn bind_keys_takes_an_argument_like_the_config() {
    let (mut ed, v) = editor("abcdef");
    let p = ed.new_owner("p").unwrap();
    ed.bind_keys(
        p,
        crate::ModeId::NORMAL,
        &[("Q", "count 3"), ("W", "count  ")],
    )
    .unwrap();
    press(&mut ed, "Q l");
    let head = ed.selection(v).unwrap().primary().head();
    assert_eq!(head, 4, "count 3 then l moves three");
    let seq = parse_sequence("Q").unwrap();
    let action = ed.keymap().lookup(crate::ModeId::NORMAL, &seq).unwrap();
    assert_eq!(action.arg.as_deref(), Some("3"));
    let blank = parse_sequence("W").unwrap();
    assert_eq!(
        ed.keymap()
            .lookup(crate::ModeId::NORMAL, &blank)
            .unwrap()
            .arg,
        None,
        "a blank argument is none"
    );
}

#[test]
fn keys_bound_during_an_override_outlive_it() {
    let (mut ed, v) = editor("abcd");
    let p = ed.new_owner("p").unwrap();
    ed.override_command("delete-selection", p, "", says("p"))
        .unwrap();
    // The user's config is read again, and another plugin binds a key,
    // both while p's override is on top.
    ed.load_config("test", Some("[keys.normal]\nQ = \"delete-selection\"\n"));
    let q = ed.new_owner("q").unwrap();
    ed.bind_keys(q, crate::ModeId::NORMAL, &[("W", "delete-selection")])
        .unwrap();
    press(&mut ed, "Q");
    assert_eq!(ed.message(), "p", "the override runs while it lives");
    ed.remove_owner(p);
    press(&mut ed, "Q");
    assert_eq!(
        text(&ed, v),
        "bcd",
        "the user's key reaches the command beneath"
    );
    press(&mut ed, "W");
    assert_eq!(text(&ed, v), "cd", "so does the other plugin's");
}

/// Any whitespace separates a binding's command from its argument
/// (owner audit 2026-11-29: `"count\t3"` was an unknown command).
#[test]
fn a_tab_separates_a_bindings_argument() {
    let (mut ed, _) = editor("abcdef");
    let p = ed.new_owner("p").unwrap();
    ed.bind_keys(p, crate::ModeId::NORMAL, &[("Q", "count\t3")])
        .unwrap();
    let seq = parse_sequence("Q").unwrap();
    let action = ed.keymap().lookup(crate::ModeId::NORMAL, &seq).unwrap();
    assert_eq!(action.arg.as_deref(), Some("3"));
    // And in the config.
    ed.load_config("c.toml", Some("[keys.normal]\nW = \"count\\t2\"\n"));
    assert!(ed.config_errors().is_empty(), "{:?}", ed.config_errors());
    let seq = parse_sequence("W").unwrap();
    let action = ed.keymap().lookup(crate::ModeId::NORMAL, &seq).unwrap();
    assert_eq!(action.arg.as_deref(), Some("2"));
}

/// A key bound to a name holds its stack's bottom; when the bottom (a
/// plugin's command) goes while another plugin's override of it stays,
/// the key runs the override, not a removed command (owner audit
/// 2026-11-29; a 12c deferred minor).
#[test]
fn a_key_follows_its_name_when_the_bottom_of_the_stack_goes() {
    let (mut ed, _) = editor("abc");
    let a = ed.new_owner("a").unwrap();
    let b = ed.new_owner("b").unwrap();
    ed.register_command("foo", a, "", says("a")).unwrap();
    ed.override_command("foo", b, "", says("b")).unwrap();
    ed.bind_keys(b, crate::ModeId::NORMAL, &[("Q", "foo")])
        .unwrap();
    press(&mut ed, "Q");
    assert_eq!(ed.message(), "b");
    ed.notify("");
    ed.remove_owner(a);
    press(&mut ed, "Q");
    assert_eq!(ed.message(), "b", "the override is the name's command now");
    assert_eq!(
        ed.commands()
            .id("foo")
            .map(|id| ed.commands().info(id).unwrap().owner),
        Some(b)
    );
}
