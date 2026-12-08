//! Multibuffers (ADR-018): one buffer showing editable excerpts of other
//! documents (search results, diagnostics, a multi-file review).
//!
//! A multibuffer is a scratch document whose text is its excerpts'
//! contents, each followed by a separator line break
//! ([`crate::multibuffer`]). The separators are covered by read-only
//! markers, so no commit, by any path, can cross from one excerpt into
//! another; a header block above each excerpt names its file and line.
//!
//! At the end of every operation ([`Editor::flush_events`]) each
//! multibuffer is brought in step with its sources:
//!
//! 1. Excerpts whose file has loaded become live, excerpts of closed
//!    documents go, and each live span is mapped through its source's
//!    changes since (whole lines kept).
//! 2. Edits made in the multibuffer since are routed to their excerpts
//!    and committed to the sources as one proposal batch
//!    ([`Editor::propose_batch`]), so their undo moves every file
//!    together.
//! 3. If a source changed elsewhere, an edit could not be routed (past
//!    the last separator), or the excerpts changed, the multibuffer's
//!    text is set to what its sources hold: sources win.

use std::path::PathBuf;

use compact_str::CompactString;

use super::builtin::{Body, on_view};
use super::{
    DocProposal, DocumentId, Editor, EditorError, Effects, LocalTarget, ModeId, OpenTarget, Owner,
    Place, ProposalMode, Request, ScratchSpec, ViewId,
};
use crate::changeset::{Assoc, ChangeSet, ChangeSetBuilder};
use crate::display::{BlockPlacement, DisplayKind, StyledText};
use crate::document::{Anchor, Revision};
use crate::marker::{MarkerId, MarkerSpec, OnDelete};
use crate::multibuffer as layout;
use crate::picker::PickTarget;
use crate::text::Text;
use crate::transaction::Transaction;

pub(super) const COMMANDS: &[(&str, &str, Body)] = &[
    (
        "multibuffer-goto-source",
        "Show the file and place an excerpt's line comes from (ret in a multibuffer).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.goto_excerpt_source(v)),
    ),
    (
        "picker-multibuffer",
        "Picker: open its rows' places as excerpts of one editable multibuffer (A-e).",
        |ed, _| ed.picker_to_multibuffer(),
    ),
];

/// An edit: `(start, end, text)`.
type Edit = (usize, usize, CompactString);

/// The namespace of the separators' read-only markers.
pub const MULTIBUFFER_NAMESPACE: &str = "multibuffer";

/// The most excerpts one multibuffer holds.
pub const MAX_EXCERPTS: usize = 1024;

slotmap::new_key_type! {
    /// Identifies a multibuffer in an [`Editor`].
    pub struct MultiBufferId;
}

/// Identifies an excerpt of a multibuffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ExcerptId(pub u64);

/// Where an excerpt's text comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExcerptSource {
    /// An open document.
    Document(DocumentId),
    /// A file: its document if open, else loaded in the background (the
    /// excerpt shows once it is). Not for plugins, which may not open
    /// files this way.
    Path(PathBuf),
}

/// Why a multibuffer call was refused. Nothing changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MultiBufferError {
    NoSuchMultiBuffer,
    /// Only the multibuffer's owner may change it.
    NotOwner,
    NoSuchDocument(DocumentId),
    /// An excerpt of a multibuffer's own text.
    Nested,
    /// The first line is past the document's last.
    NoSuchLine(usize),
    /// [`MAX_EXCERPTS`] reached.
    Full,
    Editor(EditorError),
}

impl std::fmt::Display for MultiBufferError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoSuchMultiBuffer => f.write_str("no such multibuffer"),
            Self::NotOwner => f.write_str("not the multibuffer's owner"),
            Self::NoSuchDocument(d) => write!(f, "no such document: {d:?}"),
            Self::Nested => f.write_str("a multibuffer cannot excerpt a multibuffer"),
            Self::NoSuchLine(l) => write!(f, "no line {}", l + 1),
            Self::Full => write!(f, "at most {MAX_EXCERPTS} excerpts"),
            Self::Editor(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for MultiBufferError {}

/// The editor's multibuffers.
#[derive(Debug, Clone, Default)]
pub(crate) struct MultiBuffers {
    map: slotmap::SlotMap<MultiBufferId, MultiBuffer>,
    next_excerpt: u64,
}

#[derive(Debug, Clone)]
struct MultiBuffer {
    owner: Owner,
    doc: DocumentId,
    /// A view of `doc` on no screen, for the multibuffer's own commits.
    view: ViewId,
    excerpts: Vec<Excerpt>,
    /// `doc`'s revision when last in step with the sources.
    synced: Revision,
    separators: Vec<MarkerId>,
    /// The excerpts changed: set the text from the sources.
    dirty: bool,
}

#[derive(Debug, Clone)]
struct Excerpt {
    id: ExcerptId,
    source: Source,
}

#[derive(Debug, Clone)]
enum Source {
    /// A file still loading: lines `first..=last`, `context` more around.
    Pending {
        path: PathBuf,
        first: usize,
        last: usize,
        context: usize,
    },
    Live(Span),
}

/// A live excerpt: whole lines `start..end` of `doc` at revision `rev`,
/// and the length of its content in the multibuffer's text.
#[derive(Debug, Clone, Copy)]
struct Span {
    doc: DocumentId,
    start: usize,
    end: usize,
    rev: Revision,
    /// It reaches the end of a text without a final line break: text
    /// added at its end is its own.
    eof: bool,
    shown: usize,
}

impl Editor {
    /// A new, empty multibuffer owned by `owner`, titled `title` (its
    /// buffer's name). Its buffer has no view yet: show it with
    /// [`open_view`](Self::open_view) of [`multibuffer_document`](Self::multibuffer_document).
    pub fn create_multibuffer(
        &mut self,
        owner: Owner,
        title: &str,
    ) -> Result<MultiBufferId, MultiBufferError> {
        let doc = self
            .open_scratch(
                owner,
                ScratchSpec {
                    name: title.to_owned(),
                    text: Text::new(),
                    language: None,
                    read_only: false,
                    listed: true,
                },
            )
            .map_err(MultiBufferError::Editor)?;
        let view = self.new_view(doc).map_err(MultiBufferError::Editor)?;
        let synced = self.documents[doc].revision();
        // `ret` shows an excerpt line's source; its owner may bind over it.
        let _ = self.bind_local(
            Owner::BUILTIN,
            LocalTarget::Doc(doc),
            ModeId::NORMAL,
            &[("ret", "multibuffer-goto-source")],
        );
        Ok(self.multibuffers.map.insert(MultiBuffer {
            owner,
            doc,
            view,
            excerpts: Vec::new(),
            synced,
            separators: Vec::new(),
            dirty: false,
        }))
    }

    /// The buffer that shows multibuffer `mb`.
    pub fn multibuffer_document(&self, mb: MultiBufferId) -> Option<DocumentId> {
        self.multibuffers.map.get(mb).map(|m| m.doc)
    }

    /// The multibuffer `doc` is the buffer of.
    pub fn multibuffer_of(&self, doc: DocumentId) -> Option<MultiBufferId> {
        self.multibuffers
            .map
            .iter()
            .find(|(_, m)| m.doc == doc)
            .map(|(id, _)| id)
    }

    /// Adds lines `first..=last` (0-based; `last` clamped to the text's
    /// last line), with `context` more lines around them, of `source` at
    /// the end of `mb`. A span that overlaps or touches one of the same
    /// document's excerpts widens that one instead (its ID is returned).
    pub fn push_excerpt(
        &mut self,
        mb: MultiBufferId,
        owner: Owner,
        source: ExcerptSource,
        first: usize,
        last: usize,
        context: usize,
    ) -> Result<(ExcerptId, Effects), MultiBufferError> {
        let m = self.owned(mb, owner)?;
        if m.excerpts.len() >= MAX_EXCERPTS {
            return Err(MultiBufferError::Full);
        }
        let last = last.max(first);
        let doc = match source {
            ExcerptSource::Document(doc) => doc,
            ExcerptSource::Path(path) => match self.document_at(&path) {
                Some(doc) => doc,
                None => {
                    let id = self.next_excerpt_id();
                    let m = &mut self.multibuffers.map[mb];
                    m.excerpts.push(Excerpt {
                        id,
                        source: Source::Pending {
                            path: path.clone(),
                            first,
                            last,
                            context,
                        },
                    });
                    let loading = m.excerpts.iter().filter(|e| match &e.source {
                        Source::Pending { path: p, .. } => *p == path,
                        Source::Live(_) => false,
                    });
                    // One load per file.
                    if loading.count() == 1 {
                        self.request(Request::Open {
                            path,
                            target: OpenTarget {
                                place: Place::Background,
                                ..OpenTarget::default()
                            },
                        });
                    }
                    let fx = Effects {
                        requests: true,
                        ..Effects::default()
                    };
                    return Ok((id, fx));
                }
            },
        };
        if self.multibuffer_of(doc).is_some() {
            return Err(MultiBufferError::Nested);
        }
        let span = self.span_of(doc, first, last, context)?;
        let m = &mut self.multibuffers.map[mb];
        m.dirty = true;
        let id = match widen(&mut m.excerpts, span) {
            Some(id) => id,
            None => {
                let id = self.next_excerpt_id();
                self.multibuffers.map[mb].excerpts.push(Excerpt {
                    id,
                    source: Source::Live(span),
                });
                id
            }
        };
        let changed = self.sync_multibuffer(mb);
        Ok((
            id,
            Effects {
                text: changed,
                ..Effects::default()
            },
        ))
    }

    /// Removes every excerpt of `mb`.
    pub fn clear_multibuffer(
        &mut self,
        mb: MultiBufferId,
        owner: Owner,
    ) -> Result<Effects, MultiBufferError> {
        self.owned(mb, owner)?;
        let m = &mut self.multibuffers.map[mb];
        m.excerpts.clear();
        m.dirty = true;
        let changed = self.sync_multibuffer(mb);
        Ok(Effects {
            text: changed,
            ..Effects::default()
        })
    }

    /// The source of `offset` in multibuffer buffer `doc`: the document
    /// and the offset in it. `None` on a separator, or if `doc` is no
    /// multibuffer's.
    pub fn excerpt_source(&self, doc: DocumentId, offset: usize) -> Option<(DocumentId, usize)> {
        let m = &self.multibuffers.map[self.multibuffer_of(doc)?];
        let spans: Vec<&Span> = m.excerpts.iter().filter_map(live).collect();
        let shown: Vec<usize> = spans.iter().map(|s| s.shown).collect();
        let starts = layout::starts(&shown);
        let i = starts
            .iter()
            .zip(&shown)
            .position(|(&s, &n)| s <= offset && offset <= s + n)?;
        Some((spans[i].doc, spans[i].start + offset - starts[i]))
    }

    /// `multibuffer-goto-source`: shows the source of the cursor's place
    /// in the focused tile, the cursor there.
    pub(crate) fn goto_excerpt_source(&mut self, view: ViewId) -> Effects {
        let Some((doc, cursor)) = self
            .view_selection(view)
            .map(|(doc, s)| (doc, s.primary().head()))
        else {
            return Effects::default();
        };
        let Some((source, offset)) = self.excerpt_source(doc, cursor) else {
            return self.notify("not in an excerpt");
        };
        self.push_jump(view);
        let target = match self.place_document(
            source,
            OpenTarget {
                origin: Some(view),
                ..OpenTarget::default()
            },
        ) {
            Ok(v) => v,
            Err(e) => return self.notify(e),
        };
        let selection = crate::Selection::point(offset);
        let _ = self.set_selection(target, selection);
        Effects {
            text: true,
            selection: true,
            scroll: true,
            ..Effects::default()
        }
    }

    /// `picker-multibuffer`: the places of the picker's rows (search
    /// matches, references, diagnostics), a line of context around each,
    /// as excerpts of one new multibuffer shown in the focused tile.
    pub(crate) fn picker_to_multibuffer(&mut self) -> Effects {
        let Some(p) = self.picker.as_ref() else {
            return Effects::default();
        };
        let title = format!("[matches: {}]", p.query());
        let mut places: Vec<(ExcerptSource, usize)> = Vec::new();
        for row in 0..p.rows().len() {
            let Some(item) = p.item(row) else {
                continue;
            };
            let place = match &item.target {
                PickTarget::Place {
                    open: Some((doc, rev)),
                    range,
                    ..
                } => self.documents.get(*doc).and_then(|d| {
                    let at = d
                        .resolve_anchor(Anchor {
                            revision: *rev,
                            offset: range.start,
                            assoc: Assoc::Before,
                        })
                        .ok()?;
                    let line = d.text().line_of_offset(at).ok()?;
                    Some((ExcerptSource::Document(*doc), line))
                }),
                PickTarget::Place {
                    open: None,
                    path,
                    line_col: Some(lc),
                    ..
                } => Some((
                    ExcerptSource::Path(path.clone()),
                    (lc.line as usize).saturating_sub(1),
                )),
                PickTarget::Lsp(location, _) => Some((
                    match location.open {
                        Some((doc, ..)) => ExcerptSource::Document(doc),
                        None => ExcerptSource::Path(location.path.clone()),
                    },
                    location.line as usize,
                )),
                _ => None,
            };
            places.extend(place);
        }
        if places.is_empty() {
            return self.notify("no places to excerpt");
        }
        let origin = self.focus;
        let mut fx = self.close_picker();
        let mb = match self.create_multibuffer(Owner::BUILTIN, &title) {
            Ok(mb) => mb,
            Err(e) => return fx.or(self.notify(e)),
        };
        for (source, line) in places.into_iter().take(MAX_EXCERPTS) {
            if let Ok((_, more)) = self.push_excerpt(mb, Owner::BUILTIN, source, line, line, 1) {
                fx = fx.or(more);
            }
        }
        let doc = self.multibuffers.map[mb].doc;
        match self.place_document(
            doc,
            OpenTarget {
                origin,
                ..OpenTarget::default()
            },
        ) {
            Ok(_) => fx.or(Effects {
                text: true,
                selection: true,
                scroll: true,
                ..Effects::default()
            }),
            Err(e) => fx.or(self.notify(e)),
        }
    }

    /// Drops `owner`'s multibuffers (their buffers close with it).
    pub(crate) fn remove_multibuffers_of(&mut self, owner: Owner) {
        self.multibuffers.map.retain(|_, m| m.owner != owner);
    }

    /// Brings every multibuffer in step with its sources (the module
    /// doc); whether any text changed. O(1) with no multibuffers.
    pub(crate) fn sync_multibuffers(&mut self) -> bool {
        if self.multibuffers.map.is_empty() {
            return false;
        }
        let ids: Vec<MultiBufferId> = self.multibuffers.map.keys().collect();
        let mut changed = false;
        for id in ids {
            changed |= self.sync_multibuffer(id);
        }
        changed
    }

    fn sync_multibuffer(&mut self, id: MultiBufferId) -> bool {
        let Some(m) = self.multibuffers.map.get_mut(id) else {
            return false;
        };
        let (doc, view, synced) = (m.doc, m.view, m.synced);
        if !self.documents.contains_key(doc) || !self.views.contains_key(view) {
            self.multibuffers.map.remove(id);
            return false;
        }
        let mut excerpts = std::mem::take(&mut m.excerpts);
        let mut pull = std::mem::take(&mut m.dirty);
        // 1. Loaded files, closed sources, spans mapped.
        let before = excerpts.len();
        excerpts.retain_mut(|e| match &e.source {
            Source::Pending {
                path,
                first,
                last,
                context,
            } => {
                if let Some(doc) = self.document_at(path)
                    && let Ok(span) = self.span_of(doc, *first, *last, *context)
                {
                    e.source = Source::Live(span);
                    pull = true;
                }
                true
            }
            Source::Live(s) => self.documents.contains_key(s.doc),
        });
        pull |= excerpts.len() != before;
        for e in &mut excerpts {
            if let Source::Live(s) = &mut e.source {
                pull |= self.remap(s);
            }
        }
        // 2. The multibuffer's own edits, to the sources.
        let now = self.documents[doc].revision();
        if now != synced && !pull {
            pull = !self.push_edits(doc, synced, now, &mut excerpts);
        }
        // 3. The sources' text, to the multibuffer.
        let mut changed = now != synced;
        if pull {
            changed |= self.pull_text(id, doc, view, &mut excerpts);
        }
        if let Some(m) = self.multibuffers.map.get_mut(id) {
            m.excerpts = excerpts;
            m.synced = self.documents[doc].revision();
        }
        changed
    }

    /// Routes `doc`'s change sets from `from` to `to` to the sources;
    /// `false` if one could not be (the caller pulls, undoing it).
    fn push_edits(
        &mut self,
        doc: DocumentId,
        from: Revision,
        to: Revision,
        excerpts: &mut [Excerpt],
    ) -> bool {
        let sets: Vec<ChangeSet> = match self.documents[doc].log().after(from, to) {
            Ok(sets) => sets.cloned().collect(),
            Err(_) => return false,
        };
        for changes in sets {
            let edits = crate::document::edits_of(&changes);
            let indices: Vec<usize> = (0..excerpts.len())
                .filter(|&i| matches!(excerpts[i].source, Source::Live(_)))
                .collect();
            let spans: Vec<Span> = indices
                .iter()
                .filter_map(|&i| live(&excerpts[i]).copied())
                .collect();
            // A span whose source changed in this same round no longer
            // matches what the multibuffer showed.
            if spans
                .iter()
                .any(|s| s.end - s.start != s.shown + usize::from(s.end > s.start && !s.eof))
            {
                return false;
            }
            let shown: Vec<usize> = spans.iter().map(|s| s.shown).collect();
            let Ok(routed) = layout::route(&shown, &edits) else {
                self.notify("that edit is in no excerpt: undone");
                return false;
            };
            if routed.is_empty() {
                continue;
            }
            let mut per_doc: Vec<(DocumentId, Vec<Edit>)> = Vec::new();
            for r in &routed {
                let s = spans[r.excerpt];
                let edit = (s.start + r.start, s.start + r.end, r.text.clone());
                match per_doc.iter_mut().find(|(d, _)| *d == s.doc) {
                    Some((_, edits)) => edits.push(edit),
                    None => per_doc.push((s.doc, vec![edit])),
                }
            }
            let mut batch = Vec::with_capacity(per_doc.len());
            for (source, mut edits) in per_doc {
                edits.sort_by_key(|e| e.0);
                let Some(d) = self.documents.get(source) else {
                    return false;
                };
                let mut b = ChangeSetBuilder::new(d.text().byte_len());
                let mut at = 0;
                for (start, end, text) in &edits {
                    b.retain(start - at).delete(end - start).insert(text);
                    at = *end;
                }
                b.retain(d.text().byte_len() - at);
                let expected = d.revision();
                // A commit needs a view of the document.
                if d.views().next().is_none() && self.new_view(source).is_err() {
                    return false;
                }
                let Ok(changes) = b.finish() else {
                    return false;
                };
                batch.push(DocProposal {
                    doc: source,
                    expected,
                    changes,
                });
            }
            if let Err(e) = self.propose_batch(batch, ProposalMode::Strict) {
                self.notify(format!("multibuffer: {e}"));
                return false;
            }
            for r in &routed {
                if let Some(Source::Live(s)) =
                    excerpts.get_mut(indices[r.excerpt]).map(|e| &mut e.source)
                {
                    s.shown = s.shown + r.text.len() - (r.end - r.start);
                }
            }
            for e in excerpts.iter_mut() {
                if let Source::Live(s) = &mut e.source {
                    self.remap(s);
                }
            }
        }
        true
    }

    /// Sets multibuffer `id`'s text to its sources' (the smallest
    /// replacement), its separators and headers anew; whether the text
    /// changed.
    fn pull_text(
        &mut self,
        id: MultiBufferId,
        doc: DocumentId,
        view: ViewId,
        excerpts: &mut [Excerpt],
    ) -> bool {
        let mut contents: Vec<String> = Vec::new();
        for e in excerpts.iter_mut() {
            if let Source::Live(s) = &mut e.source
                && let Some(d) = self.documents.get(s.doc)
            {
                let text = d
                    .text()
                    .slice(s.start..s.end)
                    .map(|t| t.to_string())
                    .unwrap_or_default();
                let content = layout::content(&text).to_owned();
                s.shown = content.len();
                contents.push(content);
            }
        }
        let expected = layout::join(contents.iter().map(String::as_str));
        let old: Vec<MarkerId> = self
            .multibuffers
            .map
            .get_mut(id)
            .map(|m| std::mem::take(&mut m.separators))
            .unwrap_or_default();
        if let Some(d) = self.documents.get_mut(doc) {
            for marker in old {
                d.remove_marker(marker);
            }
        }
        let actual = self.documents[doc].text().to_string();
        let mut changed = false;
        if let Some((start, end, text)) = layout::diff(&actual, &expected) {
            let mut b = ChangeSetBuilder::new(actual.len());
            b.retain(start)
                .delete(end - start)
                .insert(&text)
                .retain(actual.len() - end);
            changed = b
                .finish()
                .is_ok_and(|c| self.commit(view, Transaction::new(c, None)).is_ok());
        }
        // Separators: read-only, so nothing crosses an excerpt's edge.
        let shown: Vec<usize> = contents.iter().map(String::len).collect();
        let starts = layout::starts(&shown);
        if let Some(ns) = self.namespace(MULTIBUFFER_NAMESPACE) {
            let specs: Vec<MarkerSpec> = starts
                .iter()
                .zip(&shown)
                .map(|(&s, &n)| MarkerSpec {
                    read_only: true,
                    on_delete: OnDelete::Collapse,
                    ..MarkerSpec::new(s + n, s + n + 1, ns, Owner::BUILTIN)
                })
                .collect();
            if let Ok(ids) = self.add_markers(doc, specs)
                && let Some(m) = self.multibuffers.map.get_mut(id)
            {
                m.separators = ids;
            }
        }
        // Headers: the file and first line above each excerpt.
        self.clear_display(Some(doc), Owner::BUILTIN, DisplayKind::Blocks);
        let headers: Vec<(usize, String)> = excerpts
            .iter()
            .filter_map(live)
            .zip(&starts)
            .map(|(s, &at)| (at, self.excerpt_header(s)))
            .collect();
        for (at, header) in headers {
            let _ = self.add_block(
                doc,
                Owner::BUILTIN,
                at,
                BlockPlacement::Above,
                vec![vec![StyledText::new(&header, None)]],
            );
        }
        changed
    }

    fn excerpt_header(&self, s: &Span) -> String {
        let Some(d) = self.documents.get(s.doc) else {
            return String::new();
        };
        let name = d
            .path()
            .map(|p| p.display().to_string())
            .or_else(|| d.name().map(str::to_owned))
            .unwrap_or_else(|| "[scratch]".to_owned());
        let line = d.text().line_of_offset(s.start).unwrap_or(0);
        format!("── {name}:{} ──", line + 1)
    }

    /// Whole lines `first - context ..= last + context` of `doc`.
    fn span_of(
        &self,
        doc: DocumentId,
        first: usize,
        last: usize,
        context: usize,
    ) -> Result<Span, MultiBufferError> {
        let d = self
            .documents
            .get(doc)
            .ok_or(MultiBufferError::NoSuchDocument(doc))?;
        let text = d.text();
        let lines = text.line_count();
        if first >= lines {
            return Err(MultiBufferError::NoSuchLine(first));
        }
        let top = first.saturating_sub(context);
        let bottom = last.saturating_add(context).min(lines - 1);
        let start = text.line_start(top).unwrap_or(0);
        let end = text
            .line_range_with_terminator(bottom)
            .map_or(text.byte_len(), |r| r.end);
        Ok(Span {
            doc,
            start,
            end,
            rev: d.revision(),
            eof: end == text.byte_len() && !ends_line(text, end),
            shown: 0,
        })
    }

    /// Maps `s` to its document's current revision, whole lines kept;
    /// whether it moved.
    fn remap(&self, s: &mut Span) -> bool {
        let Some(d) = self.documents.get(s.doc) else {
            return false;
        };
        if d.revision() == s.rev {
            return false;
        }
        let text = d.text();
        let len = text.byte_len();
        let at = |offset, assoc| {
            d.resolve_anchor(Anchor {
                revision: s.rev,
                offset,
                assoc,
            })
            .unwrap_or(offset)
            .min(len)
        };
        let end_assoc = if s.eof { Assoc::After } else { Assoc::Before };
        let (start, end) = (at(s.start, Assoc::Before), at(s.end, end_assoc));
        let start = text
            .line_of_offset(start)
            .and_then(|l| text.line_start(l))
            .unwrap_or(0);
        let end = end.max(start);
        let end = if end == start
            || end == len
            || text.line_start(text.line_of_offset(end).unwrap_or(0)) == Ok(end)
        {
            end
        } else {
            text.line_of_offset(end)
                .and_then(|l| text.line_range_with_terminator(l))
                .map_or(len, |r| r.end)
        };
        *s = Span {
            start,
            end,
            rev: d.revision(),
            eof: end == len && !ends_line(text, end),
            ..*s
        };
        true
    }

    fn owned(&self, mb: MultiBufferId, owner: Owner) -> Result<&MultiBuffer, MultiBufferError> {
        let m = self
            .multibuffers
            .map
            .get(mb)
            .ok_or(MultiBufferError::NoSuchMultiBuffer)?;
        if m.owner != owner {
            return Err(MultiBufferError::NotOwner);
        }
        Ok(m)
    }

    fn next_excerpt_id(&mut self) -> ExcerptId {
        self.multibuffers.next_excerpt += 1;
        ExcerptId(self.multibuffers.next_excerpt)
    }
}

fn live(e: &Excerpt) -> Option<&Span> {
    match &e.source {
        Source::Live(s) => Some(s),
        Source::Pending { .. } => None,
    }
}

/// Whether the text before `end` is a line break (or `end` is 0).
fn ends_line(text: &Text, end: usize) -> bool {
    end == 0
        || text
            .slice(end - 1..end)
            .is_ok_and(|t| t == "\n")
}

/// Widens the live excerpt of `span`'s document that overlaps or touches
/// it to cover both; its ID, or `None` if there is none.
fn widen(excerpts: &mut [Excerpt], span: Span) -> Option<ExcerptId> {
    for e in excerpts.iter_mut() {
        if let Source::Live(s) = &mut e.source
            && s.doc == span.doc
            && s.rev == span.rev
            && s.start <= span.end
            && span.start <= s.end
        {
            s.start = s.start.min(span.start);
            if span.end > s.end {
                s.end = span.end;
                s.eof = span.eof;
            }
            return Some(e.id);
        }
    }
    None
}
