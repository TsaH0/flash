//! Syntax highlighting data (PLAN Stage 9): what the editor knows about
//! languages and parses without depending on Tree-sitter.
//!
//! The parser and its queries live in the `dragon-syntax` crate, on a
//! worker thread. The core records, at each commit of a document with a
//! language, the edits as Tree-sitter applies them ([`SyntaxEdit`]: byte
//! offsets and `(row, column)` points before and after), because only the
//! committing thread has both texts at hand. It hands them to the worker
//! with an O(1) text snapshot, and keeps the spans the worker returns as a
//! render cache mapped through every later commit.
//!
//! # Edit coordinates
//!
//! Tree-sitter applies a change's edits one after another, so the edit
//! for group *i* is in the text with groups `0..i` already applied: it
//! starts at the group's *new* offset. Rows count `'\n'` bytes; columns
//! are bytes from the row's start (a lone `'\r'` is a column byte, as in
//! [`Text`]'s line model).

pub(crate) use cache::SpanCache;
pub use cache::{
    MAX_NODE_DEPTH, ObjectAnswer, ObjectKind, ObjectQuery, Span, SyntaxDone, SyntaxJob, SyntaxNode,
    SyntaxSpan,
};

use crate::changeset::{ChangeSet, Group};
use crate::document::Revision;
use crate::text::Text;

mod cache;
#[cfg(test)]
mod proptests;
#[cfg(test)]
mod tests;

/// A registered language ([`crate::Editor::register_language`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LanguageId(pub(crate) crate::editor::slots::SlotKey);

impl LanguageId {
    /// The ID at `index`, generation 0 (tests).
    #[cfg(test)]
    pub(crate) const fn at(index: u32) -> LanguageId {
        LanguageId(crate::editor::slots::SlotKey::builtin(index))
    }
}

/// How to recognise a language: its name (the parser's, in
/// `dragon-syntax`), file extensions (compared without case), and
/// prefixes of a first line (`#!/usr/bin/env python`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanguageInfo {
    pub name: String,
    pub extensions: Vec<String>,
    pub first_lines: Vec<String>,
}

/// A position as Tree-sitter counts it: `'\n'`s before it, and bytes from
/// the start of its row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Point {
    pub row: usize,
    pub column: usize,
}

/// One edit in Tree-sitter's terms (its `InputEdit`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyntaxEdit {
    pub start_byte: usize,
    pub old_end_byte: usize,
    pub new_end_byte: usize,
    pub start: Point,
    pub old_end: Point,
    pub new_end: Point,
}

/// The edits that take a parse from one revision to another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Edits {
    /// These edits, in order, from the text at `base`.
    Incremental {
        base: Revision,
        edits: Vec<SyntaxEdit>,
    },
    /// Parse from scratch (no tree yet, too many edits, or the language
    /// changed).
    Reset,
}

impl Edits {
    /// `self`, then `later`: concatenated if `later` starts where `self`
    /// ends (`later_base_matches`: `later`'s base is the revision `self`
    /// leads to) and the two hold at most [`MAX_PENDING_EDITS`] together,
    /// else [`Edits::Reset`]. Used when a newer job replaces one the
    /// worker has not started, so no edit is lost and a job waiting behind
    /// a long parse stays bounded.
    pub fn then(self, later: Edits, later_base_matches: bool) -> Edits {
        match (self, later) {
            (Edits::Incremental { base, mut edits }, Edits::Incremental { edits: more, .. })
                if later_base_matches && edits.len() + more.len() <= MAX_PENDING_EDITS =>
            {
                edits.extend(more);
                Edits::Incremental { base, edits }
            }
            _ => Edits::Reset,
        }
    }
}

/// Pending edits above this many are dropped for a full reparse: a
/// 10,000-cursor edit costs one parse, not 10,000 tree edits, and the
/// pending list stays bounded however long the worker is busy.
pub const MAX_PENDING_EDITS: usize = 4096;

/// The edits of `changes` (valid for `old`, giving `new`) in Tree-sitter's
/// order and coordinates (module docs), appended to `out`.
/// O(groups · log n).
pub fn edits_for(old: &Text, changes: &ChangeSet, new: &Text, out: &mut Vec<SyntaxEdit>) {
    let mut groups: Vec<Group> = Vec::new();
    changes.groups_into(&mut groups);
    edits_for_groups(old, &groups, new, out);
}

/// [`edits_for`] over a change's groups (from `groups_into`): per group,
/// line-index descents for the start and end points, never a walk over
/// the deleted or inserted bytes (owner syntax review: a 7.8 MB deletion
/// took 6–9 ms to scan).
fn edits_for_groups(old: &Text, groups: &[Group], new: &Text, out: &mut Vec<SyntaxEdit>) {
    out.reserve(groups.len());
    for g in groups {
        let start = point_of(new, g.new);
        out.push(SyntaxEdit {
            start_byte: g.new,
            old_end_byte: g.new + g.deleted,
            new_end_byte: g.new + g.inserted,
            start,
            old_end: end_point(start, old, g.old, g.old + g.deleted),
            new_end: end_point(start, new, g.new, g.new + g.inserted),
        });
    }
}

/// The point of `offset` in `text` (a valid offset).
fn point_of(text: &Text, offset: usize) -> Point {
    let row = text.line_of_offset(offset).unwrap_or(0);
    let start = text.line_start(row).unwrap_or(0);
    Point {
        row,
        column: offset - start,
    }
}

/// `start` (the point of byte `from` of `text`, in Tree-sitter's
/// coordinates) moved over `text`'s bytes `from..to`, from the line
/// index: the rows between the two offsets, and the column from the end's
/// line start, or `start`'s column plus the bytes if no line ends between.
/// O(log n).
fn end_point(start: Point, text: &Text, from: usize, to: usize) -> Point {
    let (Ok(a), Ok(b)) = (text.line_of_offset(from), text.line_of_offset(to)) else {
        return start;
    };
    if a == b {
        Point {
            row: start.row,
            column: start.column + (to - from),
        }
    } else {
        Point {
            row: start.row + (b - a),
            column: to - text.line_start(b).unwrap_or(to),
        }
    }
}

/// A document's syntax state: its language, the edits since the last
/// job handed to the worker, what that job asked for, and the cached
/// highlights.
#[derive(Debug, Clone)]
pub(crate) struct DocSyntax {
    pub(crate) language: LanguageId,
    /// The revision the worker's tree will be at (the last job's), or
    /// `None` if it has no tree for this language yet.
    base: Option<Revision>,
    pending: Vec<SyntaxEdit>,
    /// Too many edits: the next job parses from scratch.
    overflow: bool,
    /// The last job's revision and windows.
    pub(crate) requested: Option<(Revision, Vec<std::ops::Range<usize>>)>,
    /// Results of jobs before this one belong to an earlier session (the
    /// language, the `syntax` option or the size cap changed since).
    pub(crate) first_job: u64,
    /// The job whose result is installed (0: none).
    pub(crate) installed_job: u64,
    pub(crate) cache: SpanCache,
    /// Scratch: the edit groups of the commit being followed.
    groups: Vec<Group>,
}

impl DocSyntax {
    pub(crate) fn new(language: LanguageId, first_job: u64) -> DocSyntax {
        DocSyntax {
            language,
            first_job,
            installed_job: 0,
            base: None,
            pending: Vec::new(),
            overflow: false,
            requested: None,
            cache: SpanCache::default(),
            groups: Vec::new(),
        }
    }

    /// Follows one commit: maps the cached spans, and records the edits
    /// for the worker's tree if it has one.
    /// O(groups · log n + spans · log groups); a commit that would pass
    /// [`MAX_PENDING_EDITS`] computes no points.
    pub(crate) fn record(&mut self, old: &Text, changes: &ChangeSet, new: &Text) {
        changes.groups_into(&mut self.groups);
        self.cache.map(&self.groups);
        if self.base.is_none() || self.overflow {
            return;
        }
        if self.pending.len() + self.groups.len() > MAX_PENDING_EDITS {
            self.pending = Vec::new();
            self.overflow = true;
            return;
        }
        edits_for_groups(old, &self.groups, new, &mut self.pending);
    }

    /// The edits since the last job, for a job at `revision`.
    pub(crate) fn take(&mut self, revision: Revision) -> Edits {
        let edits = match self.base {
            Some(base) if !self.overflow => Edits::Incremental {
                base,
                edits: std::mem::take(&mut self.pending),
            },
            _ => Edits::Reset,
        };
        self.pending.clear();
        self.overflow = false;
        self.base = Some(revision);
        edits
    }
}
