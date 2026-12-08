//! Languages and parsing through the editor (PLAN Stage 9): registered
//! languages, detection when a document is created, the `syntax` option
//! and the `language` command.

use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

use super::{
    DocumentId, Editor, Effects, OptionId, OptionValue, Owner, OwnerError, Request, ViewId,
};
use crate::Assoc;
use crate::changeset::Op;
use crate::document::Revision;
use crate::marker::ScopeId;
use crate::syntax::{LanguageId, LanguageInfo, SyntaxDone, SyntaxJob, SyntaxSpan};
use crate::text::Text;

/// The most span-revisions (spans and windows × revisions since the job)
/// an older result may cost to map on the editor thread: about 0.65 ms
/// at the owner's measured 2.5 ns each.
const STALE_MAP_BUDGET: u64 = 1 << 18;

/// Bytes of the first line read for detection.
const FIRST_LINE_BYTES: usize = 256;

/// A view's window is its lines around the screen while they span at
/// most these two together; past that (long lines), each visible line is
/// asked for only around what is drawn of it.
const WINDOW_BEFORE: usize = 32 << 10;
const WINDOW_AFTER: usize = 64 << 10;

/// The theme scopes of one language's captures, by capture index.
#[derive(Debug, Clone)]
pub(crate) struct CaptureScopes {
    captures: Arc<[String]>,
    scopes: Vec<ScopeId>,
}

/// A registered language.
#[derive(Debug, Clone)]
pub(crate) struct LanguageEntry {
    info: LanguageInfo,
    owner: Owner,
}

impl Editor {
    /// Registers a language for detection and parsing (`info.name` is the
    /// parser's name in the syntax worker). A name registered again
    /// replaces the entry and keeps its ID and its place in detection's
    /// order. Documents opened afterwards are detected against it; open
    /// ones are detected again. A removed owner registers nothing.
    pub fn register_language(
        &mut self,
        info: LanguageInfo,
        owner: Owner,
    ) -> Result<LanguageId, OwnerError> {
        self.owners.check(owner)?;
        let entry = LanguageEntry { info, owner };
        let id = match self.language_id(&entry.info.name) {
            Some(id) => {
                *self.languages.get_mut(id.0).expect("live") = entry;
                id
            }
            None => {
                let id = LanguageId(self.languages.insert(entry).ok_or(OwnerError::Exhausted)?);
                self.language_order.push(id);
                id
            }
        };
        self.apply_languages();
        Ok(id)
    }

    /// The language registered as `name`.
    pub fn language_id(&self, name: &str) -> Option<LanguageId> {
        self.languages
            .iter()
            .find(|(_, e)| e.info.name == name)
            .map(|(key, _)| LanguageId(key))
    }

    pub fn language_info(&self, id: LanguageId) -> Option<&LanguageInfo> {
        self.languages.get(id.0).map(|e| &e.info)
    }

    /// The language a document at `path` starting with `text` is in: the
    /// first exact extension match, else the first case-insensitive match,
    /// else the first whose first-line prefix the text starts with
    /// ("first": in registration order).
    pub fn detect_language(&self, path: Option<&Path>, text: &Text) -> Option<LanguageId> {
        let live = || {
            self.language_order
                .iter()
                .filter_map(|&id| Some((id, &self.languages.get(id.0)?.info)))
        };
        let extension = path
            .and_then(Path::extension)
            .and_then(|e| e.to_str())
            .unwrap_or("");
        if !extension.is_empty() {
            let mut folded = None;
            for (id, info) in live() {
                for ext in &info.extensions {
                    if ext == extension {
                        return Some(id);
                    }
                    if folded.is_none() && ext.eq_ignore_ascii_case(extension) {
                        folded = Some(id);
                    }
                }
            }
            if folded.is_some() {
                return folded;
            }
        }
        let end = text.floor_char_boundary(
            text.line_range(0)
                .map_or(0, |r| r.end)
                .min(FIRST_LINE_BYTES),
        );
        let first = text
            .slice(0..end)
            .map(|s| s.to_string())
            .unwrap_or_default();
        live()
            .find(|(_, info)| {
                info.first_lines
                    .iter()
                    .any(|p| first.starts_with(p.as_str()))
            })
            .map(|(id, _)| id)
    }

    /// The name of `doc`'s language, if it is parsed.
    pub fn language_name(&self, doc: DocumentId) -> Option<&str> {
        let id = self.documents.get(doc)?.language()?;
        self.language_info(id).map(|i| i.name.as_str())
    }

    /// Sets `doc`'s language by name, or no language (`None`), instead of
    /// the detected one. An unknown name is an error and changes nothing.
    pub fn set_language(&mut self, doc: DocumentId, name: Option<&str>) -> Result<(), String> {
        if !self.documents.contains_key(doc) {
            return Err("no such document".to_owned());
        }
        let id = match name {
            None => None,
            Some(n) => Some(
                self.language_id(n)
                    .ok_or_else(|| format!("unknown language {n:?}"))?,
            ),
        };
        self.chosen_language.insert(doc, id);
        self.apply_language(doc);
        Ok(())
    }

    /// Whether `doc` is to be highlighted: the `syntax` option, and its
    /// size within `syntax-max-bytes` (its language aside).
    fn syntax_enabled(&self, doc: DocumentId) -> bool {
        let on =
            self.options.get(OptionId::SYNTAX, None, Some(doc)) != Some(OptionValue::Bool(false));
        on && !self.over_syntax_cap(doc)
    }

    /// Whether `doc` is larger than `syntax-max-bytes`.
    fn over_syntax_cap(&self, doc: DocumentId) -> bool {
        let max = match self
            .options
            .get(OptionId::SYNTAX_MAX_BYTES, None, Some(doc))
        {
            Some(OptionValue::Int(n)) => usize::try_from(n).unwrap_or(usize::MAX),
            _ => usize::MAX,
        };
        self.documents
            .get(doc)
            .is_some_and(|d| d.text().byte_len() > max)
    }

    /// Gives `doc` the language it should have (the one chosen with
    /// [`Editor::set_language`], else detected), whatever its
    /// highlighting, then starts or ends its highlighting session
    /// ([`Editor::apply_highlighting`]).
    pub(crate) fn apply_language(&mut self, doc: DocumentId) {
        let Some(document) = self.documents.get(doc) else {
            return;
        };
        let wanted = match self.chosen_language.get(doc) {
            Some(&chosen) => chosen,
            None => self.detect_language(document.path(), document.text()),
        };
        if document.language() != wanted {
            if document.is_highlighted() {
                // The worker's tree is for the old language.
                self.requests.push(Request::SyntaxClose(doc));
            }
            if let Some(document) = self.documents.get_mut(doc) {
                document.set_language(wanted);
            }
        }
        self.apply_highlighting(doc);
        self.apply_lsp(doc);
    }

    /// Starts `doc`'s highlighting session if it has a language and is to
    /// be highlighted ([`Editor::syntax_enabled`]), or ends it (the worker
    /// forgets the tree) if not. A new session accepts only results of
    /// jobs made from now on, so a result from before (the `syntax` option
    /// off and on, the size cap crossed and back) is dropped. O(1).
    pub(crate) fn apply_highlighting(&mut self, doc: DocumentId) {
        let on = self.syntax_enabled(doc);
        let first_job = self.next_syntax_job;
        let Some(document) = self.documents.get_mut(doc) else {
            return;
        };
        let was = document.is_highlighted();
        if document.set_highlighted(on, first_job) && was {
            self.requests.push(Request::SyntaxClose(doc));
        }
    }

    /// [`Editor::apply_language`] for every document.
    /// Re-detects `doc`'s language if the changes from revision `from` to
    /// `to` may have changed what detection reads: the first
    /// [`FIRST_LINE_BYTES`] bytes. A change set that starts by keeping at
    /// least that many cannot have. O(changes in between); detection
    /// itself only when the start changed and no language was chosen.
    pub(crate) fn redetect_after(&mut self, doc: DocumentId, from: Revision, to: Revision) {
        if self.chosen_language.contains_key(doc) || self.languages.len() == 0 {
            return;
        }
        let Some(document) = self.documents.get(doc) else {
            return;
        };
        let log = document.log();
        // Changes no longer in the log (an undo past it): assume touched.
        let complete = log.oldest(to) <= from;
        let touched = !complete
            || log.since(from).any(|changes| {
                !matches!(changes.ops().first(), Some(&Op::Retain(n)) if n >= FIRST_LINE_BYTES)
            });
        if touched {
            self.apply_language(doc);
        }
    }

    /// Starts or ends every document's highlighting session and language
    /// server attachment for the options now in force, without detecting
    /// languages again (an option change does not change a language;
    /// Stage 10b).
    pub(crate) fn apply_options_to_documents(&mut self) {
        let docs: Vec<DocumentId> = self.documents.keys().collect();
        for doc in docs {
            self.apply_highlighting(doc);
            self.apply_lsp(doc);
        }
    }

    pub(crate) fn apply_languages(&mut self) {
        let docs: Vec<DocumentId> = self.documents.keys().collect();
        for doc in docs {
            self.apply_language(doc);
        }
    }

    /// Removes the languages `owner` registered; documents in them are no
    /// longer parsed. Part of [`Editor::remove_owner`].
    pub(crate) fn remove_languages_of(&mut self, owner: Owner) {
        let mut removed = false;
        let languages = &mut self.languages;
        self.language_order.retain(|&id| {
            let theirs = languages.get(id.0).is_some_and(|e| e.owner == owner);
            if theirs {
                languages.remove(id.0);
                removed = true;
            }
            !theirs
        });
        if removed {
            let gone: Vec<DocumentId> = self
                .chosen_language
                .iter()
                .filter(|&(_, l)| l.is_some_and(|l| self.language_info(l).is_none()))
                .map(|(d, _)| d)
                .collect();
            for d in gone {
                self.chosen_language.remove(d);
            }
            self.apply_languages();
        }
    }

    /// `language [name|none]`: shows `view`'s document's language, or sets
    /// it (`none`: not parsed).
    pub(crate) fn language_command(&mut self, view: ViewId, arg: Option<&str>) -> Effects {
        let Ok(doc) = self.view_doc_id(view) else {
            return Effects::default();
        };
        match arg.map(str::trim).filter(|a| !a.is_empty()) {
            None => {
                let name = self.language_name(doc).unwrap_or("none").to_owned();
                let highlighted = self.documents.get(doc).is_some_and(|d| d.is_highlighted());
                let why = if self.language_name(doc).is_none() || highlighted {
                    ""
                } else if self.over_syntax_cap(doc) {
                    " (not highlighted: larger than syntax-max-bytes)"
                } else {
                    " (not highlighted: syntax is off)"
                };
                self.notify(format_args!("language: {name}{why}"))
            }
            Some(name) => {
                let name = (name != "none").then_some(name);
                match self.set_language(doc, name) {
                    Ok(()) => {
                        let shown = self.language_name(doc).unwrap_or("none").to_owned();
                        let mut fx = self.notify(format_args!("language: {shown}"));
                        fx.syntax = true;
                        fx
                    }
                    Err(e) => self.notify(e),
                }
            }
        }
    }
}

impl Editor {
    /// Queues a [`Request::Syntax`] for each highlighted document whose
    /// highlights are out of date: its revision changed since the last
    /// job, or a view of it shows bytes the last job did not ask for.
    /// First re-checks every document with a language for highlighting,
    /// so one that grew past `syntax-max-bytes` stops and one that came
    /// back under it (an undo) starts again. O(documents + views · lines
    /// shown · log n).
    pub(crate) fn queue_syntax_jobs(&mut self) {
        let docs: Vec<DocumentId> = self
            .documents
            .iter()
            .filter(|(_, d)| d.language().is_some())
            .map(|(id, _)| id)
            .collect();
        for doc in docs {
            // Nothing that decides the windows changed since the last
            // message (the usual case while a server streams progress, or
            // keys only move a cursor that does not scroll): skipped, so
            // the idle path is O(documents + views) (Stage 10b D3).
            let key = self.syntax_key(doc);
            if self.syntax_keys.get(doc) == Some(&key) {
                continue;
            }
            self.apply_highlighting(doc);
            // After a session start: the key the next message will see.
            let key = self.syntax_key(doc);
            self.syntax_keys.insert(doc, key);
            let windows = self.syntax_windows(doc);
            if windows.is_empty() {
                continue;
            }
            let Some(document) = self.documents.get(doc) else {
                continue;
            };
            let revision = document.revision();
            let Some(state) = document.syntax_state() else {
                continue;
            };
            let covered = state.requested.as_ref().is_some_and(|(r, asked)| {
                *r == revision
                    && windows
                        .iter()
                        .all(|w| asked.iter().any(|a| a.start <= w.start && w.end <= a.end))
            });
            if covered {
                continue;
            }
            let Some(language) = self
                .language_info(state.language)
                .map(|i| Arc::<str>::from(i.name.as_str()))
            else {
                continue;
            };
            let job = self.next_syntax_job;
            self.next_syntax_job += 1;
            let Some(document) = self.documents.get_mut(doc) else {
                continue;
            };
            let edits = document.take_pending_edits();
            let text = document.text().clone();
            if let Some(state) = document.syntax_state_mut() {
                state.requested = Some((revision, windows.clone()));
            }
            self.requests.push(Request::Syntax(SyntaxJob {
                doc,
                job,
                revision,
                language,
                edits,
                text,
                windows,
                objects: None,
            }));
        }
    }

    /// A hash of what [`syntax_windows`](Self::syntax_windows) and the
    /// size cap depend on for `doc`: its revision, its highlighting session,
    /// and where each of its views on screen is, what it shows, and how it
    /// lays text out (its whole layout configuration: tab width and wrap
    /// width; Stage 10b owner review P2). O(views on screen), no
    /// allocation.
    fn syntax_key(&self, doc: DocumentId) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        if let Some(document) = self.documents.get(doc) {
            document.revision().hash(&mut h);
            document.syntax_state().map(|s| s.first_job).hash(&mut h);
        }
        for &(id, rect) in &self.tiles {
            if let Some(view) = self.views.get(id).filter(|v| v.doc == doc) {
                id.hash(&mut h);
                (rect.x, rect.y, rect.width, rect.height).hash(&mut h);
                (view.top(), view.top_row(), view.left()).hash(&mut h);
                // The layout and the text width: with wrap off the layout's
                // configuration does not hold the width (Stage 11a).
                if let Some(document) = self.documents.get(doc) {
                    view.layout_config(document).hash(&mut h);
                    view.geometry(document).hash(&mut h);
                }
            }
        }
        self.preview_window(doc).hash(&mut h);
        h.finish()
    }

    /// The bytes of `doc` the open picker's preview may show: the lines
    /// within a screen height of the line it centers on, at most
    /// [`WINDOW_BEFORE`] before and [`WINDOW_AFTER`] after that line's
    /// start (owner request 2026-11-29: previews are highlighted as the
    /// document is). `None` if no preview of `doc` shows.
    fn preview_window(&self, doc: DocumentId) -> Option<Range<usize>> {
        let shown = self.picker.as_ref().is_some_and(|p| p.preview_shown())
            && self.picker_frame().is_some_and(|f| f.has_preview_room());
        let (d, span, _) = self.picker_preview_place().filter(|_| shown)?;
        let at = span.start;
        let text = self.documents.get(d).filter(|_| d == doc)?.text();
        let h = usize::from(self.screen.1).max(1);
        let line = text.line_of_offset(at).ok()?;
        let lo = text.line_start(line.saturating_sub(h)).ok()?;
        let last = line.saturating_add(h).min(text.line_count() - 1);
        let hi = text.line_range_with_terminator(last).ok()?.end;
        let start = text.line_start(line).ok()?;
        let lo = lo.max(start.saturating_sub(WINDOW_BEFORE));
        let hi = hi.min(start.saturating_add(WINDOW_AFTER));
        Some(text.floor_char_boundary(lo)..text.floor_char_boundary(hi))
    }

    /// The byte ranges `doc`'s views on screen need highlighted, sorted
    /// and merged. For each view: its lines from one view height above
    /// its top to two below, if they span at most [`WINDOW_BEFORE`] +
    /// [`WINDOW_AFTER`] bytes (the usual case: one window). Otherwise
    /// (long lines in view), only what the screen can show of each line
    /// on it: without wrapping, each visible line's bytes from where
    /// drawing starts to its right edge, so a 100 KB line does not use up
    /// the request and hide the lines below it; with wrapping, the bytes
    /// of the rows the screen shows, laid out as the renderer does (no
    /// guess of bytes per column). Each piece has some context before it.
    /// O(views · (lines in the window · log n + visible bytes)).
    fn syntax_windows(&self, doc: DocumentId) -> Vec<Range<usize>> {
        let Some(document) = self.documents.get(doc) else {
            return Vec::new();
        };
        let text = document.text();
        let last_line = text.line_count() - 1;
        let mut windows: Vec<Range<usize>> = Vec::new();
        for &(id, rect) in &self.tiles {
            let Some(view) = self.views.get(id).filter(|v| v.doc == doc) else {
                continue;
            };
            let h = usize::from(rect.height).max(1);
            let top = view.top().min(last_line);
            let first = top.saturating_sub(h);
            let last = top.saturating_add(2 * h).min(last_line);
            let (Ok(lo), Ok(hi)) = (
                text.line_start(first),
                text.line_range_with_terminator(last),
            ) else {
                continue;
            };
            if hi.end - lo <= WINDOW_BEFORE + WINDOW_AFTER {
                windows.push(lo..hi.end);
                continue;
            }
            let cols = usize::from(view.geometry(document).text_width).max(1);
            // Before a piece, for the parser's context.
            let context = (cols * 4).max(1024);
            let mut push = |line: Range<usize>, from: usize, to: usize| {
                let a = line.start.max(from.saturating_sub(context));
                let b = line.end.min(to);
                let piece = text.floor_char_boundary(a)..text.floor_char_boundary(b);
                if !piece.is_empty() {
                    windows.push(piece);
                }
            };
            if !view.layout().is_plain() {
                // Folds or blocks (ADR-015): the shown lines from the top,
                // each whole, until their display rows fill the view.
                let display = view.layout().display();
                let mut rows_left = h;
                let mut line = display.shown_at_or_before(top);
                while rows_left > 0 && line <= last_line {
                    let Ok(range) = text.line_range_with_terminator(line) else {
                        break;
                    };
                    let (above, below) = display.block_rows(line);
                    let rows = if view.options.soft_wrap {
                        view.layout().rows(document, line, 0).count()
                    } else {
                        1
                    };
                    push(range.clone(), range.start, range.end);
                    rows_left = rows_left.saturating_sub(above + rows.max(1) + below);
                    match display.shown_at_or_after(line + 1, last_line + 1) {
                        Some(next) => line = next,
                        None => break,
                    }
                }
            } else if view.options.soft_wrap {
                // The rows the view shows, as the renderer lays them out
                // (owner review 5: a guess of bytes per column fell short
                // of a screen of emoji).
                let mut rows_left = h;
                let mut line = top;
                let mut from_row = view.top_row();
                while rows_left > 0 && line <= last_line {
                    let Ok(range) = text.line_range_with_terminator(line) else {
                        break;
                    };
                    let mut shown: Option<(usize, usize)> = None;
                    for row in view.layout().rows(document, line, from_row) {
                        shown = Some((shown.map_or(row.start, |s| s.0), row.end));
                        rows_left -= 1;
                        if rows_left == 0 {
                            break;
                        }
                    }
                    if let Some((a, b)) = shown {
                        // A last row includes the line's terminator.
                        let to = if rows_left > 0 || b >= range.end {
                            range.end
                        } else {
                            b
                        };
                        push(range, a, to);
                    }
                    line += 1;
                    from_row = 0;
                }
            } else {
                // Each line from where drawing starts to the grapheme at
                // the right edge.
                let tab = view.layout_config(document).tab_width;
                let right = view.left().saturating_add(cols);
                for line in top..=top.saturating_add(h - 1).min(last_line) {
                    let Ok(range) = text.line_range_with_terminator(line) else {
                        break;
                    };
                    let (anchor, mut column) =
                        view.layout().start_before(document, line, view.left());
                    let mut pos = anchor;
                    if let Ok(graphemes) = text.graphemes(anchor, crate::text::Direction::Forward) {
                        for g in graphemes {
                            if pos >= range.end || column >= right {
                                break;
                            }
                            column += crate::width::grapheme_width(&g, column, tab);
                            pos += g.len();
                        }
                    }
                    push(range, anchor, pos.saturating_add(context));
                }
            }
        }
        windows.extend(self.preview_window(doc).filter(|w| !w.is_empty()));
        windows.sort_by_key(|w| w.start);
        let mut merged: Vec<Range<usize>> = Vec::with_capacity(windows.len());
        for w in windows {
            match merged.last_mut() {
                Some(last) if w.start <= last.end => last.end = last.end.max(w.end),
                _ => merged.push(w),
            }
        }
        merged
    }

    /// Installs a syntax worker's result, unless it is stale: its document
    /// is gone, not highlighted, or in another language now; its job
    /// belongs to an earlier highlighting session (made before the
    /// language, the `syntax` option or the size cap last started one);
    /// the installed result is from a job as new or newer; or its
    /// revision has left the revision log. Jobs are numbered in the order
    /// they are made, so a newer job's result replaces an older one's
    /// even at the same revision (a scroll to new lines). A result for an
    /// older revision than the current one is mapped forward through the
    /// log (highlights are positions only). `Effects::syntax` says whether
    /// it was installed.
    pub fn syntax_done(&mut self, done: SyntaxDone) -> Effects {
        // A tree-sitter object answer (Stage 11b-2) first; a job that only
        // asked for objects installs no highlights.
        let objects = self.objects_done(&done);
        if done.objects.is_some() && done.windows.is_empty() {
            return objects;
        }
        objects.or(self.highlights_done(done))
    }

    /// Whether `done` is from `done.doc`'s current syntax session: the
    /// document is still parsed (`syntax` on, within the size cap), in
    /// the job's language, and the job is from after the session began.
    pub(crate) fn syntax_session_has(&self, done: &SyntaxDone) -> bool {
        self.documents
            .get(done.doc)
            .and_then(|d| d.syntax_state())
            .is_some_and(|state| {
                done.job >= state.first_job
                    && self
                        .language_info(state.language)
                        .is_some_and(|i| *i.name == *done.language)
            })
    }

    fn highlights_done(&mut self, done: SyntaxDone) -> Effects {
        let Some(document) = self.documents.get(done.doc) else {
            return Effects::default();
        };
        let Some(state) = document.syntax_state() else {
            return Effects::default();
        };
        let same_language = self
            .language_info(state.language)
            .is_some_and(|i| *i.name == *done.language);
        let current_session = done.job >= state.first_job;
        let newer = done.job > state.installed_job;
        if !same_language || !current_session || !newer || done.revision > document.revision() {
            return Effects::default();
        }
        // The language cannot be highlighted at all: say why, once (the
        // worker reports it once per language; Stage 10b).
        if let Some(error) = &done.error {
            return self.notify(format_args!(
                "syntax: {}: {error}; it is not highlighted",
                done.language
            ));
        }
        let current = done.revision == document.revision();
        // Mapping costs about a step per span and window per revision since
        // the job: past the budget the result is skipped (a newer job is
        // already queued, and the provisional spans stay; owner syntax
        // review: 8,750 spans over 500 revisions took about 11 ms).
        let behind = document
            .revision()
            .get()
            .saturating_sub(done.revision.get());
        let items = (done.spans.len() + done.windows.len()) as u64;
        if behind.saturating_mul(items) > STALE_MAP_BUDGET {
            return Effects::default();
        }
        let mut starts: Vec<usize> = Vec::new();
        let mut ends: Vec<usize> = Vec::new();
        // The windows the result covers, mapped as its spans are (starts
        // after an insert at them, ends before), so each span stays inside
        // its window.
        let mut windows = done.windows.clone();
        if !current {
            starts = done.spans.iter().map(|s| s.start).collect();
            ends = done.spans.iter().map(|s| s.end).collect();
            let mut window_starts: Vec<usize> = windows.iter().map(|w| w.start).collect();
            let mut window_ends: Vec<usize> = windows.iter().map(|w| w.end).collect();
            if document
                .map_from(done.revision, &mut starts, Assoc::After)
                .is_err()
                || document
                    .map_from(done.revision, &mut ends, Assoc::Before)
                    .is_err()
                || document
                    .map_from(done.revision, &mut window_starts, Assoc::After)
                    .is_err()
                || document
                    .map_from(done.revision, &mut window_ends, Assoc::Before)
                    .is_err()
            {
                return Effects::default();
            }
            windows = window_starts
                .into_iter()
                .zip(window_ends)
                .map(|(a, b)| a..b.max(a))
                .collect();
        }
        let scopes = self.capture_scopes(&done.language, &done.captures);
        let spans: Vec<SyntaxSpan> = if current {
            // For the current text (the usual case): nothing to map
            // (Stage 10b D15).
            done.spans
                .iter()
                .filter(|s| s.start < s.end)
                .filter_map(|s| {
                    Some(SyntaxSpan {
                        start: s.start,
                        end: s.end,
                        scope: *scopes.get(s.capture as usize)?,
                    })
                })
                .collect()
        } else {
            done.spans
                .iter()
                .zip(starts.into_iter().zip(ends))
                .filter(|(_, (start, end))| start < end)
                .filter_map(|(s, (start, end))| {
                    Some(SyntaxSpan {
                        start,
                        end,
                        scope: *scopes.get(s.capture as usize)?,
                    })
                })
                .collect()
        };
        let Some(state) = self
            .documents
            .get_mut(done.doc)
            .and_then(|d| d.syntax_state_mut())
        else {
            return Effects::default();
        };
        state.cache.install(spans, &windows);
        state.installed_job = done.job;
        Effects {
            syntax: true,
            ..Effects::default()
        }
    }

    /// The language a picker preview is highlighted in: the one `path` (or
    /// `named`, a plugin item's) is in, unless `syntax` is off (Stage 13e).
    pub(crate) fn preview_language(
        &self,
        path: Option<&Path>,
        named: Option<&str>,
    ) -> Option<Arc<str>> {
        if self.options.get(OptionId::SYNTAX, None, None) == Some(OptionValue::Bool(false)) {
            return None;
        }
        let id = match named {
            Some(name) => self
                .language_order
                .iter()
                .copied()
                .find(|&id| self.language_info(id).is_some_and(|i| *i.name == *name))?,
            None => self.detect_language(path, &Text::default())?,
        };
        self.language_info(id).map(|i| Arc::from(&*i.name))
    }

    /// A preview's highlights in theme scopes (Stage 13e).
    pub(crate) fn preview_spans(
        &mut self,
        syntax: Option<crate::picker::PreviewSyntax>,
    ) -> Vec<SyntaxSpan> {
        let Some(syntax) = syntax else {
            return Vec::new();
        };
        let scopes = self.capture_scopes(&syntax.language, &syntax.captures);
        syntax
            .spans
            .iter()
            .filter_map(|s| {
                Some(SyntaxSpan {
                    start: s.start,
                    end: s.end,
                    scope: *scopes.get(s.capture as usize)?,
                })
            })
            .collect()
    }

    /// The scopes of `language`'s captures (`syntax.<capture>`), interned
    /// once per capture list.
    fn capture_scopes(&mut self, language: &str, captures: &Arc<[String]>) -> Vec<ScopeId> {
        if let Some(c) = self.capture_scopes.get(language)
            && Arc::ptr_eq(&c.captures, captures)
        {
            return c.scopes.clone();
        }
        let scopes: Vec<ScopeId> = captures
            .iter()
            .map(|c| self.scope(&format!("syntax.{c}")))
            .collect();
        self.capture_scopes.insert(
            language.to_owned(),
            CaptureScopes {
                captures: Arc::clone(captures),
                scopes: scopes.clone(),
            },
        );
        scopes
    }
}
