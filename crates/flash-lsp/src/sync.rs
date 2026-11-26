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

/// Whether `at` falls between a CR and the LF after it in `text`: no LSP
/// position names it (a spec-following server ends the line before the
/// CR and clamps a character past it there).
fn inside_crlf(text: &Text, at: usize) -> bool {
    at > 0
        && at < text.byte_len()
        && text
            .byte_chunks(at - 1..at + 1)
            .flatten()
            .copied()
            .eq(*b"\r\n")
}

/// `change` as `contentChanges`, last edit first, ranges in `enc` against
/// the text before it. An edit that starts or ends inside a CRLF is
/// widened over the whole CRLF, the kept CR or LF sent again with its
/// text, so a server that follows the protocol's line rule ends up with
/// the editor's text (Stage 10b). O(edits · (log n + their lines'
/// prefixes)); O(edits · n) with `lone_cr` (the text before may have a
/// lone CR: [`may_add_lone_cr`]).
pub fn content_changes(change: &Change, enc: Encoding, lone_cr: bool) -> Vec<Value> {
    let before: &Text = &change.before;
    edits(change)
        .iter()
        .rev()
        .map(|e| {
            let (mut start, mut end) = (e.old, e.old + e.deleted);
            let mut text = std::borrow::Cow::Borrowed(e.inserted);
            if inside_crlf(before, start) {
                start -= 1;
                text = format!("\r{text}").into();
            }
            if inside_crlf(before, end) {
                end += 1;
                text = format!("{text}\n").into();
            }
            json!({
                "range": {
                    "start": position(to_position(before, start, enc, lone_cr)),
                    "end": position(to_position(before, end, enc, lone_cr)),
                },
                "text": text,
            })
        })
        .collect()
}

/// The lone CRs in `after`, the text `change` leaves, given `count`, the
/// number in its text before. Whether a CR is lone depends on it and the
/// next byte, so only CRs at an edit's deleted bytes or the byte before
/// them can change: those are recounted in the text before, and the
/// inserted bytes and the byte before them in `after` (windows of
/// touching edits are joined, so none is counted twice). O(edits +
/// edited bytes), where the latch it replaces turned on for good at any
/// inserted CR, an Enter in a CRLF text included (owner audit).
pub fn lone_crs_after(change: &Change, after: &Text, count: usize) -> usize {
    use flash_core::lsp::lone_crs;
    let (mut removed, mut added) = (0, 0);
    let (mut before_end, mut after_end) = (0, 0);
    // How far the edits so far moved later bytes.
    let (mut grown, mut shrunk) = (0, 0);
    for e in edits(change) {
        let start = e.old.saturating_sub(1).max(before_end);
        before_end = before_end.max(e.old + e.deleted);
        removed += lone_crs(&change.before, start..before_end);
        let new = e.old + grown - shrunk;
        let start = new.saturating_sub(1).max(after_end);
        after_end = after_end.max(new + e.inserted.len());
        added += lone_crs(after, start..after_end);
        grown += e.inserted.len();
        shrunk += e.deleted;
    }
    debug_assert!(removed <= count, "{removed} lone CRs removed of {count}");
    count.saturating_sub(removed) + added
}

/// The whole text as one content change.
pub fn full_change(text: &Text) -> Vec<Value> {
    vec![json!({ "text": text.to_string() })]
}

#[cfg(test)]
mod tests {
    use flash_core::lsp::has_lone_cr;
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

    /// The protocol's line rule: `\n`, `\r\n` and a lone `\r` end a line.
    fn offset(s: &str, line: u64, character: u64, enc: Encoding) -> usize {
        let b = s.as_bytes();
        let mut start = 0;
        for _ in 0..line {
            match s[start..].find(['\n', '\r']) {
                None => start = s.len(),
                Some(i) if b[start + i] == b'\r' && b.get(start + i + 1) == Some(&b'\n') => {
                    start += i + 2;
                }
                Some(i) => start += i + 1,
            }
        }
        let mut units = 0;
        for (i, c) in s[start..].char_indices() {
            if c == '\n' || c == '\r' || units >= character as usize {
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
        let changes = content_changes(&c, Encoding::Utf8, has_lone_cr(&c.before));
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
        let changes = content_changes(&c, Encoding::Utf16, has_lone_cr(&c.before));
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

    #[test]
    fn review_a_lone_cr_ends_a_line_for_the_server() {
        // Owner review 5: in `foo\rbar` the start of `bar` was sent as
        // (0, 4); a lone CR ends a line in the protocol, so it is (1, 0).
        let c = change("foo\rbar", &[(4..4, "X")]);
        for enc in [Encoding::Utf8, Encoding::Utf16] {
            let changes = content_changes(&c, enc, has_lone_cr(&c.before));
            assert_eq!(
                changes[0]["range"]["start"],
                json!({"line": 1, "character": 0})
            );
            let mut s = "foo\rbar".to_owned();
            apply(&mut s, &changes, enc);
            assert_eq!(s, "foo\rXbar");
        }
    }

    fn lone_crs_in(s: &str) -> usize {
        flash_core::lsp::lone_crs(&Text::from(s), 0..s.len())
    }

    #[test]
    fn the_lone_cr_count_follows_each_edit() {
        // (before, edits, lone CRs after)
        type Edits<'a> = &'a [(std::ops::Range<usize>, &'a str)];
        let cases: &[(&str, Edits, usize)] = &[
            // Enter in a CRLF text, at a line end and at the start.
            ("a\r\nb", &[(1..1, "\r\n")], 0),
            ("a\r\nb", &[(0..0, "\r\n")], 0),
            // Parting a CR from its LF, by an insert or a deletion.
            ("a\r\nb", &[(2..2, "x")], 1),
            ("a\r\nb", &[(2..3, "")], 1),
            // A CR inserted before an existing LF is not lone.
            ("a\nb", &[(1..1, "\r")], 0),
            ("a\nb", &[(1..1, "\r\r")], 1),
            // Removing or completing a lone CR.
            ("a\rb\rc", &[(1..2, "")], 1),
            ("a\rb", &[(2..2, "\n")], 0),
            ("a\rb", &[(2..3, "\n")], 0),
            // A trailing CR is lone; adjacent edits share a window.
            ("ab", &[(2..2, "\r")], 1),
            ("a\rb\r", &[(1..2, "\r\n"), (2..4, "")], 0),
            ("\r\r", &[(0..1, ""), (1..1, "\n")], 1), // "\n\r"
        ];
        for &(before, edits, want) in cases {
            let c = change(before, edits);
            let mut after = before.to_owned();
            for (r, t) in edits.iter().rev() {
                after.replace_range(r.clone(), t);
            }
            assert_eq!(lone_crs_in(&after), want, "{before:?} {edits:?}");
            let got = lone_crs_after(&c, &Text::from(after.as_str()), lone_crs_in(before));
            assert_eq!(got, want, "{before:?} {edits:?} -> {after:?}");
        }
    }

    fn piece() -> impl Strategy<Value = &'static str> {
        prop::sample::select(vec!["a", "é", "😀", "\n", "\r\n", "\r", "老", "xy", ""])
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
        /// The count updated from the edited windows is the whole text's
        /// recount, also for edits that touch each other.
        #[test]
        fn the_updated_lone_cr_count_is_a_recount(
            s in prop::collection::vec(
                prop::sample::select(vec!["a", "\n", "\r", "\r\n"]), 0..30,
            ).prop_map(|v| v.concat()),
            raw in prop::collection::vec(
                (0..40usize, 0..3usize, prop::sample::select(vec!["", "x", "\n", "\r", "\r\n", "\n\r"])),
                0..8,
            ),
        ) {
            let mut edits: Vec<(std::ops::Range<usize>, &str)> = Vec::new();
            let mut pts: Vec<(usize, usize, &str)> = raw
                .into_iter()
                .map(|(a, n, t)| (a.min(s.len()), (a + n).min(s.len()), t))
                .collect();
            pts.sort_by_key(|p| (p.0, p.1));
            for (a, b, t) in pts {
                if edits.last().is_none_or(|(r, _)| a >= r.end) {
                    edits.push((a..b, t));
                }
            }
            let Ok(changes) = ChangeSet::from_edits(s.len(), edits.iter().cloned()) else {
                return Ok(());
            };
            let mut after = s.clone();
            for (r, t) in edits.iter().rev() {
                after.replace_range(r.clone(), t);
            }
            let c = Change { revision: Revision::ZERO, before: Text::from(s.as_str()), changes };
            prop_assert_eq!(
                lone_crs_after(&c, &Text::from(after.as_str()), lone_crs_in(&s)),
                lone_crs_in(&after),
                "{:?} {:?} -> {:?}", s, edits, after
            );
        }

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
                apply(&mut server, &content_changes(&c, enc, has_lone_cr(&c.before)), enc);
                prop_assert_eq!(&server, &after, "{:?}", enc);
            }
        }
    }

    /// A server that follows the protocol's line rule: a line ends at
    /// `\r\n`, `\n` or `\r`, and a character past the line's content is
    /// clamped to its end (before the terminator).
    fn spec_offset(s: &str, line: u64, character: u64, enc: Encoding) -> usize {
        let b = s.as_bytes();
        let mut start = 0;
        for _ in 0..line {
            match b[start..].iter().position(|&c| c == b'\n' || c == b'\r') {
                Some(i) if b[start + i] == b'\r' && b.get(start + i + 1) == Some(&b'\n') => {
                    start += i + 2
                }
                Some(i) => start += i + 1,
                None => return s.len(),
            }
        }
        let mut units = 0;
        for (i, c) in s[start..].char_indices() {
            if c == '\n' || c == '\r' || units >= character as usize {
                return start + i;
            }
            units += match enc {
                Encoding::Utf8 => c.len_utf8(),
                Encoding::Utf16 => c.len_utf16(),
            };
        }
        s.len()
    }

    fn apply_spec(s: &mut String, changes: &[Value], enc: Encoding) {
        for c in changes {
            let range = &c["range"];
            let at = |p: &Value| {
                spec_offset(
                    s,
                    p["line"].as_u64().unwrap(),
                    p["character"].as_u64().unwrap(),
                    enc,
                )
            };
            let (a, b) = (at(&range["start"]), at(&range["end"]));
            s.replace_range(a..b.max(a), c["text"].as_str().unwrap());
        }
    }

    /// Stage 10b (Stage 10 review): an edit that starts or ends between a
    /// CRLF's CR and LF has no position a spec-following server can take
    /// (it clamps to the line's end, before the CR). The change is widened
    /// over the whole CRLF, with the kept byte sent again, so the server's
    /// text stays the editor's.
    #[test]
    fn edits_inside_a_crlf_keep_a_spec_server_in_step() {
        type Edits<'a> = &'a [(std::ops::Range<usize>, &'a str)];
        let cases: &[(&str, Edits<'_>)] = &[
            ("a\r\nb", &[(2..3, "")]),
            ("a\r\nb", &[(2..2, "X")]),
            ("a\r\nb", &[(1..2, "")]),
            ("a\r\nb\r\nc", &[(2..2, "X"), (5..6, "Y")]),
            ("a\r\nb\r\n", &[(2..6, "Z")]),
            ("é\r\n😀\r\nz", &[(3..3, "\r"), (9..10, "")]),
        ];
        for enc in [Encoding::Utf8, Encoding::Utf16] {
            for (before, edits) in cases {
                let c = change(before, edits);
                let mut after = before.to_string();
                for (r, t) in edits.iter().rev() {
                    after.replace_range(r.clone(), t);
                }
                let mut server = before.to_string();
                apply_spec(
                    &mut server,
                    &content_changes(&c, enc, has_lone_cr(&c.before)),
                    enc,
                );
                assert_eq!(server, after, "{before:?} {edits:?} {enc:?}");
            }
        }
    }
}
