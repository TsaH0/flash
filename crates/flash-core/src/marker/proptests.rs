//! Markers against a naive model: every marker mapped one at a time with
//! `ChangeSet::map_pos`, deletions found by walking the ops, queries by
//! filtering everything.

use proptest::prelude::*;

use super::*;
use crate::changeset::Op;
use crate::strategies::{changeset_for, floor_boundary, text_strategy};

/// What a generated marker asks for: two offsets (snapped to char
/// boundaries and ordered), gravities, and the deletion policy.
#[derive(Debug, Clone, Copy)]
struct Want {
    a: usize,
    b: usize,
    start_after: bool,
    end_after: bool,
    invalidate: bool,
}

fn want() -> impl Strategy<Value = Want> {
    (
        any::<usize>(),
        any::<usize>(),
        any::<bool>(),
        any::<bool>(),
        any::<bool>(),
    )
        .prop_map(|(a, b, start_after, end_after, invalidate)| Want {
            a,
            b,
            start_after,
            end_after,
            invalidate,
        })
}

fn assoc(after: bool) -> Assoc {
    if after { Assoc::After } else { Assoc::Before }
}

fn spec_for(s: &str, w: Want) -> MarkerSpec {
    let n = s.len() + 1;
    let (x, y) = (floor_boundary(s, w.a % n), floor_boundary(s, w.b % n));
    MarkerSpec {
        start_gravity: assoc(w.start_after),
        end_gravity: assoc(w.end_after),
        on_delete: if w.invalidate {
            OnDelete::Invalidate
        } else {
            OnDelete::Collapse
        },
        data: w.a as u64,
        ..MarkerSpec::new(x.min(y), x.max(y), Namespace(1), Owner::CONFIG)
    }
}

/// The old spans `[start, end]` the ops delete, by walking them.
fn deleted_runs(c: &ChangeSet) -> Vec<(usize, usize)> {
    let mut runs = Vec::new();
    let mut old = 0;
    for op in c.ops() {
        match op {
            Op::Retain(n) => old += n,
            Op::Delete(n) => {
                runs.push((old, old + n));
                old += n;
            }
            Op::Insert(_) => {}
        }
    }
    runs
}

/// The model's image of one marker, or `None` if it is invalidated.
fn model(c: &ChangeSet, m: &Marker) -> Option<(usize, usize)> {
    if m.on_delete == OnDelete::Invalidate {
        let whole = deleted_runs(c).iter().any(|&(a, b)| {
            if m.start == m.end {
                a < m.start && m.start < b
            } else {
                a <= m.start && m.end <= b
            }
        });
        if whole {
            return None;
        }
    }
    let start = c.map_pos(m.start, m.start_gravity).unwrap();
    let end = c.map_pos(m.end, m.end_gravity).unwrap();
    Some((start, end.max(start)))
}

fn query_model(all: &[Marker], a: usize, b: usize) -> Vec<MarkerId> {
    let mut hits: Vec<&Marker> = all.iter().filter(|m| m.start <= b && m.end >= a).collect();
    hits.sort_by_key(|m| (m.start, m.end, m.id));
    hits.iter().map(|m| m.id).collect()
}

fn query(m: &Markers, a: usize, b: usize) -> Vec<MarkerId> {
    let mut out = Vec::new();
    m.for_each_in(a..=b, |k| out.push(k.id));
    out
}

fn case() -> impl Strategy<Value = (String, ChangeSet, Vec<Want>, Vec<(usize, usize)>)> {
    text_strategy(20).prop_flat_map(|s| {
        let c = changeset_for(&s);
        (
            Just(s),
            c,
            prop::collection::vec(want(), 0..60),
            prop::collection::vec((any::<usize>(), any::<usize>()), 1..8),
        )
    })
}

proptest! {
    /// One change: every marker where the model puts it, invalidated ones
    /// gone, the store sorted, and range queries equal to filtering.
    #[test]
    fn mapping_matches_the_model((s, c, wants, queries) in case()) {
        let t = Text::from(s.as_str());
        let mut m = Markers::default();
        let ids = m.add_all(&t, wants.iter().map(|&w| spec_for(&s, w))).unwrap();
        let before: Vec<Marker> = ids.iter().map(|&id| m.get(id).unwrap()).collect();
        m.map(&c);
        let mut expected = Vec::new();
        for old in &before {
            let got = m.get(old.id);
            match model(&c, old) {
                None => prop_assert!(got.is_none(), "{:?} should be gone", old),
                Some((start, end)) => {
                    let got = got.unwrap();
                    prop_assert_eq!((got.start, got.end), (start, end), "{:?}", old);
                    prop_assert_eq!(got.data, old.data);
                    expected.push(got);
                }
            }
        }
        prop_assert_eq!(m.len(), expected.len());
        let order: Vec<(usize, usize, MarkerId)> = m.iter().map(|k| (k.start, k.end, k.id)).collect();
        prop_assert!(order.windows(2).all(|w| w[0] < w[1]), "unsorted {:?}", order);
        let len = c.len_after();
        for (x, y) in queries {
            let (a, b) = (x % (len + 2), y % (len + 2));
            let (a, b) = (a.min(b), a.max(b));
            prop_assert_eq!(query(&m, a, b), query_model(&expected, a, b), "{}..={}", a, b);
        }
    }

    /// The interval tree alone, at sizes where it has several levels.
    #[test]
    fn queries_match_filtering(
        spans in prop::collection::vec((0usize..2000, 0usize..300), 0..400),
        queries in prop::collection::vec((0usize..2400, 0usize..400), 1..20),
    ) {
        let t = Text::from("x".repeat(2400).as_str());
        let mut m = Markers::default();
        m.add_all(&t, spans.iter().map(|&(s, l)| MarkerSpec::new(s, s + l, Namespace(1), Owner::CONFIG)))
            .unwrap();
        let all: Vec<Marker> = m.iter().collect();
        for (a, l) in queries {
            prop_assert_eq!(query(&m, a, a + l), query_model(&all, a, a + l));
        }
        // Removing every third keeps the index right.
        let mut i = 0;
        m.remove_where(|_| { i += 1; i % 3 == 0 });
        let all: Vec<Marker> = m.iter().collect();
        for a in (0..2400).step_by(97) {
            prop_assert_eq!(query(&m, a, a + 50), query_model(&all, a, a + 50));
        }
    }
}
