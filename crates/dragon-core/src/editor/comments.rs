// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.
//
// Ported from Helix (https://github.com/helix-editor/helix), tag 25.07.1,
// commit a05c151bb6e8e9c65ec390b0ae2afe7a5efd619b: helix-core/src/
// comment.rs (`find_line_comment`, `toggle_line_comments`). Changed from
// Helix: byte offsets; each line's token is removed where that line has
// it (Helix removes at the block's smallest indent); no `#` fallback for
// a language without a token. The full licence is in LICENSES/MPL-2.0.txt.

//! Line comment toggles (Stage 11b-2): `C-c`, `space c` (class P: line
//! comments only) and `space A-c`. DECISIONS 083.

use super::builtin::{Body, on_view};
use super::{DocumentId, Editor, Effects, ViewId};
use crate::transaction::TransactionError;
use crate::{ChangeSet, Text, TextError, Transaction};

/// The edits toggling `token` on `lines` (sorted, each once): if every
/// non-blank line has the token at its first non-blank, each loses it
/// (with one following space, unless a line has none); otherwise each
/// gets `token ` at the lines' smallest indent. Blank lines stay.
pub(crate) fn toggle_edits(
    text: &Text,
    lines: &[usize],
    token: &str,
) -> Result<Vec<(std::ops::Range<usize>, String)>, TextError> {
    struct Line {
        start: usize,
        /// The leading whitespace, in chars and bytes.
        indent_chars: usize,
        indent: String,
        commented: bool,
    }
    let mut found = Vec::with_capacity(lines.len());
    let (mut commented, mut margin) = (true, 1);
    let mut min = usize::MAX;
    for &line in lines {
        let range = text.line_range(line)?;
        let content = text.slice(range.clone())?.to_string();
        let rest = content.trim_start();
        if rest.is_empty() {
            continue;
        }
        let indent = &content[..content.len() - rest.len()];
        let indent_chars = indent.chars().count();
        min = min.min(indent_chars);
        let has = rest.starts_with(token);
        commented &= has;
        // Sliced only after the token: a char boundary.
        if !(has && rest[token.len()..].starts_with(' ')) {
            margin = 0;
        }
        found.push(Line {
            start: range.start,
            indent_chars,
            indent: indent.to_owned(),
            commented: has,
        });
    }
    let comment = format!("{token} ");
    Ok(found
        .into_iter()
        .map(|l| {
            if commented {
                debug_assert!(l.commented);
                let at = l.start + l.indent.len();
                (at..at + token.len() + margin, String::new())
            } else {
                // The smallest indent's byte length within this line's
                // own leading whitespace.
                let skip = l.indent_chars.min(min);
                let bytes: usize = l.indent.chars().take(skip).map(char::len_utf8).sum();
                let at = l.start + bytes;
                (at..at, comment.clone())
            }
        })
        .collect())
}

impl Editor {
    /// The line comment token of `doc`'s language: the user's
    /// `[languages.<name>] comment-token`, else the defaults' (rust `//`,
    /// c `//`, python `#`, toml `#`). `None` without a language or a
    /// token (Dragon does not guess one; Helix uses `#`).
    pub fn comment_token(&self, doc: DocumentId) -> Option<&str> {
        let language = self.language_name(doc)?;
        self.comment_tokens[1]
            .get(language)
            .or_else(|| self.comment_tokens[0].get(language))
            .map(String::as_str)
    }

    /// `C-c`, `space c`, `space A-c`: toggles line comments on every
    /// selected line, one undo step; select mode ends. Without a token,
    /// says so and changes nothing.
    pub(crate) fn toggle_line_comments(&mut self, view: ViewId) -> Effects {
        let Some(doc) = self.views.get(view).map(|v| v.doc) else {
            return Effects::default();
        };
        let Some(token) = self.comment_token(doc).map(str::to_owned) else {
            let message = match self.language_name(doc) {
                Some(language) => format!("no comment token for {language}"),
                None => "no comment token for this document".to_owned(),
            };
            return self.notify(message);
        };
        let fx = self.edit(view, false, |text, sel, _| {
            let lines = Self::selected_lines(text, sel)?;
            let edits = toggle_edits(text, &lines, &token)?;
            let changes =
                ChangeSet::from_edits(text.byte_len(), edits).map_err(TransactionError::from)?;
            Ok(Transaction::new(changes, None))
        });
        fx.or(self.exit_select(view))
    }
}

pub(super) const COMMANDS: &[(&str, &str, Body)] = &[
    (
        "toggle-comments",
        "Toggle line comments on the selected lines (C-c, space c).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.toggle_line_comments(v)),
    ),
    (
        "toggle-line-comments",
        "Toggle line comments on the selected lines (space A-c).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.toggle_line_comments(v)),
    ),
];
