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
        ..MarkerSpec::new(x.min(y), x.max(y), Namespace::at(1), Owner::CONFIG)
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
    let whole = deleted_runs(c).iter().any(|&(a, b)| {
        if m.start == m.end {
            a < m.start && m.start < b
        } else {
            a <= m.start && m.end <= b
        }
    });
    if whole && m.on_delete == OnDelete::Invalidate {
        return None;
    }
    let start = c.map_pos(m.start, m.start_gravity).unwrap();
    let end = c.map_pos(m.end, m.end_gravity).unwrap();
    // A collapsed marker is empty at its start.
    Some((start, if whole { start } else { end.max(start) }))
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
    fn mapping_matches_the_model((s, c, wants, queries) in case(), chunk in 2usize..9) {
        let t = Text::from(s.as_str());
        let mut m = Markers::with_chunk_max(chunk);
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
        chunk in prop_oneof![Just(2usize), Just(5), Just(64), Just(512)],
    ) {
        let t = Text::from("x".repeat(2400).as_str());
        let mut m = Markers::with_chunk_max(chunk);
        m.add_all(&t, spans.iter().map(|&(s, l)| MarkerSpec::new(s, s + l, Namespace::at(1), Owner::CONFIG)))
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

/// A tiny deterministic generator for the sequence test.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0 >> 33
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

/// A random edit of `s` (char boundaries): a few non-overlapping
/// deletions and insertions.
fn random_change(s: &str, rng: &mut Rng) -> ChangeSet {
    let bounds: Vec<usize> = (0..=s.len()).filter(|&i| s.is_char_boundary(i)).collect();
    let mut cuts: Vec<usize> = (0..rng.below(4) * 2)
        .map(|_| bounds[rng.below(bounds.len())])
        .collect();
    cuts.sort_unstable();
    let pieces = ["", "x", "é", "\n", "ab", "👩\u{200d}💻"];
    let edits: Vec<(std::ops::Range<usize>, &str)> = cuts
        .chunks(2)
        .filter(|p| p.len() == 2)
        .map(|p| (p[0]..p[1], pieces[rng.below(pieces.len())]))
        .collect();
    // Merge touching ranges away: keep only strictly separated ones.
    let mut kept: Vec<(std::ops::Range<usize>, &str)> = Vec::new();
    for e in edits {
        if kept.last().is_none_or(|k| k.0.end < e.0.start) {
            kept.push(e);
        }
    }
    ChangeSet::from_edits(s.len(), kept).unwrap()
}

proptest! {
    /// Many operations in a row, on a store with tiny chunks: adds,
    /// removals, edits (each checked against mapping the model's markers
    /// one by one) and queries.
    #[test]
    fn a_sequence_matches_the_model(seed in any::<u64>(), steps in 1usize..60, chunk in 2usize..6) {
        let mut rng = Rng(seed);
        let mut s = "hello wörld\nsecond line\n👩\u{200d}💻 third".to_owned();
        let mut m = Markers::with_chunk_max(chunk);
        // The model: id → (start, end, gravities, invalidate).
        let mut model: Vec<Marker> = Vec::new();
        for _ in 0..steps {
            let t = Text::from(s.as_str());
            match rng.below(5) {
                0 | 1 => {
                    let w = Want {
                        a: rng.next() as usize,
                        b: rng.next() as usize,
                        start_after: rng.below(2) == 0,
                        end_after: rng.below(2) == 0,
                        invalidate: rng.below(2) == 0,
                    };
                    let id = m.add(&t, spec_for(&s, w)).unwrap();
                    model.push(m.get(id).unwrap());
                }
                2 if !model.is_empty() => {
                    let gone = model.swap_remove(rng.below(model.len()));
                    prop_assert!(m.remove(gone.id));
                }
                _ => {
                    let c = random_change(&s, &mut rng);
                    let mut next = Vec::new();
                    for old in &model {
                        if let Some((start, end)) = super::proptests::model(&c, old) {
                            next.push(Marker { start, end, ..*old });
                        }
                    }
                    model = next;
                    m.map(&c);
                    s = super::super::changeset::reference::apply_ops(c.ops(), &s);
                }
            }
            prop_assert_eq!(m.len(), model.len());
            for k in &model {
                prop_assert_eq!(m.get(k.id), Some(*k));
            }
            let order: Vec<(usize, usize, MarkerId)> = m.iter().map(|k| (k.start, k.end, k.id)).collect();
            prop_assert!(order.windows(2).all(|w| (w[0].0, w[0].1) <= (w[1].0, w[1].1)), "{:?}", order);
            let (a, b) = (rng.below(s.len() + 2), rng.below(s.len() + 2));
            let (a, b) = (a.min(b), a.max(b));
            prop_assert_eq!(query(&m, a, b), query_model(&model, a, b));
        }
    }
}

/// What a marker is, without its store's tag: its key, range, gravities,
/// deletion policy and data.
type Seen = (Key, usize, usize, Assoc, Assoc, OnDelete, u64);

fn seen(k: Marker) -> Seen {
    (
        k.id.key,
        k.start,
        k.end,
        k.start_gravity,
        k.end_gravity,
        k.on_delete,
        k.data,
    )
}

fn seen_in(m: &Markers, a: usize, b: usize) -> Vec<Seen> {
    let mut out = Vec::new();
    m.for_each_in(a..=b, |k| out.push(seen(k)));
    out
}

proptest! {
    /// Stage 11c-1: `add_all`'s append path gives the store the rebuild
    /// gives: the same ids, markers, queries and largest ends, before and
    /// after an edit. Batches often lie after every marker (`tail`), as
    /// appended output does; removals let keys be reused.
    #[test]
    fn appending_matches_rebuilding(
        batches in prop::collection::vec(
            (prop::collection::vec((0usize..300, 0usize..40, want()), 0..30), any::<bool>()),
            1..8,
        ),
        removals in prop::collection::vec(any::<usize>(), 0..10),
        queries in prop::collection::vec((0usize..2400, 0usize..400), 1..10),
        chunk in prop_oneof![Just(2usize), Just(3), Just(8), Just(512)],
        c in changeset_for(&"x".repeat(2400)),
    ) {
        let s = "x".repeat(2400);
        let t = Text::from(s.as_str());
        let (mut fast, mut slow) = (Markers::with_chunk_max(chunk), Markers::with_chunk_max(chunk));
        let mut ids: Vec<(MarkerId, MarkerId)> = Vec::new();
        let mut end = 0;
        for (i, (spans, tail)) in batches.iter().enumerate() {
            // A tail batch starts at or after the last start so far.
            let base = if *tail { end } else { 0 };
            let specs: Vec<MarkerSpec> = spans
                .iter()
                .map(|&(start, len, w)| {
                    let start = (base + start).min(2000);
                    MarkerSpec {
                        data: w.a as u64,
                        ..spec_for(&s, Want { a: start, b: start + len, ..w })
                    }
                })
                .collect();
            end = specs.iter().map(|k| k.start).fold(end, usize::max);
            let a = fast.add_all(&t, specs.iter().copied()).unwrap();
            let b = slow.add_all_rebuilding(&t, specs.iter().copied()).unwrap();
            prop_assert_eq!(
                a.iter().map(|id| id.key).collect::<Vec<_>>(),
                b.iter().map(|id| id.key).collect::<Vec<_>>()
            );
            ids.extend(a.into_iter().zip(b));
            if let Some(&r) = removals.get(i).filter(|_| !ids.is_empty()) {
                let (x, y) = ids.swap_remove(r % ids.len());
                prop_assert_eq!(fast.remove(x), slow.remove(y));
            }
            fast.assert_consistent();
            slow.assert_consistent();
        }
        // Before an edit, then after it (ids of invalidated markers gone
        // from both).
        for round in 0..2 {
            prop_assert_eq!(fast.iter().map(seen).collect::<Vec<_>>(), slow.iter().map(seen).collect::<Vec<_>>(), "round {}", round);
            for &(x, y) in &ids {
                prop_assert_eq!(fast.get(x).map(seen), slow.get(y).map(seen));
            }
            for &(a, l) in &queries {
                prop_assert_eq!(seen_in(&fast, a, a + l), seen_in(&slow, a, a + l));
            }
            if round == 0 {
                fast.map(&c);
                slow.map(&c);
                fast.assert_consistent();
                slow.assert_consistent();
            }
        }
    }
}
