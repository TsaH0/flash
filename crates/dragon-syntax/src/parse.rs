//! Parsing a job's text (incrementally when its edits allow) and
//! highlighting its windows.

use std::collections::HashMap;
use std::ops::ControlFlow;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use dragon_core::syntax::{Edits, SyntaxDone, SyntaxEdit, SyntaxJob};
use dragon_core::{Revision, Text};
use tree_sitter::{InputEdit, Language, ParseOptions, Parser, Point, Query, QueryCursor, Tree};

use crate::grammars::grammar;
use crate::highlight::highlight;

/// The worker's parse of one document: the tree, the revision it is for,
/// and its language.
pub struct DocState {
    tree: Tree,
    revision: Revision,
    language: Arc<str>,
}

impl DocState {
    pub fn tree(&self) -> &Tree {
        &self.tree
    }

    pub fn revision(&self) -> Revision {
        self.revision
    }
}

/// Why a language cannot be highlighted.
struct Failed {
    /// `None`: no grammar of that name (nothing to report).
    message: Option<String>,
    reported: bool,
}

/// A grammar ready to use: its language, compiled highlight query, and
/// the query's capture names.
struct Compiled {
    language: Language,
    query: Query,
    captures: Arc<[String]>,
    /// The textobject query, if the language has one that compiles.
    objects: Option<Query>,
}

/// A parser, a query cursor, and the queries compiled so far (lazily: the
/// Rust query takes about 25 ms to compile, so never at startup). One per
/// worker thread.
pub struct Syntax {
    parser: Parser,
    cursor: QueryCursor,
    /// By language name: compiled, or why not (unknown, its query does
    /// not compile, the parser refuses the grammar) and whether that was
    /// reported yet.
    compiled: HashMap<String, Result<Compiled, Failed>>,
}

impl Default for Syntax {
    fn default() -> Self {
        Syntax::new()
    }
}

impl Syntax {
    pub fn new() -> Syntax {
        Syntax {
            parser: Parser::new(),
            cursor: QueryCursor::new(),
            compiled: HashMap::new(),
        }
    }

    /// The highlight query's capture names of `language`.
    pub fn capture_names(&mut self, language: &str) -> Option<Arc<[String]>> {
        compiled(&mut self.compiled, language)
            .ok()
            .map(|c| Arc::clone(&c.captures))
    }

    /// A fresh parse of `text` in `language` (not cancellable).
    pub fn parse_fresh(&mut self, language: &str, text: &Text) -> Option<Tree> {
        let lang = compiled(&mut self.compiled, language)
            .ok()?
            .language
            .clone();
        parse(&mut self.parser, &lang, text, None, &AtomicBool::new(false))
    }

    /// `text` in `language`, parsed afresh and highlighted whole: its
    /// spans and the capture names they index. `None` for a language with
    /// no highlights, or once `cancel` is set (a picker's preview of a
    /// file not open, Stage 13e).
    pub fn highlight_text(
        &mut self,
        language: &str,
        text: &Text,
        cancel: &AtomicBool,
    ) -> Option<(Vec<dragon_core::syntax::Span>, Arc<[String]>)> {
        let compiled = compiled(&mut self.compiled, language).ok()?;
        let tree = parse(&mut self.parser, &compiled.language, text, None, cancel)?;
        let all = 0..text.byte_len();
        let whole = std::slice::from_ref(&all);
        let spans = highlight(
            &mut self.cursor,
            &compiled.query,
            &tree,
            text,
            whole,
            cancel,
        )?;
        Some((spans, Arc::clone(&compiled.captures)))
    }

    /// Runs `job` against `state` (the document's last parse, replaced by
    /// this one): parses incrementally if the job's edits start at the
    /// state's revision in the same language, else from scratch; skips
    /// parsing if the state is already at the job's revision; then
    /// highlights the job's windows. `None` if the language is unknown or
    /// `cancel` was set during the parse (the state is then cleared, since
    /// its tree may have been edited).
    pub fn run(
        &mut self,
        state: &mut Option<DocState>,
        job: SyntaxJob,
        cancel: &AtomicBool,
    ) -> Option<SyntaxDone> {
        let compiled = match compiled(&mut self.compiled, &job.language) {
            Ok(compiled) => compiled,
            Err(failed) => {
                *state = None;
                // Said once per language; later jobs are dropped quietly.
                let message = failed.message.clone().filter(|_| !failed.reported)?;
                failed.reported = true;
                return Some(SyntaxDone {
                    doc: job.doc,
                    job: job.job,
                    revision: job.revision,
                    language: job.language,
                    windows: job.windows,
                    spans: Vec::new(),
                    captures: Arc::from(Vec::new()),
                    error: Some(message),
                    objects: None,
                });
            }
        };
        let reusable = state
            .take()
            .filter(|s| s.language == job.language)
            .and_then(|s| match &job.edits {
                Edits::Incremental { base, edits } if *base == s.revision => Some((s, edits)),
                _ => None,
            });
        let tree = match reusable {
            Some((s, edits)) if edits.is_empty() && s.revision == job.revision => s.tree,
            Some((mut s, edits)) => {
                for e in edits {
                    s.tree.edit(&input_edit(e));
                }
                parse(
                    &mut self.parser,
                    &compiled.language,
                    &job.text,
                    Some(&s.tree),
                    cancel,
                )?
            }
            None => parse(
                &mut self.parser,
                &compiled.language,
                &job.text,
                None,
                cancel,
            )?,
        };
        let spans = highlight(
            &mut self.cursor,
            &compiled.query,
            &tree,
            &job.text,
            &job.windows,
            cancel,
        );
        let objects = match &job.objects {
            Some(q) if spans.is_some() => {
                crate::objects::answer(compiled.objects.as_ref(), &tree, &job.text, q, cancel)
                    .map(Some)
            }
            Some(_) => None,
            None => Some(None),
        };
        // The tree is parsed whatever the queries did: it is kept.
        *state = Some(DocState {
            tree,
            revision: job.revision,
            language: Arc::clone(&job.language),
        });
        // A cancelled query delivers nothing (owner syntax review).
        let (spans, objects) = (spans?, objects?);
        Some(SyntaxDone {
            doc: job.doc,
            job: job.job,
            revision: job.revision,
            language: job.language,
            windows: job.windows,
            spans,
            captures: Arc::clone(&compiled.captures),
            error: None,
            objects,
        })
    }

    /// Compiles `highlights` for `language` under its name, as if the
    /// grammar shipped it (tests of a broken query).
    #[cfg(test)]
    pub(crate) fn use_query(&mut self, name: &str, language: Language, highlights: &str) {
        self.compiled
            .insert(name.to_owned(), compile(language, highlights));
    }
}

/// `language` compiled, compiling it on first use.
fn compiled<'a>(
    cache: &'a mut HashMap<String, Result<Compiled, Failed>>,
    language: &str,
) -> Result<&'a mut Compiled, &'a mut Failed> {
    if !cache.contains_key(language) {
        let value = match grammar(language) {
            Some(g) => compile((g.language)(), g.highlights).map(|mut c| {
                c.objects = crate::objects::query(g.name).and_then(Result::ok);
                c
            }),
            None => Err(Failed {
                message: None,
                reported: false,
            }),
        };
        cache.insert(language.to_owned(), value);
    }
    cache.get_mut(language).expect("just inserted").as_mut()
}

/// `highlights` compiled for `language`, which the parser must accept; the
/// error says which failed (a grammar crate bump can break either; Stage
/// 10b).
fn compile(language: Language, highlights: &str) -> Result<Compiled, Failed> {
    let failed = |message: String| Failed {
        message: Some(message),
        reported: false,
    };
    Parser::new()
        .set_language(&language)
        .map_err(|e| failed(format!("the grammar cannot be used: {e}")))?;
    let query = Query::new(&language, highlights)
        .map_err(|e| failed(format!("the highlight query does not compile: {e}")))?;
    let captures: Arc<[String]> = query
        .capture_names()
        .iter()
        .map(|&n| n.to_owned())
        .collect();
    Ok(Compiled {
        language,
        query,
        captures,
        objects: None,
    })
}

/// Parses `text` from its rope chunks, reusing `old` (already edited to
/// match). `None` if `cancel` is set while parsing (the parser is reset,
/// so the next parse starts over).
fn parse(
    parser: &mut Parser,
    language: &Language,
    text: &Text,
    old: Option<&Tree>,
    cancel: &AtomicBool,
) -> Option<Tree> {
    parser.set_language(language).ok()?;
    let mut read = |byte: usize, _: Point| -> &[u8] {
        match text.chunk_containing(byte) {
            Some((chunk, start)) => &chunk.as_bytes()[byte - start..],
            None => &[],
        }
    };
    let mut progress = |_: &tree_sitter::ParseState| {
        if cancel.load(Ordering::Relaxed) {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    };
    let options = ParseOptions::new().progress_callback(&mut progress);
    let tree = parser.parse_with_options(&mut read, old, Some(options));
    if tree.is_none() {
        parser.reset();
    }
    tree
}

fn input_edit(e: &SyntaxEdit) -> InputEdit {
    let point = |p: dragon_core::syntax::Point| Point::new(p.row, p.column);
    InputEdit {
        start_byte: e.start_byte,
        old_end_byte: e.old_end_byte,
        new_end_byte: e.new_end_byte,
        start_position: point(e.start),
        old_end_position: point(e.old_end),
        new_end_position: point(e.new_end),
    }
}
