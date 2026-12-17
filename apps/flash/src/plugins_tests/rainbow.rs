//! The rainbow delimiters plugin.

use super::*;

/// The rainbow marks of the focused view's document: (offset, level 1..6).
fn rainbow(ed: &Editor) -> Vec<(usize, u8)> {
    let doc = ed.view_document(ed.focus().unwrap()).unwrap().1;
    let mut list: Vec<(usize, u8)> = doc
        .markers()
        .iter()
        .filter_map(|m| {
            let name = ed.scope_name(m.decoration?)?;
            let level = name.strip_prefix("ui.rainbow.")?.parse().ok()?;
            Some((m.start, level))
        })
        .collect();
    list.sort_unstable();
    list
}

fn rainbow_session(text: &str, height: u16) -> (Editor, Plugins) {
    let mut ed = Editor::new(80, height);
    crate::bundled::register(&mut ed);
    ed.load_config("config.toml", None);
    let doc = ed.open(Text::from(text), None);
    ed.open_view(doc).unwrap();
    let mut plugins = Plugins::default();
    plugins.load_init(&mut ed, None);
    keys(&mut ed, &mut plugins, "space u r");
    assert_eq!(ed.message(), "rainbow on");
    (ed, plugins)
}

#[test]
fn rainbow_colours_by_depth_and_follows_an_edit() {
    let (mut ed, mut plugins) = rainbow_session("f(a[b{c}]) (x)\n", 10);
    assert_eq!(
        rainbow(&ed),
        [
            (1, 1),
            (3, 2),
            (5, 3),
            (7, 3),
            (8, 2),
            (9, 1),
            (11, 1),
            (13, 1)
        ]
    );
    // A bracket typed at the start: everything after it one deeper.
    keys(&mut ed, &mut plugins, "i ( esc");
    let levels: Vec<u8> = rainbow(&ed).iter().map(|&(_, l)| l).collect();
    assert_eq!(levels, [1, 2, 3, 4, 4, 3, 2, 2, 2]);
    // Off: no marks.
    keys(&mut ed, &mut plugins, "space u r");
    assert_eq!(rainbow(&ed), []);
}

#[test]
fn rainbow_depth_from_above_the_screen() {
    // Two blocks open above the lines on screen (a 5-row screen).
    let mut text = String::from("{\n{\n");
    for _ in 0..30 {
        text.push_str("x\n");
    }
    text.push_str("}\n}\n");
    let (mut ed, mut plugins) = rainbow_session(&text, 5);
    keys(&mut ed, &mut plugins, "g e");
    let closers: Vec<u8> = rainbow(&ed).iter().map(|&(_, l)| l).collect();
    assert_eq!(closers, [2, 1], "{:?}", rainbow(&ed));
}

#[test]
fn rainbow_survives_unbalanced() {
    let (ed, _plugins) = rainbow_session(")) ]( }\n", 10);
    // More closers than openers: level 1, never below.
    // The `(` opens at level 1, and the `}` closes it there.
    assert_eq!(
        rainbow(&ed),
        [(0, 1), (1, 1), (3, 1), (4, 1), (6, 1)],
        "{}",
        ed.message()
    );
}

/// Regression: two views of one buffer starting on the same line, one
/// taller: the taller one's extra lines are marked too (they were skipped
/// when a line start already done stood for the whole range).
#[test]
fn rainbow_marks_every_line_of_unequal_splits_of_one_buffer() {
    let mut text: String = (0..40).map(|_| "x\n").collect();
    text.replace_range(40..41, "(");
    let (mut ed, mut plugins) = rainbow_session(&text, 30);
    // A tall pane on the left, two short ones on the right, all at line 0.
    ed.run_named("vsplit", &Context::default());
    ed.run_named("split", &Context::default());
    keys(&mut ed, &mut plugins, "k");
    let heights: Vec<u16> = ed.tiles().iter().map(|(_, r)| r.height).collect();
    assert!(heights.iter().max() > heights.iter().min(), "{heights:?}");
    // The `(` on line 20 shows only in the tall pane.
    let marked: Vec<usize> = rainbow(&ed).iter().map(|&(at, _)| at).collect();
    assert_eq!(marked, [40], "{heights:?}");
}

/// Regression: rainbow turned on after another plugin wanting what is on
/// screen (todo) loaded colours the screen at once, with no scroll.
#[test]
fn rainbow_after_todo_colours_at_once() {
    let mut ed = Editor::new(80, 10);
    crate::bundled::register(&mut ed);
    ed.load_config("config.toml", None);
    let doc = ed.open(Text::from("f(x)\n// TODO\n"), None);
    ed.open_view(doc).unwrap();
    let mut plugins = Plugins::default();
    plugins.load_init(&mut ed, None);
    // todo loads, and wants `visible`.
    keys(&mut ed, &mut plugins, "] n");
    assert!(plugins.host().unwrap().owner("todo").is_some());
    keys(&mut ed, &mut plugins, "space u r");
    assert_eq!(ed.message(), "rainbow on");
    assert_eq!(rainbow(&ed), [(1, 1), (3, 1)]);
}
