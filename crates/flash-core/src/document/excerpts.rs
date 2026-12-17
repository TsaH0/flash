//! Excerpts: runs of a buffer's lines that show lines of other documents.
//!
//! A buffer made of pieces of many files says which lines come from where
//! ([`crate::Editor::set_excerpts`]). The editor then numbers them as their
//! own file does and colours them as their own document is highlighted, and
//! both follow edits: an excerpt's range the buffer's, its place the
//! source's.

use std::ops::Range;

use crate::changeset::{Assoc, ChangeSet, Group, map_through};
use crate::document::Revision;
use crate::editor::DocumentId;
use crate::syntax::{SpanCache, SyntaxSpan};
use crate::text::Text;

/// One run of lines, as it is now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Excerpt {
    /// Its first line in the buffer, and how many it has (0: emptied).
    pub line: usize,
    pub count: usize,
    /// The line of its file it starts at, from 0.
    pub source_line: usize,
    /// Its bytes in the buffer, its last line break included. Text typed
    /// at either end is part of it.
    pub range: Range<usize>,
    pub(crate) source: Option<Source>,
}

/// The document an excerpt's lines are from: their bytes in it at
/// `revision`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Source {
    pub(crate) doc: DocumentId,
    pub(crate) revision: Revision,
    pub(crate) range: Range<usize>,
}

impl Excerpt {
    /// Where its bytes `range` start and end as lines of `text`.
    fn place(&mut self, text: &Text) {
        let line = |at| text.line_of_offset(at).unwrap_or(0);
        self.line = line(self.range.start);
        self.count = if self.range.is_empty() {
            0
        } else {
            line(self.range.end - 1) - self.line + 1
        };
    }
}

/// A buffer's excerpts, in order, and the highlights of their lines.
#[derive(Debug, Clone, Default)]
pub(crate) struct Excerpts {
    pub(crate) list: Vec<Excerpt>,
    pub(crate) colors: SpanCache,
    /// The most digits a line number has had: the gutter never shrinks
    /// while the list is edited.
    last_number: usize,
    /// Scratch: the edit groups of the commit being followed.
    groups: Vec<Group>,
}

impl Excerpts {
    pub(crate) fn new(list: Vec<Excerpt>) -> Excerpts {
        let mut excerpts = Excerpts {
            list,
            ..Excerpts::default()
        };
        excerpts.note_numbers();
        excerpts
    }

    /// The largest line number shown, or shown before.
    pub(crate) fn last_number(&self) -> usize {
        self.last_number
    }

    pub(crate) fn note_numbers(&mut self) {
        let last = self.list.iter().map(|e| e.source_line + e.count).max();
        self.last_number = self.last_number.max(last.unwrap_or(0));
    }

    /// Follows one commit of the buffer, now `text`. O(excerpts · log n +
    /// spans · log groups).
    pub(crate) fn record(&mut self, changes: &ChangeSet, text: &Text) {
        changes.groups_into(&mut self.groups);
        self.colors.map(&self.groups);
        let mut floor = 0;
        for e in &mut self.list {
            let start = map_through(&self.groups, e.range.start, Assoc::Before).max(floor);
            let end = map_through(&self.groups, e.range.end, Assoc::After).max(start);
            e.range = start..end;
            floor = end;
            e.place(text);
        }
        self.note_numbers();
    }

    /// The file line (from 0) shown on the buffer's `line`. O(log
    /// excerpts).
    pub(crate) fn source_line(&self, line: usize) -> Option<usize> {
        let i = self.list.partition_point(|e| e.line + e.count <= line);
        let e = self.list.get(i).filter(|e| e.line <= line)?;
        Some(e.source_line + line - e.line)
    }

    /// Puts `spans` (of the source's text) on excerpt `i`, whose text is
    /// the same: replaces its colours.
    pub(crate) fn paint(&mut self, i: usize, spans: &[SyntaxSpan]) {
        let Some(e) = self.list.get(i) else {
            return;
        };
        let Some(source) = &e.source else {
            return;
        };
        let moved = spans
            .iter()
            .map(|s| SyntaxSpan {
                start: s.start.max(source.range.start) - source.range.start + e.range.start,
                end: s.end.min(source.range.end) - source.range.start + e.range.start,
                scope: s.scope,
            })
            .filter(|s| s.start < s.end)
            .collect();
        self.colors.install(moved, std::slice::from_ref(&e.range));
    }
}
