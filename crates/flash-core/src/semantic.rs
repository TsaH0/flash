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
    sources: Vec<(SemanticSource, Chunked)>,
    /// With two sources or more, what is drawn: every source's spans,
    /// later ones over earlier ones (with one, that source is drawn).
    merged: Option<Chunked>,
    /// Scratch for a commit's edit groups.
    groups: Vec<Group>,
}

impl SemanticLayers {
    pub fn is_empty(&self) -> bool {
        self.sources.is_empty()
    }

    /// What is drawn.
    fn drawn(&self) -> Option<&Chunked> {
        self.merged
            .as_ref()
            .or_else(|| self.sources.first().map(|(_, spans)| spans))
    }

    /// Every span drawn, in order. O(spans).
    pub fn spans(&self) -> Vec<SemanticSpan> {
        self.drawn().map(Chunked::to_vec).unwrap_or_default()
    }

    /// The spans drawn that overlap `range`, in order. O(log spans +
    /// those returned).
    pub fn spans_in(&self, range: Range<usize>) -> Vec<SemanticSpan> {
        let mut out = Vec::new();
        if let Some(drawn) = self.drawn() {
            drawn.overlapping(range, &mut out);
        }
        out
    }

    fn find(&self, source: SemanticSource) -> Option<&Chunked> {
        self.sources
            .iter()
            .find(|(s, _)| *s == source)
            .map(|(_, spans)| spans)
    }

    /// `source`'s own spans, if it has any. O(spans).
    pub fn source(&self, source: SemanticSource) -> Option<Vec<SemanticSpan>> {
        self.find(source).map(Chunked::to_vec)
    }

    /// How many spans `source` has (0 if none).
    pub fn source_len(&self, source: SemanticSource) -> usize {
        self.find(source).map_or(0, Chunked::len)
    }

    /// Replaces `source`'s spans with `spans` (offsets in a text of
    /// `len` bytes): sorted, empty ones and those past the text dropped,
    /// and of overlapping ones the first kept; at most
    /// [`MAX_SEMANTIC_SPANS`]. None removes the source.
    pub(crate) fn set(&mut self, source: SemanticSource, mut spans: Vec<SemanticSpan>, len: usize) {
        normalize(&mut spans, len);
        let at = self.sources.iter().position(|(s, _)| *s == source);
        let spans = Chunked::from_vec(spans);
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
    /// O(chunks + spans in the chunks the edits touch · log groups): the
    /// chunks after the last edit only take a shift.
    pub(crate) fn map(&mut self, changes: &ChangeSet) {
        if self.sources.is_empty() {
            return;
        }
        changes.groups_into(&mut self.groups);
        if self.groups.is_empty() {
            return;
        }
        for (_, spans) in &mut self.sources {
            spans.map(&self.groups);
        }
        if let Some(merged) = &mut self.merged {
            merged.map(&self.groups);
        }
        self.sources.retain(|(_, spans)| !spans.is_empty());
        if self.sources.len() < 2 {
            self.merged = None;
        }
    }

    fn merge(&mut self) {
        if self.sources.len() < 2 {
            self.merged = None;
            return;
        }
        let mut sources = self.sources.iter();
        let mut merged = sources.next().map(|(_, s)| s.to_vec()).unwrap_or_default();
        for (_, top) in sources {
            merged = overlay(&merged, &top.to_vec());
        }
        self.merged = Some(Chunked::from_vec(merged));
    }
}

/// The most spans a chunk of [`Chunked`] starts with.
const CHUNK: usize = 256;

/// Sorted, non-overlapping spans in chunks, each with a shift its spans'
/// offsets take: an edit rewrites the chunks it touches and only adds to
/// the shift of those after it, so typing in a large file with spans all
/// over it costs O(chunks), not O(spans).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Chunked {
    /// None empty.
    chunks: Vec<Chunk>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Chunk {
    /// Added to every offset in `spans`.
    shift: isize,
    spans: Vec<SemanticSpan>,
}

impl Chunk {
    fn get(&self, i: usize) -> SemanticSpan {
        let s = self.spans[i];
        SemanticSpan {
            start: s.start.wrapping_add_signed(self.shift),
            end: s.end.wrapping_add_signed(self.shift),
            ..s
        }
    }

    fn start(&self) -> usize {
        self.get(0).start
    }

    fn end(&self) -> usize {
        self.get(self.spans.len() - 1).end
    }
}

impl Chunked {
    fn from_vec(spans: Vec<SemanticSpan>) -> Chunked {
        Chunked {
            chunks: spans
                .chunks(CHUNK)
                .map(|c| Chunk {
                    shift: 0,
                    spans: c.to_vec(),
                })
                .collect(),
        }
    }

    fn to_vec(&self) -> Vec<SemanticSpan> {
        let mut out = Vec::with_capacity(self.len());
        for c in &self.chunks {
            out.extend((0..c.spans.len()).map(|i| c.get(i)));
        }
        out
    }

    fn len(&self) -> usize {
        self.chunks.iter().map(|c| c.spans.len()).sum()
    }

    fn is_empty(&self) -> bool {
        self.chunks.is_empty()
    }

    /// Pushes the spans overlapping `range` onto `out`, in order.
    fn overlapping(&self, range: Range<usize>, out: &mut Vec<SemanticSpan>) {
        let first = self.chunks.partition_point(|c| c.end() <= range.start);
        for c in &self.chunks[first..] {
            if c.start() >= range.end {
                return;
            }
            let shift = c.shift;
            let from = c
                .spans
                .partition_point(|s| s.end.wrapping_add_signed(shift) <= range.start);
            for i in from..c.spans.len() {
                let s = c.get(i);
                if s.start >= range.end {
                    return;
                }
                out.push(s);
            }
        }
    }

    /// Maps the spans through a change's edit groups; a span left empty
    /// goes. Chunks past the last group only shift.
    fn map(&mut self, groups: &[Group]) {
        let (Some(first_group), Some(last)) = (groups.first(), groups.last()) else {
            return;
        };
        let old_end = last.old + last.deleted;
        let new_end = last.new + last.inserted;
        let delta = new_end as isize - old_end as isize;
        let mut i = self.chunks.partition_point(|c| c.end() <= first_group.old);
        while i < self.chunks.len() {
            if self.chunks[i].start() > old_end {
                for c in &mut self.chunks[i..] {
                    c.shift += delta;
                }
                return;
            }
            let c = &mut self.chunks[i];
            let shift = std::mem::take(&mut c.shift);
            c.spans.retain_mut(|s| {
                let (start, end) = (
                    s.start.wrapping_add_signed(shift),
                    s.end.wrapping_add_signed(shift),
                );
                if start > old_end {
                    s.start = start.wrapping_add_signed(delta);
                    s.end = end.wrapping_add_signed(delta);
                } else {
                    s.start = map_through(groups, start, Assoc::After);
                    s.end = map_through(groups, end, Assoc::Before);
                }
                s.start < s.end
            });
            if c.spans.is_empty() {
                self.chunks.remove(i);
            } else {
                i += 1;
            }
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
    /// sorted by start, any ending before it starts or past the text
    /// dropped; at most [`MAX_FOLD_RANGES`]. None removes the source.
    pub(crate) fn set(&mut self, source: SemanticSource, mut ranges: Vec<FoldRange>, len: usize) {
        ranges.retain(|r| r.start <= r.end && r.end <= len);
        if !ranges.is_sorted_by_key(|r| r.start) {
            ranges.sort_by_key(|r| r.start);
        }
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
        let (Some(first), Some(last)) = (groups.first(), groups.last()) else {
            return;
        };
        let old_end = last.old + last.deleted;
        let delta = (last.new + last.inserted) as isize - old_end as isize;
        for (_, ranges) in &mut self.sources {
            // Sorted by start: those starting after the last edit only
            // shift; of the others, those ending before the first are
            // left as they are.
            let after = ranges.partition_point(|r| r.start <= old_end);
            for r in &mut ranges[after..] {
                r.start = r.start.wrapping_add_signed(delta);
                r.end = r.end.wrapping_add_signed(delta);
            }
            let mut gone = false;
            for r in &mut ranges[..after] {
                if r.end < first.old {
                    continue;
                }
                let was_empty = r.start == r.end;
                r.start = map_through(groups, r.start, Assoc::After);
                r.end = map_through(groups, r.end, Assoc::Before).max(r.start);
                if !was_empty && r.start == r.end {
                    gone = true;
                    r.start = usize::MAX;
                }
            }
            if gone {
                ranges.retain(|r| r.start != usize::MAX);
            }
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

    fn ranges(spans: Vec<SemanticSpan>) -> Vec<(usize, usize, u32)> {
        spans.iter().map(|s| (s.start, s.end, s.scope.0)).collect()
    }

    /// Spans over many chunks follow random edits as mapping each one
    /// alone would, whatever chunks the edits touch, and a range finds
    /// the same ones as a scan.
    #[test]
    fn chunked_spans_map_as_each_span_alone_would() {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        let mut len = 10_000;
        let spans: Vec<SemanticSpan> = (0..1_500)
            .map(|i| span(i * 6 + 1, i * 6 + 4, (i % 5) as u32))
            .collect();
        let mut layers = SemanticLayers::default();
        layers.set(SemanticSource::Lsp, spans.clone(), len);
        let mut expected = spans;
        for _ in 0..300 {
            let at = next(len);
            let edits: Vec<(Range<usize>, &str)> = match next(3) {
                0 => vec![(at..at, "abc")],
                1 => vec![(at..(at + next(40)).min(len), "")],
                // Two cursors far apart.
                _ => {
                    let b = (at + 3_000).min(len);
                    vec![(at..at, "x"), (b..b, "\n")]
                }
            };
            let changes = ChangeSet::from_edits(len, edits).unwrap();
            let mut groups = Vec::new();
            changes.groups_into(&mut groups);
            expected = expected
                .into_iter()
                .map(|s| SemanticSpan {
                    start: map_through(&groups, s.start, Assoc::After),
                    end: map_through(&groups, s.end, Assoc::Before),
                    ..s
                })
                .filter(|s| s.start < s.end)
                .collect();
            layers.map(&changes);
            len = changes.len_after();
            assert_eq!(layers.spans(), expected);
            let (a, b) = (next(len), next(len));
            let range = a.min(b)..a.max(b);
            let scan: Vec<SemanticSpan> = expected
                .iter()
                .filter(|s| s.end > range.start && s.start < range.end)
                .copied()
                .collect();
            assert_eq!(layers.spans_in(range), scan);
        }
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

    /// Nested folding ranges follow random edits as mapping each one
    /// alone would (a range whose text all went goes).
    #[test]
    fn fold_ranges_map_as_each_range_alone_would() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        let mut len = 8_000;
        // Functions of 40 bytes, each with a block inside.
        let ranges: Vec<FoldRange> = (0..200)
            .flat_map(|i| {
                let at = i * 40;
                [(at, at + 38), (at + 10, at + 30)]
            })
            .map(|(start, end)| FoldRange {
                start,
                end,
                text: None,
            })
            .collect();
        let mut folds = FoldRanges::default();
        folds.set(SemanticSource::Lsp, ranges.clone(), len);
        let mut expected = ranges;
        for _ in 0..300 {
            let at = next(len);
            let edits: Vec<(Range<usize>, &str)> = match next(3) {
                0 => vec![(at..at, "ab\n")],
                1 => vec![(at..(at + next(60)).min(len), "")],
                _ => {
                    let b = (at + 2_000).min(len);
                    vec![(at..at, "x"), (b..(b + 5).min(len), "")]
                }
            };
            let changes = ChangeSet::from_edits(len, edits).unwrap();
            let mut groups = Vec::new();
            changes.groups_into(&mut groups);
            expected = expected
                .into_iter()
                .filter_map(|r| {
                    let start = map_through(&groups, r.start, Assoc::After);
                    let end = map_through(&groups, r.end, Assoc::Before).max(start);
                    (start < end).then_some(FoldRange { start, end, ..r })
                })
                .collect();
            folds.map(&changes);
            len = changes.len_after();
            let got: Vec<FoldRange> = folds.iter().map(|(_, r)| r.clone()).collect();
            assert_eq!(got, expected);
        }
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
