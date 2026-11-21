//! Jobs for the syntax worker, its results, and the span cache a document
//! keeps of them (Stage 9).

use std::fmt;
use std::ops::Range;
use std::sync::Arc;

use super::Edits;
use crate::changeset::{Assoc, Group, map_through};
use crate::document::Revision;
use crate::editor::DocumentId;
use crate::marker::ScopeId;
use crate::text::Text;

/// A highlight from the worker: bytes `start..end` in capture `capture` of
/// the language's highlight query.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub capture: u32,
}

/// A cached highlight: bytes `start..end` drawn in theme scope `scope`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyntaxSpan {
    pub start: usize,
    pub end: usize,
    pub scope: ScopeId,
}

/// Parse `text` (document `doc` at `revision`) in `language` and
/// highlight `windows` (sorted, disjoint byte ranges). `edits` take the
/// worker's last tree for `doc` to this text.
#[derive(Clone)]
pub struct SyntaxJob {
    pub doc: DocumentId,
    /// The job's number: editor-wide, in the order jobs are made. Its
    /// result carries it back ([`SyntaxDone::job`]).
    pub job: u64,
    pub revision: Revision,
    pub language: Arc<str>,
    pub edits: Edits,
    /// An O(1) snapshot of the text at `revision`.
    pub text: Text,
    pub windows: Vec<Range<usize>>,
    /// A tree-sitter object query to answer from the tree (Stage 11b-2);
    /// a job may carry one with no windows.
    /// Boxed: most jobs carry none, and `Request` stays small.
    pub objects: Option<Box<ObjectQuery>>,
}

/// What a tree-sitter object key asks the worker (Stage 11b-2): the
/// object around (`Select`) or next to (`Goto`) each range's cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectQuery {
    /// The editor's number for the request; the answer carries it.
    pub id: u64,
    /// The capture base name: `function`, `class`, `parameter`,
    /// `comment`, `test` or `entry`.
    pub object: &'static str,
    pub kind: ObjectKind,
    /// Each range of the selection as (anchor, head), at the job's
    /// revision.
    pub ranges: Vec<(usize, usize)>,
    pub count: usize,
}

/// `m i`/`m a` (`Select`) or `]`/`[` (`Goto`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjectKind {
    Select { around: bool },
    Goto { forward: bool },
}

/// The worker's answer to an [`ObjectQuery`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectAnswer {
    pub id: u64,
    /// One per range: the object's (start, end), or `None` (none found).
    pub ranges: Vec<Option<(usize, usize)>>,
    /// The language has no such capture, or no object query at all.
    pub missing: bool,
}

impl fmt::Debug for SyntaxJob {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SyntaxJob")
            .field("doc", &self.doc)
            .field("job", &self.job)
            .field("revision", &self.revision)
            .field("language", &self.language)
            .field("edits", &self.edits)
            .field("windows", &self.windows)
            .finish_non_exhaustive()
    }
}

/// Jobs are equal if they ask for the same thing (the text follows from
/// the document and revision).
impl PartialEq for SyntaxJob {
    fn eq(&self, other: &Self) -> bool {
        (
            self.doc,
            self.job,
            self.revision,
            &self.language,
            &self.edits,
            &self.windows,
            &self.objects,
        ) == (
            other.doc,
            other.job,
            other.revision,
            &other.language,
            &other.edits,
            &other.windows,
            &other.objects,
        )
    }
}

impl Eq for SyntaxJob {}

/// A finished [`SyntaxJob`]: the highlights of its windows at its
/// revision, sorted and disjoint, and the query's capture names (`Span`'s
/// `capture` indexes them). With `error`, the language cannot be
/// highlighted at all (its query or grammar failed to load; reported once
/// per language, with no spans; Stage 10b).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyntaxDone {
    pub doc: DocumentId,
    /// The job this answers ([`SyntaxJob::job`]).
    pub job: u64,
    pub revision: Revision,
    pub language: Arc<str>,
    pub windows: Vec<Range<usize>>,
    pub spans: Vec<Span>,
    pub captures: Arc<[String]>,
    /// The answer to the job's [`ObjectQuery`], if it had one.
    pub objects: Option<ObjectAnswer>,
    pub error: Option<String>,
}

/// The highlights a document draws: sorted, disjoint spans over the
/// windows the last installed result covered, mapped to the current
/// revision. Spans an edit touched since are provisional (kept, mapped)
/// until the next result replaces them.
#[derive(Debug, Clone, Default)]
pub(crate) struct SpanCache {
    spans: Vec<SyntaxSpan>,
}

impl SpanCache {
    /// Replaces the spans with a result's (already mapped to the current
    /// text).
    pub(crate) fn install(&mut self, spans: Vec<SyntaxSpan>) {
        self.spans = spans;
    }

    /// Maps every span through a change's edit groups (`groups_into`):
    /// starts move past text inserted at them, ends stay before it, so a
    /// span never grows at its edges; a span whose text was deleted is
    /// dropped. O(spans · log groups).
    pub(crate) fn map(&mut self, groups: &[Group]) {
        if self.spans.is_empty() || groups.is_empty() {
            return;
        }
        self.spans.retain_mut(|s| {
            s.start = map_through(groups, s.start, Assoc::After);
            s.end = map_through(groups, s.end, Assoc::Before);
            s.start < s.end
        });
    }

    /// The spans overlapping `range` (`start < range.end && end >
    /// range.start`), in order. O(log spans).
    pub(crate) fn spans_in(&self, range: Range<usize>) -> &[SyntaxSpan] {
        let from = self.spans.partition_point(|s| s.end <= range.start);
        let to = from + self.spans[from..].partition_point(|s| s.start < range.end);
        &self.spans[from..to]
    }
}
