//! Highlight captures over rope chunks, flattened into disjoint spans.

use std::ops::{ControlFlow, Range};
use std::sync::atomic::{AtomicBool, Ordering};

use flash_core::Text;
use flash_core::syntax::Span;
use streaming_iterator::StreamingIterator;
use tree_sitter::{Node, Query, QueryCursor, QueryCursorOptions, QueryCursorState, Tree};

/// In-progress matches a query cursor keeps at first (Tree-sitter drops
/// the oldest beyond it; highlighting a window usually needs few at once).
const MATCH_LIMIT: u32 = 256;
/// The largest limit a window is retried with (Stage 10b): each retry
/// multiplies the limit by [`LIMIT_STEP`]. Past it, what was found is kept.
const MAX_MATCH_LIMIT: u32 = 1 << 17;
const LIMIT_STEP: u32 = 8;

/// A query cursor's progress check: stops the query once `cancel` is set
/// (a closed document, a stopping worker; owner syntax review).
pub(crate) fn stop_on(
    cancel: &AtomicBool,
) -> impl FnMut(&QueryCursorState) -> ControlFlow<()> + '_ {
    move |_| {
        if cancel.load(Ordering::Relaxed) {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    }
}

/// The highlights of `windows` (sorted, disjoint) of `tree` over `text`:
/// sorted, disjoint spans, each inside its window. `None` once `cancel`
/// is set.
pub(crate) fn highlight(
    cursor: &mut QueryCursor,
    query: &Query,
    tree: &Tree,
    text: &Text,
    windows: &[Range<usize>],
    cancel: &AtomicBool,
) -> Option<Vec<Span>> {
    let mut progress = stop_on(cancel);
    let mut out = Vec::new();
    let mut captures: Vec<(usize, usize, u32, u32)> = Vec::with_capacity(256);
    let drawn: Vec<bool> = query
        .capture_names()
        .iter()
        .map(|n| is_highlight(n))
        .collect();
    for window in windows {
        if window.is_empty() {
            continue;
        }
        // A window with more matches in progress at once than the limit
        // (deeply nested code) would silently lose some: it is run again
        // with a larger limit (Stage 10b).
        let mut limit = MATCH_LIMIT;
        loop {
            captures.clear();
            cursor.set_match_limit(limit);
            cursor.set_byte_range(window.clone());
            let provider = |node: Node| text.byte_chunks(node.byte_range());
            let options = QueryCursorOptions::new().progress_callback(&mut progress);
            let mut matches =
                cursor.captures_with_options(query, tree.root_node(), provider, options);
            while let Some((m, i)) = matches.next() {
                let c = m.captures[*i];
                if !drawn.get(c.index as usize).copied().unwrap_or(false) {
                    continue;
                }
                let (start, end) = (c.node.start_byte(), c.node.end_byte());
                captures.push((start, end, precedence(m.pattern_index), c.index));
            }
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            if !cursor.did_exceed_match_limit() || limit >= MAX_MATCH_LIMIT {
                break;
            }
            limit = limit.saturating_mul(LIMIT_STEP);
        }
        for mut span in flatten(&mut captures) {
            span.start = span.start.max(window.start);
            span.end = span.end.min(window.end);
            if span.start < span.end {
                out.push(span);
            }
        }
    }
    Some(out)
}

/// Whether capture `name` is a highlight: not a helper a predicate reads
/// (`@_name`), a spell-check marker, or an injection's or a scope
/// analysis's bookkeeping, which would otherwise draw (and, as an inner
/// node's capture, hide the real highlight).
pub(crate) fn is_highlight(name: &str) -> bool {
    !(name.starts_with('_')
        || matches!(name, "spell" | "nospell" | "conceal")
        || name.starts_with("injection.")
        || name.starts_with("local."))
}

/// The `flatten` rank of a capture by pattern `pattern_index`: of the
/// patterns capturing one node, the LAST in the query wins, as in
/// Tree-sitter's reference highlighter, so a query lists general rules
/// (`(identifier) @variable`) before specific ones (`@function.method`).
/// Every query in `queries/*/highlights.scm` is written for this rule.
pub(crate) fn precedence(pattern_index: usize) -> u32 {
    u32::MAX - u32::try_from(pattern_index).unwrap_or(u32::MAX)
}

/// Flattens captures `(start, end, rank, capture)` (nested or disjoint,
/// as a tree's nodes are) into disjoint spans in order: inside a node,
/// an inner node's capture wins; for one node captured by several
/// patterns, the lowest `rank` wins ([`highlight`] ranks by
/// [`precedence`], so it is the last pattern), and for one pattern's two
/// captures of it, the lower capture index.
/// Adjacent spans of one capture merge; empty captures are dropped.
/// O(c log c).
pub fn flatten(captures: &mut Vec<(usize, usize, u32, u32)>) -> Vec<Span> {
    captures.retain(|c| c.0 < c.1);
    // The capture index last, so one node captured twice by one pattern
    // keeps the same capture every time (owner audit).
    captures.sort_unstable_by(|a, b| {
        a.0.cmp(&b.0)
            .then(b.1.cmp(&a.1))
            .then(a.2.cmp(&b.2))
            .then(a.3.cmp(&b.3))
    });
    captures.dedup_by(|later, earlier| (later.0, later.1) == (earlier.0, earlier.1));
    let mut out: Vec<Span> = Vec::with_capacity(captures.len());
    let mut emit = |start: usize, end: usize, capture: u32| {
        if start >= end {
            return;
        }
        match out.last_mut() {
            Some(last) if last.end == start && last.capture == capture => last.end = end,
            _ => out.push(Span {
                start,
                end,
                capture,
            }),
        }
    };
    // Open captures (end, capture), innermost last; `pos`: drawn up to.
    let mut stack: Vec<(usize, u32)> = Vec::with_capacity(16);
    let mut pos = 0;
    for &(start, end, _, capture) in captures.iter() {
        while let Some(&(e, c)) = stack.last() {
            if e > start {
                break;
            }
            emit(pos, e, c);
            pos = pos.max(e);
            stack.pop();
        }
        if let Some(&(_, c)) = stack.last() {
            emit(pos, start, c);
        }
        pos = pos.max(start);
        // Nodes nest; clamp a capture that would outlive its parent.
        let end = stack.last().map_or(end, |&(e, _)| end.min(e));
        stack.push((end, capture));
    }
    while let Some((e, c)) = stack.pop() {
        emit(pos, e, c);
        pos = pos.max(e);
    }
    out
}
