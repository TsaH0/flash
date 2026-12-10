//! Semantic highlights (ADR-021): spans a language server or a plugin
//! says a document's text means (a method, a readonly variable, a
//! deprecated call), drawn over its Tree-sitter highlights.
//!
//! A document keeps one span list per source: its language server's
//! ([`SemanticSource::Lsp`]) and each plugin's that pushed some through
//! `core.language` ([`SemanticSource::Plugin`]). Within a source spans are
//! sorted and do not overlap; across sources, a later source's span is
//! drawn over an earlier's (the server's first, then plugins in the order
//! they first pushed), and all of them over the Tree-sitter captures. The
//! renderer reads the merged list ([`SemanticLayers::spans_in`]).
//!
//! Like markers, every commit maps the spans through its change set
//! before it returns: a span's start moves past text inserted at it and
//! its end stays before, so a span never grows at its edges, and one
//! whose text was deleted goes. Highlights therefore stay where they
//! were while a newer answer is on its way, with no flicker; an answer
//! for an older revision is mapped forward through the revision log
//! before it is installed.
//!
//! # Scopes
//!
//! A server's token type and modifiers become a theme scope under
//! `syntax.` ([`type_scope`], [`refinement`]): `method` is
//! `syntax.function.method`, `parameter` `syntax.variable.parameter`;
//! `defaultLibrary`, `readonly`, `mutable` and `async` refine it
//! (`syntax.function.builtin`, `syntax.variable.readonly`). A scope with
//! no theme entry of its own takes its nearest prefix's, as every scope
//! does. `deprecated` and `unsafe` are drawn over the token's style in
//! `syntax.deprecated` and `syntax.unsafe` ([`overlay_scope`]).
//!
//! # Folding ranges
//!
//! The same sources say where the text can fold ([`FoldRanges`]): ranges
//! the fold commands collapse on request, with the text to show for each
//! collapsed (a server's `collapsedText`). They are candidates, not folds:
//! a range becomes a fold of the document's display (ADR-015) only when
//! a command collapses it. They follow commits as the spans do.

use std::ops::Range;

use crate::changeset::{Assoc, ChangeSet, Group, map_through};
use crate::editor::Owner;
use crate::marker::ScopeId;

/// A semantic highlight: bytes `start..end` in scope `scope`, with
/// `modifier`'s style drawn over it if set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SemanticSpan {
    pub start: usize,
    pub end: usize,
    pub scope: ScopeId,
    pub modifier: Option<ScopeId>,
}

/// Where a document's semantic spans came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SemanticSource {
    /// The document's language server.
    Lsp,
    /// A plugin, through `core.language`.
    Plugin(Owner),
}

/// The most semantic spans one source may hold in a document.
pub const MAX_SEMANTIC_SPANS: usize = 500_000;

/// A document's semantic spans, by source, and merged for drawing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SemanticLayers {
    /// The server's first if present, then plugins in the order they
    /// first pushed.
    sources: Vec<(SemanticSource, Vec<SemanticSpan>)>,
    /// What is drawn: every source's spans, later ones over earlier
    /// ones. Sorted, not overlapping.
    merged: Vec<SemanticSpan>,
    /// Scratch for a commit's edit groups.
    groups: Vec<Group>,
}

impl SemanticLayers {
    pub fn is_empty(&self) -> bool {
        self.sources.is_empty()
    }

    /// Every span drawn, in order.
    pub fn spans(&self) -> &[SemanticSpan] {
        &self.merged
    }

    /// The spans drawn that overlap `range`, in order. O(log spans).
    pub fn spans_in(&self, range: Range<usize>) -> &[SemanticSpan] {
        let from = self.merged.partition_point(|s| s.end <= range.start);
        let to = from + self.merged[from..].partition_point(|s| s.start < range.end);
        &self.merged[from..to]
    }

    /// `source`'s own spans, if it has any.
    pub fn source(&self, source: SemanticSource) -> Option<&[SemanticSpan]> {
        self.sources
            .iter()
            .find(|(s, _)| *s == source)
            .map(|(_, spans)| spans.as_slice())
    }

    /// Replaces `source`'s spans with `spans` (offsets in a text of
    /// `len` bytes): sorted, empty ones and those past the text dropped,
    /// and of overlapping ones the first kept; at most
    /// [`MAX_SEMANTIC_SPANS`]. None removes the source.
    pub(crate) fn set(&mut self, source: SemanticSource, mut spans: Vec<SemanticSpan>, len: usize) {
        normalize(&mut spans, len);
        let at = self.sources.iter().position(|(s, _)| *s == source);
        match (at, spans.is_empty()) {
            (Some(i), true) => {
                self.sources.remove(i);
            }
            (Some(i), false) => self.sources[i].1 = spans,
            (None, true) => return,
            (None, false) if source == SemanticSource::Lsp => {
                self.sources.insert(0, (source, spans));
            }
            (None, false) => self.sources.push((source, spans)),
        }
        self.merge();
    }

    /// Removes `source`'s spans. Whether it had any.
    pub(crate) fn clear(&mut self, source: SemanticSource) -> bool {
        let before = self.sources.len();
        self.sources.retain(|(s, _)| *s != source);
        let removed = before != self.sources.len();
        if removed {
            self.merge();
        }
        removed
    }

    /// Maps every span through `changes` (valid for the text before it).
    /// O(spans after the first edit · log groups).
    pub(crate) fn map(&mut self, changes: &ChangeSet) {
        if self.sources.is_empty() {
            return;
        }
        changes.groups_into(&mut self.groups);
        if self.groups.is_empty() {
            return;
        }
        for (_, spans) in &mut self.sources {
            map_spans(spans, &self.groups);
        }
        if self.sources.len() == 1 {
            self.merged.clone_from(&self.sources[0].1);
        } else {
            map_spans(&mut self.merged, &self.groups);
        }
        self.sources.retain(|(_, spans)| !spans.is_empty());
    }

    fn merge(&mut self) {
        let mut sources = self.sources.iter();
        self.merged = sources.next().map(|(_, s)| s.clone()).unwrap_or_default();
        for (_, top) in sources {
            self.merged = overlay(&self.merged, top);
        }
    }
}

/// Sorts `spans`, drops empty ones and those past `len`, and keeps the
/// first of overlapping ones.
fn normalize(spans: &mut Vec<SemanticSpan>, len: usize) {
    if !spans.is_sorted_by_key(|s| s.start) {
        spans.sort_by_key(|s| s.start);
    }
    let mut end = 0;
    spans.retain(|s| {
        let keep = s.start < s.end && s.end <= len && s.start >= end;
        if keep {
            end = s.end;
        }
        keep
    });
    spans.truncate(MAX_SEMANTIC_SPANS);
}

/// `base` with `top` drawn over it: `base`'s spans cut around `top`'s,
/// then both merged by start. Both sorted, neither overlapping itself.
fn overlay(base: &[SemanticSpan], top: &[SemanticSpan]) -> Vec<SemanticSpan> {
    let mut kept: Vec<SemanticSpan> = Vec::with_capacity(base.len());
    for s in base {
        let mut from = s.start;
        let first = top.partition_point(|t| t.end <= s.start);
        for t in &top[first..] {
            if t.start >= s.end {
                break;
            }
            if t.start > from {
                kept.push(SemanticSpan {
                    start: from,
                    end: t.start,
                    ..*s
                });
            }
            from = from.max(t.end);
            if from >= s.end {
                break;
            }
        }
        if from < s.end {
            kept.push(SemanticSpan { start: from, ..*s });
        }
    }
    let mut merged = Vec::with_capacity(kept.len() + top.len());
    let (mut a, mut b) = (kept.into_iter().peekable(), top.iter().copied().peekable());
    loop {
        let next = match (a.peek(), b.peek()) {
            (Some(x), Some(y)) if x.start <= y.start => a.next(),
            (Some(_), Some(_)) | (None, Some(_)) => b.next(),
            (Some(_), None) => a.next(),
            (None, None) => break,
        };
        merged.extend(next);
    }
    merged
}

/// Maps sorted, non-overlapping spans through a change's edit groups;
/// a span left empty goes. Spans past the last group only shift.
fn map_spans(spans: &mut Vec<SemanticSpan>, groups: &[Group]) {
    let (Some(first_group), Some(last)) = (groups.first(), groups.last()) else {
        return;
    };
    let first = spans.partition_point(|s| s.end <= first_group.old);
    let old_end = last.old + last.deleted;
    let new_end = last.new + last.inserted;
    let shift = |p: usize| p - old_end + new_end;
    let mut write = first;
    for read in first..spans.len() {
        let mut s = spans[read];
        if s.start > old_end {
            s.start = shift(s.start);
            s.end = shift(s.end);
        } else {
            s.start = map_through(groups, s.start, Assoc::After);
            s.end = map_through(groups, s.end, Assoc::Before);
        }
        if s.start < s.end {
            spans[write] = s;
            write += 1;
        }
    }
    spans.truncate(write);
}

/// A range the text can fold over, in bytes: from its first line (where
/// a collapsed fold shows `text`, or the default placeholder) through
/// its last.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoldRange {
    pub start: usize,
    pub end: usize,
    pub text: Option<compact_str::CompactString>,
}

/// The most folding ranges one source may hold in a document.
pub const MAX_FOLD_RANGES: usize = 20_000;

/// A document's folding ranges, by source.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FoldRanges {
    sources: Vec<(SemanticSource, Vec<FoldRange>)>,
    groups: Vec<Group>,
}

impl FoldRanges {
    pub fn is_empty(&self) -> bool {
        self.sources.is_empty()
    }

    /// Every range, with its source.
    pub fn iter(&self) -> impl Iterator<Item = (SemanticSource, &FoldRange)> {
        self.sources
            .iter()
            .flat_map(|(source, ranges)| ranges.iter().map(move |r| (*source, r)))
    }

    /// `source`'s own ranges, if it has any.
    pub fn source(&self, source: SemanticSource) -> Option<&[FoldRange]> {
        self.sources
            .iter()
            .find(|(s, _)| *s == source)
            .map(|(_, r)| r.as_slice())
    }

    /// Replaces `source`'s ranges (offsets in a text of `len` bytes):
    /// any ending before it starts or past the text is dropped; at most
    /// [`MAX_FOLD_RANGES`]. None removes the source.
    pub(crate) fn set(&mut self, source: SemanticSource, mut ranges: Vec<FoldRange>, len: usize) {
        ranges.retain(|r| r.start <= r.end && r.end <= len);
        ranges.truncate(MAX_FOLD_RANGES);
        let at = self.sources.iter().position(|(s, _)| *s == source);
        match (at, ranges.is_empty()) {
            (Some(i), true) => {
                self.sources.remove(i);
            }
            (Some(i), false) => self.sources[i].1 = ranges,
            (None, true) => {}
            (None, false) => self.sources.push((source, ranges)),
        }
    }

    /// Removes `source`'s ranges. Whether it had any.
    pub(crate) fn clear(&mut self, source: SemanticSource) -> bool {
        let before = self.sources.len();
        self.sources.retain(|(s, _)| *s != source);
        before != self.sources.len()
    }

    /// Maps every range through `changes`: its start after text inserted
    /// at it, its end before. One whose text was all deleted goes.
    pub(crate) fn map(&mut self, changes: &ChangeSet) {
        if self.sources.is_empty() {
            return;
        }
        changes.groups_into(&mut self.groups);
        if self.groups.is_empty() {
            return;
        }
        let groups = &self.groups;
        for (_, ranges) in &mut self.sources {
            ranges.retain_mut(|r| {
                let was_empty = r.start == r.end;
                r.start = map_through(groups, r.start, Assoc::After);
                r.end = map_through(groups, r.end, Assoc::Before).max(r.start);
                was_empty || r.start < r.end
            });
        }
        self.sources.retain(|(_, r)| !r.is_empty());
    }
}

/// The theme scope of an LSP semantic token type (ADR-021): the
/// protocol's standard types on the `syntax.` hierarchy the Tree-sitter
/// captures use; any other type as `syntax.<type>`.
pub fn type_scope(ty: &str) -> String {
    let scope = match ty {
        "namespace" => "namespace",
        "type" => "type",
        "class" => "type.class",
        "struct" => "type.struct",
        "enum" => "type.enum",
        "interface" => "type.interface",
        "typeParameter" => "type.parameter",
        "enumMember" => "type.enum.variant",
        "function" => "function",
        "method" => "function.method",
        "macro" => "function.macro",
        "decorator" => "attribute",
        "variable" => "variable",
        "parameter" => "variable.parameter",
        "property" => "property",
        "event" => "variable.event",
        "keyword" => "keyword",
        "modifier" => "keyword.modifier",
        "comment" => "comment",
        "string" => "string",
        "regexp" => "string.regexp",
        "number" => "number",
        "operator" => "operator",
        other => return format!("syntax.{other}"),
    };
    format!("syntax.{scope}")
}

/// The token modifiers that refine a type's scope, most telling first,
/// with the suffix each adds.
pub const REFINEMENTS: &[(&str, &str)] = &[
    ("defaultLibrary", "builtin"),
    ("readonly", "readonly"),
    ("mutable", "mutable"),
    ("async", "async"),
];

/// The token modifiers drawn over a token's style, most telling first,
/// with their scopes.
pub const OVERLAYS: &[(&str, &str)] = &[
    ("deprecated", "syntax.deprecated"),
    ("unsafe", "syntax.unsafe"),
];

/// The suffix the first of [`REFINEMENTS`] set in `modifiers` (named by
/// `is_set`) adds to a type's scope.
pub fn refinement(is_set: impl Fn(&str) -> bool) -> Option<&'static str> {
    REFINEMENTS
        .iter()
        .find(|(name, _)| is_set(name))
        .map(|(_, suffix)| *suffix)
}

/// The scope of the first of [`OVERLAYS`] set.
pub fn overlay_scope(is_set: impl Fn(&str) -> bool) -> Option<&'static str> {
    OVERLAYS
        .iter()
        .find(|(name, _)| is_set(name))
        .map(|(_, scope)| *scope)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(start: usize, end: usize, scope: u32) -> SemanticSpan {
        SemanticSpan {
            start,
            end,
            scope: ScopeId(scope),
            modifier: None,
        }
    }

    fn ranges(spans: &[SemanticSpan]) -> Vec<(usize, usize, u32)> {
        spans.iter().map(|s| (s.start, s.end, s.scope.0)).collect()
    }

    #[test]
    fn spans_are_normalized() {
        let mut layers = SemanticLayers::default();
        layers.set(
            SemanticSource::Lsp,
            vec![
                span(5, 8, 1),
                span(0, 3, 0),
                span(2, 4, 2),
                span(9, 9, 3),
                span(9, 30, 4),
            ],
            20,
        );
        assert_eq!(ranges(layers.spans()), [(0, 3, 0), (5, 8, 1)]);
        layers.set(SemanticSource::Lsp, Vec::new(), 20);
        assert!(layers.is_empty() && layers.spans().is_empty());
    }

    #[test]
    fn a_later_source_is_drawn_over_an_earlier_one() {
        let owner = Owner(9);
        let mut layers = SemanticLayers::default();
        layers.set(SemanticSource::Plugin(owner), vec![span(2, 4, 7)], 20);
        // The server's spans go first, whenever they come.
        layers.set(
            SemanticSource::Lsp,
            vec![span(0, 10, 1), span(12, 14, 2)],
            20,
        );
        assert_eq!(
            ranges(layers.spans()),
            [(0, 2, 1), (2, 4, 7), (4, 10, 1), (12, 14, 2)]
        );
        assert_eq!(
            ranges(layers.spans_in(3..13)),
            [(2, 4, 7), (4, 10, 1), (12, 14, 2)]
        );
        assert!(layers.clear(SemanticSource::Plugin(owner)));
        assert_eq!(ranges(layers.spans()), [(0, 10, 1), (12, 14, 2)]);
        assert!(!layers.clear(SemanticSource::Plugin(owner)));
    }

    #[test]
    fn spans_follow_edits_without_growing() {
        let mut layers = SemanticLayers::default();
        layers.set(
            SemanticSource::Lsp,
            vec![span(0, 3, 0), span(4, 7, 1), span(8, 11, 2)],
            11,
        );
        layers.set(SemanticSource::Plugin(Owner(9)), vec![span(8, 9, 5)], 11);
        // Insert at 4 (the second span's start), delete 8..11 (the last).
        let changes = ChangeSet::from_edits(11, [(4..4, "xx"), (8..11, "")]).unwrap();
        layers.map(&changes);
        assert_eq!(
            ranges(layers.source(SemanticSource::Lsp).unwrap()),
            [(0, 3, 0), (6, 9, 1)]
        );
        assert!(layers.source(SemanticSource::Plugin(Owner(9))).is_none());
        assert_eq!(ranges(layers.spans()), [(0, 3, 0), (6, 9, 1)]);
        // Typing at a span's end stays outside it; text after shifts it.
        let changes = ChangeSet::from_edits(10, [(3..3, "y")]).unwrap();
        layers.map(&changes);
        assert_eq!(ranges(layers.spans()), [(0, 3, 0), (7, 10, 1)]);
    }

    #[test]
    fn token_types_and_modifiers_name_scopes() {
        assert_eq!(type_scope("method"), "syntax.function.method");
        assert_eq!(type_scope("parameter"), "syntax.variable.parameter");
        assert_eq!(type_scope("typeParameter"), "syntax.type.parameter");
        assert_eq!(type_scope("lifetime"), "syntax.lifetime");
        let set = |names: &'static [&'static str]| move |n: &str| names.contains(&n);
        assert_eq!(
            refinement(set(&["readonly", "defaultLibrary"])),
            Some("builtin")
        );
        assert_eq!(refinement(set(&["async"])), Some("async"));
        assert_eq!(refinement(set(&["declaration"])), None);
        assert_eq!(
            overlay_scope(set(&["unsafe", "deprecated"])),
            Some("syntax.deprecated")
        );
        assert_eq!(overlay_scope(set(&["static"])), None);
    }
}
