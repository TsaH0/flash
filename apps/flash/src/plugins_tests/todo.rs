//! The todo plugin.

use super::*;

#[test]
fn todo_marks_the_words_on_screen_and_picks_one() {
    let mut ed = Editor::new(80, 20);
    crate::bundled::register(&mut ed);
    ed.load_config("config.toml", None);
    let text = "a\n// TODO: tidy\nb NOTE c\nTODOS are not\nx FIXME\n";
    let doc = ed.open(Text::from(text), None);
    let view = ed.open_view(doc).unwrap();
    let mut plugins = Plugins::default();
    plugins.load_init(&mut ed, None);
    keys(&mut ed, &mut plugins, "space T");
    assert_eq!(ed.picker_title(), "TODO", "{}", ed.message());
    let p = ed.picker().unwrap();
    let rows: Vec<String> = (0..p.rows().len())
        .map(|i| p.item(i).unwrap().label.clone())
        .collect();
    assert_eq!(rows, ["TODO: tidy", "NOTE c", "FIXME"]);
    // The words on screen are marked, each in its scope.
    let d = ed.document(doc).unwrap();
    let mut marks: Vec<(String, String)> = d
        .markers()
        .iter()
        .map(|m| {
            (
                text[m.start..m.end].to_owned(),
                ed.scope_name(m.decoration.unwrap()).unwrap().to_owned(),
            )
        })
        .collect();
    marks.sort();
    assert_eq!(
        marks,
        [
            ("FIXME".to_owned(), "ui.todo.fixme".to_owned()),
            ("NOTE".to_owned(), "ui.todo.note".to_owned()),
            ("TODO:".to_owned(), "ui.todo".to_owned()),
        ]
    );
    // Picking one goes to its word.
    keys(&mut ed, &mut plugins, "N O ret");
    assert!(ed.picker().is_none());
    assert_eq!(ed.cursor_position(view), Some(text.find("NOTE").unwrap()));
    // A word typed later is marked once the edit is drawn.
    keys(&mut ed, &mut plugins, "g g i T O D O space esc");
    let d = ed.document(doc).unwrap();
    let now = d.text().to_string();
    let todos = d
        .markers()
        .iter()
        .filter(|m| m.decoration.and_then(|s| ed.scope_name(s)) == Some("ui.todo"))
        .map(|m| now[m.start..m.end].to_owned())
        .collect::<Vec<_>>();
    assert_eq!(todos.len(), 2, "{now:?} {todos:?}");
}

#[test]
fn todo_next_prev_wrap() {
    let (mut ed, mut plugins) = started(None);
    let doc = ed.open(Text::from("a\n// TODO: one\nb\nx FIXME two\n"), None);
    ed.open_view(doc).unwrap();
    let v = ed.focus().unwrap();
    let at = |ed: &Editor| ed.selection(v).unwrap().primary().start();
    keys(&mut ed, &mut plugins, "] n");
    assert_eq!(at(&ed), 5, "{}", ed.message());
    keys(&mut ed, &mut plugins, "] n");
    assert_eq!(at(&ed), 19);
    keys(&mut ed, &mut plugins, "] n");
    assert_eq!(at(&ed), 5, "wraps");
    keys(&mut ed, &mut plugins, "[ n");
    assert_eq!(at(&ed), 19, "wraps back");
}
