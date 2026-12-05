//! Search and replace (PLAN Stage 7b).
//!
//! `/` and `?` open a prompt; as it is typed, the next (or previous) match
//! from where the search started is selected, wrapping around the text.
//! Enter keeps it and makes the pattern the current one (a pattern that
//! does not compile keeps the prompt open with the error); Esc restores
//! the selection and the search from before the prompt. `n`/`N` repeat it from the primary selection (in extend mode
//! adding the match as a new selection), `*` makes the selected text the
//! pattern, and `:s/pattern/replacement/` (in the selections) or
//! `:%s/…/…/` (the whole text) replace with `$1`/`${name}` captures, as
//! one undo step.
//!
//! A document of [`INLINE_MAX`] bytes or more is searched off the main
//! thread: the editor queues a [`Request::Search`] with a snapshot of the
//! text (O(1)) and its revision, and the frontend runs it
//! ([`SearchJob::run`]) and reports back with [`Editor::search_done`]. Only
//! the latest search's result is applied; one computed against an older
//! revision is mapped forward through the revision log, or dropped if it
//! cannot be. A replay runs searches synchronously, so traces stay exact.

use std::fmt;
use std::ops::Range as Span;

use super::{DocumentId, Editor, Effects, PromptKind, Request, ViewId};
use crate::changeset::{Assoc, ChangeSet};
use crate::document::Revision;
use crate::search::{Matcher, escape};
use crate::selection::{Range, Selection};
use crate::text::Text;
use crate::transaction::Transaction;

#[cfg(test)]
mod tests;

/// Said when the selection the prompt opened on cannot be mapped to the
/// text any more (its revision left the log), so it can be neither
/// restored nor searched from.
const ORIGIN_LOST: &str = "the text changed too much since the search started; the selection stays";

/// Documents at least this long are searched off the main thread.
pub const INLINE_MAX: usize = 256 * 1024;

/// A search to run off the main thread.
#[derive(Clone)]
pub struct SearchJob {
    pub id: u64,
    pub doc: DocumentId,
    pub revision: Revision,
    /// A snapshot of the document's text at `revision`.
    pub text: Text,
    pub matcher: Matcher,
    /// Search from here: the first match starting at or after it, or
    /// (backward) the last starting before it.
    pub from: usize,
    pub backward: bool,
}

impl SearchJob {
    /// Runs the search (any thread). O(bytes searched).
    pub fn run(&self) -> SearchDone {
        SearchDone {
            id: self.id,
            doc: self.doc,
            revision: self.revision,
            found: find(&self.matcher, &self.text, self.from, self.backward),
        }
    }
}

impl fmt::Debug for SearchJob {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SearchJob")
            .field("id", &self.id)
            .field("doc", &self.doc)
            .field("revision", &self.revision)
            .field("from", &self.from)
            .field("backward", &self.backward)
            .finish_non_exhaustive()
    }
}

/// Jobs are equal if they are the same request (the snapshot and pattern
/// follow from it).
impl PartialEq for SearchJob {
    fn eq(&self, other: &Self) -> bool {
        (self.id, self.doc, self.revision, self.from, self.backward)
            == (
                other.id,
                other.doc,
                other.revision,
                other.from,
                other.backward,
            )
    }
}

impl Eq for SearchJob {}

/// A finished [`SearchJob`]: the match and whether the search wrapped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchDone {
    pub id: u64,
    pub doc: DocumentId,
    pub revision: Revision,
    pub found: Option<(Span<usize>, bool)>,
}

fn find(
    matcher: &Matcher,
    text: &Text,
    from: usize,
    backward: bool,
) -> Option<(Span<usize>, bool)> {
    if backward {
        matcher.previous_before(text, from)
    } else {
        matcher.next_after(text, from)
    }
}

/// The search state of the editor.
#[derive(Debug, Clone, Default)]
pub(crate) struct Search {
    /// The current pattern (the last accepted, or the one being typed).
    pattern: String,
    matcher: Option<Matcher>,
    /// Whether the current search goes backward.
    backward: bool,
    /// Whether to highlight the current pattern's matches.
    highlight: bool,
    /// While the search prompt is open: the input last searched for, the
    /// selection to restore, and the pattern to restore on Esc.
    typed: String,
    origin: Option<(ViewId, Origin)>,
    previous: Option<Previous>,
    /// The search whose result is awaited.
    pending: Option<Pending>,
    next_id: u64,
    /// A counted `n` that has more matches to go (set by a result,
    /// taken by whoever runs the next search).
    again: Option<Again>,
}

/// The rest of a counted `n`/`N` (Helix repeats the search `count`
/// times; backlog B27).
#[derive(Debug, Clone)]
struct Again {
    view: ViewId,
    backward: bool,
    extend: bool,
    matcher: Matcher,
    repeat: usize,
}

/// A search to start ([`Editor::run_search`]).
struct Run {
    view: ViewId,
    from: usize,
    backward: bool,
    extend: bool,
    incremental: bool,
    matcher: Matcher,
    repeat: usize,
}

/// A selection to put back, with the revision it is valid for: other
/// panes may edit the document meanwhile, so it is mapped forward before
/// it is restored (a review on `stage-11b`: unmapped offsets selected
/// other text).
#[derive(Debug, Clone)]
struct Origin {
    selection: Selection,
    revision: Revision,
}

/// The search state from before the prompt opened, restored on Esc.
#[derive(Debug, Clone)]
struct Previous {
    pattern: String,
    matcher: Option<Matcher>,
    backward: bool,
    highlight: bool,
}

#[derive(Debug, Clone)]
struct Pending {
    id: u64,
    view: ViewId,
    extend: bool,
    /// An incremental search: the selection from before the prompt, put
    /// back if nothing matches. It is the search's own, so Enter before
    /// the result arrives (which closes the prompt) still restores it (a
    /// review on `stage-11b`: the no-match result left the previous match
    /// selected).
    restore: Option<Origin>,
    /// The view's [`selection_version`](crate::Document::selection_version)
    /// when the search started: if the user has moved the selection
    /// since, the result is dropped (a review on `stage-11b`: a late match
    /// replaced the selection `l` had made, so the next `d` deleted it).
    version: u64,
    /// The pattern searched for (a register's for `" x n`), its
    /// direction, and how many more times to search after this one.
    matcher: Matcher,
    backward: bool,
    repeat: usize,
}

impl Editor {
    /// The pattern whose matches a renderer highlights, if any.
    pub fn search_highlight(&self) -> Option<&Matcher> {
        self.search
            .matcher
            .as_ref()
            .filter(|_| self.search.highlight)
    }

    /// The current search pattern ("" before the first search).
    pub fn search_pattern(&self) -> &str {
        &self.search.pattern
    }

    /// Opens the search prompt (`/`, or `?` with `backward`).
    pub(crate) fn search_prompt(&mut self, view: ViewId, backward: bool) -> Effects {
        let Some((selection, revision)) = self
            .view_document(view)
            .and_then(|(_, d)| Some((d.selection(view)?.clone(), d.revision())))
        else {
            return Effects::default();
        };
        // This prompt supersedes any repeat still running, even before typing.
        self.search.pending = None;
        self.search.previous = Some(Previous {
            pattern: self.search.pattern.clone(),
            matcher: self.search.matcher.clone(),
            backward: self.search.backward,
            highlight: self.search.highlight,
        });
        self.search.origin = Some((
            view,
            Origin {
                selection,
                revision,
            },
        ));
        self.search.typed.clear();
        self.search.backward = backward;
        self.open_prompt(
            PromptKind::Search { backward },
            if backward { "?" } else { "/" },
        )
    }

    /// After an event while the search prompt is open: searches again if
    /// the input changed.
    pub(crate) fn search_incremental(&mut self) -> Effects {
        let Some(input) = self
            .prompt
            .as_ref()
            .filter(|p| matches!(p.kind(), PromptKind::Search { .. }))
            .map(|p| p.input())
        else {
            return Effects::default();
        };
        if input == self.search.typed {
            return Effects::default();
        }
        self.search.typed = input.to_owned();
        let Some((view, origin)) = self.search.origin.clone() else {
            return Effects::default();
        };
        self.search.pending = None;
        if self.search.typed.is_empty() {
            self.search.matcher = None;
            return self.restore(view, origin);
        }
        match Matcher::new(&self.search.typed) {
            Ok(m) => {
                self.search.pattern = self.search.typed.clone();
                self.search.matcher = Some(m.clone());
                self.search.highlight = true;
                let backward = self.search.backward;
                // Where the search starts: the origin as it is now.
                let Some(origin) = self.origin_now(view, &origin) else {
                    return self.notify(ORIGIN_LOST);
                };
                let search = Run {
                    view,
                    from: from_of(&origin, backward),
                    backward,
                    extend: false,
                    incremental: true,
                    matcher: m,
                    repeat: 0,
                };
                self.run_search(search)
            }
            // Not yet a valid pattern: say why, keep what is selected.
            Err(e) => self.notify(e),
        }
    }

    /// Why `input`, the search prompt's text, cannot be accepted: it is
    /// not empty and does not compile. `None` if it can.
    pub(crate) fn invalid_search_draft(&self, input: &str) -> Option<String> {
        if input.is_empty()
            || self
                .search
                .matcher
                .as_ref()
                .is_some_and(|m| m.pattern() == input)
        {
            return None;
        }
        Matcher::new(input).err().map(|e| e.to_string())
    }

    /// The search prompt closed: `accept` keeps the match, else the
    /// selection and the pattern from before the prompt come back.
    pub(crate) fn search_closed(&mut self, accept: bool) -> Effects {
        let origin = self.search.origin.take();
        let previous = self.search.previous.take();
        let has_input = !self.search.typed.is_empty();
        self.search.typed.clear();
        if accept && has_input && self.search.matcher.is_some() {
            return Effects::default();
        }
        self.search.pending = None;
        if let Some(p) = previous {
            self.search.pattern = p.pattern;
            self.search.matcher = p.matcher;
            self.search.backward = p.backward;
            self.search.highlight = p.highlight;
        }
        match origin {
            Some((view, selection)) => self.restore(view, selection),
            None => Effects::default(),
        }
    }

    /// `n` (or `N` with `reverse`): the next match of the current pattern
    /// from the primary selection, `count` times; with `extend`, each
    /// added as a new primary selection. A register selected with `"x`
    /// holds the pattern for this repeat only (Helix's
    /// `search_next_or_prev_impl`; backlog B27, B28); `/` is the current
    /// search.
    pub(crate) fn search_next(
        &mut self,
        view: ViewId,
        reverse: bool,
        extend: bool,
        count: usize,
    ) -> Effects {
        let matcher = match self.command_register.take().filter(|&r| r != '/') {
            Some(register) => {
                let values = match self.read_register(register, view) {
                    Ok(v) => v,
                    Err(e) => return self.notify(e),
                };
                let Some(pattern) = values.first() else {
                    return self.notify(format_args!("register {register} is empty"));
                };
                match Matcher::new(pattern) {
                    Ok(m) => m,
                    Err(e) => return self.notify(format_args!("invalid regex: {e}")),
                }
            }
            None => match self.search.matcher.clone() {
                Some(m) => m,
                None => return self.notify("no search pattern"),
            },
        };
        let Some(selection) = self.selection(view).cloned() else {
            return Effects::default();
        };
        let backward = self.search.backward != reverse;
        self.search.highlight = true;
        self.run_search(Run {
            view,
            from: from_of(&selection, backward),
            backward,
            extend,
            incremental: false,
            matcher,
            repeat: count.max(1) - 1,
        })
    }

    /// Makes `matcher` the current search, forward, highlighted (`*`, and
    /// writing the `/` register). A search still running is for the old
    /// pattern, so it is dropped.
    pub(crate) fn set_search(&mut self, matcher: Matcher) {
        self.search.pending = None;
        self.search.pattern = matcher.pattern().to_owned();
        self.search.matcher = Some(matcher);
        self.search.backward = false;
        self.search.highlight = true;
    }

    /// Stops highlighting matches (the pattern stays for `n`).
    pub(crate) fn search_clear(&mut self) -> Effects {
        let was = std::mem::take(&mut self.search.highlight);
        Effects {
            selection: was,
            ..Effects::default()
        }
    }

    /// Searches the document of `run.view` from `run.from` with
    /// `run.matcher`: at once for a short document, else by a request. A
    /// counted search goes on from each match it lands on (short
    /// documents in this loop, long ones as each result comes back).
    fn run_search(&mut self, run: Run) -> Effects {
        let mut fx = Effects::default();
        let mut next = Some(run);
        while let Some(run) = next.take() {
            let Some(job) = self.queue_search(run) else {
                break;
            };
            // A replay searches inline, so `n` in a macro selects before
            // the next key (Stage 11b-1 T6).
            if job.text.byte_len() < INLINE_MAX || self.replaying() {
                fx = fx.or(self.apply_search(job.run()));
                next = self.search.again.take().and_then(|a| self.run_again(a));
            } else {
                self.request(Request::Search(job));
                fx = fx.or(Effects {
                    requests: true,
                    ..self.notify("searching…")
                });
            }
        }
        fx
    }

    /// The next search of a counted `n`, from where the last one landed.
    fn run_again(&self, a: Again) -> Option<Run> {
        let selection = self.selection(a.view)?;
        Some(Run {
            view: a.view,
            from: from_of(selection, a.backward),
            backward: a.backward,
            extend: a.extend,
            incremental: false,
            matcher: a.matcher,
            repeat: a.repeat,
        })
    }

    /// Makes `run` the awaited search and returns its job.
    fn queue_search(&mut self, run: Run) -> Option<SearchJob> {
        let (doc_id, doc) = self
            .views
            .get(run.view)
            .and_then(|v| Some((v.doc, self.documents.get(v.doc)?)))?;
        let version = doc.selection_version(run.view)?;
        let restore = match &self.search.origin {
            Some((v, origin)) if run.incremental && *v == run.view => Some(origin.clone()),
            _ => None,
        };
        self.search.next_id += 1;
        let id = self.search.next_id;
        let job = SearchJob {
            id,
            doc: doc_id,
            revision: doc.revision(),
            text: doc.text().clone(),
            matcher: run.matcher.clone(),
            from: run.from,
            backward: run.backward,
        };
        self.search.again = None;
        self.search.pending = Some(Pending {
            id,
            view: run.view,
            extend: run.extend,
            restore,
            version,
            matcher: run.matcher,
            backward: run.backward,
            repeat: run.repeat,
        });
        Some(job)
    }

    /// Reports a finished search (from [`Request::Search`]): see
    /// [`apply_search`](Self::apply_search). A counted `n` then searches
    /// again from the match.
    pub fn search_done(&mut self, done: SearchDone) -> Effects {
        let fx = self.apply_search(done);
        match self.search.again.take().and_then(|a| self.run_again(a)) {
            Some(run) => fx.or(self.run_search(run)),
            None => fx,
        }
    }

    /// Applies a finished search. Applied only
    /// if it is the latest search, its view still shows the document, and
    /// the user has not moved that view's selection since the search
    /// started (edits from other views do not count); a match computed
    /// against an older revision is mapped forward, or dropped if the log
    /// no longer reaches back to it.
    fn apply_search(&mut self, done: SearchDone) -> Effects {
        let Some(pending) = self.search.pending.take_if(|p| p.id == done.id) else {
            return Effects::default();
        };
        let view = pending.view;
        if self.views.get(view).map(|v| v.doc) != Some(done.doc) {
            return Effects::default();
        }
        let Some(doc) = self.documents.get(done.doc) else {
            return Effects::default();
        };
        if doc.selection_version(view) != Some(pending.version) {
            // The user moved on: their selection wins. Clear "searching…".
            return self.notify("");
        }
        let found = match done.found {
            Some((span, wrapped)) => {
                let mut ends = [span.start, span.end];
                // Start after text inserted at it, end before: the match
                // keeps its own text.
                let current = done.revision == doc.revision();
                let mapped = if current {
                    Ok(())
                } else {
                    doc.map_from(done.revision, &mut ends[..1], Assoc::After)
                        .and_then(|()| doc.map_from(done.revision, &mut ends[1..], Assoc::Before))
                };
                // Mapped ends do not prove the text between them is the
                // match: an edit inside it maps too. The pattern must
                // still match exactly there (every pattern change drops
                // the pending search, so the current matcher is the
                // job's).
                let still = |span: &Span<usize>| {
                    current || pending.matcher.matches_at(doc.text(), span.clone())
                };
                match mapped {
                    Ok(()) if ends[0] < ends[1] && still(&(ends[0]..ends[1])) => {
                        Some((ends[0]..ends[1], wrapped))
                    }
                    _ => return self.notify("the text changed during the search; search again"),
                }
            }
            None => None,
        };
        let Some((span, wrapped)) = found else {
            let message = format!("no match for {}", pending.matcher.pattern());
            let mut fx = self.notify(message);
            if let Some(origin) = pending.restore {
                fx = fx.or(self.restore(view, origin));
            }
            return fx;
        };
        let Some(current) = self.selection(view).cloned() else {
            return Effects::default();
        };
        let range = Range::new(span.start, span.end);
        let next = if pending.extend {
            current.with_range(range)
        } else {
            Selection::single(range)
        };
        let moved = next != current;
        let mut fx = match self.set_selection(view, next) {
            Ok(()) => Effects {
                selection: true,
                ..Effects::default()
            },
            Err(e) => return self.notify(e),
        };
        // More to go, unless this search found nothing new (one match).
        if pending.repeat > 0 && moved {
            self.search.again = Some(Again {
                view,
                backward: pending.backward,
                extend: pending.extend,
                matcher: pending.matcher.clone(),
                repeat: pending.repeat - 1,
            });
        }
        fx = fx.or(if wrapped {
            self.notify("search wrapped around")
        } else {
            self.notify("")
        });
        fx
    }

    /// `origin` mapped to `view`'s document as it is now; `None` if it
    /// cannot be (the revision log no longer reaches back to it).
    fn origin_now(&self, view: ViewId, origin: &Origin) -> Option<Selection> {
        let (_, doc) = self.view_document(view)?;
        doc.map_selection_from(origin.revision, &origin.selection)
    }

    /// Puts `origin` back on `view`, mapped through the edits since it
    /// was taken. If it cannot be mapped the selection stays as it is.
    fn restore(&mut self, view: ViewId, origin: Origin) -> Effects {
        let Some(selection) = self.origin_now(view, &origin) else {
            return self.notify(ORIGIN_LOST);
        };
        match self.set_selection(view, selection) {
            Ok(()) => Effects {
                selection: true,
                ..Effects::default()
            },
            Err(_) => Effects::default(),
        }
    }

    /// `:s/pattern/replacement/` in the selections, or the whole text with
    /// `whole`: every match replaced, `$1`/`${name}`/`$$` expanded, as one
    /// undo step.
    pub(crate) fn replace(&mut self, view: ViewId, whole: bool, spec: &str) -> Effects {
        let Some((pattern, replacement)) = parse_substitution(spec) else {
            return self.notify("usage: s/pattern/replacement/ (any delimiter; flag i)");
        };
        let matcher = match Matcher::new(&pattern) {
            Ok(m) => m,
            Err(e) => return self.notify(e),
        };
        let mut count = 0;
        let mut error = None;
        let fx = self.edit(view, false, |text, sel, _| {
            let spans: Vec<Span<usize>> = if whole {
                std::iter::once(0..text.byte_len()).collect()
            } else {
                sel.ranges().iter().map(|r| r.start()..r.end()).collect()
            };
            let mut edits = Vec::new();
            for span in spans {
                match matcher.replacements(text, span, &replacement) {
                    Ok(e) => edits.extend(e),
                    Err(e) => error = Some(e.to_string()),
                }
            }
            count = edits.len();
            let changes = ChangeSet::from_edits(text.byte_len(), edits)
                .map_err(crate::transaction::TransactionError::from)?;
            Ok(Transaction::new(changes, None))
        });
        if let Some(e) = error {
            return fx.or(self.notify(e));
        }
        if count > 0 && !fx.text {
            return fx;
        }
        let message = match count {
            0 if whole => format!("no match for {pattern}"),
            0 => format!("no match for {pattern} in the selections (:%s for the whole text)"),
            1 => "1 replacement".to_owned(),
            n => format!("{n} replacements"),
        };
        self.search.pending = None;
        self.search.pattern = pattern;
        self.search.matcher = Some(matcher);
        fx.or(self.notify(message))
    }
}

/// Where a search from `selection` starts: after the primary selection
/// going forward (so a match at the cursor is skipped), at its start
/// going backward.
fn from_of(selection: &Selection, backward: bool) -> usize {
    let p = selection.primary();
    if backward { p.start() } else { p.end() }
}

/// Parses `/pattern/replacement/flags` (the first char is the delimiter;
/// a backslash before it makes it literal; flag `i` ignores case).
///
/// A literal delimiter keeps its meaning in each part: in the pattern, a
/// regex meta character stays escaped (`|a\|b|` matches the text `a|b`,
/// not `a` or `b`); in the replacement, a `$` becomes `$$`. In the
/// replacement `\\` is one backslash; other escapes are kept as written.
fn parse_substitution(spec: &str) -> Option<(String, String)> {
    let mut chars = spec.chars();
    let delim = chars
        .next()
        .filter(|c| !c.is_alphanumeric() && !c.is_whitespace() && *c != '\\')?;
    let literal = [
        escape(delim.encode_utf8(&mut [0; 4])),
        if delim == '$' {
            "$$".to_owned()
        } else {
            delim.to_string()
        },
    ];
    let mut parts = vec![String::new()];
    let mut escaped = false;
    for c in chars {
        if escaped {
            if c == '\\' && parts.len() == 2 {
                // In the replacement, `\\` is one backslash: the regex
                // crate's replacement syntax takes `\` literally (Stage 10b
                // #14). In the pattern it stays the regex escape.
                parts.last_mut()?.push('\\');
            } else if c != delim {
                parts.last_mut()?.push('\\');
                parts.last_mut()?.push(c);
            } else {
                let part = parts.len() - 1;
                let s = literal.get(part).map_or(c.to_string(), Clone::clone);
                parts.last_mut()?.push_str(&s);
            }
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == delim {
            parts.push(String::new());
        } else {
            parts.last_mut()?.push(c);
        }
    }
    if escaped {
        parts.last_mut()?.push('\\');
    }
    let (pattern, replacement, flags) = match parts.len() {
        2 => (parts[0].clone(), parts[1].clone(), String::new()),
        3 => (parts[0].clone(), parts[1].clone(), parts[2].clone()),
        _ => return None,
    };
    // A leading `\v` (vim's very-magic) is accepted and dropped: the
    // regex syntax already behaves that way, and in it `\v` is a vertical
    // tab (owner, PLAN Stage 11; `space v`). Elsewhere it keeps that
    // meaning.
    let pattern = pattern
        .strip_prefix("\\v")
        .map_or(pattern.clone(), str::to_owned);
    if pattern.is_empty() || flags.chars().any(|f| f != 'i' && f != 'g') {
        return None;
    }
    let pattern = if flags.contains('i') {
        format!("(?i){pattern}")
    } else {
        pattern
    };
    Some((pattern, replacement))
}
