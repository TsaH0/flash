//! Helix selection-first modal editing plugin for Flash (WASM).
//!
//! Binds the complete Helix-inspired normal and select (extend) keymaps via Flash's
//! WASM host API. Unloading this plugin cleanly removes every binding so
//! another modal plugin (such as `neovim-mode`) can take its place.

use flash_wasm_sdk as d;

const CMD_ACTIVATE: u32 = 1;

/// Normal mode's motions and mode keys: each moves the selection.
const NORMAL_BINDS: &[(&str, &str)] = &[
    // Basic & word motions
    ("h", "move-left"),
    ("j", "move-visual-line-down"),
    ("k", "move-visual-line-up"),
    ("l", "move-right"),
    ("left", "move-left"),
    ("down", "move-visual-line-down"),
    ("up", "move-visual-line-up"),
    ("right", "move-right"),
    ("w", "move-next-word-start"),
    ("b", "move-prev-word-start"),
    ("e", "move-next-word-end"),
    ("W", "move-next-long-word-start"),
    ("B", "move-prev-long-word-start"),
    ("E", "move-next-long-word-end"),
    ("g h", "move-line-start"),
    ("g l", "move-line-last-char"),
    ("g g", "goto-file-start"),
    ("g e", "goto-last-line"),
    ("g j", "move-line-down"),
    ("g k", "move-line-up"),
    ("H", "move-line-first-nonblank"),
    ("L", "move-line-last-char"),
    ("home", "move-line-start"),
    ("end", "move-line-last-char"),
    // Mode entry
    ("v", "extend-mode"),
    ("esc", "filter-stop"),
    // Search
    ("n", "search-next"),
    ("N", "search-previous"),
    // Char find
    ("t", "find-till-char"),
    ("f", "find-next-char"),
    ("T", "till-prev-char"),
    ("F", "find-prev-char"),
    // Labeled char find, flash.nvim-style: the find, then a letter on each
    // further match on screen. On their own keys, because a label letter
    // takes the next key: on `f` itself, `f x w` or `f x g r` would jump
    // to a label instead of moving.
    ("A-t", "find-till-char-labeled"),
    ("A-f", "find-next-char-labeled"),
    ("A-T", "till-prev-char-labeled"),
    ("A-F", "find-prev-char-labeled"),
];

/// Keys that act the same in normal and select (extend) mode: everything
/// but the motions. Select mode keeps them all, as in Helix, so `v` never
/// strands the user without `:`, `u`, search or the edits. Bound in both
/// modes; the tables are disjoint (a key twice in a layer refuses it).
const SHARED_BINDS: &[(&str, &str)] = &[
    // Goto & paging
    ("g d", "goto-definition"),
    ("g r", "goto-references"),
    ("g w", "goto-word"),
    ("g a", "goto-last-accessed"),
    ("pageup", "page-up"),
    ("pagedown", "page-down"),
    ("C-u", "page-cursor-half-up"),
    ("C-d", "page-cursor-half-down"),
    // Selection & mode entry
    ("x", "select-line"),
    ("X", "select-line-upward"),
    ("V", "select-line-by-word-rule"),
    ("%", "select-all"),
    ("i", "insert-mode"),
    ("a", "append-mode"),
    ("I", "insert-at-line-start"),
    ("A", "append-line-end"),
    ("o", "open-below"),
    ("O", "open-above"),
    // Editing & registers
    ("d", "delete-selection"),
    ("c", "change-selection"),
    ("y", "copy"),
    ("p", "paste-after"),
    ("P", "paste-before"),
    ("R", "replace-with-yanked"),
    ("\"", "select-register"),
    ("u", "undo"),
    ("U", "redo"),
    (";", "collapse"),
    (",", "keep-primary"),
    ("C", "copy-selection-on-next-line"),
    ("A-C", "copy-selection-on-prev-line"),
    // Regex & search
    ("s", "select-regex"),
    ("S", "split-regex"),
    ("A-s", "split-lines"),
    ("K", "keep-matching"),
    ("A-K", "remove-matching"),
    ("/", "search"),
    ("?", "search-backward"),
    ("*", "search-selection-detect-word-boundaries"),
    ("space v", "substitute"),
    ("space k", "hover"),
    // Shell filters
    ("|", "shell-pipe"),
    ("A-|", "shell-pipe-to"),
    ("!", "shell-insert-output"),
    ("A-!", "shell-append-output"),
    ("$", "shell-keep-pipe"),
    // Selection rotation & command line
    ("(", "rotate-primary-backward"),
    (")", "rotate-primary-forward"),
    (":", "command-line"),
    // Counts
    ("1", "count 1"),
    ("2", "count 2"),
    ("3", "count 3"),
    ("4", "count 4"),
    ("5", "count 5"),
    ("6", "count 6"),
    ("7", "count 7"),
    ("8", "count 8"),
    ("9", "count 9"),
    ("0", "count 0"),
    // Jumps & misc
    ("C-s", "save-selection"),
    ("C-o", "jump-backward"),
    ("C-i", "jump-forward"),
    ("tab", "jump-forward"),
    ("C-z", "suspend"),
    ("C-x", "decrement"),
    ("C-a", "increment"),
    // Replace & repeat
    ("r", "replace-char"),
    ("A-.", "repeat-last-motion"),
    // Macros
    ("Q", "record-macro"),
    ("q", "replay-macro"),
    // Match / text objects / surround
    ("m i", "select-textobject-inner"),
    ("m a", "select-textobject-around"),
    ("m m", "match-brackets"),
    ("m s", "surround-add"),
    ("m r", "surround-replace"),
    ("m d", "surround-delete"),
    // Tree-sitter & diagnostic jumps
    ("] f", "goto-next-function"),
    ("[ f", "goto-prev-function"),
    ("] t", "goto-next-class"),
    ("[ t", "goto-prev-class"),
    ("] a", "goto-next-parameter"),
    ("[ a", "goto-prev-parameter"),
    ("] c", "goto-next-comment"),
    ("[ c", "goto-prev-comment"),
    ("] e", "goto-next-entry"),
    ("[ e", "goto-prev-entry"),
    ("] T", "goto-next-test"),
    ("[ T", "goto-prev-test"),
    ("] d", "goto-next-diag"),
    ("[ d", "goto-prev-diag"),
    ("] D", "goto-last-diag"),
    ("[ D", "goto-first-diag"),
    ("] p", "goto-next-paragraph"),
    ("[ p", "goto-prev-paragraph"),
    ("C-c", "toggle-comments"),
    ("space m", "toggle-comments"),
    ("space A-c", "toggle-line-comments"),
    // Indentation & join
    (">", "indent"),
    ("<", "unindent"),
    ("J", "join-selections"),
    // Windows / panes
    ("C-w v", "vsplit"),
    ("C-w s", "split"),
    ("C-w h", "jump-view-left"),
    ("C-w j", "jump-view-down"),
    ("C-w k", "jump-view-up"),
    ("C-w l", "jump-view-right"),
    ("C-w w", "next-tile"),
    ("C-w q", "close-view"),
    ("C-w o", "only"),
    // View scrolling
    ("z z", "align-view-center"),
    ("z t", "align-view-top"),
    ("z b", "align-view-bottom"),
    // Folds (ADR-021): the cursor line's innermost fold or folding range,
    // the selection's lines, or the whole buffer.
    ("z c", "fold-close"),
    ("z o", "fold-open"),
    ("z a", "fold-toggle"),
    ("z f", "fold-selection"),
    ("z C", "fold-close-all"),
    ("z O", "fold-open-all"),
    ("z A", "fold-toggle-all"),
];


/// Select (extend) mode's motions: each extends the selections.
const EXTEND_BINDS: &[(&str, &str)] = &[
    ("h", "extend-left"),
    ("j", "extend-visual-line-down"),
    ("k", "extend-visual-line-up"),
    ("l", "extend-right"),
    ("left", "extend-left"),
    ("down", "extend-visual-line-down"),
    ("up", "extend-visual-line-up"),
    ("right", "extend-right"),
    ("w", "extend-next-word-start"),
    ("b", "extend-prev-word-start"),
    ("e", "extend-next-word-end"),
    ("W", "extend-next-long-word-start"),
    ("B", "extend-prev-long-word-start"),
    ("E", "extend-next-long-word-end"),
    ("g h", "extend-line-start"),
    ("g l", "extend-line-last-char"),
    ("g g", "extend-to-file-start"),
    ("g e", "extend-to-last-line"),
    ("L", "extend-line-last-char"),
    ("home", "extend-line-start"),
    ("end", "extend-line-last-char"),
    ("v", "normal-mode"),
    ("esc", "normal-mode"),
    ("n", "extend-search-next"),
    ("N", "extend-search-previous"),
    // Char finds extend (without labels)
    ("t", "extend-till-char"),
    ("f", "extend-next-char"),
    ("T", "extend-till-prev-char"),
    ("F", "extend-prev-char"),
];

#[unsafe(no_mangle)]
pub extern "C" fn flash_init() -> i32 {
    d::register_command(
        "helix-mode",
        "Activate Helix selection-first modal editing",
        CMD_ACTIVATE,
    );
    for &(seq, cmd) in NORMAL_BINDS {
        d::bind_key("normal", seq, cmd);
    }
    for &(seq, cmd) in EXTEND_BINDS {
        d::bind_key("extend", seq, cmd);
    }
    for &(seq, cmd) in SHARED_BINDS {
        d::bind_key("normal", seq, cmd);
        d::bind_key("extend", seq, cmd);
    }
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn flash_on_command(cb_id: u32, _arg_ptr: i32, _arg_len: i32) -> i32 {
    if cb_id == CMD_ACTIVATE {
        d::set_mode("normal");
        d::set_message("Helix mode active (WASM)");
    }
    0
}
