//! A server's JSON as Flash's own types: symbols, diagnostics, hover text and
//! completions.

use std::io;
use std::sync::Arc;

use flash_core::lsp::{CompletionItem, Diagnostic, Severity};
use flash_core::{DocumentId, Revision, Text};
use serde_json::Value;

use crate::encoding::{Encoding, from_position, to_position};

/// An LSP `uinteger` (a line or character), saturated to `u32::MAX`: a
/// larger one lies past any text and is clamped to its end, never wrapped
/// to a small one. A call's document as the call saw it: places in it are
/// converted against this text.
pub(super) struct Snapshot<'a> {
    pub(super) doc: DocumentId,
    pub(super) revision: Revision,
    pub(super) text: &'a Text,
    pub(super) lone_cr: bool,
}

/// A symbol from a reply before conversion: its file (`None`: the call's
/// document), the range to go to, and the range of all of it.
#[derive(Debug, PartialEq)]
pub(super) struct RawSymbol<'a> {
    pub(super) name: String,
    pub(super) kind: u32,
    pub(super) container: Option<String>,
    pub(super) uri: Option<&'a str>,
    pub(super) range: &'a Value,
    pub(super) extent: Option<&'a Value>,
}

/// The symbols of a `documentSymbol` or `workspace/symbol` answer, in
/// order: a nested `DocumentSymbol` tree flattened depth first, each
/// child with its parent's name as its container and its name's range
/// (`selectionRange`, as Helix) and its whole `range` as its extent; a
/// flat `SymbolInformation` with its `containerName` and location's range
/// (which LSP has span the whole symbol) as both. An entry without a range
/// (a `WorkspaceSymbol` whose location is only a URI) is skipped.
pub(super) fn flatten_symbols(result: &Value) -> Vec<RawSymbol<'_>> {
    let top = result.as_array().map_or(&[][..], Vec::as_slice);
    let mut out = Vec::new();
    // Depth first, in order, without recursion (a reply can nest deeply).
    let mut stack: Vec<(&Value, Option<&str>)> = top.iter().rev().map(|v| (v, None)).collect();
    while let Some((v, parent)) = stack.pop() {
        let Some(name) = v["name"].as_str() else {
            continue;
        };
        let kind = uint(&v["kind"]).unwrap_or(0);
        if let Some(location) = v.get("location") {
            if location.get("range").is_some() {
                out.push(RawSymbol {
                    name: name.to_owned(),
                    kind,
                    container: v["containerName"].as_str().map(str::to_owned),
                    uri: location["uri"].as_str(),
                    range: &location["range"],
                    extent: Some(&location["range"]),
                });
            }
            continue;
        }
        if let Some(range) = v.get("selectionRange").or_else(|| v.get("range")) {
            out.push(RawSymbol {
                name: name.to_owned(),
                kind,
                container: parent.map(str::to_owned),
                uri: None,
                range,
                extent: v.get("range"),
            });
        }
        if let Some(children) = v["children"].as_array() {
            stack.extend(children.iter().rev().map(|c| (c, Some(name))));
        }
    }
    out
}

pub(super) fn uint(v: &Value) -> Option<u32> {
    v.as_u64().map(|n| u32::try_from(n).unwrap_or(u32::MAX))
}

/// Encoded bytes of content changes one didChange may carry for commits
/// caught up together: well under a server's frame limit (64 MiB for
/// Flash's own reader), so batching never makes a frame a server cannot
/// read. A commit larger than this goes alone, as a whole text does.
pub(super) const FRAME_BUDGET: usize = 1 << 20;

/// The commits' content changes as didChange frames, each at its last
/// commit's revision: consecutive commits share a frame while their
/// encoded changes fit in `budget`; one that would not fit starts the
/// next (alone if it is over the budget itself). Split only between
/// commits, so every frame ends at a revision the editor had.
pub(super) fn frames(
    commits: impl IntoIterator<Item = (Revision, Vec<Value>)>,
    budget: usize,
) -> Vec<(Revision, Vec<Value>)> {
    let commits: Vec<(Revision, Vec<Value>)> = commits.into_iter().collect();
    // One commit goes alone whatever its size: nothing to measure (the
    // common case, a key typed while the server keeps up).
    if commits.len() < 2 {
        return commits;
    }
    let mut out: Vec<(Revision, Vec<Value>)> = Vec::new();
    let mut used = 0;
    for (revision, changes) in commits {
        let size: usize = changes.iter().map(encoded_len).sum();
        match out.last_mut() {
            Some((last, frame)) if used + size <= budget => {
                *last = revision;
                frame.extend(changes);
                used += size;
            }
            _ => {
                out.push((revision, changes));
                used = size;
            }
        }
    }
    out
}

/// The length of `v` as JSON, counted without building it.
pub(super) fn encoded_len(v: &Value) -> usize {
    struct Count(usize);
    impl io::Write for Count {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0 += buf.len();
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut count = Count(0);
    // Writing to a counter cannot fail; a Value always serializes.
    let _ = serde_json::to_writer(&mut count, v);
    count.0
}

pub(super) fn diagnostic(
    v: &Value,
    text: &Text,
    enc: Encoding,
    lone_cr: bool,
) -> Option<Diagnostic> {
    let range = v.get("range")?;
    let at = |p: &Value| -> Option<usize> {
        Some(from_position(
            text,
            uint(&p["line"])?,
            uint(&p["character"])?,
            enc,
            lone_cr,
        ))
    };
    let start = at(&range["start"])?;
    let end = at(&range["end"])?.max(start);
    let severity = match v["severity"].as_u64() {
        Some(2) => Severity::Warning,
        Some(3) => Severity::Info,
        Some(4) => Severity::Hint,
        _ => Severity::Error,
    };
    let mut message = v["message"].as_str().unwrap_or_default().to_owned();
    message.truncate(message.floor_char_boundary_compat(1000));
    Some(Diagnostic {
        start,
        end,
        severity,
        message,
    })
}

/// `char::floor_char_boundary` is newer than the build minimum.
pub(super) trait FloorBoundary {
    fn floor_char_boundary_compat(&self, at: usize) -> usize;
}

pub(super) fn hover_text(contents: &Value) -> Option<String> {
    fn part(v: &Value) -> Option<String> {
        match v {
            // Legacy MarkedString: a string is Markdown, a language/value pair is code.
            Value::String(s) => Some(hover_markdown(s)),
            Value::Object(o) => {
                let value = o.get("value")?.as_str()?;
                Some(
                    if o.get("kind").and_then(Value::as_str) == Some("markdown") {
                        hover_markdown(value)
                    } else {
                        value.to_owned()
                    },
                )
            }
            _ => None,
        }
    }
    let text = match contents {
        Value::Array(a) => a.iter().filter_map(part).collect::<Vec<_>>().join("\n"),
        v => part(v)?,
    };
    let text = text.trim_end();
    (!text.trim().is_empty()).then(|| text.to_owned())
}

/// Flatten Markdown to readable terminal text without interpreting code as markup.
fn hover_markdown(source: &str) -> String {
    use pulldown_cmark::{Event, Parser, Tag, TagEnd};

    let mut out = String::new();
    for event in Parser::new(source) {
        match event {
            Event::Text(s) | Event::Code(s) | Event::InlineHtml(s) | Event::Html(s) => {
                out.push_str(&s)
            }
            Event::SoftBreak => out.push(' '),
            Event::HardBreak => out.push('\n'),
            Event::Start(Tag::Item) => out.push_str("• "),
            Event::End(TagEnd::Item) => {
                if !out.ends_with('\n') {
                    out.push('\n');
                }
            }
            Event::End(
                TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::CodeBlock | TagEnd::List(_),
            )
            | Event::Rule
                if !out.is_empty() && !out.ends_with("\n\n") =>
            {
                if !out.ends_with('\n') {
                    out.push('\n');
                }
                out.push('\n');
            }
            _ => {}
        }
    }
    out.truncate(out.trim_end_matches('\n').len());
    out
}

/// Completion items kept from one answer, at most (after matching).
pub(super) const MAX_COMPLETIONS: usize = 500;

/// How the server orders an item: its `sortText`, else its label.
pub(super) fn sort_key(item: &Value) -> &str {
    item["sortText"]
        .as_str()
        .or_else(|| item["label"].as_str())
        .unwrap_or("")
}

/// A completion reply's items for `word` (the word before the cursor), as
/// [`flash_core::lsp::matching`] orders them (by match group, then the
/// server's order: `sortText`, else the label), at most
/// [`MAX_COMPLETIONS`]. Matched on the raw items' filter text first, so
/// only the items kept are sorted and decoded (positions converted,
/// `additionalTextEdits` read): an item that does not decode is skipped
/// as before, and the next one taken.
pub(super) fn completion_items(
    items: &[Value],
    text: &Text,
    word: &str,
    encoding: Encoding,
    lone_cr: bool,
) -> Vec<CompletionItem> {
    let lower = word.to_lowercase();
    // (group, sort key, item): each key looked up once, not per compare.
    let mut ranked: Vec<(u8, &str, &Value)> = items
        .iter()
        .filter_map(|item| {
            let label = item["label"].as_str()?;
            let filter = item["filterText"].as_str().unwrap_or(label);
            let rank = flash_core::lsp::match_rank(filter, word, &lower)?;
            Some((rank, sort_key(item), item))
        })
        .collect();
    // Stable: equal keys keep the server's list order.
    ranked.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)));
    ranked
        .into_iter()
        .filter_map(|(_, _, item)| completion_item(item, text, encoding, lone_cr))
        .take(MAX_COMPLETIONS)
        .collect()
}

pub(super) fn completion_item(
    item: &Value,
    text: &Text,
    enc: Encoding,
    lone_cr: bool,
) -> Option<CompletionItem> {
    let label = item["label"].as_str()?.to_owned();
    let filter = item["filterText"].as_str().unwrap_or(&label).to_owned();
    let edit = item.get("textEdit");
    let insert = match edit {
        Some(e) => e["newText"].as_str()?,
        None => item["insertText"].as_str().unwrap_or(&label),
    }
    .to_owned();
    let bytes = |range: &Value, exact: bool| {
        let at = |p: &Value| -> Option<usize> {
            let line = uint(&p["line"])?;
            let col = uint(&p["character"])?;
            let byte = from_position(text, line, col, enc, lone_cr);
            if !exact {
                return Some(byte);
            }
            // Exact, or clamped to the end of an existing line (LSP: a
            // column past the line's length is its length). A position
            // inside a char rounds down to a byte the char follows, never
            // the line's end, so it is still refused.
            let (got_line, got_col) = to_position(text, byte, enc, lone_cr);
            let clamped =
                got_col < col && byte == from_position(text, line, u32::MAX, enc, lone_cr);
            (got_line == line && (got_col == col || clamped)).then_some(byte)
        };
        let start = at(&range["start"])?;
        let end = at(&range["end"])?;
        (start <= end).then_some((start, end))
    };
    let replace = match edit {
        Some(e) => Some(bytes(e.get("range").or_else(|| e.get("replace"))?, false)?),
        None => None,
    };
    let mut additional = Vec::new();
    if let Some(edits) = item.get("additionalTextEdits") {
        for e in edits.as_array()? {
            let (start, end) = bytes(&e["range"], true)?;
            additional.push((start..end, e["newText"].as_str()?.to_owned()));
        }
    }
    let kind = item["kind"].as_u64().and_then(|k| u32::try_from(k).ok());
    let detail = item["detail"]
        .as_str()
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .map(str::to_owned);
    let label_details = item.get("labelDetails");
    let label_detail = label_details
        .and_then(|d| d["detail"].as_str())
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .map(str::to_owned);
    let label_description = label_details
        .and_then(|d| d["description"].as_str())
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .map(str::to_owned);
    let needs_resolve = additional.is_empty();
    let resolve_data = if needs_resolve {
        Some(Arc::new(item.clone()))
    } else {
        None
    };
    Some(CompletionItem {
        label,
        filter,
        insert,
        replace,
        additional,
        kind,
        detail,
        label_detail,
        label_description,
        resolve_data,
        resolved: !needs_resolve,
    })
}
