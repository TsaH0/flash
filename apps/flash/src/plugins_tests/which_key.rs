//! The which-key plugin.

use super::*;

#[test]
fn which_key_loads_on_the_first_pending_sequence_and_follows_it() {
    let mut ed = Editor::new(200, 30);
    crate::bundled::register(&mut ed);
    ed.load_config("config.toml", None);
    let doc = ed.open(Text::from("abc\n"), None);
    let view = ed.open_view(doc).unwrap();
    let mut plugins = Plugins::default();
    plugins.load_init(&mut ed, None);
    assert!(
        plugins
            .host()
            .is_none_or(|h| h.owner("which-key").is_none()),
        "lazy"
    );
    keys(&mut ed, &mut plugins, "space");
    assert_eq!(ed.panels().count(), 0, "not before the wait");
    let later = ed
        .now()
        .saturating_add(std::time::Duration::from_millis(600));
    ed.tick_at(later);
    pump(&mut ed, &mut plugins);
    assert_eq!(ed.panels().count(), 1, "{}", ed.message());
    let shown = pane(&ed, 1);
    assert!(
        shown.contains("f    picker-files") && shown.contains("l    +prefix"),
        "{shown}"
    );
    assert_eq!(ed.focus(), Some(view), "the focus stays");
    // The next key goes on with the sequence; the dock follows it.
    keys(&mut ed, &mut plugins, "w");
    assert_eq!(ed.pending_keys().map(|p| p.keys.len()), Some(2));
    assert!(pane(&ed, 1).contains("vsplit"), "{}", pane(&ed, 1));
    keys(&mut ed, &mut plugins, "esc");
    assert_eq!(ed.panels().count(), 0);
    assert_eq!(ed.focus(), Some(view));
}

/// Loading a plugin applies the user's config again: keys it binds as
/// before must not end the sequence which-key was loaded to show.
#[test]
fn which_key_loading_keeps_the_sequence_with_keys_in_the_config() {
    let mut ed = Editor::new(200, 30);
    crate::bundled::register(&mut ed);
    ed.load_config("config.toml", Some("[keys.normal]\n\"C-s\" = \"save\"\n"));
    assert!(ed.config_errors().is_empty(), "{:?}", ed.config_errors());
    let doc = ed.open(Text::from("abc\n"), None);
    ed.open_view(doc).unwrap();
    let mut plugins = Plugins::default();
    plugins.load_init(&mut ed, None);
    keys(&mut ed, &mut plugins, "space");
    let later = ed
        .now()
        .saturating_add(std::time::Duration::from_millis(600));
    ed.tick_at(later);
    pump(&mut ed, &mut plugins);
    assert_eq!(ed.panels().count(), 1, "{}", ed.message());
    assert_eq!(ed.pending_keys().map(|p| p.keys.len()), Some(1));
    keys(&mut ed, &mut plugins, "w");
    assert_eq!(ed.pending_keys().map(|p| p.keys.len()), Some(2));
}
