//! Semantic tokens, folding ranges and linked editing ranges (ADR-021):
//! the capabilities a server offers, and its answers decoded into byte
//! offsets of the text the request was made against, on the LSP threads.
//!
//! Semantic tokens come as one flat array of `u32` quintuples
//! `(deltaLine, deltaStart, length, tokenType, tokenModifiers)`, each
//! relative to the token before it; a `full/delta` answer edits the
//! array of the answer before. The manager keeps each document's last
//! array, applies edits to it ([`apply_edits`]) and decodes the whole of
//! it ([`decode`]) for the editor, which keeps no array of its own.

use std::sync::Arc;

use flash_core::Text;
use flash_core::lsp::{
    FoldingRange, LinkedRanges, MAX_FOLDING_RANGES, MAX_SEMANTIC_TOKENS, SemanticLegend,
    SemanticToken, ServerFeatures, offset_of_position,
};
use serde_json::Value;

use crate::encoding::{Encoding, from_position};

/// The token types the client names in `initialize`: the protocol's
/// standard ones.
pub const TOKEN_TYPES: &[&str] = &[
    "namespace",
    "type",
    "class",
    "enum",
    "interface",
    "struct",
    "typeParameter",
    "parameter",
    "variable",
    "property",
    "enumMember",
    "event",
    "function",
    "method",
    "macro",
    "keyword",
    "modifier",
    "comment",
    "string",
    "number",
    "regexp",
    "operator",
    "decorator",
];

/// The token modifiers the client names in `initialize`.
pub const TOKEN_MODIFIERS: &[&str] = &[
    "declaration",
    "definition",
    "readonly",
    "static",
    "deprecated",
    "abstract",
    "async",
    "modification",
    "documentation",
    "defaultLibrary",
    "mutable",
    "unsafe",
];

/// Longest legend list kept (a server's own types beyond the standard
/// ones included); a modifier past the 32nd cannot be set in a `u32`.
const MAX_LEGEND: usize = 256;

/// What `capabilities` (an `initialize` answer's) offers.
pub fn features(caps: &Value) -> ServerFeatures {
    let semantic = &caps["semanticTokensProvider"];
    let full = &semantic["full"];
    let full_ok = full.as_bool().unwrap_or(false) || full.is_object();
    let semantic_tokens = if full_ok {
        legend(&semantic["legend"]).map(Arc::new)
    } else {
        None
    };
    let offered = |v: &Value| v.as_bool().unwrap_or(false) || v.is_object();
    ServerFeatures {
        semantic_delta: semantic_tokens.is_some() && full["delta"].as_bool().unwrap_or(false),
        semantic_tokens,
        folding_ranges: offered(&caps["foldingRangeProvider"]),
        linked_editing: offered(&caps["linkedEditingRangeProvider"]),
    }
}

/// A `SemanticTokensLegend`: `None` without a `tokenTypes` list.
pub fn legend(v: &Value) -> Option<SemanticLegend> {
    let names = |list: &Value| -> Option<Vec<String>> {
        Some(
            list.as_array()?
                .iter()
                .take(MAX_LEGEND)
                .map(|n| n.as_str().unwrap_or_default().to_owned())
                .collect(),
        )
    };
    Some(SemanticLegend {
        types: names(&v["tokenTypes"])?,
        modifiers: names(&v["tokenModifiers"]).unwrap_or_default(),
    })
}

/// The client capabilities for the three requests, for `initialize`.
pub fn client_capabilities() -> Value {
    serde_json::json!({
        "semanticTokens": {
            "dynamicRegistration": false,
            "requests": { "range": false, "full": { "delta": true } },
            "tokenTypes": TOKEN_TYPES,
            "tokenModifiers": TOKEN_MODIFIERS,
            "formats": ["relative"],
            "overlappingTokenSupport": false,
            "multilineTokenSupport": false,
            "serverCancelSupport": false,
            "augmentsSyntaxTokens": true,
        },
        "foldingRange": {
            "dynamicRegistration": false,
            "lineFoldingOnly": false,
            "foldingRangeKind": { "valueSet": ["comment", "imports", "region"] },
            "foldingRange": { "collapsedText": true },
        },
        "linkedEditingRange": { "dynamicRegistration": false },
    })
}

/// A semantic tokens answer's array (`data`): its numbers, cut to whole
/// quintuples. `None` if it is not an array of numbers.
pub fn data(v: &Value) -> Option<Vec<u32>> {
    let list = v.as_array()?;
    let whole = list.len() - list.len() % 5;
    list[..whole]
        .iter()
        .map(|n| n.as_u64().map(|n| u32::try_from(n).unwrap_or(u32::MAX)))
        .collect()
}

/// Applies a `full/delta` answer's `edits` to `data` (the array of the
/// answer before it): each replaces `deleteCount` numbers from `start`
/// with its `data`. Edits are positions in the array before any of them
/// and must not overlap. On error `data` is unchanged.
pub fn apply_edits(data: &mut Vec<u32>, edits: &Value) -> Result<(), String> {
    let list = edits.as_array().ok_or("edits is not an array")?;
    let mut parsed: Vec<(usize, usize, Vec<u32>)> = Vec::with_capacity(list.len());
    for e in list {
        let start = e["start"].as_u64().ok_or("an edit has no start")? as usize;
        let delete = e["deleteCount"]
            .as_u64()
            .ok_or("an edit has no deleteCount")? as usize;
        let insert = match e.get("data") {
            None | Some(Value::Null) => Vec::new(),
            Some(d) => d
                .as_array()
                .ok_or("an edit's data is not an array")?
                .iter()
                .map(|n| n.as_u64().map(|n| u32::try_from(n).unwrap_or(u32::MAX)))
                .collect::<Option<Vec<u32>>>()
                .ok_or("an edit's data is not numbers")?,
        };
        parsed.push((start, delete, insert));
    }
    parsed.sort_by_key(|e| e.0);
    let mut end = 0;
    for (start, delete, _) in &parsed {
        if *start < end {
            return Err("edits overlap".into());
        }
        end = start
            .checked_add(*delete)
            .filter(|e| *e <= data.len())
            .ok_or("an edit is past the end")?;
    }
    for (start, delete, insert) in parsed.into_iter().rev() {
        data.splice(start..start + delete, insert);
    }
    data.truncate(data.len() - data.len() % 5);
    Ok(())
}

/// Byte offsets of positions on one line after another (tokens come in
/// order): the line's range is found once, and a UTF-16 column is
/// counted on from the last one on the same line.
struct Columns<'a> {
    text: &'a Text,
    enc: Encoding,
    lone_cr: bool,
    line: Option<u32>,
    range: std::ops::Range<usize>,
    content: String,
    /// The last UTF-16 column counted on this line, and its byte in
    /// `content`.
    at: (u32, usize),
}

impl<'a> Columns<'a> {
    fn new(text: &'a Text, enc: Encoding, lone_cr: bool) -> Self {
        Columns {
            text,
            enc,
            lone_cr,
            line: None,
            range: 0..0,
            content: String::new(),
            at: (0, 0),
        }
    }

    fn offset(&mut self, line: u32, character: u32) -> usize {
        if self.lone_cr {
            return from_position(self.text, line, character, self.enc, true);
        }
        if self.line != Some(line) {
            self.line = Some(line);
            self.at = (0, 0);
            self.content.clear();
            match self.text.line_range(line as usize) {
                Ok(range) => {
                    if self.enc == Encoding::Utf16
                        && let Ok(slice) = self.text.slice(range.clone())
                    {
                        for chunk in slice.chunks() {
                            self.content.push_str(chunk);
                        }
                    }
                    self.range = range;
                }
                Err(_) => {
                    let end = self.text.byte_len();
                    self.range = end..end;
                }
            }
        }
        match self.enc {
            Encoding::Utf8 => {
                offset_of_position(self.text, line, character, false, false).max(self.range.start)
            }
            Encoding::Utf16 => {
                if character < self.at.0 {
                    self.at = (0, 0);
                }
                let (mut units, mut byte) = self.at;
                for c in self.content[byte..].chars() {
                    let width = c.len_utf16() as u32;
                    if units + width > character {
                        break;
                    }
                    units += width;
                    byte += c.len_utf8();
                }
                self.at = (units, byte);
                self.range.start + byte
            }
        }
    }
}

/// Decodes `data` (relative quintuples) into tokens in bytes of `text`
/// (the text the answer is for). A token whose type is not in the
/// legend's `types` (`type_count` of them), that is empty, or that
/// overlaps the one before is dropped; one past its line's content is
/// cut at its end. At most [`MAX_SEMANTIC_TOKENS`].
pub fn decode(
    data: &[u32],
    text: &Text,
    enc: Encoding,
    lone_cr: bool,
    type_count: usize,
) -> Vec<SemanticToken> {
    let mut out: Vec<SemanticToken> = Vec::with_capacity((data.len() / 5).min(MAX_SEMANTIC_TOKENS));
    let mut columns = Columns::new(text, enc, lone_cr);
    let (mut line, mut column) = (0u32, 0u32);
    for q in data.chunks_exact(5) {
        let [delta_line, delta_start, length, ty, modifiers] = [q[0], q[1], q[2], q[3], q[4]];
        if delta_line > 0 {
            line = line.saturating_add(delta_line);
            column = delta_start;
        } else {
            column = column.saturating_add(delta_start);
        }
        if length == 0 || ty as usize >= type_count {
            continue;
        }
        if out.len() >= MAX_SEMANTIC_TOKENS {
            break;
        }
        let start = columns.offset(line, column);
        let end = columns.offset(line, column.saturating_add(length));
        if start < end && out.last().is_none_or(|t| t.end <= start) {
            out.push(SemanticToken {
                start,
                end,
                ty,
                modifiers,
            });
        }
    }
    out
}

/// A `foldingRange` answer in bytes of `text`. A range without a start
/// or end column runs from the end of its first line's content to the
/// end of its last's. Ranges ending before they start are dropped; at
/// most [`MAX_FOLDING_RANGES`], in the server's order.
pub fn folding_ranges(
    result: &Value,
    text: &Text,
    enc: Encoding,
    lone_cr: bool,
) -> Vec<FoldingRange> {
    let Some(list) = result.as_array() else {
        return Vec::new();
    };
    let uint = |v: &Value| v.as_u64().map(|n| u32::try_from(n).unwrap_or(u32::MAX));
    list.iter()
        .filter_map(|r| {
            let start_line = uint(&r["startLine"])?;
            let end_line = uint(&r["endLine"])?;
            if end_line < start_line {
                return None;
            }
            let start_char = uint(&r["startCharacter"]).unwrap_or(u32::MAX);
            let end_char = uint(&r["endCharacter"]).unwrap_or(u32::MAX);
            let start = from_position(text, start_line, start_char, enc, lone_cr);
            let end = from_position(text, end_line, end_char, enc, lone_cr);
            (start <= end).then(|| FoldingRange {
                start,
                end,
                kind: r["kind"].as_str().map(str::to_owned),
                collapsed_text: r["collapsedText"].as_str().map(str::to_owned),
            })
        })
        .take(MAX_FOLDING_RANGES)
        .collect()
}

/// A `linkedEditingRange` answer in bytes of `text`: its ranges sorted,
/// any overlapping one before dropped; none for `null`.
pub fn linked_ranges(result: &Value, text: &Text, enc: Encoding, lone_cr: bool) -> LinkedRanges {
    let uint = |v: &Value| v.as_u64().map(|n| u32::try_from(n).unwrap_or(u32::MAX));
    let mut ranges: Vec<(usize, usize)> = result["ranges"]
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|r| {
                    let (s, e) = (&r["start"], &r["end"]);
                    let start = from_position(
                        text,
                        uint(&s["line"])?,
                        uint(&s["character"])?,
                        enc,
                        lone_cr,
                    );
                    let end = from_position(
                        text,
                        uint(&e["line"])?,
                        uint(&e["character"])?,
                        enc,
                        lone_cr,
                    );
                    (start <= end).then_some((start, end))
                })
                .collect()
        })
        .unwrap_or_default();
    ranges.sort_unstable();
    let mut kept: Vec<(usize, usize)> = Vec::with_capacity(ranges.len());
    for r in ranges {
        if kept.last().is_none_or(|last| last.1 <= r.0) {
            kept.push(r);
        }
    }
    LinkedRanges {
        ranges: kept,
        word_pattern: result["wordPattern"].as_str().map(str::to_owned),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn legend_of(types: &[&str], modifiers: &[&str]) -> Value {
        json!({ "tokenTypes": types, "tokenModifiers": modifiers })
    }

    #[test]
    fn the_legend_and_features_come_from_the_capabilities() {
        let caps = json!({
            "semanticTokensProvider": {
                "legend": legend_of(&["function", "variable"], &["readonly"]),
                "full": { "delta": true },
            },
            "foldingRangeProvider": true,
            "linkedEditingRangeProvider": { "workDoneProgress": false },
        });
        let f = features(&caps);
        let legend = f.semantic_tokens.expect("a legend");
        assert_eq!(legend.types, ["function", "variable"]);
        assert_eq!(legend.modifiers, ["readonly"]);
        assert!(f.semantic_delta && f.folding_ranges && f.linked_editing);

        // `full: true` without delta; nothing else.
        let f = features(&json!({ "semanticTokensProvider": {
            "legend": legend_of(&["type"], &[]), "full": true,
        }}));
        assert!(f.semantic_tokens.is_some() && !f.semantic_delta);
        assert!(!f.folding_ranges && !f.linked_editing && f.any());

        // Range-only tokens are not used; no legend, no tokens.
        let f = features(&json!({ "semanticTokensProvider": {
            "legend": legend_of(&["type"], &[]), "range": true,
        }}));
        assert!(f.semantic_tokens.is_none() && !f.any());
        assert!(
            features(&json!({ "semanticTokensProvider": { "full": true } }))
                .semantic_tokens
                .is_none()
        );
    }

    #[test]
    fn the_client_asks_for_relative_tokens_with_deltas_and_collapsed_text() {
        let caps = client_capabilities();
        assert_eq!(caps["semanticTokens"]["formats"], json!(["relative"]));
        assert_eq!(caps["semanticTokens"]["requests"]["full"]["delta"], true);
        for name in ["namespace", "typeParameter", "macro", "operator"] {
            assert!(TOKEN_TYPES.contains(&name), "{name}");
        }
        for name in [
            "readonly",
            "mutable",
            "deprecated",
            "async",
            "unsafe",
            "defaultLibrary",
        ] {
            assert!(TOKEN_MODIFIERS.contains(&name), "{name}");
        }
        assert_eq!(caps["foldingRange"]["lineFoldingOnly"], false);
        assert_eq!(caps["foldingRange"]["foldingRange"]["collapsedText"], true);
        assert!(caps["linkedEditingRange"].is_object());
    }

    #[test]
    fn tokens_decode_to_bytes_with_the_legend() {
        // fn main() { let x = 1; }
        // let y😀 = x;
        let text = Text::from("fn main() { let x = 1; }\nlet y😀 = x;\n");
        let data = [
            0, 3, 4, 0, 0, // main: function
            0, 13, 1, 1, 1, // x: variable, readonly
            1, 4, 3, 1, 0, // y😀: variable (3 UTF-16 units)
            0, 6, 1, 1, 0, // x: variable
            0, 1, 1, 7, 0, // type 7 is not in the legend: dropped
        ];
        let tokens = decode(&data, &text, Encoding::Utf16, false, 2);
        let spans: Vec<(String, u32, u32)> = tokens
            .iter()
            .map(|t| {
                (
                    text.slice(t.start..t.end).unwrap().to_string(),
                    t.ty,
                    t.modifiers,
                )
            })
            .collect();
        let want = [("main", 0, 0), ("x", 1, 1), ("y😀", 1, 0), ("x", 1, 0)];
        assert_eq!(spans, want.map(|(s, ty, m)| (s.to_owned(), ty, m)).to_vec());
        // In UTF-8 the emoji is 4 columns, not 2.
        let utf8 = [1, 4, 5, 1, 0, 0, 8, 1, 1, 0];
        let tokens = decode(&utf8, &text, Encoding::Utf8, false, 2);
        assert_eq!(
            text.slice(tokens[0].start..tokens[0].end)
                .unwrap()
                .to_string(),
            "y😀"
        );
        assert_eq!(
            text.slice(tokens[1].start..tokens[1].end)
                .unwrap()
                .to_string(),
            "x"
        );
    }

    #[test]
    fn tokens_past_a_line_or_overlapping_are_cut_or_dropped() {
        let text = Text::from("ab\r\ncd\n");
        // Past the content of line 0: cut before the CRLF. Then one
        // overlapping it (deltaStart 0 on the same line): dropped.
        let data = [0, 1, 9, 0, 0, 0, 0, 1, 0, 0, 1, 0, 2, 0, 0, 0, 0, 0, 0, 0];
        let tokens = decode(&data, &text, Encoding::Utf16, false, 1);
        assert_eq!(
            tokens.iter().map(|t| (t.start, t.end)).collect::<Vec<_>>(),
            [(1, 2), (4, 6)]
        );
        // A lone CR ends a line for the protocol.
        let text = Text::from("ab\rcd");
        let tokens = decode(&[1, 0, 2, 0, 0], &text, Encoding::Utf16, true, 1);
        assert_eq!((tokens[0].start, tokens[0].end), (3, 5));
    }

    #[test]
    fn delta_edits_insert_delete_and_replace() {
        let base: Vec<u32> = (0..15).collect();
        // Insert five numbers at 5.
        let mut d = base.clone();
        apply_edits(
            &mut d,
            &json!([{ "start": 5, "deleteCount": 0, "data": [9, 9, 9, 9, 9] }]),
        )
        .unwrap();
        assert_eq!(d.len(), 20);
        assert_eq!(&d[5..10], &[9; 5]);
        assert_eq!(&d[10..], &base[5..]);
        // Delete the middle quintuple (no data).
        let mut d = base.clone();
        apply_edits(&mut d, &json!([{ "start": 5, "deleteCount": 5 }])).unwrap();
        assert_eq!(d, [0, 1, 2, 3, 4, 10, 11, 12, 13, 14]);
        // Two replacements, given out of order, both against the array
        // before either.
        let mut d = base.clone();
        apply_edits(
            &mut d,
            &json!([
                { "start": 10, "deleteCount": 1, "data": [100] },
                { "start": 1, "deleteCount": 2, "data": [7, 7] },
            ]),
        )
        .unwrap();
        assert_eq!(d, [0, 7, 7, 3, 4, 5, 6, 7, 8, 9, 100, 11, 12, 13, 14]);
        // Past the end, overlapping, or malformed: refused, unchanged.
        for bad in [
            json!([{ "start": 14, "deleteCount": 2 }]),
            json!([{ "start": 0, "deleteCount": 3 }, { "start": 2, "deleteCount": 1 }]),
            json!([{ "deleteCount": 1 }]),
            json!({ "start": 0 }),
        ] {
            let mut d = base.clone();
            assert!(apply_edits(&mut d, &bad).is_err(), "{bad}");
            assert_eq!(d, base);
        }
    }

    #[test]
    fn data_is_cut_to_whole_quintuples() {
        assert_eq!(
            data(&json!([1, 2, 3, 4, 5, 6, 7])),
            Some(vec![1, 2, 3, 4, 5])
        );
        assert_eq!(data(&json!([1, "x", 3, 4, 5])), None);
        assert_eq!(data(&json!(null)), None);
    }

    #[test]
    fn folding_ranges_keep_kind_and_collapsed_text() {
        let text = Text::from("fn a() {\n    1\n}\n// one\n// two\n");
        let result = json!([
            { "startLine": 0, "endLine": 1, "kind": "region", "collapsedText": "{…}" },
            { "startLine": 3, "startCharacter": 2, "endLine": 4, "endCharacter": 3, "kind": "comment" },
            { "startLine": 4, "endLine": 3 },
            { "endLine": 3 },
        ]);
        let ranges = folding_ranges(&result, &text, Encoding::Utf16, false);
        assert_eq!(ranges.len(), 2);
        assert_eq!((ranges[0].start, ranges[0].end), (8, 14), "line ends");
        assert_eq!(ranges[0].kind.as_deref(), Some("region"));
        assert_eq!(ranges[0].collapsed_text.as_deref(), Some("{…}"));
        assert_eq!((ranges[1].start, ranges[1].end), (19, 27));
        assert_eq!(ranges[1].collapsed_text, None);
        assert!(folding_ranges(&json!(null), &text, Encoding::Utf8, false).is_empty());
    }

    #[test]
    fn linked_ranges_are_sorted_and_disjoint() {
        let text = Text::from("<div>x</div>\n");
        let range = |a: u32, b: u32| json!({ "start": { "line": 0, "character": a }, "end": { "line": 0, "character": b } });
        let result = json!({
            "ranges": [range(8, 11), range(1, 4), range(2, 3)],
            "wordPattern": "[a-z]+",
        });
        let linked = linked_ranges(&result, &text, Encoding::Utf16, false);
        assert_eq!(linked.ranges, [(1, 4), (8, 11)]);
        assert_eq!(linked.word_pattern.as_deref(), Some("[a-z]+"));
        assert_eq!(
            linked_ranges(&json!(null), &text, Encoding::Utf16, false),
            LinkedRanges::default()
        );
    }
}
