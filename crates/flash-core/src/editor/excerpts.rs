//! Excerpts through the editor ([`crate::document::Excerpt`]): setting
//! them on a plugin's buffer, following their sources, and colouring them
//! from the sources' highlights.

use std::ops::Range;

use super::{DocumentId, Editor, EditorError, Effects, Owner};
use crate::changeset::Assoc;
use crate::document::{Document, Excerpt, ExcerptSource, Excerpts};
use crate::text::Text;

/// One excerpt to set: lines `line..line + count` of the buffer are those
/// from `source_line` on of `source` (or of a file not open: numbered, not
/// coloured).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExcerptSpec {
    pub line: usize,
    pub count: usize,
    pub source: Option<DocumentId>,
    pub source_line: usize,
}

/// The bytes of lines `line..line + count`, the last line break included.
fn bytes_of(text: &Text, line: usize, count: usize) -> Option<Range<usize>> {
    let start = text.line_start(line).ok()?;
    let last = match count.checked_sub(1) {
        Some(more) => line.checked_add(more)?,
        None => return Some(start..start),
    };
    Some(start..text.line_range_with_terminator(last).ok()?.end)
}

/// Whether bytes `a` of `x` are bytes `b` of `y`, a last line break aside
/// (a file's last line may have none).
fn same_text(x: &Text, a: &Range<usize>, y: &Text, b: &Range<usize>) -> bool {
    let (Ok(x), Ok(y)) = (x.slice(a.clone()), y.slice(b.clone())) else {
        return false;
    };
    let (short, long) = if x.len() <= y.len() { (x, y) } else { (y, x) };
    let extra = long.len() - short.len();
    if extra > 1 {
        return false;
    }
    let mut rest = long.chunks().flat_map(str::bytes);
    short
        .chunks()
        .flat_map(str::bytes)
        .all(|b| rest.next() == Some(b))
        && (extra == 0 || rest.next() == Some(b'\n'))
}

impl Editor {
    /// Says which lines of `owner`'s scratch buffer `doc` are excerpts of
    /// other documents, in order and apart, replacing what was said
    /// before. A new text ([`Editor::replace_scratch_text`]) has none.
    pub fn set_excerpts(
        &mut self,
        owner: Owner,
        doc: DocumentId,
        specs: &[ExcerptSpec],
    ) -> Result<Effects, EditorError> {
        let document = self
            .documents
            .get(doc)
            .filter(|_| self.scratch.get(doc).is_some_and(|e| e.owner == owner))
            .ok_or(EditorError::NoSuchDocument(doc))?;
        let mut list: Vec<Excerpt> = Vec::with_capacity(specs.len());
        for spec in specs {
            let range = bytes_of(document.text(), spec.line, spec.count)
                .filter(|r| list.last().is_none_or(|e| e.range.end <= r.start))
                .ok_or(EditorError::InvalidExcerpt(spec.line))?;
            let source = spec.source.and_then(|id| {
                let d = self.documents.get(id).filter(|_| id != doc)?;
                Some(ExcerptSource {
                    doc: id,
                    revision: d.revision(),
                    range: bytes_of(d.text(), spec.source_line, spec.count)?,
                })
            });
            list.push(Excerpt {
                line: spec.line,
                count: spec.count,
                source_line: spec.source_line,
                range,
                source,
            });
        }
        if let Some(d) = self.documents.get_mut(doc) {
            d.set_excerpts((!list.is_empty()).then(|| Excerpts::new(list)));
        }
        self.excerpted.retain(|&d| d != doc);
        if !specs.is_empty() {
            self.excerpted.push(doc);
            self.color_excerpts(doc, None);
        }
        self.relayout();
        Ok(Effects {
            syntax: true,
            resize: true,
            ..Effects::default()
        })
    }

    /// Excerpts of `doc` as they are now, each at its source's line now.
    pub fn excerpts(&mut self, doc: DocumentId) -> &[Excerpt] {
        self.follow_sources();
        self.documents.get(doc).map_or(&[], Document::excerpts)
    }

    /// Moves every excerpt with the edits of its source since it was last
    /// looked at. One whose source closed, or changed too much to follow,
    /// keeps its line and its colours. O(excerpts) when nothing changed.
    pub(crate) fn follow_sources(&mut self) {
        if self.excerpted.is_empty() {
            return;
        }
        let mut wider = false;
        let mut docs = std::mem::take(&mut self.excerpted);
        docs.retain(|&doc| {
            let Some(mut excerpts) = self
                .documents
                .get_mut(doc)
                .and_then(Document::take_excerpts)
            else {
                return false;
            };
            for e in &mut excerpts.list {
                let Some(source) = &mut e.source else {
                    continue;
                };
                let moved = self.documents.get(source.doc).and_then(|d| {
                    if d.revision() == source.revision {
                        return Some((source.range.clone(), e.source_line));
                    }
                    let mut start = [source.range.start];
                    let mut end = [source.range.end];
                    d.map_from(source.revision, &mut start, Assoc::Before)
                        .ok()?;
                    d.map_from(source.revision, &mut end, Assoc::After).ok()?;
                    let line = d.text().line_of_offset(start[0]).ok()?;
                    source.revision = d.revision();
                    Some((start[0]..end[0].max(start[0]), line))
                });
                match moved {
                    Some((range, line)) => {
                        source.range = range;
                        e.source_line = line;
                    }
                    None => e.source = None,
                }
            }
            let before = excerpts.last_number();
            excerpts.note_numbers();
            wider |= super::gutter::digits(excerpts.last_number()) != super::gutter::digits(before);
            if let Some(d) = self.documents.get_mut(doc) {
                d.set_excerpts(Some(excerpts));
            }
            true
        });
        self.excerpted = docs;
        if wider {
            self.relayout();
        }
    }

    /// The bytes of `source` shown as excerpts elsewhere: what its
    /// highlights must cover besides its own views.
    pub(crate) fn excerpt_windows(
        &self,
        source: DocumentId,
    ) -> impl Iterator<Item = Range<usize>> + '_ {
        self.excerpted
            .iter()
            .filter_map(|&doc| self.documents.get(doc))
            .flat_map(Document::excerpts)
            .filter_map(move |e| e.source.as_ref().filter(|s| s.doc == source))
            .map(|s| s.range.clone())
            .filter(|r| !r.is_empty())
    }

    /// Colours the excerpts of `source` everywhere, from highlights just
    /// installed on it.
    pub(crate) fn color_excerpts_of(&mut self, source: DocumentId) {
        if self.excerpted.is_empty() {
            return;
        }
        self.follow_sources();
        for doc in self.excerpted.clone() {
            self.color_excerpts(doc, Some(source));
        }
    }

    /// Colours `doc`'s excerpts (of `source` only, if given) as their
    /// sources are. One edited since keeps the colours it has.
    fn color_excerpts(&mut self, doc: DocumentId, source: Option<DocumentId>) {
        let Some(mut excerpts) = self
            .documents
            .get_mut(doc)
            .and_then(Document::take_excerpts)
        else {
            return;
        };
        for i in 0..excerpts.list.len() {
            let e = &excerpts.list[i];
            let Some(from) = e
                .source
                .as_ref()
                .filter(|s| source.is_none_or(|only| s.doc == only))
            else {
                continue;
            };
            let (Some(own), Some(theirs)) = (self.documents.get(doc), self.documents.get(from.doc))
            else {
                continue;
            };
            let spans = theirs.syntax_spans(from.range.clone());
            if spans.is_empty() || !same_text(own.text(), &e.range, theirs.text(), &from.range) {
                continue;
            }
            excerpts.paint(i, spans);
        }
        if let Some(d) = self.documents.get_mut(doc) {
            d.set_excerpts(Some(excerpts));
        }
    }
}
