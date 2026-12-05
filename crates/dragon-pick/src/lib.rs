//! Ranking for Dragon's pickers (Stage 11c-2, DECISIONS 103): `frizbee`
//! over string slices, cancellable between slices, with no Dragon types,
//! so the editor's tests and the binary's picker worker share it.
//!
//! The query is `frizbee`'s: space-separated atoms, `'` substring, `^`
//! prefix, `$` suffix, `!` negation. Its defaults are Helix's behaviour:
//! no typos, smart case, ties in item order. An empty query keeps every
//! item, in order.

#![forbid(unsafe_code)]

use std::sync::atomic::{AtomicBool, Ordering};

use frizbee::{Config, Matcher};

/// Items matched between two looks at the cancel flag.
pub const MATCH_CHUNK: usize = 8192;

/// A ranking: the best rows, and how many items matched in all.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Ranked {
    pub rows: Vec<Row>,
    pub matched: usize,
}

/// One matched item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// The item's index, counted across the chunks in order.
    pub item: u32,
    pub score: u16,
    /// Byte offsets in the label of the matched chars' starts, ascending.
    pub highlights: Vec<u32>,
}

/// Ranks the labels of `chunks` (one list, split however the caller
/// keeps it) against `query`: the best `limit` rows by score, ties by
/// item order, with highlights for those rows only, and the count of
/// every match. `None` if `cancel` was set (checked every
/// [`MATCH_CHUNK`] items). Items past `u32::MAX` are not ranked.
pub fn rank<S: AsRef<str>>(
    query: &str,
    chunks: &[&[S]],
    limit: usize,
    cancel: &AtomicBool,
) -> Option<Ranked> {
    if cancel.load(Ordering::Relaxed) {
        return None;
    }
    if query.trim().is_empty() {
        let mut total: u64 = 0;
        let max_items = u64::from(u32::MAX) + 1;
        for chunk in chunks {
            total = total.saturating_add(chunk.len() as u64).min(max_items);
        }
        let matched = total as usize;
        let take = matched.min(limit);
        let rows = (0..take)
            .map(|i| Row {
                item: i as u32,
                score: 0,
                highlights: Vec::new(),
            })
            .collect();
        return Some(Ranked { rows, matched });
    }
    let mut matcher = Matcher::from_query(query, &Config::default());
    let prune_at = limit.saturating_mul(2).max(MATCH_CHUNK);
    // (score, item): the best kept so far.
    let mut best: Vec<(u16, u32)> = Vec::with_capacity(prune_at.min(MATCH_CHUNK * 2));
    let mut cutoff: Option<(u16, u32)> = None;
    let mut matched = 0;
    let mut base: u64 = 0;
    let order = |a: &(u16, u32), b: &(u16, u32)| b.0.cmp(&a.0).then(a.1.cmp(&b.1));
    'chunks: for chunk in chunks {
        for slice in chunk.chunks(MATCH_CHUNK) {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            for m in matcher.match_list(slice) {
                let Ok(item) = u32::try_from(base + u64::from(m.index)) else {
                    break 'chunks;
                };
                matched += 1;
                if limit > 0 {
                    let cand = (m.score, item);
                    if cutoff.is_none_or(|c| order(&cand, &c).is_lt()) {
                        best.push(cand);
                    }
                }
            }
            if limit > 0 && best.len() > prune_at {
                best.select_nth_unstable_by(limit - 1, order);
                best.truncate(limit);
                cutoff = Some(best[limit - 1]);
            }
            base += slice.len() as u64;
        }
    }
    if cancel.load(Ordering::Relaxed) {
        return None;
    }
    if limit > 0 && best.len() > limit {
        best.select_nth_unstable_by(limit, order);
        best.truncate(limit);
    }
    best.sort_unstable_by(order);
    best.truncate(limit);
    let mut starts: Vec<usize> = Vec::with_capacity(chunks.len());
    let mut acc = 0usize;
    for chunk in chunks {
        starts.push(acc);
        acc = acc.saturating_add(chunk.len());
    }
    let mut rows = Vec::with_capacity(best.len());
    for (score, item) in best {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let label = label_at(chunks, &starts, item);
        let highlights = matcher
            .match_one_indices(label, item)
            .map(|m| char_starts(label, m.indices))
            .unwrap_or_default();
        rows.push(Row {
            item,
            score,
            highlights,
        });
    }
    Some(Ranked { rows, matched })
}

/// The label of item `item`, counted across `chunks` using precomputed `starts`.
fn label_at<'a, S: AsRef<str>>(chunks: &[&'a [S]], starts: &[usize], item: u32) -> &'a str {
    let at = item as usize;
    let Some(ci) = starts.partition_point(|&s| s <= at).checked_sub(1) else {
        return "";
    };
    chunks[ci].get(at - starts[ci]).map_or("", AsRef::as_ref)
}

/// `frizbee`'s byte indices (in reverse, every byte of a matched
/// multi-byte char) as the ascending starts of the matched chars.
fn char_starts(label: &str, mut indices: Vec<u32>) -> Vec<u32> {
    for i in &mut indices {
        let mut at = (*i as usize).min(label.len());
        while !label.is_char_boundary(at) {
            at -= 1;
        }
        *i = at as u32;
    }
    indices.sort_unstable();
    indices.dedup();
    indices
}

#[cfg(test)]
mod tests;
