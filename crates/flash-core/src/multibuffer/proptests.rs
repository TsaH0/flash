//! Routing under random excerpts and edits (ADR-018): routed edits
//! applied to each content, joined, give what the edits give applied to
//! the joined text; an edit routing refuses touches a separator.

use proptest::prelude::*;

use super::*;

fn apply(text: &str, edits: &[(usize, usize, CompactString)]) -> String {
    let mut out = String::new();
    let mut at = 0;
    for (s, e, t) in edits {
        out.push_str(&text[at..*s]);
        out.push_str(t);
        at = *e;
    }
    out.push_str(&text[at..]);
    out
}

fn scene() -> impl Strategy<Value = (Vec<String>, Vec<(usize, usize, CompactString)>)> {
    prop::collection::vec("[ab\n]{0,6}", 0..5).prop_flat_map(|contents| {
        let len = join(contents.iter().map(String::as_str)).len();
        let edits =
            prop::collection::vec((0..=len, 0..4usize, "[xy\n]{0,2}"), 0..4).prop_map(move |raw| {
                // Sorted, disjoint edits inside the text.
                let mut raw = raw;
                raw.sort();
                let mut out: Vec<(usize, usize, CompactString)> = Vec::new();
                let mut floor = 0;
                for (s, n, t) in raw {
                    if s < floor || (s == floor && !out.is_empty() && out.last().unwrap().0 == s) {
                        continue;
                    }
                    let e = (s + n).min(len);
                    out.push((s, e, t.into()));
                    floor = e.max(s + 1);
                }
                out
            });
        (Just(contents), edits)
    })
}

proptest! {
    #[test]
    fn routed_edits_compose_with_join((contents, edits) in scene()) {
        let joined = join(contents.iter().map(String::as_str));
        let lens: Vec<usize> = contents.iter().map(String::len).collect();
        let starts = starts(&lens);
        match route(&lens, &edits) {
            Ok(routed) => {
                let mut each: Vec<String> = contents.clone();
                for (k, c) in each.iter_mut().enumerate() {
                    let mine: Vec<_> = routed
                        .iter()
                        .filter(|r| r.excerpt == k)
                        .map(|r| (r.start, r.end, r.text.clone()))
                        .collect();
                    *c = apply(c, &mine);
                }
                prop_assert_eq!(join(each.iter().map(String::as_str)), apply(&joined, &edits));
            }
            Err(Crossing { start, end }) => {
                // It touches a separator or lies past the last one.
                let touches = starts.iter().zip(&lens).any(|(&s, &l)| start <= s + l && s + l < end)
                    || starts.iter().zip(&lens).all(|(&s, &l)| start < s || start > s + l);
                prop_assert!(touches, "refused {start}..{end} in {joined:?}");
            }
        }
    }
}
