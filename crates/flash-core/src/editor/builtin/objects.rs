//! `m i`/`m a` (text objects, with forward seek), `m m` and `[ p`/`] p`, as
//! Helix 25.07.1's `select_textobject`, `match_brackets` and
//! `goto_*_paragraph`. The objects themselves are [`crate::textobject`].

use std::sync::Arc;

use super::super::mode::{self, ModeId};
use super::super::pending_input::InputKind;
use super::super::{DocumentId, Editor, Effects, Request, ViewId};
use super::{Body, on_view};
use crate::document::Revision;
use crate::syntax::{ObjectKind, ObjectQuery, SyntaxDone, SyntaxJob};
use crate::textobject::{self, Object, pairs, paragraph};
use crate::{Context, Range, Selection};

/// A tree-sitter object request waiting for the worker. Its answer applies
/// only if it is the latest request and the pane, its document, revision,
/// mode and selection are still the same and focused (two panes may show
/// one document with the same selection).
#[derive(Debug, Clone)]
pub(crate) struct PendingObjects {
    id: u64,
    view: ViewId,
    doc: DocumentId,
    revision: Revision,
    version: u64,
    mode: ModeId,
    kind: ObjectKind,
    object: &'static str,
    language: String,
}

/// `m i` and `m a`: the object the argument names, else the next key.
fn textobject(ed: &mut Editor, cx: &Context<'_>, around: bool) -> Effects {
    let named = cx.arg.and_then(|a| a.chars().next());
    on_view(ed, cx, |ed, v| match named {
        Some(ch) => ed.select_textobject(v, around, ch, cx.count()),
        None => ed.await_textobject(v, around, cx.count),
    })
}

impl Editor {
    /// `m i` / `m a`: the next key names the object.
    fn await_textobject(
        &mut self,
        view: ViewId,
        around: bool,
        count: Option<std::num::NonZeroUsize>,
    ) -> Effects {
        self.await_input(view, InputKind::TextObject { around }, count)
    }

    /// The object `ch` for every range (Helix's object chars; a char that
    /// is not alphanumeric is a pair, with the seek rule).
    pub(crate) fn select_textobject(
        &mut self,
        view: ViewId,
        around: bool,
        ch: char,
        count: usize,
    ) -> Effects {
        let object = if around {
            Object::Around
        } else {
            Object::Inside
        };
        match ch {
            'w' | 'W' => {
                self.map_ranges(view, |text, r| textobject::word(text, r, object, ch == 'W'))
            }
            'p' => self.map_ranges(view, |text, r| {
                textobject::paragraph(text, r, object, count)
            }),
            'm' => self.map_ranges(view, |text, r| {
                Ok(textobject::closest_pair(text, r, object, count)?.unwrap_or(r))
            }),
            'g' => self.notify("no diff for this document (no version control)"),
            't' | 'f' | 'a' | 'c' | 'T' | 'e' => {
                self.request_objects(view, ts_object(ch), ObjectKind::Select { around }, count)
            }
            ch if !ch.is_ascii_alphanumeric() => {
                let mut found = false;
                let fx = self.map_ranges(view, |text, r| {
                    Ok(match textobject::pair_seek(text, r, object, ch, count)? {
                        Some(next) => {
                            found = true;
                            next
                        }
                        None => r,
                    })
                });
                if found {
                    fx
                } else {
                    fx.or(self.notify(format_args!("no \"{ch}\" pair on the line")))
                }
            }
            _ => Effects::default(),
        }
    }

    /// `m m`: from a bracket to its match (plain text); select mode
    /// extends.
    fn match_brackets(&mut self, view: ViewId) -> Effects {
        let extend = self.in_select(view);
        self.map_ranges(view, |text, r| {
            let pos = mode::cursor_grapheme(text, r)?;
            Ok(match pairs::matching_bracket(text, pos) {
                Some(at) if extend => mode::put_cursor(text, r, at)?,
                Some(at) => Range::new(at, mode::next(text, at)),
                None => r,
            })
        })
    }

    /// `] p` / `[ p`, `count` paragraphs; select mode extends.
    fn goto_paragraph(&mut self, view: ViewId, forward: bool, count: usize) -> Effects {
        let extend = self.in_select(view);
        self.map_ranges(view, |text, r| {
            if forward {
                paragraph::next_paragraph(text, r, count, extend)
            } else {
                paragraph::prev_paragraph(text, r, count, extend)
            }
        })
    }
}

/// The capture base name of a tree-sitter object char (Helix's).
fn ts_object(ch: char) -> &'static str {
    match ch {
        't' => "class",
        'f' => "function",
        'a' => "parameter",
        'c' => "comment",
        'T' => "test",
        _ => "entry",
    }
}

impl Editor {
    /// Asks the syntax worker for `object` around or next to each range of
    /// `view` (a job with no windows), or says why not. Refused during a
    /// macro replay, which cannot wait for the answer.
    pub(crate) fn request_objects(
        &mut self,
        view: ViewId,
        object: &'static str,
        kind: ObjectKind,
        count: usize,
    ) -> Effects {
        if self.replaying() {
            return self.notify("tree-sitter objects do not run in macros");
        }
        let Some(v) = self.views.get(view) else {
            return Effects::default();
        };
        let (doc, mode) = (v.doc, v.mode);
        let no_tree = format!("no syntax tree for {object} objects in this document");
        let Some(document) = self.documents.get(doc) else {
            return Effects::default();
        };
        let Some(language) = document
            .syntax_state()
            .and_then(|s| self.language_info(s.language))
            .map(|i| i.name.clone())
        else {
            return self.notify(no_tree);
        };
        let (Some(sel), Some(version)) =
            (document.selection(view), document.selection_version(view))
        else {
            return Effects::default();
        };
        let ranges = sel
            .ranges()
            .iter()
            .map(|r| (r.anchor(), r.head()))
            .collect();
        let revision = document.revision();
        let id = self.next_object_request;
        self.next_object_request += 1;
        let job = self.next_syntax_job;
        self.next_syntax_job += 1;
        let Some(document) = self.documents.get_mut(doc) else {
            return Effects::default();
        };
        let edits = document.take_pending_edits();
        let text = document.text().clone();
        self.object_request = Some(PendingObjects {
            id,
            view,
            doc,
            revision,
            version,
            mode,
            kind,
            object,
            language: language.clone(),
        });
        self.requests.push(Request::Syntax(SyntaxJob {
            doc,
            job,
            revision,
            language: Arc::from(language.as_str()),
            edits,
            text,
            windows: Vec::new(),
            objects: Some(Box::new(ObjectQuery {
                id,
                object,
                kind,
                ranges,
                count,
            })),
        }));
        Effects {
            requests: true,
            ..Effects::default()
        }
    }

    /// Applies `done`'s object answer if it is still wanted (else drops it
    /// quietly: the user moved on).
    pub(crate) fn objects_done(&mut self, done: &SyntaxDone) -> Effects {
        let Some(answer) = &done.objects else {
            return Effects::default();
        };
        if self.plugin_node_done(done, answer) {
            return Effects::default();
        }
        let Some(p) = self.object_request.take_if(|p| p.id == answer.id) else {
            return Effects::default();
        };
        let current = self.focus == Some(p.view)
            && done.doc == p.doc
            && done.revision == p.revision
            && self
                .views
                .get(p.view)
                .is_some_and(|v| v.doc == p.doc && v.mode == p.mode)
            && self.documents.get(p.doc).is_some_and(|d| {
                d.revision() == p.revision && d.selection_version(p.view) == Some(p.version)
            })
            && self.syntax_session_has(done);
        if !current {
            return Effects::default();
        }
        if answer.missing {
            return self.notify(format_args!("no {} object for {}", p.object, p.language));
        }
        let Some(sel) = self.selection(p.view).cloned() else {
            return Effects::default();
        };
        if sel.ranges().len() != answer.ranges.len() {
            return Effects::default();
        }
        let ranges = sel
            .ranges()
            .iter()
            .zip(&answer.ranges)
            .map(|(&r, a)| match (*a, p.kind) {
                (None, _) => r,
                (Some((s, e)), ObjectKind::Select { .. }) => Range::new(s, e),
                // Helix's `goto_ts_object_impl`: select mode keeps the anchor.
                (Some((s, e)), ObjectKind::Goto { .. }) if p.mode == ModeId::EXTEND => {
                    Range::new(r.anchor(), if e < r.anchor() { s } else { e })
                }
                (Some((s, e)), ObjectKind::Goto { forward: true }) => Range::new(s, e),
                (Some((s, e)), ObjectKind::Goto { forward: false }) => Range::new(e, s),
                (Some(_), ObjectKind::Node) => r,
            });
        match Selection::new(ranges, sel.primary_index()) {
            Ok(next) if next != sel => match self.set_selection(p.view, next) {
                Ok(()) => Effects {
                    selection: true,
                    ..Effects::default()
                },
                Err(e) => self.notify(e),
            },
            _ => Effects::default(),
        }
    }
}

/// `]`/`[` + an object char: Helix's `goto_next_*`/`goto_prev_*`.
fn goto_object(
    ed: &mut Editor,
    cx: &super::super::command::Context<'_>,
    object: &'static str,
    forward: bool,
) -> Effects {
    on_view(ed, cx, |ed, v| {
        ed.request_objects(v, object, ObjectKind::Goto { forward }, cx.count())
    })
}

pub(super) const COMMANDS: &[(&str, &str, Body)] = &[
    (
        "goto-next-function",
        "Go to the next function (] f; tree-sitter).",
        |ed, cx| goto_object(ed, cx, "function", true),
    ),
    (
        "goto-prev-function",
        "Go to the previous function ([ f; tree-sitter).",
        |ed, cx| goto_object(ed, cx, "function", false),
    ),
    (
        "goto-next-class",
        "Go to the next type definition (] t; tree-sitter).",
        |ed, cx| goto_object(ed, cx, "class", true),
    ),
    (
        "goto-prev-class",
        "Go to the previous type definition ([ t; tree-sitter).",
        |ed, cx| goto_object(ed, cx, "class", false),
    ),
    (
        "goto-next-parameter",
        "Go to the next parameter (] a; tree-sitter).",
        |ed, cx| goto_object(ed, cx, "parameter", true),
    ),
    (
        "goto-prev-parameter",
        "Go to the previous parameter ([ a; tree-sitter).",
        |ed, cx| goto_object(ed, cx, "parameter", false),
    ),
    (
        "goto-next-comment",
        "Go to the next comment (] c; tree-sitter).",
        |ed, cx| goto_object(ed, cx, "comment", true),
    ),
    (
        "goto-prev-comment",
        "Go to the previous comment ([ c; tree-sitter).",
        |ed, cx| goto_object(ed, cx, "comment", false),
    ),
    (
        "goto-next-entry",
        "Go to the next data structure entry (] e; tree-sitter).",
        |ed, cx| goto_object(ed, cx, "entry", true),
    ),
    (
        "goto-prev-entry",
        "Go to the previous data structure entry ([ e; tree-sitter).",
        |ed, cx| goto_object(ed, cx, "entry", false),
    ),
    (
        "goto-next-test",
        "Go to the next test (] T; tree-sitter).",
        |ed, cx| goto_object(ed, cx, "test", true),
    ),
    (
        "goto-prev-test",
        "Go to the previous test ([ T; tree-sitter).",
        |ed, cx| goto_object(ed, cx, "test", false),
    ),
    (
        "select-textobject-inner",
        "Select inside the object the argument or the next key names (m i; pairs seek forward on the line).",
        |ed, cx| textobject(ed, cx, false),
    ),
    (
        "select-textobject-around",
        "Select around the object the argument or the next key names (m a; pairs seek forward on the line).",
        |ed, cx| textobject(ed, cx, true),
    ),
    (
        "match-brackets",
        "Go to the bracket matching the one under the cursor (m m; plain text).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.match_brackets(v)),
    ),
    (
        "goto-next-paragraph",
        "Go to the next paragraph, count times (] p).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.goto_paragraph(v, true, cx.count())),
    ),
    (
        "goto-prev-paragraph",
        "Go to the previous paragraph, count times ([ p).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.goto_paragraph(v, false, cx.count())),
    ),
];
