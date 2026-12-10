//! `core.language` (ADR-021): what a plugin, in any runtime, knows about
//! a document's language, shown as a language server's would be. Each
//! method acts on the caller's own data in the document; unloading the
//! caller removes all of it.
//!
//! - `set_semantic(doc, spans, revision?) -> int`: replaces the caller's
//!   semantic highlights with `spans`, each `[start, end, type,
//!   modifiers?]`: bytes, a token type in the protocol's vocabulary
//!   (`function`, `method`, `parameter`, …, or any other name, as
//!   `syntax.<type>`) and a list of modifier names (`readonly`,
//!   `deprecated`, …). Drawn over the server's and the Tree-sitter
//!   highlights. How many were kept (overlapping and empty ones are not).
//! - `clear_semantic(doc) -> bool`.
//! - `set_folds(doc, ranges, revision?) -> int`: replaces the caller's
//!   folding ranges, each `[start, end, text?]` (`text`: what a collapsed
//!   fold shows); the fold commands collapse them on request.
//! - `clear_folds(doc) -> bool`.
//! - `set_inlays(doc, inlays, revision?) -> int`: replaces the caller's
//!   inlay hints, each `[offset, text, kind?]` (`type`, `parameter`,
//!   `blame` or `custom`; `type` by default).
//! - `clear_inlays(doc) -> int`.
//! - `clear(doc) -> bool`: all three.
//!
//! Offsets are in the text at `revision` (a revision handle), else the
//! current text; older ones are mapped forward through the revision log,
//! and refused once it no longer reaches them.

use super::{
    MethodSchema, ServiceDescriptor, ServiceError, ServiceHandler, ServiceOutcome, ServiceValue,
    ValueType as T,
};
use crate::display::{DisplayKind, InlayKind, StyledText};
use crate::document::Revision;
use crate::editor::{DocumentId, Editor, Effects, LanguageError, Owner, PluginSpan};
use crate::semantic::FoldRange;

/// Semantic highlights, folding ranges and inlay hints from plugins.
pub const CORE_LANGUAGE: &str = "core.language";

pub(super) fn descriptor() -> ServiceDescriptor {
    ServiceDescriptor {
        name: CORE_LANGUAGE.into(),
        version: (1, 0),
        owner: Owner::BUILTIN,
        methods: vec![
            MethodSchema::new("set_semantic", &[T::Doc, T::List, T::Revision], T::Int)
                .optional_from(2),
            MethodSchema::new("clear_semantic", &[T::Doc], T::Bool),
            MethodSchema::new("set_folds", &[T::Doc, T::List, T::Revision], T::Int)
                .optional_from(2),
            MethodSchema::new("clear_folds", &[T::Doc], T::Bool),
            MethodSchema::new("set_inlays", &[T::Doc, T::List, T::Revision], T::Int)
                .optional_from(2),
            MethodSchema::new("clear_inlays", &[T::Doc], T::Int),
            MethodSchema::new("clear", &[T::Doc], T::Bool),
        ],
    }
}

pub(super) struct Language;

fn invalid(m: impl Into<String>) -> ServiceError {
    ServiceError::InvalidArg(m.into())
}

fn arg(args: &ServiceValue, i: usize) -> &ServiceValue {
    args.as_list()
        .and_then(|a| a.get(i))
        .unwrap_or(&ServiceValue::Null)
}

fn doc_of(editor: &Editor, v: &ServiceValue) -> Result<DocumentId, ServiceError> {
    match v {
        ServiceValue::Doc(d) if editor.document(*d).is_some() => Ok(*d),
        ServiceValue::Doc(_) => Err(invalid("that buffer is closed")),
        _ => Err(invalid("not a buffer")),
    }
}

fn revision_of(v: &ServiceValue) -> Result<Option<Revision>, ServiceError> {
    match v {
        ServiceValue::Null => Ok(None),
        ServiceValue::Revision(r) => Ok(Some(*r)),
        _ => Err(invalid("not a revision")),
    }
}

/// The items of list argument `v`, each a list.
fn items<'a>(v: &'a ServiceValue, what: &str) -> Result<Vec<&'a [ServiceValue]>, ServiceError> {
    v.as_list()
        .ok_or_else(|| invalid(format!("{what} are a list")))?
        .iter()
        .map(|item| {
            item.as_list()
                .ok_or_else(|| invalid(format!("each of the {what} is a list")))
        })
        .collect()
}

fn offset(v: Option<&ServiceValue>) -> Result<usize, ServiceError> {
    match v {
        Some(ServiceValue::Int(n)) => usize::try_from(*n).map_err(|_| invalid("a negative offset")),
        _ => Err(invalid("an offset is an integer")),
    }
}

fn optional_str<'a>(
    v: Option<&'a ServiceValue>,
    what: &str,
) -> Result<Option<&'a str>, ServiceError> {
    match v {
        None | Some(ServiceValue::Null) => Ok(None),
        Some(ServiceValue::Str(s)) => Ok(Some(s)),
        Some(_) => Err(invalid(format!("{what} is a string"))),
    }
}

fn spans_of(v: &ServiceValue) -> Result<Vec<PluginSpan>, ServiceError> {
    items(v, "spans")?
        .into_iter()
        .map(|s| {
            let ty = optional_str(s.get(2), "a span's type")?
                .ok_or_else(|| invalid("a span is [start, end, type, modifiers?]"))?;
            let modifiers = match s.get(3) {
                None | Some(ServiceValue::Null) => Vec::new(),
                Some(ServiceValue::List(names)) => names
                    .iter()
                    .map(|n| {
                        n.as_str()
                            .map(str::to_owned)
                            .ok_or_else(|| invalid("a modifier is a string"))
                    })
                    .collect::<Result<_, _>>()?,
                Some(_) => return Err(invalid("a span's modifiers are a list")),
            };
            Ok(PluginSpan {
                start: offset(s.first())?,
                end: offset(s.get(1))?,
                ty: ty.to_owned(),
                modifiers,
            })
        })
        .collect()
}

fn folds_of(v: &ServiceValue) -> Result<Vec<FoldRange>, ServiceError> {
    items(v, "folding ranges")?
        .into_iter()
        .map(|r| {
            Ok(FoldRange {
                start: offset(r.first())?,
                end: offset(r.get(1))?,
                text: optional_str(r.get(2), "a fold's text")?.map(Into::into),
            })
        })
        .collect()
}

fn inlays_of(v: &ServiceValue) -> Result<Vec<(usize, InlayKind, StyledText)>, ServiceError> {
    items(v, "inlays")?
        .into_iter()
        .map(|i| {
            let text = optional_str(i.get(1), "an inlay's text")?
                .ok_or_else(|| invalid("an inlay is [offset, text, kind?]"))?;
            let kind = match optional_str(i.get(2), "an inlay's kind")? {
                None => InlayKind::Type,
                Some(k) => {
                    InlayKind::parse(k).ok_or_else(|| invalid(format!("no inlay kind {k:?}")))?
                }
            };
            Ok((offset(i.first())?, kind, StyledText::new(text, None)))
        })
        .collect()
}

fn failed(e: LanguageError) -> ServiceError {
    match e {
        LanguageError::Stale(_) => ServiceError::Runtime(format!("stale: {e}")),
        LanguageError::Retired(_) => ServiceError::Runtime(e.to_string()),
        _ => invalid(e.to_string()),
    }
}

/// Highlights or folds changed on screen.
fn redraw(editor: &mut Editor) {
    editor.note_service_effects(Effects {
        syntax: true,
        markers: true,
        scroll: true,
        ..Effects::default()
    });
}

impl ServiceHandler for Language {
    fn invoke(
        &self,
        editor: &mut Editor,
        caller: Owner,
        method: &str,
        args: ServiceValue,
    ) -> Result<ServiceOutcome, ServiceError> {
        let doc = doc_of(editor, arg(&args, 0))?;
        let int = |n: usize| Ok(ServiceOutcome::Ready(ServiceValue::Int(n as i64)));
        let done = |b: bool| Ok(ServiceOutcome::Ready(ServiceValue::Bool(b)));
        let outcome = match method {
            "set_semantic" => {
                let spans = spans_of(arg(&args, 1))?;
                let revision = revision_of(arg(&args, 2))?;
                let n = editor
                    .set_semantic_spans(doc, caller, revision, spans)
                    .map_err(failed)?;
                int(n)
            }
            "clear_semantic" => done(editor.clear_semantic_spans(doc, caller)),
            "set_folds" => {
                let ranges = folds_of(arg(&args, 1))?;
                let revision = revision_of(arg(&args, 2))?;
                let n = editor
                    .set_fold_ranges(doc, caller, revision, ranges)
                    .map_err(failed)?;
                int(n)
            }
            "clear_folds" => done(editor.clear_fold_ranges(doc, caller)),
            "set_inlays" => {
                let inlays = inlays_of(arg(&args, 1))?;
                let revision = revision_of(arg(&args, 2))?;
                let ids = editor
                    .set_inlay_hints(doc, caller, revision, inlays)
                    .map_err(failed)?;
                int(ids.len())
            }
            "clear_inlays" => int(editor.clear_display(Some(doc), caller, DisplayKind::Inlays)),
            "clear" => {
                let semantic = editor.clear_semantic_spans(doc, caller);
                let folds = editor.clear_fold_ranges(doc, caller);
                let inlays = editor.clear_display(Some(doc), caller, DisplayKind::Inlays) > 0;
                done(semantic || folds || inlays)
            }
            other => {
                return Err(ServiceError::MethodNotFound {
                    service: CORE_LANGUAGE.into(),
                    method: other.into(),
                });
            }
        };
        redraw(editor);
        outcome
    }
}
