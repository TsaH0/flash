//! Language features through the editor (ADR-021): semantic tokens and
//! folding ranges asked of a document's server as its text changes,
//! linked editing ranges asked as the user types, and the same spans and
//! ranges pushed by plugins (`core.language`).
//!
//! # When the server is asked
//!
//! A document shown in a view, whose server offers semantic tokens or
//! folding ranges, is asked for them as soon as the server says it
//! offers them, and again once typing pauses for [`REFRESH_DELAY`] after
//! an edit. The core has no clock: the pause is a deadline the frontend
//! waits for ([`Editor::deadline`]), as auto-completion's. Each kind has
//! at most one call outstanding per document; a newer one replaces it.
//!
//! # Answers
//!
//! An answer is used only for the document's current attachment and
//! server session, and for a revision the document has reached. One for
//! an older revision is mapped forward through the revision log (spans
//! and ranges are positions only); one the log no longer reaches is
//! dropped (a newer call is on its way). Semantic tokens become
//! [`SemanticSpan`]s of the server's source, drawn over the Tree-sitter
//! highlights; folding ranges become the server's [`FoldRanges`]
//! candidates, which the fold commands collapse on request.
//!
//! # Linked editing
//!
//! Each key that changes the text in insert mode, with one cursor, asks
//! the server for the ranges linked with the cursor's. When they come,
//! the range holding the cursor is mapped to the current text (growing
//! with what was typed at its edges), and every other range whose text
//! differs is replaced with its text, proposed against the answer's
//! revision with [`ProposalMode::MapNonOverlapping`] (ADR-016): a range
//! changed since the answer refuses the whole proposal, so a late answer
//! never overwrites newer text. Text not matching the server's
//! `wordPattern` (a space typed into a tag name) is not mirrored.
//!
//! [`FoldRanges`]: crate::semantic::FoldRanges

use std::ops::Range;
use std::time::Duration;

use compact_str::CompactString;
use rustc_hash::FxHashMap;

use super::mode::ModeId;
use super::{DocumentId, Editor, Effects, Event, Owner, ProposalMode, Request, ViewId};
use crate::Assoc;
use crate::changeset::ChangeSet;
use crate::document::{Document, Revision};
use crate::lsp::{
    Call, CallKind, FoldingRange, LinkedRanges, Reply, ReplyBody, ReplyOutcome, SemanticLegend,
    SemanticToken,
};
use crate::marker::ScopeId;
use crate::semantic::{
    FoldRange, OVERLAYS, REFINEMENTS, SemanticSource, SemanticSpan, overlay_scope, refinement,
    type_scope,
};
use crate::transaction::Transaction;

/// How long typing pauses before semantic tokens and folding ranges are
/// asked for again.
pub const REFRESH_DELAY: Duration = Duration::from_millis(150);

/// A call the editor made on its own (ADR-021), waiting for its answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PendingBackground {
    id: u64,
    doc: DocumentId,
    /// The view whose typing asked (linked editing).
    view: Option<ViewId>,
    kind: CallKind,
    session: u64,
    attachment: u64,
    /// The offset asked about, at the call's revision.
    offset: usize,
}

/// Why a plugin's language data was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LanguageError {
    NoSuchDocument(DocumentId),
    /// The owner was removed.
    Retired(Owner),
    /// The revision is in the future or no longer in the log.
    Stale(Revision),
    /// A position is not in the text at the revision.
    InvalidRange(usize, usize),
    /// A scope name was refused (too long, or too many interned).
    Scope(&'static str),
    /// The display refused an inlay (too many).
    Display(crate::display::DisplayError),
}

impl std::fmt::Display for LanguageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LanguageError::NoSuchDocument(d) => write!(f, "no document {d:?}"),
            LanguageError::Retired(o) => write!(f, "owner {} was removed", o.get()),
            LanguageError::Stale(r) => write!(f, "revision {} is gone", r.get()),
            LanguageError::InvalidRange(a, b) => write!(f, "invalid range {a}..{b}"),
            LanguageError::Scope(why) => f.write_str(why),
            LanguageError::Display(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for LanguageError {}

/// A semantic span a plugin pushes: bytes, a token type in the
/// protocol's vocabulary (`function`, `parameter`, …, or any other name)
/// and modifier names (`readonly`, `deprecated`, …).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginSpan {
    pub start: usize,
    pub end: usize,
    pub ty: String,
    pub modifiers: Vec<String>,
}

/// `positions` (offsets at `from`, in any order) mapped to `document`'s
/// current text with `assoc`; `false`, and unchanged, if `from` is out of
/// the log's reach or a position does not fit the text at `from`.
fn map_any(document: &Document, from: Revision, positions: &mut [usize], assoc: Assoc) -> bool {
    if from == document.revision() {
        return positions
            .iter()
            .all(|&p| document.text().check_offset(p).is_ok());
    }
    let mut order: Vec<usize> = (0..positions.len()).collect();
    order.sort_by_key(|&i| positions[i]);
    let mut sorted: Vec<usize> = order.iter().map(|&i| positions[i]).collect();
    if document.map_from(from, &mut sorted, assoc).is_err() {
        return false;
    }
    for (k, &i) in order.iter().enumerate() {
        positions[i] = sorted[k];
    }
    true
}

/// `spans` (at `from`) mapped to the current text, starts after text
/// inserted at them and ends before; emptied ones dropped. `None` if
/// they cannot be mapped.
fn map_spans_from(
    document: &Document,
    from: Revision,
    spans: &mut Vec<SemanticSpan>,
) -> Option<()> {
    if from == document.revision() {
        return Some(());
    }
    spans.sort_by_key(|s| s.start);
    let mut starts: Vec<usize> = spans.iter().map(|s| s.start).collect();
    let mut ends: Vec<usize> = spans.iter().map(|s| s.end).collect();
    // Ends of non-overlapping spans sorted by start are sorted too; a
    // plugin's may overlap, so they are mapped in any order.
    if !map_any(document, from, &mut starts, Assoc::After)
        || !map_any(document, from, &mut ends, Assoc::Before)
    {
        return None;
    }
    for (s, (a, b)) in spans.iter_mut().zip(starts.into_iter().zip(ends)) {
        (s.start, s.end) = (a, b);
    }
    spans.retain(|s| s.start < s.end);
    Some(())
}

/// `ranges` (at `from`) mapped to the current text; `None` if they
/// cannot be.
fn map_folds_from(document: &Document, from: Revision, ranges: &mut [FoldRange]) -> Option<()> {
    let mut starts: Vec<usize> = ranges.iter().map(|r| r.start).collect();
    let mut ends: Vec<usize> = ranges.iter().map(|r| r.end).collect();
    if !map_any(document, from, &mut starts, Assoc::After)
        || !map_any(document, from, &mut ends, Assoc::Before)
    {
        return None;
    }
    for (r, (a, b)) in ranges.iter_mut().zip(starts.into_iter().zip(ends)) {
        (r.start, r.end) = (a, b.max(a));
    }
    Some(())
}

/// Whether `word` is all of one match of `pattern` (a server's
/// `wordPattern`); a pattern that does not compile matches anything.
fn whole_match(pattern: &str, word: &str) -> bool {
    match regex_cursor::regex_automata::meta::Regex::new(&format!("^(?:{pattern})$")) {
        Ok(re) => re.is_match(word),
        Err(_) => true,
    }
}

impl Editor {
    // ---- asking ----

    /// Schedules semantic tokens and folding ranges for every document
    /// shown, attached to a server offering them, whose text changed
    /// since they were last asked for. O(documents).
    pub(crate) fn schedule_language_refresh(&mut self) {
        let due = self.now.saturating_add(REFRESH_DELAY);
        for (_, d) in self.documents.iter_mut() {
            let shown = d.views().next().is_some();
            let revision = d.revision();
            let Some(lsp) = d.lsp_state_mut() else {
                continue;
            };
            let offered = lsp.features.semantic_tokens.is_some() || lsp.features.folding_ranges;
            if offered
                && shown
                && lsp.session.is_some()
                && lsp.refresh_due.is_none()
                && lsp.refreshed != Some(revision)
            {
                lsp.refresh_due = Some(due);
                self.language_due = Some(self.language_due.map_or(due, |t| t.min(due)));
            }
        }
    }

    /// Asks `doc`'s server for its semantic tokens and folding ranges now
    /// (its features just arrived).
    pub(crate) fn refresh_language_now(&mut self, doc: DocumentId) {
        let now = self.now;
        if let Some(lsp) = self.documents.get_mut(doc).and_then(|d| d.lsp_state_mut()) {
            lsp.refresh_due = Some(now);
            lsp.refreshed = None;
            self.language_due = Some(self.language_due.map_or(now, |t| t.min(now)));
        }
    }

    /// When the next refresh is due.
    pub(crate) fn language_deadline(&self) -> Option<crate::document::Timestamp> {
        self.language_due
    }

    /// Asks every document whose refresh is due by `now`.
    pub(crate) fn fire_language(&mut self, now: crate::document::Timestamp) {
        if self.language_due.is_none_or(|t| t > now) {
            return;
        }
        self.language_due = None;
        let due: Vec<(DocumentId, crate::document::Timestamp)> = self
            .documents
            .iter()
            .filter_map(|(id, d)| Some((id, d.lsp_state()?.refresh_due?)))
            .collect();
        for (doc, at) in due {
            if at > now {
                self.language_due = Some(self.language_due.map_or(at, |t| t.min(at)));
                continue;
            }
            let Some(d) = self.documents.get_mut(doc) else {
                continue;
            };
            let revision = d.revision();
            let shown = d.views().next().is_some();
            let Some(lsp) = d.lsp_state_mut() else {
                continue;
            };
            lsp.refresh_due = None;
            if !shown {
                continue;
            }
            lsp.refreshed = Some(revision);
            let (semantic, folding) = (
                lsp.features.semantic_tokens.is_some(),
                lsp.features.folding_ranges,
            );
            if semantic {
                self.send_background(doc, None, CallKind::SemanticTokens, 0);
            }
            if folding {
                self.send_background(doc, None, CallKind::FoldingRanges, 0);
            }
        }
    }

    /// Queues a background call of `kind` about `doc` at `offset`, after
    /// the document's pending changes; it replaces an outstanding one of
    /// its kind for the document. Whether it was queued (the document is
    /// attached to a running session).
    fn send_background(
        &mut self,
        doc: DocumentId,
        view: Option<ViewId>,
        kind: CallKind,
        offset: usize,
    ) -> bool {
        let Some(document) = self.documents.get_mut(doc) else {
            return false;
        };
        let revision = document.revision();
        let text = document.text().clone();
        let lone_crs = document.lone_crs();
        let Some(lsp) = document.lsp_state_mut() else {
            return false;
        };
        let (Some(session), attachment) = (lsp.session, lsp.attachment) else {
            return false;
        };
        if let Some(sync) = lsp.take() {
            self.requests.push(Request::LspSync {
                doc,
                sync,
                text,
                lone_crs,
                revision,
            });
        }
        let id = self.next_lsp_call;
        self.next_lsp_call += 1;
        self.requests.push(Request::LspCall(Call {
            id,
            doc,
            revision,
            offset,
            kind: kind.clone(),
        }));
        self.lsp_background
            .retain(|b| !(b.doc == doc && b.kind == kind));
        self.lsp_background.push(PendingBackground {
            id,
            doc,
            view,
            kind,
            session,
            attachment,
            offset,
        });
        true
    }

    /// After `event`: a key that changed the text (`typed`) in insert
    /// mode, with one cursor, in a document whose server offers linked
    /// editing, asks for the ranges linked with the cursor's.
    pub(crate) fn note_linked_editing(&mut self, event: &Event, typed: bool) {
        if !typed || !matches!(event, Event::Key(_)) || self.prompt.is_some() {
            return;
        }
        let Some(view) = self.focus else {
            return;
        };
        let Some((v, d)) = self.view_document(view) else {
            return;
        };
        let doc = v.doc();
        let offered = v.mode == ModeId::INSERT
            && d.lsp_state()
                .is_some_and(|l| l.session.is_some() && l.features.linked_editing)
            && d.selection(view).is_some_and(|s| s.ranges().len() == 1);
        if !offered {
            return;
        }
        if let Some(at) = self.cursor_position(view) {
            self.send_background(doc, Some(view), CallKind::LinkedEditing, at);
        }
    }

    // ---- answers ----

    /// The answer to a background call, if `reply` is one; else `reply`
    /// back.
    pub(crate) fn background_reply(
        &mut self,
        reply: Reply,
    ) -> Result<(Effects, ReplyOutcome), Reply> {
        let Some(i) = self.lsp_background.iter().position(|b| b.id == reply.id) else {
            return Err(reply);
        };
        let call = self.lsp_background.swap_remove(i);
        Ok(self.background_answered(call, reply))
    }

    fn background_answered(
        &mut self,
        call: PendingBackground,
        reply: Reply,
    ) -> (Effects, ReplyOutcome) {
        let stale = (Effects::default(), ReplyOutcome::Stale);
        let Some(document) = self.documents.get(call.doc) else {
            return stale;
        };
        let current = document
            .lsp_state()
            .is_some_and(|l| l.session == Some(call.session) && l.attachment == call.attachment)
            && reply.session == call.session
            && reply.doc == call.doc
            && reply.revision <= document.revision();
        if !current {
            return stale;
        }
        match reply.body {
            ReplyBody::SemanticTokens { legend, tokens } => {
                self.semantic_answered(call.doc, reply.revision, &legend, &tokens)
            }
            ReplyBody::FoldingRanges(ranges) => {
                self.folds_answered(call.doc, reply.revision, ranges)
            }
            ReplyBody::LinkedEditing(linked) => self.linked_answered(&call, reply.revision, linked),
            ReplyBody::Failed(_) => (Effects::default(), ReplyOutcome::Failed),
            ReplyBody::TimedOut => (Effects::default(), ReplyOutcome::TimedOut),
            _ => stale,
        }
    }

    /// The scopes of `legend`'s tokens: `(type, modifiers)` to the type's
    /// scope (refined by a modifier) and an overlay's.
    fn semantic_spans(
        &mut self,
        legend: &SemanticLegend,
        tokens: &[SemanticToken],
    ) -> Vec<SemanticSpan> {
        let bit = |name: &str| {
            legend
                .modifiers
                .iter()
                .position(|m| m == name)
                .filter(|&i| i < 32)
                .map_or(0, |i| 1u32 << i)
        };
        let mask = REFINEMENTS
            .iter()
            .chain(OVERLAYS)
            .fold(0, |m, (name, _)| m | bit(name));
        let mut table: FxHashMap<(u32, u32), (ScopeId, Option<ScopeId>)> = FxHashMap::default();
        let mut spans = Vec::with_capacity(tokens.len());
        for t in tokens {
            let key = (t.ty, t.modifiers & mask);
            let (scope, modifier) = match table.get(&key) {
                Some(found) => *found,
                None => {
                    let Some(name) = legend.types.get(t.ty as usize) else {
                        continue;
                    };
                    let is_set = |m: &str| key.1 & bit(m) != 0;
                    let mut scope = type_scope(name);
                    if let Some(suffix) = refinement(is_set) {
                        scope.push('.');
                        scope.push_str(suffix);
                    }
                    let scope = self.scope(&scope);
                    let modifier = overlay_scope(is_set).map(|s| self.scope(s));
                    table.insert(key, (scope, modifier));
                    (scope, modifier)
                }
            };
            spans.push(SemanticSpan {
                start: t.start,
                end: t.end,
                scope,
                modifier,
            });
        }
        spans
    }

    fn semantic_answered(
        &mut self,
        doc: DocumentId,
        revision: Revision,
        legend: &SemanticLegend,
        tokens: &[SemanticToken],
    ) -> (Effects, ReplyOutcome) {
        let mut spans = self.semantic_spans(legend, tokens);
        let Some(document) = self.documents.get_mut(doc) else {
            return (Effects::default(), ReplyOutcome::Stale);
        };
        if map_spans_from(document, revision, &mut spans).is_none() {
            return (Effects::default(), ReplyOutcome::Stale);
        }
        let empty = spans.is_empty();
        let (layers, len) = document.semantic_mut();
        let before = layers.source(SemanticSource::Lsp).is_some();
        layers.set(SemanticSource::Lsp, spans, len);
        let fx = Effects {
            syntax: before || !empty,
            ..Effects::default()
        };
        (
            fx,
            if empty {
                ReplyOutcome::Empty
            } else {
                ReplyOutcome::Used
            },
        )
    }

    fn folds_answered(
        &mut self,
        doc: DocumentId,
        revision: Revision,
        ranges: Vec<FoldingRange>,
    ) -> (Effects, ReplyOutcome) {
        let Some(document) = self.documents.get_mut(doc) else {
            return (Effects::default(), ReplyOutcome::Stale);
        };
        let mut ranges: Vec<FoldRange> = ranges
            .into_iter()
            .map(|r| FoldRange {
                start: r.start,
                end: r.end,
                text: r.collapsed_text.map(CompactString::from),
            })
            .collect();
        if map_folds_from(document, revision, &mut ranges).is_none() {
            return (Effects::default(), ReplyOutcome::Stale);
        }
        let empty = ranges.is_empty();
        let (folds, len) = document.fold_ranges_mut();
        folds.set(SemanticSource::Lsp, ranges, len);
        let outcome = if empty {
            ReplyOutcome::Empty
        } else {
            ReplyOutcome::Used
        };
        (Effects::default(), outcome)
    }

    fn linked_answered(
        &mut self,
        call: &PendingBackground,
        revision: Revision,
        linked: LinkedRanges,
    ) -> (Effects, ReplyOutcome) {
        let empty = (Effects::default(), ReplyOutcome::Empty);
        let stale = (Effects::default(), ReplyOutcome::Stale);
        let Some(view) = call
            .view
            .filter(|v| self.views.get(*v).is_some_and(|v| v.doc == call.doc))
        else {
            return stale;
        };
        let at = call.offset;
        let Some(&primary) = linked.ranges.iter().find(|(s, e)| *s <= at && at <= *e) else {
            return empty;
        };
        if linked.ranges.len() < 2 {
            return empty;
        }
        let Some(document) = self.documents.get(call.doc) else {
            return stale;
        };
        // The cursor's range now, with what was typed at its edges.
        let (mut start, mut end) = ([primary.0], [primary.1]);
        if !map_any(document, revision, &mut start, Assoc::Before)
            || !map_any(document, revision, &mut end, Assoc::After)
        {
            return stale;
        }
        let Ok(word) = document
            .text()
            .slice(start[0]..end[0].max(start[0]))
            .map(|s| s.to_string())
        else {
            return stale;
        };
        if linked
            .word_pattern
            .as_deref()
            .is_some_and(|p| !whole_match(p, &word))
        {
            return empty;
        }
        let Some(then) = document.text_at(revision) else {
            return stale;
        };
        let edits: Vec<(Range<usize>, &str)> = linked
            .ranges
            .iter()
            .filter(|r| **r != primary)
            .filter(|(a, b)| then.slice(*a..*b).is_ok_and(|s| s != word.as_str()))
            .map(|(a, b)| (*a..*b, word.as_str()))
            .collect();
        if edits.is_empty() {
            return empty;
        }
        let Ok(changes) = ChangeSet::from_edits(then.byte_len(), edits) else {
            return stale;
        };
        match self.propose_with(
            view,
            revision,
            Transaction::new(changes, None),
            ProposalMode::MapNonOverlapping,
        ) {
            Ok(_) => (
                Effects {
                    text: true,
                    selection: true,
                    scroll: true,
                    ..Effects::default()
                },
                ReplyOutcome::Used,
            ),
            Err(_) => stale,
        }
    }

    /// Forgets `doc`'s server's spans, ranges and outstanding calls (its
    /// session ended or changed, or it was detached).
    pub(crate) fn clear_lsp_language(&mut self, doc: DocumentId) -> Effects {
        self.lsp_background.retain(|b| b.doc != doc);
        let Some(d) = self.documents.get_mut(doc) else {
            return Effects::default();
        };
        if let Some(lsp) = d.lsp_state_mut() {
            lsp.refresh_due = None;
            lsp.refreshed = None;
        }
        d.fold_ranges_mut().0.clear(SemanticSource::Lsp);
        Effects {
            syntax: d.semantic_mut().0.clear(SemanticSource::Lsp),
            ..Effects::default()
        }
    }

    // ---- plugins (`core.language`) ----

    fn language_doc(
        &mut self,
        doc: DocumentId,
        owner: Owner,
    ) -> Result<&mut Document, LanguageError> {
        self.owners
            .check(owner)
            .map_err(|_| LanguageError::Retired(owner))?;
        self.documents
            .get_mut(doc)
            .ok_or(LanguageError::NoSuchDocument(doc))
    }

    /// Replaces `owner`'s semantic spans in `doc` with `spans`, offsets
    /// in the text at `revision` (the current one if `None`), mapped to
    /// the current text. Drawn over the server's. How many are kept.
    pub fn set_semantic_spans(
        &mut self,
        doc: DocumentId,
        owner: Owner,
        revision: Option<Revision>,
        spans: Vec<PluginSpan>,
    ) -> Result<usize, LanguageError> {
        let revision = revision.unwrap_or_else(|| {
            self.documents
                .get(doc)
                .map_or(Revision::ZERO, Document::revision)
        });
        let len = self
            .language_doc(doc, owner)?
            .text_len_at(revision)
            .ok_or(LanguageError::Stale(revision))?;
        if let Some(s) = spans.iter().find(|s| s.start > s.end || s.end > len) {
            return Err(LanguageError::InvalidRange(s.start, s.end));
        }
        let mut names: FxHashMap<(String, Vec<String>), (ScopeId, Option<ScopeId>)> =
            FxHashMap::default();
        let mut out = Vec::with_capacity(spans.len());
        for s in spans {
            let key = (s.ty, s.modifiers);
            let (scope, modifier) = match names.get(&key) {
                Some(found) => *found,
                None => {
                    let is_set = |m: &str| key.1.iter().any(|n| n == m);
                    let mut scope = type_scope(&key.0);
                    if let Some(suffix) = refinement(is_set) {
                        scope.push('.');
                        scope.push_str(suffix);
                    }
                    let scope = self.plugin_scope(&scope).map_err(LanguageError::Scope)?;
                    let modifier = overlay_scope(is_set).map(|s| self.scope(s));
                    names.insert(key, (scope, modifier));
                    (scope, modifier)
                }
            };
            out.push(SemanticSpan {
                start: s.start,
                end: s.end,
                scope,
                modifier,
            });
        }
        let document = self.language_doc(doc, owner)?;
        map_spans_from(document, revision, &mut out).ok_or(LanguageError::Stale(revision))?;
        let (layers, len) = document.semantic_mut();
        layers.set(SemanticSource::Plugin(owner), out, len);
        Ok(layers
            .source(SemanticSource::Plugin(owner))
            .map_or(0, <[_]>::len))
    }

    /// Removes `owner`'s semantic spans from `doc`. Whether it had any.
    pub fn clear_semantic_spans(&mut self, doc: DocumentId, owner: Owner) -> bool {
        self.documents
            .get_mut(doc)
            .is_some_and(|d| d.semantic_mut().0.clear(SemanticSource::Plugin(owner)))
    }

    /// Replaces `owner`'s folding ranges in `doc` (offsets at `revision`,
    /// the current one if `None`): candidates the fold commands collapse,
    /// as a server's. How many are kept.
    pub fn set_fold_ranges(
        &mut self,
        doc: DocumentId,
        owner: Owner,
        revision: Option<Revision>,
        mut ranges: Vec<FoldRange>,
    ) -> Result<usize, LanguageError> {
        let document = self.language_doc(doc, owner)?;
        let revision = revision.unwrap_or(document.revision());
        let len = document
            .text_len_at(revision)
            .ok_or(LanguageError::Stale(revision))?;
        if let Some(r) = ranges.iter().find(|r| r.start > r.end || r.end > len) {
            return Err(LanguageError::InvalidRange(r.start, r.end));
        }
        map_folds_from(document, revision, &mut ranges).ok_or(LanguageError::Stale(revision))?;
        let (folds, len) = document.fold_ranges_mut();
        folds.set(SemanticSource::Plugin(owner), ranges, len);
        Ok(folds
            .source(SemanticSource::Plugin(owner))
            .map_or(0, <[_]>::len))
    }

    /// Removes `owner`'s folding ranges from `doc`. Whether it had any.
    pub fn clear_fold_ranges(&mut self, doc: DocumentId, owner: Owner) -> bool {
        self.documents
            .get_mut(doc)
            .is_some_and(|d| d.fold_ranges_mut().0.clear(SemanticSource::Plugin(owner)))
    }

    /// Replaces `owner`'s inlays in `doc` with `inlays` (`(offset, kind,
    /// text)`, offsets at `revision`, the current one if `None`), mapped
    /// to the current text: inlay hints from a plugin. Their IDs.
    pub fn set_inlay_hints(
        &mut self,
        doc: DocumentId,
        owner: Owner,
        revision: Option<Revision>,
        mut inlays: Vec<(usize, crate::display::InlayKind, crate::display::StyledText)>,
    ) -> Result<Vec<crate::display::InlayId>, LanguageError> {
        let document = self.language_doc(doc, owner)?;
        let revision = revision.unwrap_or(document.revision());
        let len = document
            .text_len_at(revision)
            .ok_or(LanguageError::Stale(revision))?;
        if let Some((at, ..)) = inlays.iter().find(|(at, ..)| *at > len) {
            return Err(LanguageError::InvalidRange(*at, *at));
        }
        let mut at: Vec<usize> = inlays.iter().map(|i| i.0).collect();
        if !map_any(document, revision, &mut at, Assoc::Before) {
            return Err(LanguageError::Stale(revision));
        }
        for (inlay, at) in inlays.iter_mut().zip(at) {
            inlay.0 = at;
        }
        self.set_inlays(doc, owner, inlays).map_err(|e| match e {
            super::DisplayApiError::NoSuchDocument(d) => LanguageError::NoSuchDocument(d),
            super::DisplayApiError::Retired(o) => LanguageError::Retired(o),
            super::DisplayApiError::Display(e) => LanguageError::Display(e),
        })
    }

    /// Everything `owner` pushed to any document's language layers.
    pub(crate) fn remove_language_of(&mut self, owner: Owner) {
        let source = SemanticSource::Plugin(owner);
        for (_, d) in self.documents.iter_mut() {
            if !d.semantic().is_empty() {
                d.semantic_mut().0.clear(source);
            }
            if !d.fold_ranges().is_empty() {
                d.fold_ranges_mut().0.clear(source);
            }
        }
    }

    /// The owner of folds the fold commands make from folding ranges
    /// (allocated once; never removed).
    pub(crate) fn fold_ranges_owner(&mut self) -> Owner {
        if let Some(owner) = self.fold_ranges_owner {
            return owner;
        }
        let owner = self.new_owner("folding-ranges").unwrap_or(Owner::BUILTIN);
        self.fold_ranges_owner = Some(owner);
        owner
    }
}
