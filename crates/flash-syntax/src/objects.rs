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

use flash_core::syntax::{ObjectAnswer, ObjectKind, ObjectQuery};
use flash_core::{Direction, Text};
use streaming_iterator::StreamingIterator;
use tree_sitter::{Node, Query, QueryCursor, Tree};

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
fn captured(query: &Query, tree: &Tree, text: &Text, index: u32) -> Vec<(usize, usize)> {
    let mut cursor = QueryCursor::new();
    let provider = |node: Node| text.byte_chunks(node.byte_range());
    let mut matches = cursor.matches(query, tree.root_node(), provider);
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
    out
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
pub(crate) fn answer(
    query: Option<&Query>,
    tree: &Tree,
    text: &Text,
    q: &ObjectQuery,
) -> ObjectAnswer {
    let missing = || ObjectAnswer {
        id: q.id,
        ranges: vec![None; q.ranges.len()],
        missing: true,
    };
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
    };
    let Some(query) = query else {
        return missing();
    };
    // Helix's `capture_nodes_any`: the first of the names the query has.
    let Some(index) = names.iter().find_map(|n| query.capture_index_for_name(n)) else {
        return missing();
    };
    let nodes = captured(query, tree, text, index);
    let len = text.byte_len();
    // Helix refuses a node that ends at (or starts past) the text's end.
    let usable = |&(s, e): &(usize, usize)| s < len && e < len;
    let ranges = q
        .ranges
        .iter()
        .map(|&range| match q.kind {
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
                for _ in 0..q.count.max(1) {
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
        .collect();
    ObjectAnswer {
        id: q.id,
        ranges,
        missing: false,
    }
}
