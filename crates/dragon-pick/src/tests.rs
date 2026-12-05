use std::sync::atomic::AtomicBool;

use super::*;

fn go<S: AsRef<str>>(query: &str, chunks: &[&[S]], limit: usize) -> Ranked {
    rank(query, chunks, limit, &AtomicBool::new(false)).expect("not cancelled")
}

fn items(r: &Ranked) -> Vec<u32> {
    r.rows.iter().map(|row| row.item).collect()
}

#[test]
fn ranking_puts_better_matches_first() {
    let labels = ["foo_bar", "fob", "xfxbx", "nothing"];
    let r = go("fb", &[&labels], 10);
    assert_eq!(r.matched, 3);
    assert!(matches!(r.rows[0].item, 0 | 1), "{:?}", items(&r));
    assert!(!items(&r).contains(&3));
    assert!(r.rows.windows(2).all(|w| w[0].score >= w[1].score));
}

#[test]
fn an_empty_query_keeps_the_item_order() {
    let labels = ["c", "a", "b"];
    let r = go("", &[&labels], 10);
    assert_eq!((items(&r), r.matched), (vec![0, 1, 2], 3));
    assert!(r.rows.iter().all(|row| row.highlights.is_empty()));
}

#[test]
fn ties_keep_the_item_order() {
    let labels = ["same", "other", "same"];
    let r = go("sa", &[&labels], 10);
    assert_eq!(items(&r), [0, 2]);
}

#[test]
fn items_are_counted_across_chunks() {
    let r = go("b", &[&["a"][..], &["b", "ab"][..]], 10);
    let mut got = items(&r);
    got.sort_unstable();
    assert_eq!(got, [1, 2]);
}

#[test]
fn the_limit_cuts_rows_not_the_count() {
    let labels = vec!["abc"; 5000];
    let r = go("a", &[&labels], 2000);
    assert_eq!((r.rows.len(), r.matched), (2000, 5000));
    // The kept rows are the first items (equal scores keep item order).
    assert_eq!(items(&r), (0..2000).collect::<Vec<u32>>());
}

#[test]
fn a_long_list_is_ranked_across_match_chunks() {
    // More than one MATCH_CHUNK: the best item is in the second slice.
    let mut labels = vec!["zzzz xq"; MATCH_CHUNK + 10];
    labels[MATCH_CHUNK + 5] = "xq";
    let r = go("xq", &[&labels], 5);
    assert_eq!(r.matched, MATCH_CHUNK + 10);
    assert_eq!(r.rows[0].item as usize, MATCH_CHUNK + 5);
}

#[test]
fn a_cancelled_job_returns_none() {
    let labels = ["a"];
    assert!(rank("a", &[&labels], 10, &AtomicBool::new(true)).is_none());
}

#[test]
fn highlights_are_byte_offsets_in_the_label() {
    let r = go("ab", &[&["xaéb"]], 10);
    assert_eq!(r.rows[0].highlights, [1, 4]);
    let r = go("ab", &[&["xab"]], 10);
    assert_eq!(r.rows[0].highlights, [1, 2]);
}

#[test]
fn query_atoms_work() {
    let r = go("!foo", &[&["foo.rs", "bar.rs"]], 10);
    assert_eq!(items(&r), [1]);
    let r = go("^src", &[&["src/a", "a/src"]], 10);
    assert_eq!(items(&r), [0]);
}

/// The kept rows across many prunes (more matches than twice the limit
/// and a match chunk) are exactly the best `limit` by score, ties by
/// item order, as one sort of every match gives.
#[test]
fn pruning_keeps_exactly_the_best_rows() {
    let labels: Vec<String> = (0..40_000u32)
        .map(|i| {
            // Scores spread by how close the match is.
            let gap = "_".repeat((i.wrapping_mul(2_654_435_761) % 7) as usize);
            format!("x{gap}q{i}")
        })
        .collect();
    let all = go("xq", &[&labels], usize::MAX);
    let mut reference: Vec<(u16, u32)> = all.rows.iter().map(|r| (r.score, r.item)).collect();
    reference.sort_unstable_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    reference.truncate(3_000);
    let r = go("xq", &[&labels], 3_000);
    let got: Vec<(u16, u32)> = r.rows.iter().map(|r| (r.score, r.item)).collect();
    assert_eq!(r.matched, all.matched);
    assert_eq!(got, reference);
}
