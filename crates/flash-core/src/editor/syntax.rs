//! Languages and parsing through the editor (PLAN Stage 9): registered
//! languages, detection when a document is created, the `syntax` option
//! and the `language` command.

use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

use super::{DocumentId, Editor, Effects, OptionId, OptionValue, Owner, Request, ViewId};
use crate::Assoc;
use crate::marker::ScopeId;
use crate::syntax::{LanguageId, LanguageInfo, SyntaxDone, SyntaxJob, SyntaxSpan};
use crate::text::Text;

/// Bytes of the first line read for detection.
const FIRST_LINE_BYTES: usize = 256;

/// Bytes a window reaches before and after the first visible byte, so a
/// long line does not ask for its whole length.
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
    /// replaces the entry and keeps its ID. Documents opened afterwards
    /// are detected against it; open ones are detected again.
    pub fn register_language(&mut self, info: LanguageInfo, owner: Owner) -> LanguageId {
        let entry = LanguageEntry { info, owner };
        let id = match self.language_id(&entry.info.name) {
            Some(id) => {
                self.languages[id.0 as usize] = Some(entry);
                id
            }
            None => {
                self.languages.push(Some(entry));
                LanguageId((self.languages.len() - 1) as u32)
            }
        };
        self.apply_languages();
        id
    }

    /// The language registered as `name`.
    pub fn language_id(&self, name: &str) -> Option<LanguageId> {
        self.languages
            .iter()
            .position(|e| e.as_ref().is_some_and(|e| e.info.name == name))
            .map(|i| LanguageId(i as u32))
    }

    pub fn language_info(&self, id: LanguageId) -> Option<&LanguageInfo> {
        self.languages.get(id.0 as usize)?.as_ref().map(|e| &e.info)
    }

    /// The language a document at `path` starting with `text` is in: the
    /// first registered language with the path's extension (any case),
    /// else the first whose first-line prefix the text starts with.
    pub fn detect_language(&self, path: Option<&Path>, text: &Text) -> Option<LanguageId> {
        let live = || {
            self.languages
                .iter()
                .enumerate()
                .filter_map(|(i, e)| Some((LanguageId(i as u32), &e.as_ref()?.info)))
        };
        let extension = path
            .and_then(Path::extension)
            .and_then(|e| e.to_str())
            .unwrap_or("");
        if !extension.is_empty() {
            let by_extension = live().find(|(_, info)| {
                info.extensions
                    .iter()
                    .any(|e| e.eq_ignore_ascii_case(extension))
            });
            if let Some((id, _)) = by_extension {
                return Some(id);
            }
        }
        let end = text
            .line_range(0)
            .map_or(0, |r| r.end)
            .min(FIRST_LINE_BYTES);
        let mut end = end;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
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

    /// Whether `doc` is parsed at all: the `syntax` option, and its size
    /// within `syntax-max-bytes`.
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

    /// Gives `doc` the language it should have: none with `syntax` off,
    /// else the one chosen with [`Editor::set_language`], else detected.
    pub(crate) fn apply_language(&mut self, doc: DocumentId) {
        let Some(document) = self.documents.get(doc) else {
            return;
        };
        let wanted = if !self.syntax_enabled(doc) {
            None
        } else {
            match self.chosen_language.get(doc) {
                Some(&chosen) => chosen,
                None => self.detect_language(document.path(), document.text()),
            }
        };
        let had = document.language();
        if had.is_some() && had != wanted {
            // The worker's tree is for the old language.
            self.requests.push(Request::SyntaxClose(doc));
        }
        if let Some(document) = self.documents.get_mut(doc) {
            document.set_syntax(wanted);
        }
    }

    /// [`Editor::apply_language`] for every document.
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
        for e in &mut self.languages {
            if e.as_ref().is_some_and(|e| e.owner == owner) {
                *e = None;
                removed = true;
            }
        }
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
                let why = if self.over_syntax_cap(doc) {
                    " (larger than syntax-max-bytes)"
                } else {
                    ""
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
    /// Queues a [`Request::Syntax`] for each document with a language
    /// whose highlights are out of date: its revision changed since the
    /// last job, or a view of it shows bytes the last job did not ask for.
    /// O(documents + views · log n).
    pub(crate) fn queue_syntax_jobs(&mut self) {
        let docs: Vec<DocumentId> = self
            .documents
            .iter()
            .filter(|(_, d)| d.language().is_some())
            .map(|(id, _)| id)
            .collect();
        for doc in docs {
            if self.over_syntax_cap(doc) {
                // Grew past the cap: stop parsing it.
                self.apply_language(doc);
                continue;
            }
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
                revision,
                language,
                edits,
                text,
                windows,
            }));
        }
    }

    /// The byte ranges `doc`'s views on screen need highlighted: each
    /// view's lines from one view height above its top to two below,
    /// clamped to [`WINDOW_BEFORE`] before and [`WINDOW_AFTER`] after its
    /// first visible byte; sorted and merged.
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
            let anchor = if view.options.soft_wrap {
                view.layout()
                    .rows(document, top, view.top_row())
                    .next()
                    .map_or(lo, |r| r.start)
            } else {
                view.layout().start_before(document, top, view.left()).0
            };
            let lo = floor_boundary(text, lo.max(anchor.saturating_sub(WINDOW_BEFORE)));
            let hi = floor_boundary(text, hi.end.min(anchor.saturating_add(WINDOW_AFTER)));
            windows.push(lo..hi.max(lo));
        }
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
    /// is gone or in another language now, a result at least as new is
    /// installed, or its revision has left the revision log. A result for
    /// an older revision than the current one is mapped forward through
    /// the log (highlights are positions only). `Effects::syntax` says
    /// whether it was installed.
    pub fn syntax_done(&mut self, done: SyntaxDone) -> Effects {
        let Some(document) = self.documents.get(done.doc) else {
            return Effects::default();
        };
        let Some(state) = document.syntax_state() else {
            return Effects::default();
        };
        let same_language = self
            .language_info(state.language)
            .is_some_and(|i| *i.name == *done.language);
        let newer = state.cache.computed().is_none_or(|c| c < done.revision);
        if !same_language || !newer || done.revision > document.revision() {
            return Effects::default();
        }
        let mut starts: Vec<usize> = done.spans.iter().map(|s| s.start).collect();
        let mut ends: Vec<usize> = done.spans.iter().map(|s| s.end).collect();
        if document
            .map_from(done.revision, &mut starts, Assoc::After)
            .is_err()
            || document
                .map_from(done.revision, &mut ends, Assoc::Before)
                .is_err()
        {
            return Effects::default();
        }
        let scopes = self.capture_scopes(&done.language, &done.captures);
        let spans: Vec<SyntaxSpan> = done
            .spans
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
            .collect();
        let Some(state) = self
            .documents
            .get_mut(done.doc)
            .and_then(|d| d.syntax_state_mut())
        else {
            return Effects::default();
        };
        state.cache.install(done.revision, spans);
        Effects {
            syntax: true,
            ..Effects::default()
        }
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

/// The largest char boundary of `text` at or before `offset`.
fn floor_boundary(text: &Text, offset: usize) -> usize {
    let mut at = offset.min(text.byte_len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}
