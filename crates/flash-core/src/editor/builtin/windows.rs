//! Stage 11b-1 T5: windows (`C-w`/`space w` directional focus, new
//! scratch documents in a split) and opening the file named under the
//! cursor in place or in a split (`g f`, `C-w f`, `C-w F`), as Helix
//! 25.07.1 (`commands.rs.txt` `jump_view_*`, `hsplit_new`, `vsplit_new`,
//! `goto_file*`; `tree.rs.txt` `find_split_in_direction`). Swapping and
//! transposing views (`C-w H J K L`, `C-w t`) are the 11b follow-up
//! (`swap_split_in_direction`, `transpose`).

use std::path::{Path, PathBuf};

use super::super::commands::{OpenTarget, Place};
use super::super::mode;
use super::super::tiles::Side;
use super::super::{Editor, Effects, Request, ViewId};
use super::{Body, on_view};
use crate::text::Text;

/// Chars a path under the cursor is made of: anything but whitespace and
/// the quotes, brackets and separators that usually surround one.
fn is_path_char(c: char) -> bool {
    !c.is_whitespace()
        && !matches!(
            c,
            '"' | '\'' | '`' | '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>' | ',' | ';'
        )
}

/// The path-like run of chars around `pos` (empty if none).
fn path_at(text: &Text, pos: usize) -> String {
    let line = text.line_of_offset(pos).unwrap_or(0);
    let Ok(range) = text.line_range(line) else {
        return String::new();
    };
    let Ok(slice) = text.slice(range.clone()) else {
        return String::new();
    };
    let s = slice.to_string();
    let at = (pos - range.start).min(s.len());
    let start = s[..at]
        .char_indices()
        .rev()
        .take_while(|&(_, c)| is_path_char(c))
        .last()
        .map_or(at, |(i, _)| i);
    let end = s[at..]
        .char_indices()
        .find(|&(_, c)| !is_path_char(c))
        .map_or(s.len(), |(i, _)| at + i);
    s[start..end].to_owned()
}

impl Editor {
    /// `C-w h j k l`: focus the view on that side (Helix's rule).
    fn jump_view(&mut self, view: ViewId, side: Side) -> Effects {
        let tiles = self.tiles.clone();
        match self.tiling.find_split_in_direction(view, side, &tiles) {
            Some(next) => match self.set_focus(next) {
                Ok(()) => Effects {
                    text: true,
                    selection: true,
                    scroll: true,
                    ..Effects::default()
                },
                Err(e) => self.notify(e),
            },
            None => Effects::default(),
        }
    }

    /// `C-w H J K L`: swap `view` with the view on that side (Helix's
    /// `swap_split_in_direction`); the focus stays with `view`.
    fn swap_view(&mut self, view: ViewId, side: Side) -> Effects {
        let tiles = self.tiles.clone();
        let Some(other) = self.tiling.find_split_in_direction(view, side, &tiles) else {
            return Effects::default();
        };
        if !self.tiling.swap(view, other) {
            return Effects::default();
        }
        self.relayout();
        self.scroll(view);
        self.scroll(other);
        Effects {
            resize: true,
            ..Effects::default()
        }
    }

    /// `C-w t`: the views beside `view` stack, or the stacked ones go side
    /// by side (Helix's `transpose_view`).
    fn transpose_view(&mut self, view: ViewId) -> Effects {
        if !self.tiling.transpose(view) {
            return Effects::default();
        }
        self.relayout();
        for v in self.tiling.leaves() {
            self.scroll(v);
        }
        Effects {
            resize: true,
            ..Effects::default()
        }
    }

    /// `C-w n s`/`C-w n v`: a new scratch document in a split of `view`.
    fn split_new(&mut self, view: ViewId, vertical: bool) -> Effects {
        let document = self.new_document(None);
        let doc = self.insert_document(document);
        let target = OpenTarget {
            origin: Some(view),
            place: Place::Split { vertical },
            at: None,
            visit: None,
        };
        match self.place_document(doc, target) {
            Ok(_) => Effects {
                resize: true,
                ..Effects::default()
            },
            Err(e) => self.notify(e),
        }
    }

    /// `g f` (`place` in the focused tile) and `C-w f`/`C-w F` (a split):
    /// the path under a single cursor, or each selection's trimmed text,
    /// relative to the document's directory. Documents already open are
    /// shown at once; others are loaded (`Request::Open`). URLs are not
    /// opened (class P: local files only).
    fn goto_file(&mut self, view: ViewId, place: Place) -> Effects {
        let Some((_, doc)) = self.view_document(view) else {
            return Effects::default();
        };
        let Some(sel) = doc.selection(view) else {
            return Effects::default();
        };
        let text = doc.text();
        let base = doc
            .path()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let single = sel.ranges().len() == 1 && {
            let r = *sel.primary();
            mode::next(text, r.start()) >= r.end()
        };
        let names: Vec<String> = if single {
            let at = mode::cursor_grapheme(text, *sel.primary()).unwrap_or(0);
            vec![path_at(text, at)]
        } else {
            sel.ranges()
                .iter()
                .filter_map(|r| text.slice(r.start()..r.end()).ok())
                .map(|s| s.to_string().trim().to_owned())
                .collect()
        };
        let names: Vec<String> = names.into_iter().filter(|n| !n.is_empty()).collect();
        if names.is_empty() {
            return self.notify("no file name under the cursor");
        }
        let target = OpenTarget {
            origin: Some(view),
            place,
            at: None,
            visit: None,
        };
        let mut fx = Effects::default();
        let mut skipped_url = false;
        for name in names {
            if name.contains("://") {
                skipped_url = true;
                continue;
            }
            let path = match expand_home(&name, self.home_dir.as_deref()) {
                Some(home) => home,
                None => base.join(PathBuf::from(&name)),
            };
            match self.document_at(&path) {
                Some(doc) => match self.place_document(doc, target) {
                    Ok(_) => fx.resize = true,
                    Err(e) => return fx.or(self.notify(e)),
                },
                None => {
                    self.request(Request::Open { path, target });
                    fx.requests = true;
                }
            }
        }
        if skipped_url {
            fx = fx.or(self.notify("opening a URL is not supported (local files only)"));
        }
        fx
    }
}

/// `~` or `~/rest` under `home` (Helix's `expand_tilde`); `None` for any
/// other name, or without a home.
fn expand_home(name: &str, home: Option<&Path>) -> Option<PathBuf> {
    let home = home?;
    match name.strip_prefix('~')? {
        "" => Some(home.to_path_buf()),
        rest => rest
            .strip_prefix(std::path::MAIN_SEPARATOR)
            .or_else(|| rest.strip_prefix('/'))
            .map(|rest| home.join(rest)),
    }
}

pub(super) const COMMANDS: &[(&str, &str, Body)] = &[
    (
        "jump-view-left",
        "Focus the view on the left (C-w h).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.jump_view(v, Side::Left)),
    ),
    (
        "jump-view-right",
        "Focus the view on the right (C-w l).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.jump_view(v, Side::Right)),
    ),
    ("jump-view-up", "Focus the view above (C-w k).", |ed, cx| {
        on_view(ed, cx, |ed, v| ed.jump_view(v, Side::Up))
    }),
    (
        "jump-view-down",
        "Focus the view below (C-w j).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.jump_view(v, Side::Down)),
    ),
    (
        "swap-view-left",
        "Swap this view with the one on the left (C-w H).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.swap_view(v, Side::Left)),
    ),
    (
        "swap-view-right",
        "Swap this view with the one on the right (C-w L).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.swap_view(v, Side::Right)),
    ),
    (
        "swap-view-up",
        "Swap this view with the one above (C-w K).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.swap_view(v, Side::Up)),
    ),
    (
        "swap-view-down",
        "Swap this view with the one below (C-w J).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.swap_view(v, Side::Down)),
    ),
    (
        "transpose-view",
        "Turn the views beside this one into rows, or its rows into columns (C-w t).",
        |ed, cx| on_view(ed, cx, Editor::transpose_view),
    ),
    (
        "hsplit-new",
        "A new scratch document in a split below (C-w n s).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.split_new(v, false)),
    ),
    (
        "vsplit-new",
        "A new scratch document in a split beside (C-w n v).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.split_new(v, true)),
    ),
    (
        "goto-file",
        "Open the file named under the cursor or by the selections, here (g f; local files).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.goto_file(v, Place::Focused)),
    ),
    (
        "goto-file-hsplit",
        "Open the file named under the cursor in a split below (C-w f).",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                ed.goto_file(v, Place::Split { vertical: false })
            })
        },
    ),
    (
        "goto-file-vsplit",
        "Open the file named under the cursor in a split beside (C-w F).",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                ed.goto_file(v, Place::Split { vertical: true })
            })
        },
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_path_under_the_cursor() {
        let text = Text::from("see (src/a.rs) here\n");
        assert_eq!(path_at(&text, 6), "src/a.rs");
        assert_eq!(path_at(&text, 0), "see");
        assert_eq!(
            path_at(&text, 3),
            "see",
            "next to the cursor counts, as in Helix"
        );
        assert_eq!(path_at(&Text::from("a  b"), 2), "", "between spaces");
    }
}
