//! Stage 8: markers through the editor (namespaces, owners, commands).

use super::*;
use crate::marker::{MarkerSpec, Namespace};

#[test]
fn plugin_scopes_are_bounded_across_owners() {
    let (mut ed, _, _) = editor("x");
    let first = ed.plugin_scope("plugin.0").unwrap();
    for i in 1..1024 {
        ed.plugin_scope(&format!("plugin.{i}")).unwrap();
    }
    assert!(ed.plugin_scope("one-too-many").is_err());
    assert!(ed.plugin_scope(&"x".repeat(257)).is_err());
    assert_eq!(ed.plugin_scope("plugin.0").unwrap(), first);
    assert_ne!(ed.scope("syntax.new"), first);
}

fn key(c: char) -> Event {
    Event::Key(KeyEvent::plain(KeyCode::Char(c)))
}

fn editor(s: &str) -> (Editor, DocumentId, ViewId) {
    let mut ed = Editor::new(40, 10);
    let doc = ed.open(Text::from(s), None);
    let view = ed.open_view(doc).unwrap();
    (ed, doc, view)
}

fn ranges(ed: &Editor, doc: DocumentId) -> Vec<(usize, usize)> {
    ed.document(doc)
        .unwrap()
        .markers()
        .iter()
        .map(|m| (m.start, m.end))
        .collect()
}

#[test]
fn namespaces_are_named_and_owned() {
    let (mut ed, _, _) = editor("");
    let spell = ed.register_namespace("spell", Owner(10)).unwrap();
    assert_eq!(
        ed.register_namespace("spell", Owner(10)),
        Ok(spell),
        "the same"
    );
    assert_eq!(
        ed.register_namespace("spell", Owner(11)),
        Err(MarkerApiError::NamespaceTaken {
            name: "spell".into(),
            owner: Owner(10)
        })
    );
    let other = ed.register_namespace("git", Owner(11)).unwrap();
    assert_ne!(spell, other);
    assert_eq!(ed.namespace("spell"), Some(spell));
    assert_eq!(ed.namespace_info(other), Some(("git", Owner(11))));
}

#[test]
fn markers_added_through_the_editor_follow_typing() {
    let (mut ed, doc, view) = editor("hello world");
    let ns = ed.register_namespace("test", Owner(10)).unwrap();
    let id = ed
        .add_marker(doc, MarkerSpec::new(6, 11, ns, Owner(10)))
        .unwrap();
    // Insert mode at the start, then type.
    ed.handle(&key('i'));
    ed.set_selection(view, Selection::point(0)).unwrap();
    for c in "say ".chars() {
        ed.handle(&key(c));
    }
    let m = ed.document(doc).unwrap().markers().get(id).unwrap();
    assert_eq!((m.start, m.end), (10, 15));
    assert!(ed.remove_marker(doc, id));
    assert!(!ed.remove_marker(doc, id));
}

#[test]
fn unknown_documents_and_namespaces_are_refused() {
    let (mut ed, doc, _) = editor("abc");
    let ghost = Namespace::at(999);
    assert_eq!(
        ed.add_marker(doc, MarkerSpec::new(0, 1, ghost, Owner(10))),
        Err(MarkerApiError::NoSuchNamespace(ghost))
    );
    let ns = ed.register_namespace("test", Owner(10)).unwrap();
    assert!(matches!(
        ed.add_marker(doc, MarkerSpec::new(2, 9, ns, Owner(10))),
        Err(MarkerApiError::Marker(_))
    ));
    ed.close_document(doc).ok();
    assert!(matches!(
        ed.add_marker(doc, MarkerSpec::new(0, 1, ns, Owner(10))),
        Err(MarkerApiError::NoSuchDocument(_))
    ));
}

#[test]
fn clearing_by_namespace_or_owner_reaches_every_document() {
    let mut ed = Editor::new(40, 10);
    let a = ed.open(Text::from("aaaa"), None);
    let b = ed.open(Text::from("bbbb"), None);
    let spell = ed.register_namespace("spell", Owner(10)).unwrap();
    let git = ed.register_namespace("git", Owner(11)).unwrap();
    for doc in [a, b] {
        ed.add_marker(doc, MarkerSpec::new(0, 1, spell, Owner(10)))
            .unwrap();
        ed.add_marker(doc, MarkerSpec::new(1, 2, git, Owner(11)))
            .unwrap();
        // A marker in another's namespace, by owner 10.
        ed.add_marker(doc, MarkerSpec::new(2, 3, git, Owner(10)))
            .unwrap();
    }
    assert_eq!(ed.clear_namespace(spell), 2);
    assert_eq!(ranges(&ed, a), [(1, 2), (2, 3)]);
    // Removing owner 10 removes its markers in any namespace, and its
    // namespaces (none left registered for it after this).
    ed.remove_owner(Owner(10));
    assert_eq!(ranges(&ed, a), [(1, 2)]);
    assert_eq!(ranges(&ed, b), [(1, 2)]);
    assert_eq!(ed.namespace("spell"), None);
    assert_eq!(ed.namespace("git"), Some(git));
    // A removed namespace's ID is not reused.
    let again = ed.register_namespace("spell", Owner(12)).unwrap();
    assert_ne!(again, spell);
}

#[test]
fn scopes_are_interned_and_styled_by_the_theme() {
    let (mut ed, _, _) = editor("");
    let a = ed.scope("ui.search");
    assert_eq!(ed.scope("ui.search"), a);
    let b = ed.scope("spell.typo");
    assert_ne!(a, b);
    assert_eq!(ed.scope_name(b), Some("spell.typo"));
    assert_eq!(ed.scope_style(a), ed.theme().get("ui.search").unwrap());
    // A scope the theme does not style draws as plain text.
    assert_eq!(ed.scope_style(b), crate::theme::Style::default());
}

/// `mark` decorates every selection in the `mark` namespace (the
/// argument names the theme scope, `ui.mark` without one); `mark-clear`
/// removes them.
#[test]
fn mark_and_mark_clear() {
    let (mut ed, doc, view) = editor("one two three");
    ed.set_selection(
        view,
        Selection::new([Range::new(0, 3), Range::new(4, 7)], 0).unwrap(),
    )
    .unwrap();
    ed.command_line("mark diagnostic.warning");
    let marks: Vec<_> = ed.document(doc).unwrap().markers().iter().collect();
    assert_eq!(marks.len(), 2);
    let scope = ed.scope("diagnostic.warning");
    assert!(marks.iter().all(|m| m.decoration == Some(scope)));
    assert_eq!(ranges(&ed, doc), [(0, 3), (4, 7)]);
    ed.command_line("mark");
    let default = ed.scope("ui.mark");
    assert_eq!(
        ed.document(doc)
            .unwrap()
            .markers()
            .iter()
            .filter(|m| m.decoration == Some(default))
            .count(),
        2
    );
    ed.command_line("mark-clear");
    assert!(ed.document(doc).unwrap().markers().is_empty());
}

/// Follow-up review (Stage 8 note): a marker handle from one document
/// never resolves in another, even though each document keeps its own
/// store.
#[test]
fn a_marker_id_does_not_resolve_in_another_document() {
    let mut ed = Editor::new(40, 10);
    let a = ed.open(Text::from("aaaa"), None);
    let b = ed.open(Text::from("bbbb"), None);
    let ns = ed.register_namespace("test", Owner(10)).unwrap();
    let in_a = ed
        .add_marker(a, MarkerSpec::new(0, 1, ns, Owner(10)))
        .unwrap();
    let in_b = ed
        .add_marker(b, MarkerSpec::new(0, 1, ns, Owner(10)))
        .unwrap();
    assert_ne!(in_a, in_b);
    assert!(ed.document(b).unwrap().markers().get(in_a).is_none());
    assert!(!ed.remove_marker(b, in_a));
    assert_eq!(ed.document(b).unwrap().markers().len(), 1);
    assert!(ed.remove_marker(a, in_a));
}

/// Bulk clear by owner, without removing anything else it registered.
#[test]
fn clearing_an_owners_markers_keeps_its_namespaces() {
    let mut ed = Editor::new(40, 10);
    let a = ed.open(Text::from("aaaa"), None);
    let ns = ed.register_namespace("spell", Owner(10)).unwrap();
    let other = ed.register_namespace("git", Owner(11)).unwrap();
    ed.add_marker(a, MarkerSpec::new(0, 1, ns, Owner(10)))
        .unwrap();
    ed.add_marker(a, MarkerSpec::new(1, 2, other, Owner(10)))
        .unwrap();
    ed.add_marker(a, MarkerSpec::new(2, 3, other, Owner(11)))
        .unwrap();
    assert_eq!(ed.clear_owner_markers(Owner(10)), 2);
    assert_eq!(ranges(&ed, a), [(2, 3)]);
    assert_eq!(ed.namespace("spell"), Some(ns));
}

/// Review (Stage 8): the `mark` namespace is registered by the built-ins
/// only on the first `mark`, so another owner can register the name
/// first. `mark-clear` then clears that owner's markers (it clears
/// whatever namespace is called "mark"), and `mark` stops working.
#[test]
fn review_mark_clear_leaves_another_owners_mark_namespace_alone() {
    let (mut ed, doc, view) = editor("one two three");
    let plugin = Owner(10);
    // Adapted with the fix: the built-ins own "mark" from the start, so
    // another owner cannot take it, and uses its own namespace.
    assert!(matches!(
        ed.register_namespace(MARK_NAMESPACE, plugin),
        Err(MarkerApiError::NamespaceTaken {
            owner: Owner::BUILTIN,
            ..
        })
    ));
    let theirs = ed.register_namespace("plugin-marks", plugin).unwrap();
    ed.add_marker(doc, MarkerSpec::new(4, 7, theirs, plugin))
        .unwrap();
    ed.set_selection(view, Selection::single(Range::new(0, 3)))
        .unwrap();
    ed.command_line("mark");
    ed.command_line("mark-clear");
    let left: Vec<(usize, usize, Owner)> = ed
        .document(doc)
        .unwrap()
        .markers()
        .iter()
        .map(|m| (m.start, m.end, m.owner))
        .collect();
    assert_eq!(
        left,
        [(4, 7, plugin)],
        "mark-clear removed another owner's marker (and `mark` added none)"
    );
}

#[test]
fn clearing_a_namespace_in_one_document_leaves_the_others() {
    let mut ed = Editor::new(80, 24);
    let a = ed.open(Text::from("abc"), None);
    let b = ed.open(Text::from("abc"), None);
    let p = ed.new_owner("p").unwrap();
    let ns = ed.register_namespace("p", p).unwrap();
    let other = ed.register_namespace("q", p).unwrap();
    for doc in [a, b] {
        ed.add_marker(doc, MarkerSpec::new(0, 1, ns, p)).unwrap();
    }
    ed.add_marker(a, MarkerSpec::new(1, 2, other, p)).unwrap();
    assert_eq!(ed.clear_namespace_in(a, ns), 1);
    assert_eq!(ed.document(a).unwrap().markers().len(), 1, "q's stays");
    assert_eq!(ed.document(b).unwrap().markers().len(), 1, "b untouched");
    assert_eq!(ed.clear_namespace_in(a, ns), 0);
}
