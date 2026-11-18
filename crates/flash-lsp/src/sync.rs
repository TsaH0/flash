//! A committed change as LSP `contentChanges`.
//!
//! A server applies `contentChanges` one after another, each against the
//! text the previous ones left. A Flash change set's edits are all in the
//! coordinates of the text before it, so they are sent **last first**:
//! an edit never moves the text before it, so every range, taken in the
//! text before the change set, is still right when its turn comes.
//! Positions are converted against that text in the server's encoding.

use flash_core::lsp::Change;
use flash_core::{Op, Text};
use serde_json::{Value, json};

use crate::encoding::{Encoding, to_position};

/// One edit of a change set: `deleted` bytes at `old` (in the text
/// before) replaced by `inserted`.
struct Edit<'a> {
    old: usize,
    deleted: usize,
    inserted: &'a str,
}

/// The edits of a change set in order of position.
fn edits(change: &Change) -> Vec<Edit<'_>> {
    let mut out = Vec::new();
    let mut old = 0;
    let mut ops = change.changes.ops().iter().peekable();
    while let Some(op) = ops.next() {
        match op {
            Op::Retain(n) => old += n,
            Op::Delete(n) => {
                let inserted = match ops.next_if(|op| matches!(op, Op::Insert(_))) {
                    Some(Op::Insert(s)) => s.as_str(),
                    _ => "",
                };
                out.push(Edit {
                    old,
                    deleted: *n,
                    inserted,
                });
                old += n;
            }
            Op::Insert(s) => out.push(Edit {
                old,
                deleted: 0,
                inserted: s.as_str(),
            }),
        }
    }
    out
}

fn position((line, character): (u32, u32)) -> Value {
    json!({ "line": line, "character": character })
}

/// `change` as `contentChanges`, last edit first, ranges in `enc` against
/// the text before it. O(edits · (log n + their lines' prefixes)).
pub fn content_changes(change: &Change, enc: Encoding) -> Vec<Value> {
    let before: &Text = &change.before;
    edits(change)
        .iter()
        .rev()
        .map(|e| {
            json!({
                "range": {
                    "start": position(to_position(before, e.old, enc)),
                    "end": position(to_position(before, e.old + e.deleted, enc)),
                },
                "text": e.inserted,
            })
        })
        .collect()
}

/// The whole text as one content change.
pub fn full_change(text: &Text) -> Vec<Value> {
    vec![json!({ "text": text.to_string() })]
}

#[cfg(test)]
mod tests {
    use flash_core::{ChangeSet, Revision};
    use proptest::prelude::*;

    use super::*;

    /// A server's view: applies content changes in order to a String,
    /// converting positions in `enc` against the string as it is then.
    pub(crate) fn apply(s: &mut String, changes: &[Value], enc: Encoding) {
        for c in changes {
            let Some(range) = c.get("range") else {
                *s = c["text"].as_str().unwrap().to_owned();
                continue;
            };
            let at = |p: &Value| {
                offset(
                    s,
                    p["line"].as_u64().unwrap(),
                    p["character"].as_u64().unwrap(),
                    enc,
                )
            };
            let (a, b) = (at(&range["start"]), at(&range["end"]));
            s.replace_range(a..b, c["text"].as_str().unwrap());
        }
    }

    fn offset(s: &str, line: u64, character: u64, enc: Encoding) -> usize {
        let mut start = 0;
        for _ in 0..line {
            start += s[start..].find('\n').map_or(s.len() - start, |i| i + 1);
        }
        let mut units = 0;
        for (i, c) in s[start..].char_indices() {
            if c == '\n' || units >= character as usize {
                return start + i;
            }
            units += match enc {
                Encoding::Utf8 => c.len_utf8(),
                Encoding::Utf16 => c.len_utf16(),
            };
        }
        s.len()
    }

    fn change(before: &str, edits: &[(std::ops::Range<usize>, &str)]) -> Change {
        Change {
            revision: Revision::ZERO,
            before: Text::from(before),
            changes: ChangeSet::from_edits(before.len(), edits.iter().cloned()).unwrap(),
        }
    }

    #[test]
    fn edits_are_sent_last_first_in_the_text_before() {
        let c = change("ab\ncd\n", &[(0..0, "X"), (3..5, "Y\nZ")]);
        let changes = content_changes(&c, Encoding::Utf8);
        assert_eq!(changes.len(), 2);
        assert_eq!(
            changes[0]["range"]["start"],
            json!({"line": 1, "character": 0})
        );
        assert_eq!(changes[0]["text"], "Y\nZ");
        assert_eq!(
            changes[1]["range"]["end"],
            json!({"line": 0, "character": 0})
        );
        let mut s = "ab\ncd\n".to_owned();
        apply(&mut s, &changes, Encoding::Utf8);
        assert_eq!(s, "Xab\nY\nZ\n");
    }

    #[test]
    fn utf16_ranges_after_astral_characters() {
        let c = change("😀a😀b\n", &[(4..5, ""), (9..10, "c")]);
        let changes = content_changes(&c, Encoding::Utf16);
        assert_eq!(
            changes[0]["range"]["start"],
            json!({"line": 0, "character": 5})
        );
        assert_eq!(
            changes[1]["range"]["start"],
            json!({"line": 0, "character": 2})
        );
        let mut s = "😀a😀b\n".to_owned();
        apply(&mut s, &changes, Encoding::Utf16);
        assert_eq!(s, "😀😀c\n");
    }

    fn piece() -> impl Strategy<Value = &'static str> {
        prop::sample::select(vec!["a", "é", "😀", "\n", "\r\n", "老", "xy", ""])
    }

    fn text_and_edits() -> impl Strategy<Value = (String, Vec<(std::ops::Range<usize>, String)>)> {
        prop::collection::vec(piece(), 0..40)
            .prop_map(|v| v.concat())
            .prop_flat_map(|s| {
                let bounds: Vec<usize> = (0..=s.len()).filter(|&i| s.is_char_boundary(i)).collect();
                let n = bounds.len();
                let edits = prop::collection::vec(
                    (
                        0..n,
                        0..n,
                        prop::collection::vec(piece(), 0..3).prop_map(|v| v.concat()),
                    ),
                    0..12,
                )
                .prop_map(move |raw| {
                    let mut pts: Vec<(usize, usize, String)> = raw
                        .into_iter()
                        .map(|(a, b, t)| {
                            let (a, b) = (bounds[a.min(b)], bounds[a.max(b)]);
                            (a, b, t)
                        })
                        .collect();
                    pts.sort_by_key(|p| (p.0, p.1));
                    // Sorted, apart from each other (as a change set's
                    // edits are).
                    let mut out: Vec<(std::ops::Range<usize>, String)> = Vec::new();
                    for (a, b, t) in pts {
                        if out.last().is_none_or(|(r, _)| a > r.end) {
                            out.push((a..b, t));
                        }
                    }
                    out
                });
                (Just(s), edits)
            })
    }

    proptest! {
        /// Applied in order by a server, the content changes give the text
        /// Flash has after the change set, in both encodings.
        #[test]
        fn a_server_applying_the_changes_in_order_gets_flashs_text(
            (s, edits) in text_and_edits(),
        ) {
            let changes = ChangeSet::from_edits(s.len(), edits.iter().map(|(r, t)| (r.clone(), t.as_str())));
            let Ok(changes) = changes else { return Ok(()) };
            let mut after = s.clone();
            for (r, t) in edits.iter().rev() {
                after.replace_range(r.clone(), t);
            }
            let c = Change { revision: Revision::ZERO, before: Text::from(s.as_str()), changes };
            for enc in [Encoding::Utf8, Encoding::Utf16] {
                let mut server = s.clone();
                apply(&mut server, &content_changes(&c, enc), enc);
                prop_assert_eq!(&server, &after, "{:?}", enc);
            }
        }
    }
}
