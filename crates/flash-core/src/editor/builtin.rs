//! Built-in commands (owner [`Owner::BUILTIN`]): every action the editor
//! has, by name. Keys reach them only through keymaps (Stage 7); the
//! command line and plugins reach them by name.

use std::path::PathBuf;
use std::sync::Arc;

use std::num::NonZeroUsize;

use super::command::{CommandFn, Context};
use super::commands::{Paste, PluginOp};
use super::mode::{self, ModeId};
use super::owner::Owner;
use super::pending_input::InputKind;
use super::{Editor, Effects, OpenTarget, Prompt, PromptKind, RegexAction, Request, ViewId};
use crate::lsp::CallKind;
use crate::motion::word::WordTarget;
use crate::{Direction, Motion, Movement, Range, Selection, Transaction};

mod edit;
mod find;
mod goto;
pub(super) mod objects;
mod selections;
mod surround;
mod windows;

pub(super) type Body = fn(&mut Editor, &Context<'_>) -> Effects;

/// The view a command acts on: the context's, else the focused one.
fn view(ed: &Editor, cx: &Context<'_>) -> Option<ViewId> {
    cx.view.or(ed.focus)
}

pub(super) fn on_view(
    ed: &mut Editor,
    cx: &Context<'_>,
    f: impl FnOnce(&mut Editor, ViewId) -> Effects,
) -> Effects {
    match view(ed, cx) {
        Some(v) if ed.views.contains_key(v) => f(ed, v),
        // A view named but gone is an error; no view at all, a no-op.
        Some(_) => ed.notify("no view"),
        None => Effects::default(),
    }
}

fn tab(ed: &Editor, v: ViewId) -> std::num::NonZeroU8 {
    ed.views
        .get(v)
        .map_or(Editor::DEFAULT_TAB_WIDTH, |view| view.options.tab_width)
}

fn page(ed: &Editor, v: ViewId) -> usize {
    ed.views
        .get(v)
        .map_or(1, |view| usize::from(view.height).max(1))
}

/// The motion a named motion command applies, for `count` repeats.
fn motion_of(ed: &Editor, v: ViewId, name: &str, count: usize) -> Option<Motion> {
    use Direction::{Backward, Forward};
    let tab_width = tab(ed, v);
    Some(match name {
        "left" => Motion::Grapheme {
            count,
            direction: Backward,
        },
        "right" => Motion::Grapheme {
            count,
            direction: Forward,
        },
        "up" => Motion::Vertical {
            count,
            direction: Backward,
            tab_width,
        },
        "down" => Motion::Vertical {
            count,
            direction: Forward,
            tab_width,
        },
        "word-left" => Motion::Word {
            count,
            direction: Backward,
        },
        "word-right" => Motion::Word {
            count,
            direction: Forward,
        },
        "line-start" => Motion::LineStart,
        "line-first-nonblank" => Motion::LineFirstNonblank,
        "line-end" => Motion::LineEnd,
        "line-last-char" => Motion::LineLastChar,
        "document-start" => Motion::DocumentStart,
        "document-end" => Motion::DocumentEnd,
        "page-up" => Motion::Vertical {
            count: count.saturating_mul(page(ed, v)),
            direction: Backward,
            tab_width,
        },
        "page-down" => Motion::Vertical {
            count: count.saturating_mul(page(ed, v)),
            direction: Forward,
            tab_width,
        },
        "row-up" => Motion::Row {
            count,
            direction: Backward,
            tab_width,
        },
        "row-down" => Motion::Row {
            count,
            direction: Forward,
            tab_width,
        },
        // Helix's names (Stage 11b-1 T3): visual lines are rows, lines
        // are file lines.
        "visual-line-up" => Motion::Row {
            count,
            direction: Backward,
            tab_width,
        },
        "visual-line-down" => Motion::Row {
            count,
            direction: Forward,
            tab_width,
        },
        "line-up" => Motion::Vertical {
            count,
            direction: Backward,
            tab_width,
        },
        "line-down" => Motion::Vertical {
            count,
            direction: Forward,
            tab_width,
        },
        _ => return None,
    })
}

const MOTIONS: [&str; 20] = [
    "left",
    "right",
    "up",
    "down",
    "word-left",
    "word-right",
    "line-start",
    "line-first-nonblank",
    "line-end",
    "line-last-char",
    "document-start",
    "document-end",
    "page-up",
    "page-down",
    "row-up",
    "row-down",
    "visual-line-up",
    "visual-line-down",
    "line-up",
    "line-down",
];

static COMMANDS: &[(&str, &str, Body)] = &[
    (
        "insert-newline",
        "Insert the document's line ending at each cursor (with auto-indent, the new line indented).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.insert_newline(v, true)),
    ),
    (
        "insert-tab",
        "Insert a tab at each cursor (with auto-indent, the file's indent: spaces to the next stop).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.insert_tab(v)),
    ),
    (
        "insert-text",
        "Insert the argument at each cursor.",
        |ed, cx| {
            let text = cx.arg.unwrap_or("");
            on_view(ed, cx, |ed, v| {
                ed.edit(v, false, |t, sel, _| Transaction::insert(t, sel, text))
            })
        },
    ),
    (
        "delete-backward",
        "Delete the grapheme before each head; selections keep the rest of their text.",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                if let Some(fx) = ed.indent_backspace(v) {
                    return fx;
                }
                let pairs = ed.auto_pairs_enabled(v);
                ed.edit(v, true, |t, sel, _| {
                    Transaction::delete_before_heads(t, sel, pairs)
                })
            })
        },
    ),
    (
        "delete-forward",
        "Delete the grapheme after each head; selections keep the rest of their text.",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                ed.edit(v, true, |t, sel, _| Transaction::delete_after_heads(t, sel))
            })
        },
    ),
    (
        "undo",
        "Undo the last change (a change to several buffers, in all of them).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.history_command(v, false, false)),
    ),
    (
        "redo",
        "Redo the last undone change (a change to several buffers, in all of them).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.history_command(v, true, false)),
    ),
    (
        "undo-local",
        "Undo the last change in this buffer alone.",
        |ed, cx| on_view(ed, cx, |ed, v| ed.history_command(v, false, true)),
    ),
    (
        "redo-local",
        "Redo the last undone change in this buffer alone.",
        |ed, cx| on_view(ed, cx, |ed, v| ed.history_command(v, true, true)),
    ),
    (
        "copy",
        "Yank every selection to the register (\"x for register x; Helix's yank).",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                let register = ed.take_register();
                ed.yank(v, register, false)
            })
        },
    ),
    (
        "cut",
        "Yank every selection to the register and delete it.",
        |ed, cx| on_view(ed, cx, |ed, v| ed.delete_selection(v, false, true)),
    ),
    ("paste", "Paste the register at every cursor.", |ed, cx| {
        on_view(ed, cx, |ed, v| {
            let register = ed.take_register();
            ed.paste(v, register, Paste::Cursor, cx.count())
        })
    }),
    (
        "add-cursor-below",
        "Add a cursor on the line below the last one.",
        |ed, cx| on_view(ed, cx, |ed, v| ed.add_cursor(v, Direction::Forward)),
    ),
    (
        "add-cursor-above",
        "Add a cursor on the line above the first one.",
        |ed, cx| on_view(ed, cx, |ed, v| ed.add_cursor(v, Direction::Backward)),
    ),
    (
        "search",
        "Search forward as a pattern is typed (Enter keeps the match).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.search_prompt(v, false)),
    ),
    (
        "search-backward",
        "Search backward as a pattern is typed.",
        |ed, cx| on_view(ed, cx, |ed, v| ed.search_prompt(v, true)),
    ),
    (
        "search-next",
        "Select the next match of the search pattern.",
        |ed, cx| on_view(ed, cx, |ed, v| ed.search_next(v, false, false, cx.count())),
    ),
    (
        "search-previous",
        "Select the match of the search pattern the other way.",
        |ed, cx| on_view(ed, cx, |ed, v| ed.search_next(v, true, false, cx.count())),
    ),
    (
        "extend-search-next",
        "Add the next match of the search pattern as a selection.",
        |ed, cx| on_view(ed, cx, |ed, v| ed.search_next(v, false, true, cx.count())),
    ),
    (
        "extend-search-previous",
        "Add the match the other way as a selection.",
        |ed, cx| on_view(ed, cx, |ed, v| ed.search_next(v, true, true, cx.count())),
    ),
    (
        "search-selection",
        "Search for the selections' texts, escaped and joined with | (A-*; Helix's search_selection).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.search_selections(v, false)),
    ),
    (
        "search-clear",
        "Stop highlighting the search pattern's matches.",
        |ed, _| ed.search_clear(),
    ),
    (
        "replace",
        "Replace in the selections: the argument is /pattern/replacement/.",
        |ed, cx| on_view(ed, cx, |ed, v| ed.replace(v, false, cx.arg.unwrap_or(""))),
    ),
    (
        "replace-all",
        "Replace in the whole text: the argument is /pattern/replacement/.",
        |ed, cx| on_view(ed, cx, |ed, v| ed.replace(v, true, cx.arg.unwrap_or(""))),
    ),
    (
        "mark",
        "Mark every selection with a decoration (the argument: a theme scope, default ui.mark).",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                ed.mark_selections(v, cx.arg.filter(|a| !a.is_empty()))
            })
        },
    ),
    (
        "language",
        "Show the document's language, or set it (the argument: a language name, or none).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.language_command(v, cx.arg)),
    ),
    (
        "mark-clear",
        "Remove every mark made with `mark`.",
        |ed, _| ed.mark_clear(),
    ),
    (
        "keep-primary",
        "Keep only the primary selection.",
        |ed, cx| on_view(ed, cx, |ed, v| ed.collapse_to_primary(v)),
    ),
    (
        "reload",
        "Read the document's file again (the one at the argument's path, if given); \
         refused with unsaved changes (Emacs's revert-buffer).",
        |ed, cx| match ed.reload_target(cx.arg) {
            Ok(doc) => ed.request_reload(doc, false),
            Err(why) => ed.notify(why),
        },
    ),
    (
        "reload-force",
        "Read the document's file again, discarding unsaved changes (undo brings them back).",
        |ed, cx| match ed.reload_target(cx.arg) {
            Ok(doc) => ed.request_reload(doc, true),
            Err(why) => ed.notify(why),
        },
    ),
    (
        "reload-all",
        "Read every unmodified file document's file again.",
        |ed, _| ed.reload_all(),
    ),
    (
        "save",
        "Save the document (to the argument's path, if given).",
        |ed, cx| {
            on_view(ed, cx, |ed, v| match cx.arg.filter(|a| !a.is_empty()) {
                Some(path) => match ed.view_doc_id(v) {
                    Ok(doc) => {
                        ed.request(Request::Save {
                            doc,
                            path: PathBuf::from(path),
                            force: false,
                        });
                        Effects::default()
                    }
                    Err(e) => ed.notify(e),
                },
                None => ed.save(v),
            })
        },
    ),
    (
        "open",
        "Open the argument's path, or ask for one.",
        |ed, cx| match cx.arg.filter(|a| !a.is_empty()) {
            Some(path) => {
                ed.request(Request::Open {
                    path: PathBuf::from(path),
                    target: OpenTarget::default(),
                });
                Effects::default()
            }
            None => ed.open_command(),
        },
    ),
    (
        "change-current-directory",
        "Change Flash's working directory: cd <dir> (none: home; -: the previous one).",
        |ed, cx| ed.cd_command(cx.arg.filter(|a| !a.is_empty())),
    ),
    (
        "show-directory",
        "Show Flash's working directory.",
        |ed, _| ed.pwd_command(),
    ),
    (
        "close-view",
        "Close the view (asks if it holds the last copy of unsaved changes).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.close_view_command(v)),
    ),
    ("quit", "Quit (asks if anything is unsaved).", |ed, _| {
        ed.quit_command()
    }),
    ("quit-force", "Quit without saving.", |ed, _| ed.quit_now()),
    (
        "suspend",
        "Suspend the editor (the terminal's Ctrl+Z).",
        |ed, _| ed.suspend(),
    ),
    ("next-view", "Focus the next view.", |ed, _| {
        ed.cycle_view(true)
    }),
    ("config-reload", "Read the config file again.", |ed, _| {
        ed.request(Request::LoadConfig);
        Effects::default()
    }),
    (
        "theme",
        "Switch to a built-in color theme preset (or show the active theme and available presets).",
        |ed, cx| ed.theme_command(cx.arg),
    ),
    (
        "theme-next",
        "Switch to the next built-in color theme preset.",
        |ed, _| ed.cycle_theme(true),
    ),
    (
        "theme-prev",
        "Switch to the previous built-in color theme preset.",
        |ed, _| ed.cycle_theme(false),
    ),
    (
        "toggle-diagnostics",
        "Toggle Helix-style inline diagnostic messages next to lines.",
        |ed, _| ed.toggle_inline_diagnostics(),
    ),
    (
        "notify",
        "Show a styled toast notification: notify [info|success|warn|error] <message>.",
        |ed, cx| ed.notify_command(cx.arg),
    ),
    (
        "toast-dismiss",
        "Dismiss all active toast notifications.",
        |ed, _| ed.dismiss_toasts(),
    ),
    (
        "notifications",
        "Show the latest entry from the notification history.",
        |ed, _| ed.notifications_command(),
    ),
    // Terminal panes (Stage 13d-2 D7).
    (
        "terminal-leave",
        "Stop sending keys to the terminal: normal keys act on the editor again.",
        |ed, _| match ed.focus {
            Some(view) if ed.view(view).is_some_and(|v| v.mode() == ModeId::TERMINAL) => {
                ed.set_mode(view, ModeId::NORMAL)
            }
            _ => Effects::default(),
        },
    ),
    (
        "terminal-enter",
        "Send keys to the focused terminal pane's program.",
        |ed, _| match ed.focus {
            Some(view) => ed.terminal_enter(view),
            None => Effects::default(),
        },
    ),
    ("plugin-load", "Load a Luau plugin file.", |ed, cx| {
        plugin_op(ed, "plugin-load", "a plugin file", cx, |a| PluginOp::Load {
            path: a.into(),
        })
    }),
    ("plugin-unload", "Unload a plugin by name.", |ed, cx| {
        plugin_op(ed, "plugin-unload", "a plugin name", cx, |a| {
            PluginOp::Unload { name: a.into() }
        })
    }),
    (
        "plugin-reload",
        "Read a plugin's file again and reload it.",
        |ed, cx| {
            plugin_op(ed, "plugin-reload", "a plugin name", cx, |a| {
                PluginOp::Reload { name: a.into() }
            })
        },
    ),
    (
        "plugin-recover",
        "Unload every plugin at once, whatever their keys and modes (also the plugin-recovery-key).",
        |ed, _| ed.recover_plugins(),
    ),
    (
        "lua",
        "Evaluate Luau and show the result (:lua ed:line_count(ed:focus())), as Emacs's M-:.",
        |ed, cx| {
            plugin_op(ed, "lua", "some Luau", cx, |a| PluginOp::Eval {
                code: a.into(),
            })
        },
    ),
    ("plugin-list", "Show the loaded plugins.", |ed, _| {
        let by = ed.acting();
        ed.request(Request::Plugin {
            by,
            op: PluginOp::List,
        });
        Effects::default()
    }),
    ("previous-view", "Focus the previous view.", |ed, _| {
        ed.cycle_view(false)
    }),
    (
        "split",
        "Split the view: a second view of the document below it.",
        |ed, _| ed.split(false),
    ),
    (
        "vsplit",
        "Split the view: a second view of the document beside it.",
        |ed, _| ed.split(true),
    ),
    ("only", "Show only the focused view.", |ed, _| ed.only()),
    ("next-tile", "Focus the next view on screen.", |ed, _| {
        ed.cycle_tile(true)
    }),
    (
        "previous-tile",
        "Focus the previous view on screen.",
        |ed, _| ed.cycle_tile(false),
    ),
];

/// Commands of modes, selections, the prompt, and the command line.
static MODAL: &[(&str, &str, Body)] = &[
    // Language servers (Stage 10).
    (
        "goto-definition",
        "Go to the definition under the cursor (language server).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.lsp_request(v, CallKind::Definition)),
    ),
    (
        "hover",
        "Show what the language server says about the cursor's symbol.",
        |ed, cx| on_view(ed, cx, |ed, v| ed.lsp_request(v, CallKind::Hover)),
    ),
    (
        "complete",
        "List the language server's completions at the cursor (one cursor).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.lsp_request(v, CallKind::Completion)),
    ),
    ("completion-next", "Select the next completion.", |ed, _| {
        ed.completion_select(true)
    }),
    (
        "completion-previous",
        "Select the previous completion.",
        |ed, _| ed.completion_select(false),
    ),
    (
        "completion-accept",
        "Insert the selected completion (one undo step).",
        |ed, _| ed.completion_accept(),
    ),
    (
        "completion-dismiss",
        "Close the completion list.",
        |ed, _| Effects {
            popup: ed.close_popup(),
            ..Effects::default()
        },
    ),
    ("normal-mode", "Enter normal mode.", |ed, cx| {
        on_view(ed, cx, |ed, v| ed.set_mode(v, ModeId::NORMAL))
    }),
    (
        "extend-mode",
        "Toggle extend mode (motions extend the selections).",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                let to = if ed.views[v].mode == ModeId::EXTEND {
                    ModeId::NORMAL
                } else {
                    ModeId::EXTEND
                };
                ed.set_mode(v, to)
            })
        },
    ),
    ("insert-mode", "Insert before each selection.", |ed, cx| {
        on_view(ed, cx, |ed, v| {
            let fx = ed.map_ranges(v, |_, r| Ok(Range::new(r.end(), r.start())));
            fx.or(ed.set_mode(v, ModeId::INSERT))
        })
    }),
    ("append-mode", "Insert after each selection.", |ed, cx| {
        on_view(ed, cx, |ed, v| {
            let fx = ed.map_ranges(v, |_, r| Ok(Range::new(r.start(), r.end())));
            fx.or(ed.set_mode(v, ModeId::INSERT))
        })
    }),
    (
        "insert-line-start",
        "Insert at the start of each cursor's line.",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                let fx = ed.collapse_to_cursors(v);
                let fx = fx.or(ed.motion(v, Motion::LineStart, Movement::Move));
                fx.or(ed.set_mode(v, ModeId::INSERT))
            })
        },
    ),
    (
        "append-line-end",
        "Insert at the end of each cursor's line.",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                let fx = ed.collapse_to_cursors(v);
                let fx = fx.or(ed.motion(v, Motion::LineEnd, Movement::Move));
                fx.or(ed.set_mode(v, ModeId::INSERT))
            })
        },
    ),
    (
        "open-below",
        "Open a line below each cursor and insert there.",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                let fx = ed.collapse_to_cursors(v);
                let fx = fx.or(ed.motion(v, Motion::LineEnd, Movement::Move));
                let fx = fx.or(ed.set_mode(v, ModeId::INSERT));
                fx.or(ed.insert_newline(v, false))
            })
        },
    ),
    (
        "open-above",
        "Open a line above each cursor and insert there.",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                let fx = ed.collapse_to_cursors(v);
                let fx = fx.or(ed.motion(v, Motion::LineStart, Movement::Move));
                let fx = fx.or(ed.set_mode(v, ModeId::INSERT));
                // One edit (so `O` and what is typed next undo together):
                // an indented line above each cursor, the cursor on it.
                fx.or(ed.open_line_above(v))
            })
        },
    ),
    (
        "move-next-word-start",
        "Select to the next word start (count words; Helix's move_next_word_start).",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                ed.word_key(v, WordTarget::NextWordStart, false, cx.count())
            })
        },
    ),
    (
        "extend-next-word-start",
        "Extend to the next word start, keeping the anchor (count words).",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                ed.word_key(v, WordTarget::NextWordStart, true, cx.count())
            })
        },
    ),
    (
        "move-prev-word-start",
        "Select to the previous word start (count words; Helix's move_prev_word_start).",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                ed.word_key(v, WordTarget::PrevWordStart, false, cx.count())
            })
        },
    ),
    (
        "extend-prev-word-start",
        "Extend to the previous word start, keeping the anchor (count words).",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                ed.word_key(v, WordTarget::PrevWordStart, true, cx.count())
            })
        },
    ),
    (
        "move-next-word-end",
        "Select to the next word end (count words; Helix's move_next_word_end).",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                ed.word_key(v, WordTarget::NextWordEnd, false, cx.count())
            })
        },
    ),
    (
        "extend-next-word-end",
        "Extend to the next word end, keeping the anchor (count words).",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                ed.word_key(v, WordTarget::NextWordEnd, true, cx.count())
            })
        },
    ),
    (
        "move-next-long-word-start",
        "Select to the next WORD start (count words; Helix's move_next_long_word_start).",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                ed.word_key(v, WordTarget::NextLongWordStart, false, cx.count())
            })
        },
    ),
    (
        "extend-next-long-word-start",
        "Extend to the next WORD start, keeping the anchor (count words).",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                ed.word_key(v, WordTarget::NextLongWordStart, true, cx.count())
            })
        },
    ),
    (
        "move-prev-long-word-start",
        "Select to the previous WORD start (count words; Helix's move_prev_long_word_start).",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                ed.word_key(v, WordTarget::PrevLongWordStart, false, cx.count())
            })
        },
    ),
    (
        "extend-prev-long-word-start",
        "Extend to the previous WORD start, keeping the anchor (count words).",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                ed.word_key(v, WordTarget::PrevLongWordStart, true, cx.count())
            })
        },
    ),
    (
        "move-next-long-word-end",
        "Select to the next WORD end (count words; Helix's move_next_long_word_end).",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                ed.word_key(v, WordTarget::NextLongWordEnd, false, cx.count())
            })
        },
    ),
    (
        "extend-next-long-word-end",
        "Extend to the next WORD end, keeping the anchor (count words).",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                ed.word_key(v, WordTarget::NextLongWordEnd, true, cx.count())
            })
        },
    ),
    // The names before Stage 11a, kept so existing keymaps load (owner,
    // 2026-11-21).
    (
        "select-next-word",
        "Old name of move-next-word-start.",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                ed.word_key(v, WordTarget::NextWordStart, false, cx.count())
            })
        },
    ),
    (
        "select-previous-word",
        "Old name of move-prev-word-start.",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                ed.word_key(v, WordTarget::PrevWordStart, false, cx.count())
            })
        },
    ),
    (
        "select-line",
        "Select each selection's whole lines; again, the next line too.",
        |ed, cx| on_view(ed, cx, |ed, v| ed.map_ranges(v, select_lines)),
    ),
    (
        "select-line-upward",
        "Select each selection's whole lines facing up; again, count more lines up (X).",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                let (count, extend) = (cx.count(), ed.in_select(v));
                ed.map_ranges(v, |t, r| select_lines_upward(t, r, count, extend))
            })
        },
    ),
    (
        "select-line-by-word-rule",
        "Select from the cursor through its line's end; again, the next whole line (V).",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                let (count, extend) = (cx.count(), ed.in_select(v));
                ed.map_ranges(v, |t, r| select_lines_by_word_rule(t, r, count, extend))
            })
        },
    ),
    ("select-all", "Select the whole document.", |ed, cx| {
        on_view(ed, cx, |ed, v| {
            ed.reselect(v, |text, _| {
                Ok::<_, String>(Selection::single(Range::new(0, text.byte_len())))
            })
        })
    }),
    (
        "collapse",
        "Reduce each selection to its cursor.",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                let block = ed.block_cursor(v);
                ed.map_ranges(v, move |text, r| {
                    if block {
                        Ok(mode::block(text, mode::cursor_grapheme(text, r)?))
                    } else {
                        Ok(Range::point(r.head()))
                    }
                })
            })
        },
    ),
    (
        "delete-selection",
        "Yank every selection to the register and delete it (d).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.delete_selection(v, false, true)),
    ),
    (
        "change-selection",
        "Yank every selection, delete it and insert in its place (c).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.delete_selection(v, true, true)),
    ),
    (
        "delete-selection-noyank",
        "Delete every selection without yanking it (A-d).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.delete_selection(v, false, false)),
    ),
    (
        "change-selection-noyank",
        "Delete every selection without yanking it and insert in its place (A-c).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.delete_selection(v, true, false)),
    ),
    (
        "paste-after",
        "Paste the register after each selection, count times (p).",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                let register = ed.take_register();
                let fx = ed.paste(v, register, Paste::After, cx.count());
                fx.or(ed.exit_select(v))
            })
        },
    ),
    (
        "paste-before",
        "Paste the register before each selection, count times (P).",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                let register = ed.take_register();
                let fx = ed.paste(v, register, Paste::Before, cx.count());
                fx.or(ed.exit_select(v))
            })
        },
    ),
    (
        "replace-with-yanked",
        "Replace each selection with the register's piece for it, count times (R).",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                let register = ed.take_register();
                ed.replace_with_yanked(v, register, cx.count())
            })
        },
    ),
    (
        "paste-clipboard-after",
        "Paste the system clipboard (register +) after each selection, count times (space p).",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                let fx = ed.paste(v, '+', Paste::After, cx.count());
                fx.or(ed.exit_select(v))
            })
        },
    ),
    (
        "paste-clipboard-before",
        "Paste the system clipboard (register +) before each selection, count times (space P).",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                let fx = ed.paste(v, '+', Paste::Before, cx.count());
                fx.or(ed.exit_select(v))
            })
        },
    ),
    (
        "replace-selections-with-clipboard",
        "Replace each selection with the system clipboard's piece for it (register +) (space R).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.replace_with_yanked(v, '+', cx.count())),
    ),
    (
        "yank-to-clipboard",
        "Yank every selection to the system clipboard (register +).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.yank(v, '+', false)),
    ),
    (
        "yank-main-selection-to-clipboard",
        "Yank the primary selection to the system clipboard (register +).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.yank(v, '+', true)),
    ),
    (
        "record-macro",
        "Start recording a macro into the register (@), or stop and save it (Q).",
        |ed, _| ed.record_macro(),
    ),
    (
        "replay-macro",
        "Replay the register's macro (@) count times, as one undo step per document (q).",
        |ed, cx| ed.replay_macro(cx.count()),
    ),
    (
        "jump-forward",
        "Go forward count entries in the jumplist (C-i, tab).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.jump(v, true, cx.count())),
    ),
    (
        "jump-backward",
        "Go back count entries in the jumplist (C-o).",
        |ed, cx| on_view(ed, cx, |ed, v| ed.jump(v, false, cx.count())),
    ),
    (
        "save-selection",
        "Save the selections on the jumplist (C-s).",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                ed.push_jump(v);
                ed.notify("selection saved to the jumplist")
            })
        },
    ),
    (
        "select-register",
        "Use the next key's register for the next command (\").",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                ed.await_input(v, InputKind::SelectRegister, cx.count)
            })
        },
    ),
    (
        "insert-register",
        "Insert the next key's register at each cursor (insert C-r).",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                ed.await_input(v, InputKind::InsertRegister, cx.count)
            })
        },
    ),
    (
        "count",
        "Add the argument digit to the count for the next command.",
        |ed, cx| {
            let digit = cx
                .arg
                .and_then(|a| a.parse::<usize>().ok())
                .filter(|&d| d < 10);
            let (Some(digit), prev) = (digit, cx.count.map(NonZeroUsize::get)) else {
                return ed.notify("count: expected a digit");
            };
            // A count does not use the register `"x` selected: it stays
            // for the command the count is for (backlog B10).
            ed.selected_register = ed.command_register;
            ed.count = prev
                .unwrap_or(0)
                .checked_mul(10)
                .and_then(|n| n.checked_add(digit))
                .and_then(NonZeroUsize::new)
                .or(cx.count);
            Effects {
                pending: true,
                ..Effects::default()
            }
        },
    ),
    (
        "select-regex",
        "Select the regex's matches inside the selections.",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                ed.regex_command(v, RegexAction::Select, cx.arg)
            })
        },
    ),
    (
        "split-regex",
        "Split the selections on the regex's matches.",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                ed.regex_command(v, RegexAction::Split, cx.arg)
            })
        },
    ),
    (
        "split-lines",
        "Split the selections into their lines.",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                ed.regex_command(v, RegexAction::Split, Some(r"\r?\n"))
            })
        },
    ),
    (
        "keep-matching",
        "Keep the selections that contain a regex match.",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                ed.regex_command(v, RegexAction::Keep, cx.arg)
            })
        },
    ),
    (
        "remove-matching",
        "Remove the selections that contain a regex match.",
        |ed, cx| {
            on_view(ed, cx, |ed, v| {
                ed.regex_command(v, RegexAction::Remove, cx.arg)
            })
        },
    ),
    (
        "rotate-primary-forward",
        "Make the next selection the primary.",
        |ed, cx| on_view(ed, cx, |ed, v| ed.rotate_primary(v, true)),
    ),
    (
        "rotate-primary-backward",
        "Make the previous selection the primary.",
        |ed, cx| on_view(ed, cx, |ed, v| ed.rotate_primary(v, false)),
    ),
    (
        "command-line",
        "Run a command by name: `name [argument]`.",
        |ed, _| ed.open_prompt(PromptKind::Command, ":"),
    ),
    ("prompt-accept", "Accept the prompt's input.", |ed, _| {
        ed.answer(true)
    }),
    ("prompt-cancel", "Close the prompt.", |ed, _| {
        ed.answer(false)
    }),
    ("prompt-yes", "Answer yes.", |ed, _| ed.answer(true)),
    ("prompt-no", "Answer no.", |ed, _| ed.answer(false)),
    (
        "prompt-backspace",
        "Delete the character before the prompt cursor.",
        |ed, _| ed.prompt_edit(Prompt::backspace),
    ),
    (
        "prompt-delete",
        "Delete the character after the prompt cursor.",
        |ed, _| ed.prompt_edit(Prompt::delete),
    ),
    ("prompt-left", "Move the prompt cursor left.", |ed, _| {
        ed.prompt_edit(Prompt::left)
    }),
    ("prompt-right", "Move the prompt cursor right.", |ed, _| {
        ed.prompt_edit(Prompt::right)
    }),
    (
        "prompt-home",
        "Move the prompt cursor to the start.",
        |ed, _| ed.prompt_edit(Prompt::home),
    ),
    (
        "prompt-end",
        "Move the prompt cursor to the end.",
        |ed, _| ed.prompt_edit(Prompt::end),
    ),
    (
        "prompt-complete-next",
        "Complete the command line with the next suggestion.",
        |ed, _| ed.prompt_complete(true),
    ),
    (
        "prompt-complete-prev",
        "Complete the command line with the previous suggestion.",
        |ed, _| ed.prompt_complete(false),
    ),
];

/// `r` widened to whole lines (with terminators); if it already is, one
/// more line.
fn select_lines(text: &crate::Text, r: Range) -> Result<Range, crate::TextError> {
    let start = text.line_start(text.line_of_offset(r.start())?)?;
    // The start of the selection's last character (not the byte before
    // the end, which may be inside it).
    let last = if r.end() > r.start() {
        text.floor_char_boundary(r.end() - 1)
    } else {
        r.end()
    };
    let line_end = |line: usize| -> Result<usize, crate::TextError> {
        if line + 1 < text.line_count() {
            text.line_start(line + 1)
        } else {
            Ok(text.byte_len())
        }
    };
    let mut end = line_end(text.line_of_offset(last)?)?;
    if (start, end) == (r.start(), r.end()) && end < text.byte_len() {
        end = line_end(text.line_of_offset(end)?)?;
    }
    Ok(Range::new(start, end))
}

/// Where the line holding `pos` ends: the next line's start, or the
/// text's end.
fn line_end_at(text: &crate::Text, pos: usize) -> Result<usize, crate::TextError> {
    let line = text.line_of_offset(pos)?;
    if line + 1 < text.line_count() {
        text.line_start(line + 1)
    } else {
        Ok(text.byte_len())
    }
}

/// Whether `pos` starts a line.
fn at_line_start(text: &crate::Text, pos: usize) -> Result<bool, crate::TextError> {
    Ok(text.line_start(text.line_of_offset(pos)?)? == pos)
}

/// `X` (owner: `x` mirrored; Helix 25.07.1's `extend_line_above`): `r`'s
/// whole lines facing backward, `count - 1` more lines up; if it already
/// is whole lines, `count` more. In select mode the anchor stays and the
/// head goes up instead (to its line's start, then by lines).
fn select_lines_upward(
    text: &crate::Text,
    r: Range,
    count: usize,
    extend: bool,
) -> Result<Range, crate::TextError> {
    let count = count.max(1);
    if extend {
        // The head's cursor, on its own line (review of `c084354`: the
        // range's start was the anchor's line for a forward selection).
        let cursor = mode::cursor_grapheme(text, r)?;
        let grow = at_line_start(text, cursor)?;
        let line = text.line_of_offset(cursor)?;
        let up = if grow { count } else { count - 1 };
        let at = text.line_start(line.saturating_sub(up))?;
        if at == cursor {
            return Ok(r);
        }
        return mode::put_cursor(text, r, at);
    }
    // `r`'s lines, not grown (`select_lines` grows whole lines).
    let first = text.line_start(text.line_of_offset(r.start())?)?;
    let last = if r.end() > r.start() {
        text.floor_char_boundary(r.end() - 1)
    } else {
        r.end()
    };
    let end = line_end_at(text, last)?;
    let already = (first, end) == (r.start(), r.end()) && r.end() > r.start();
    let line = text.line_of_offset(first)?;
    let up = if already { count } else { count - 1 };
    Ok(Range::new(end, text.line_start(line.saturating_sub(up))?))
}

/// One `V` step (owner: lines like `w`): a range that ends just after a
/// line break with its head there, or that is whole lines, becomes the
/// whole next line; otherwise the cursor's grapheme through its line's
/// end (the break included). `None`: no line after (unchanged).
fn line_by_word_rule(text: &crate::Text, r: Range) -> Result<Option<Range>, crate::TextError> {
    let end = r.end();
    let after_break = end > r.start() && at_line_start(text, end)?;
    let cursor = mode::cursor_grapheme(text, r)?;
    let to = line_end_at(text, cursor)?;
    let fresh = Range::new(cursor, to);
    // A step already taken: wider than the cursor's grapheme (a cursor on
    // an empty line also ends just after a break).
    let wide = mode::next(text, r.start()) < end;
    let done = after_break && wide && (r.head() == end || at_line_start(text, r.start())?);
    if !done && fresh != r {
        // Through the end of the last, unterminated line already.
        if !after_break && r.head() == end && end == to {
            return Ok(None);
        }
        return Ok(Some(fresh));
    }
    if !after_break {
        return Ok(None);
    }
    let next = line_end_at(text, end)?;
    Ok((next > end).then(|| Range::new(end, next)))
}

/// `V`, `count` steps; in select mode the anchor stays and the head goes
/// to the step's end.
fn select_lines_by_word_rule(
    text: &crate::Text,
    r: Range,
    count: usize,
    extend: bool,
) -> Result<Range, crate::TextError> {
    let mut step = r;
    for _ in 0..count.max(1) {
        match line_by_word_rule(text, step)? {
            Some(next) => step = next,
            None => break,
        }
    }
    if step == r {
        return Ok(r);
    }
    if extend {
        let anchored = mode::put_cursor(text, r, mode::prev(text, step.end()))?;
        return Ok(anchored);
    }
    Ok(step)
}

/// Registers every built-in command.
pub(crate) fn register(ed: &mut Editor) {
    for &(name, doc, body) in COMMANDS
        .iter()
        .chain(MODAL)
        .chain(find::COMMANDS)
        .chain(goto::COMMANDS)
        .chain(edit::COMMANDS)
        .chain(selections::COMMANDS)
        .chain(windows::COMMANDS)
        .chain(objects::COMMANDS)
        .chain(surround::COMMANDS)
        .chain(super::labels::COMMANDS)
        .chain(super::comments::COMMANDS)
        .chain(super::display::COMMANDS)
        .chain(super::multibuffer::COMMANDS)
        .chain(super::compile::COMMANDS)
        .chain(super::filter::COMMANDS)
        .chain(super::lsp::DIAGNOSTIC_COMMANDS)
        .chain(super::picker::COMMANDS)
        .chain(super::surfaces::COMMANDS)
    {
        let run: Arc<CommandFn> = Arc::new(body);
        let registered = ed.commands.register(name, Owner::BUILTIN, doc, run);
        debug_assert!(registered.is_ok(), "built-in {name}: {registered:?}");
    }
    for name in MOTIONS {
        for (prefix, movement) in [("move", Movement::Move), ("extend", Movement::Extend)] {
            let full = format!("{prefix}-{name}");
            let doc = format!(
                "{prefix} each selection: {name} (count repeats; in normal and extend \
                 mode the cursor is a grapheme)."
            );
            let extend = movement == Movement::Extend;
            let run: Arc<CommandFn> = Arc::new(move |ed: &mut Editor, cx: &Context<'_>| {
                on_view(ed, cx, |ed, v| match motion_of(ed, v, name, cx.count()) {
                    Some(m) => ed.mode_motion(v, m, extend),
                    None => Effects::default(),
                })
            });
            let registered = ed.commands.register(&full, Owner::BUILTIN, &doc, run);
            debug_assert!(registered.is_ok(), "built-in {full}: {registered:?}");
        }
    }
}

/// Queues a plugin lifecycle request for the command's argument, or says
/// what argument it needs.
fn plugin_op(
    ed: &mut Editor,
    name: &str,
    what: &str,
    cx: &Context<'_>,
    op: impl FnOnce(&str) -> PluginOp,
) -> Effects {
    match cx.arg.map(str::trim).filter(|a| !a.is_empty()) {
        Some(arg) => {
            let by = ed.acting();
            ed.request(Request::Plugin { by, op: op(arg) });
            Effects::default()
        }
        None => ed.notify(format_args!("{name}: {what}")),
    }
}
