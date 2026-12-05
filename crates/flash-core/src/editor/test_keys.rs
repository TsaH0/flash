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

/// Asserts that `ed` resolved each row (`"normal f"`, `"select g g"`:
/// the manifest's mode name, then the keys) by running its binding. A
/// behaviour test calls it after checking what the keys did, so the
/// table test's scan of these calls proves every claimed row was
/// pressed (Stage 11b-1).
pub(crate) fn covers(ed: &Editor, rows: &[&str]) {
    for row in rows {
        let (mode, keys) = row.split_once(' ').unwrap_or_else(|| panic!("row {row:?}"));
        let mode = match mode {
            "normal" => ModeId::NORMAL,
            "select" => ModeId::EXTEND,
            "insert" => ModeId::INSERT,
            other => panic!("unknown manifest mode {other:?} in {row:?}"),
        };
        let seq: KeySeq = parse_sequence(keys)
            .unwrap_or_else(|e| panic!("{row:?}: {e}"))
            .into_iter()
            .map(normalize)
            .collect();
        assert!(
            ed.keymap().resolved().contains(&(mode, seq)),
            "{row:?} was claimed but never resolved by this editor"
        );
    }
}
