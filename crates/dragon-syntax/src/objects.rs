// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.
//
// Ported from Helix (https://github.com/helix-editor/helix), tag 25.07.1,
// commit a05c151bb6e8e9c65ec390b0ae2afe7a5efd619b: helix-core/src/
// textobject.rs (`textobject_treesitter`) and movement.rs
// (`goto_treesitter_object`), and the grouping of `TextObjectQuery`'s
// `capture_nodes`. Changed from Helix: byte offsets on `Text`, answered on
// the syntax worker for every range of a query at once. The full licence
// is in LICENSES/MPL-2.0.txt.

//! Tree-sitter text objects (Stage 11b-2): the answer to an
//! [`ObjectQuery`] from the document's tree and its language's ported
//! `textobjects.scm`.

use std::cmp::Reverse;
use std::sync::atomic::{AtomicBool, Ordering};

use dragon_core::syntax::{ObjectAnswer, ObjectKind, ObjectQuery};
use dragon_core::{Direction, Text};
use streaming_iterator::StreamingIterator;
use tree_sitter::{Node, Query, QueryCursor, QueryCursorOptions, Tree};

use crate::grammars::grammar;

/// `language`'s textobject query compiled, `None` if it has none.
pub(crate) fn query(language: &str) -> Option<Result<Query, String>> {
    let g = grammar(language)?;
    let source = g.textobjects?;
    Some(Query::new(&(g.language)(), source).map_err(|e| e.to_string()))
}

/// The ranges `name` captures, one per match: a capture with several
/// nodes in one match (a quantifier, or a name used twice) spans from its
/// first node's start to its last node's end.
/// `None` once `cancel` is set.
fn captured(
    query: &Query,
    tree: &Tree,
    text: &Text,
    index: u32,
    cancel: &AtomicBool,
) -> Option<Vec<(usize, usize)>> {
    let mut cursor = QueryCursor::new();
    let provider = |node: Node| text.byte_chunks(node.byte_range());
    let mut progress = crate::highlight::stop_on(cancel);
    let options = QueryCursorOptions::new().progress_callback(&mut progress);
    let mut matches = cursor.matches_with_options(query, tree.root_node(), provider, options);
    let mut out = Vec::new();
    while let Some(m) = matches.next() {
        let span = m
            .captures
            .iter()
            .filter(|c| c.index == index)
            .map(|c| (c.node.start_byte(), c.node.end_byte()))
            .reduce(|(a, b), (s, e)| (a.min(s), b.max(e)));
        out.extend(span);
    }
    (!cancel.load(Ordering::Relaxed)).then_some(out)
}

/// The cursor of (anchor, head): the head's grapheme start, as
/// `Range::cursor`.
fn cursor_of(text: &Text, (anchor, head): (usize, usize)) -> usize {
    if head > anchor {
        text.move_graphemes(head, 1, Direction::Backward)
            .unwrap_or(head)
            .max(anchor)
    } else {
        head
    }
}

/// Answers `q` over `tree`; `query` is the language's textobject query.
/// `None` once `cancel` is set.
pub(crate) fn answer(
    query: Option<&Query>,
    tree: &Tree,
    text: &Text,
    q: &ObjectQuery,
    cancel: &AtomicBool,
) -> Option<ObjectAnswer> {
    let missing = || ObjectAnswer {
        id: q.id,
        ranges: vec![None; q.ranges.len()],
        missing: true,
        nodes: Vec::new(),
    };
    if q.kind == ObjectKind::Node {
        return Some(node_answer(tree, q));
    }
    let names: Vec<String> = match q.kind {
        ObjectKind::Select { around } => {
            vec![format!(
                "{}.{}",
                q.object,
                if around { "around" } else { "inside" }
            )]
        }
        ObjectKind::Goto { .. } => ["movement", "around", "inside"]
            .iter()
            .map(|t| format!("{}.{t}", q.object))
            .collect(),
        ObjectKind::Node => unreachable!("answered above"),
    };
    let Some(query) = query else {
        return Some(missing());
    };
    // Helix's `capture_nodes_any`: the first of the names the query has.
    let Some(index) = names.iter().find_map(|n| query.capture_index_for_name(n)) else {
        return Some(missing());
    };
    let nodes = captured(query, tree, text, index, cancel)?;
    let ranges = resolve(text, nodes, &q.ranges, q.kind, q.count);
    Some(ObjectAnswer {
        id: q.id,
        ranges,
        missing: false,
        nodes: Vec::new(),
    })
}

/// The named nodes around the first range's head, innermost first, at
/// most [`MAX_NODE_DEPTH`](dragon_core::syntax::MAX_NODE_DEPTH) (Stage 13c).
fn node_answer(tree: &Tree, q: &ObjectQuery) -> ObjectAnswer {
    let mut nodes = Vec::new();
    if let Some(&(_, at)) = q.ranges.first() {
        let mut node = tree.root_node().named_descendant_for_byte_range(at, at);
        while let Some(n) = node {
            if nodes.len() >= dragon_core::syntax::MAX_NODE_DEPTH {
                break;
            }
            if n.is_named() {
                nodes.push(dragon_core::syntax::SyntaxNode {
                    kind: n.kind().to_owned(),
                    start: n.start_byte(),
                    end: n.end_byte(),
                });
            }
            node = n.parent();
        }
    }
    ObjectAnswer {
        id: q.id,
        ranges: vec![None; q.ranges.len()],
        missing: false,
        nodes,
    }
}

/// The answer for each of `ranges` from the captured `nodes` (in match
/// order), as Helix 25.07.1's rules:
/// - select: the smallest node containing the range's cursor (the first
///   in match order among equally small ones);
/// - goto forward: `count` times, the node with the least start after the
///   cursor (ties: the longer); backward: the greatest end before it
///   (ties: the earlier start); a step that finds nothing new stops.
///
/// A node ending at (or starting past) the text's end is refused.
///
/// O((nodes + ranges) log nodes + steps log nodes): the nodes are sorted
/// once and each answer is a binary search, or for selects one sweep of
/// the cursors in order with a heap of the nodes open there
/// (independent review of `879ec5b`: scanning every node per range and
/// per step was quadratic, 1.2 s for `99999 ] f` over 40 000 functions,
/// on the worker that highlights every document).
pub(crate) fn resolve(
    text: &Text,
    nodes: Vec<(usize, usize)>,
    ranges: &[(usize, usize)],
    kind: ObjectKind,
    count: usize,
) -> Vec<Option<(usize, usize)>> {
    let len = text.byte_len();
    let usable = |&(s, e): &(usize, usize)| s < len && e < len;
    match kind {
        ObjectKind::Node => vec![None; ranges.len()],
        ObjectKind::Select { .. } => {
            use std::collections::BinaryHeap;
            // Node indices by start; cursors by position.
            let mut by_start: Vec<usize> = (0..nodes.len()).collect();
            by_start.sort_by_key(|&i| nodes[i].0);
            let mut cursors: Vec<(usize, usize)> = ranges
                .iter()
                .enumerate()
                .map(|(i, &r)| (cursor_of(text, r), i))
                .collect();
            cursors.sort_unstable();
            let mut out = vec![None; ranges.len()];
            // The open nodes, smallest (then first matched) on top; a node
            // ending at or before the cursor is popped when it surfaces
            // (cursors only move on, so it stays closed).
            let mut open: BinaryHeap<Reverse<(usize, usize)>> = BinaryHeap::new();
            let mut next = 0;
            for (pos, i) in cursors {
                while next < by_start.len() && nodes[by_start[next]].0 <= pos {
                    let n = by_start[next];
                    open.push(Reverse((nodes[n].1 - nodes[n].0, n)));
                    next += 1;
                }
                while let Some(&Reverse((_, n))) = open.peek() {
                    if nodes[n].1 > pos {
                        break;
                    }
                    open.pop();
                }
                out[i] = open.peek().map(|&Reverse((_, n))| nodes[n]).filter(usable);
            }
            out
        }
        ObjectKind::Goto { forward } => {
            let mut sorted = nodes;
            if forward {
                sorted.sort_unstable_by_key(|&(s, e)| (s, Reverse(e)));
            } else {
                sorted.sort_unstable_by_key(|&(s, e)| (e, Reverse(s)));
            }
            ranges
                .iter()
                .map(|&range| {
                    let mut last = range;
                    for _ in 0..count.max(1) {
                        let pos = cursor_of(text, last);
                        let next = if forward {
                            let i = sorted.partition_point(|&(s, _)| s <= pos);
                            sorted.get(i).copied()
                        } else {
                            let i = sorted.partition_point(|&(_, e)| e < pos);
                            i.checked_sub(1).map(|i| sorted[i])
                        };
                        match next.filter(usable) {
                            Some(r) if r != last => last = r,
                            _ => break,
                        }
                    }
                    (last != range).then_some(last)
                })
                .collect()
        }
    }
}

/// The scans [`resolve`] replaced (every node per range and per step), for
/// its equivalence test.
#[cfg(test)]
pub(crate) fn resolve_by_scan(
    text: &Text,
    nodes: Vec<(usize, usize)>,
    ranges: &[(usize, usize)],
    kind: ObjectKind,
    count: usize,
) -> Vec<Option<(usize, usize)>> {
    let len = text.byte_len();
    let usable = |&(s, e): &(usize, usize)| s < len && e < len;
    ranges
        .iter()
        .map(|&range| match kind {
            ObjectKind::Node => None,
            ObjectKind::Select { .. } => {
                let pos = cursor_of(text, range);
                nodes
                    .iter()
                    .copied()
                    .filter(|&(s, e)| s <= pos && pos < e)
                    .min_by_key(|&(s, e)| e - s)
                    .filter(usable)
            }
            ObjectKind::Goto { forward } => {
                let mut last = range;
                for _ in 0..count.max(1) {
                    let pos = cursor_of(text, last);
                    let next = if forward {
                        nodes
                            .iter()
                            .copied()
                            .filter(|&(s, _)| s > pos)
                            .min_by_key(|&(s, e)| (s, Reverse(e)))
                    } else {
                        nodes
                            .iter()
                            .copied()
                            .filter(|&(_, e)| e < pos)
                            .max_by_key(|&(s, e)| (e, Reverse(s)))
                    };
                    match next.filter(usable) {
                        Some(r) if r != last => last = r,
                        _ => break,
                    }
                }
                (last != range).then_some(last)
            }
        })
        .collect()
}
