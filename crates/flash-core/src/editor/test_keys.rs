//! Test helpers for driving the editor with keys.

use super::*;

/// Feeds a key sequence in the keymap's notation (`"g d"`, `"C-space"`).
pub(crate) fn press(ed: &mut Editor, keys: &str) -> Effects {
    let mut fx = Effects::default();
    for k in parse_sequence(keys).unwrap() {
        fx = fx.or(ed.handle(&Event::Key(k)));
    }
    fx
}
