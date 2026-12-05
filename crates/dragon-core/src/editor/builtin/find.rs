//! Stage 11b-1 T1: the keys that find or replace with the next key's
//! char (`f t F T r`), and `A-.` (Helix 25.07.1's names, `replace-char`
//! for its `replace`: Dragon's `replace` is the regex replace).

use super::super::pending_input::InputKind;
use super::{Body, on_view};

fn find(till: bool, backward: bool, extend: bool) -> InputKind {
    InputKind::FindChar {
        till,
        backward,
        extend,
    }
}

pub(super) const COMMANDS: &[(&str, &str, Body)] = &[
    (
        "find-next-char",
        "Select to the next occurrence of the next key's char (f).",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                ed.await_input(v, find(false, false, false), cx.count)
            })
        },
    ),
    (
        "find-till-char",
        "Select till (just before) the next occurrence of the next key's char (t).",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                ed.await_input(v, find(true, false, false), cx.count)
            })
        },
    ),
    (
        "find-prev-char",
        "Select back to the previous occurrence of the next key's char (F).",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                ed.await_input(v, find(false, true, false), cx.count)
            })
        },
    ),
    (
        "till-prev-char",
        "Select back till (just after) the previous occurrence of the next key's char (T).",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                ed.await_input(v, find(true, true, false), cx.count)
            })
        },
    ),
    (
        "extend-next-char",
        "Extend to the next occurrence of the next key's char.",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                ed.await_input(v, find(false, false, true), cx.count)
            })
        },
    ),
    (
        "extend-till-char",
        "Extend till the next occurrence of the next key's char.",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                ed.await_input(v, find(true, false, true), cx.count)
            })
        },
    ),
    (
        "extend-prev-char",
        "Extend back to the previous occurrence of the next key's char.",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                ed.await_input(v, find(false, true, true), cx.count)
            })
        },
    ),
    (
        "extend-till-prev-char",
        "Extend back till the previous occurrence of the next key's char.",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                ed.await_input(v, find(true, true, true), cx.count)
            })
        },
    ),
    (
        "replace-char",
        "Replace every grapheme of every selection with the next key's char (r).",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                ed.await_input(v, InputKind::Replace, cx.count)
            })
        },
    ),
    (
        "repeat-last-motion",
        "Repeat the last find (A-.), count times.",
        |ed, cx| on_view(ed, cx, |ed, v| ed.repeat_last_motion(v, cx.count())),
    ),
];
