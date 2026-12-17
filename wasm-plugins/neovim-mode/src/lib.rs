//! Neovim's modal editing: operators with motions and objects, visual
//! modes, registers, `.`, macros, multicursors and the `:` language.
//!
//! The tables below bind keys to commands. Most keys go to `engine`, which
//! reads the rest of a command itself (`nvim-key`, `nvim-next`); keys after
//! a prefix have commands of their own, so `which-key` can name them.

mod engine;
mod ex;
mod insert;
mod motion;
mod multi;
mod normal;
mod object;
mod ops;
mod pattern;
mod text;
mod visual;

use flash_wasm_sdk as d;

/// Normal mode's and visual mode's keys that the engine reads. Those that
/// need more keys (`d`, `f`) ask for them.
const NVIM_SHARED: &[(&str, &str)] = &[
    ("1", "count 1"),
    ("2", "count 2"),
    ("3", "count 3"),
    ("4", "count 4"),
    ("5", "count 5"),
    ("6", "count 6"),
    ("7", "count 7"),
    ("8", "count 8"),
    ("9", "count 9"),
    ("0", "nvim-zero"),
    ("\"", "select-register"),
    // Motions
    ("h", "nvim-key h"),
    ("j", "nvim-key j"),
    ("k", "nvim-key k"),
    ("l", "nvim-key l"),
    ("left", "nvim-key left"),
    ("down", "nvim-key down"),
    ("up", "nvim-key up"),
    ("right", "nvim-key right"),
    ("backspace", "nvim-key backspace"),
    ("ret", "nvim-jump"),
    ("w", "nvim-key w"),
    ("b", "nvim-key b"),
    ("e", "nvim-key e"),
    ("W", "nvim-key W"),
    ("B", "nvim-key B"),
    ("E", "nvim-key E"),
    ("S-right", "nvim-key S-right"),
    ("S-left", "nvim-key S-left"),
    ("^", "nvim-key ^"),
    ("$", "nvim-key $"),
    ("H", "nvim-key H"),
    ("L", "nvim-key L"),
    ("M", "nvim-key M"),
    ("home", "nvim-key home"),
    ("end", "nvim-key end"),
    ("_", "nvim-key _"),
    ("+", "nvim-key +"),
    ("minus", "nvim-explorer"),
    ("|", "nvim-key |"),
    ("G", "nvim-key G"),
    ("f", "nvim-key f"),
    ("F", "nvim-key F"),
    ("t", "nvim-key t"),
    ("T", "nvim-key T"),
    (";", "nvim-key ;"),
    (",", "nvim-key ,"),
    ("%", "nvim-key %"),
    ("(", "nvim-key ("),
    (")", "nvim-key )"),
    ("{", "nvim-key {"),
    ("}", "nvim-key }"),
    ("'", "nvim-key '"),
    ("`", "nvim-key `"),
    ("/", "nvim-key /"),
    ("?", "nvim-key ?"),
    ("n", "nvim-key n"),
    ("N", "nvim-key N"),
    ("*", "nvim-key *"),
    ("#", "nvim-key #"),
    ("C-d", "nvim-key C-d"),
    ("C-u", "nvim-key C-u"),
    ("C-f", "nvim-key C-f"),
    ("C-b", "nvim-key C-b"),
    ("pagedown", "nvim-key C-f"),
    ("pageup", "nvim-key C-b"),
    ("C-e", "nvim-key C-e"),
    ("C-y", "nvim-key C-y"),
    // Operators and commands
    ("d", "nvim-key d"),
    ("c", "nvim-key c"),
    ("y", "nvim-key y"),
    (">", "nvim-key >"),
    ("<", "nvim-key <"),
    ("=", "nvim-key ="),
    ("x", "nvim-key x"),
    ("del", "nvim-key del"),
    ("X", "nvim-key X"),
    ("D", "nvim-key D"),
    ("C", "nvim-key C"),
    ("Y", "nvim-key Y"),
    ("s", "nvim-key s"),
    ("i", "nvim-key i"),
    ("a", "nvim-key a"),
    ("I", "nvim-key I"),
    ("A", "nvim-key A"),
    ("o", "nvim-key o"),
    ("O", "nvim-key O"),
    ("R", "nvim-key R"),
    ("r", "nvim-key r"),
    ("p", "nvim-key p"),
    ("P", "nvim-key P"),
    ("J", "nvim-key J"),
    ("~", "nvim-key ~"),
    ("u", "nvim-key u"),
    ("U", "nvim-key U"),
    ("v", "nvim-key v"),
    ("V", "nvim-key V"),
    ("C-v", "nvim-key C-v"),
    ("C-q", "nvim-key C-v"),
    ("Q", "nvim-key Q"),
    ("C-a", "nvim-key C-a"),
    ("C-x", "nvim-key C-x"),
    (":", "nvim-key :"),
    ("esc", "nvim-key esc"),
    ("C-c", "nvim-key esc"),
    ("A-h", "nvim-move-left"),
    ("A-j", "nvim-move-down"),
    ("A-k", "nvim-move-up"),
    ("A-l", "nvim-move-right"),
    // `g`
    ("g g", "nvim-file-start"),
    ("g e", "nvim-prev-word-end"),
    ("g E", "nvim-prev-long-word-end"),
    ("g _", "nvim-last-nonblank"),
    ("g H", "nvim-column-1"),
    ("g 0", "nvim-column-1"),
    ("g j", "nvim-screen-line-down"),
    ("g k", "nvim-screen-line-up"),
    ("g o", "nvim-goto-byte"),
    ("g v", "nvim-reselect"),
    ("g n", "nvim-select-match"),
    ("g N", "nvim-select-prev-match"),
    ("g u", "nvim-lower"),
    ("g U", "nvim-upper"),
    ("g ~", "nvim-swap-case"),
    ("g ?", "nvim-rot13"),
    ("g c", "nvim-comment"),
    ("g q", "nvim-reflow"),
    ("g w", "nvim-reflow-stay"),
    ("g J", "nvim-join-as-is"),
    ("g *", "nvim-search-part"),
    ("g #", "nvim-search-part-back"),
    ("g '", "nvim-mark-line"),
    ("g `", "nvim-mark-place"),
    ("g C-a", "nvim-count-up"),
    ("g C-x", "nvim-count-down"),
    // `z`
    ("z z", "nvim-view-center"),
    ("z .", "nvim-view-center-start"),
    ("z t", "nvim-view-top"),
    ("z ret", "nvim-view-top-start"),
    ("z b", "nvim-view-bottom"),
    ("z minus", "nvim-view-bottom-start"),
    ("z q", "nvim-place-cursors"),
    // `[` and `]`
    ("[ (", "nvim-open-paren"),
    ("[ {", "nvim-open-brace"),
    ("] )", "nvim-close-paren"),
    ("] }", "nvim-close-brace"),
    ("[ h", "nvim-run git-hunk-prev"),
    ("] h", "nvim-run git-hunk-next"),
    ("[ t", "nvim-run todo-prev"),
    ("] t", "nvim-run todo-next"),
    ("[ q", "nvim-run previous-error"),
    ("] q", "nvim-run next-error"),
    ("[ d", "nvim-run goto-prev-diag"),
    ("] d", "nvim-run goto-next-diag"),
    ("[ D", "nvim-run goto-first-diag"),
    ("] D", "nvim-run goto-last-diag"),
    ("[ C", "nvim-prev-cursor"),
    ("] C", "nvim-next-cursor"),
    ("[ m", "nvim-run goto-prev-function"),
    ("] m", "nvim-run goto-next-function"),
    // The leader, in both modes
    ("space w", "save"),
    ("space v", "nvim-substitute"),
    ("space y", "nvim-yank-clipboard"),
    ("space p", "nvim-paste-clipboard"),
    ("space f w", "nvim-grep-word"),
    ("space g B", "nvim-run git-browse"),
    ("space g h", "nvim-run git-hunk-stage"),
    ("space g r", "nvim-run git-hunk-reset"),
    ("space c a", "nvim-missing code actions"),
    ("space c f", "nvim-run format"),
];

/// Normal mode's alone.
const NVIM_NORMAL: &[(&str, &str)] = &[
    ("S", "nvim-missing selecting by syntax tree (S)"),
    ("K", "hover"),
    (".", "nvim-key ."),
    ("m", "nvim-key m"),
    ("q", "nvim-key q"),
    ("@", "nvim-key @"),
    ("&", "nvim-key &"),
    ("Z Z", "nvim-save-quit"),
    ("Z Q", "nvim-quit-force"),
    ("C-r", "nvim-key C-r"),
    ("C-g", "nvim-key C-g"),
    ("C-o", "jump-backward"),
    ("C-i", "jump-forward"),
    ("tab", "jump-forward"),
    ("C-6", "nvim-last-buffer"),
    ("C-^", "nvim-last-buffer"),
    ("C-z", "suspend"),
    ("C-h", "jump-view-left"),
    ("C-j", "jump-view-down"),
    ("C-k", "jump-view-up"),
    ("C-l", "jump-view-right"),
    ("C-up", "nvim-missing resizing windows"),
    ("C-down", "nvim-missing resizing windows"),
    ("C-left", "nvim-missing resizing windows"),
    ("C-right", "nvim-missing resizing windows"),
    ("C-/", "nvim-run terminal-toggle"),
    ("C-_", "nvim-run terminal-toggle"),
    // `g`
    ("g I", "nvim-missing incoming calls"),
    ("g O", "nvim-missing outgoing calls"),
    ("g D", "nvim-missing going to a declaration"),
    ("g d", "goto-definition"),
    ("g r", "goto-references"),
    ("g i", "nvim-missing going to an implementation"),
    ("g y", "nvim-missing going to a type definition"),
    ("g f", "goto-file"),
    ("g F", "goto-file"),
    ("g x", "goto-file"),
    ("g a", "nvim-show-character"),
    ("g p", "nvim-paste-after-past"),
    ("g P", "nvim-paste-before-past"),
    ("g &", "nvim-repeat-substitute"),
    ("g ;", "nvim-last-change"),
    ("g ,", "nvim-last-change"),
    ("g t", "goto-next-buffer"),
    ("g T", "goto-previous-buffer"),
    ("g Q", "nvim-restore-cursors"),
    ("g C-g", "nvim-show-position"),
    // `[` and `]`
    ("[ b", "goto-previous-buffer"),
    ("] b", "goto-next-buffer"),
    ("[ [", "nvim-prev-same-word"),
    ("] ]", "nvim-next-same-word"),
    ("[ p", "nvim-paste-above-indented"),
    ("] p", "nvim-paste-below-indented"),
    ("[ P", "nvim-paste-above-indented"),
    ("] P", "nvim-paste-above-indented"),
    ("[ space", "add-newline-above"),
    ("] space", "add-newline-below"),
    // `C-w`
    ("C-w v", "vsplit"),
    ("C-w C-v", "vsplit"),
    ("C-w s", "split"),
    ("C-w C-s", "split"),
    ("C-w S", "split"),
    ("C-w n", "hsplit-new"),
    ("C-w h", "jump-view-left"),
    ("C-w j", "jump-view-down"),
    ("C-w k", "jump-view-up"),
    ("C-w l", "jump-view-right"),
    ("C-w C-h", "jump-view-left"),
    ("C-w C-j", "jump-view-down"),
    ("C-w C-k", "jump-view-up"),
    ("C-w C-l", "jump-view-right"),
    ("C-w left", "jump-view-left"),
    ("C-w down", "jump-view-down"),
    ("C-w up", "jump-view-up"),
    ("C-w right", "jump-view-right"),
    ("C-w w", "next-view"),
    ("C-w C-w", "next-view"),
    ("C-w W", "previous-view"),
    ("C-w p", "previous-view"),
    ("C-w q", "close-view"),
    ("C-w c", "close-view"),
    ("C-w o", "only"),
    ("C-w C-o", "only"),
    ("C-w f", "goto-file-hsplit"),
    ("C-w =", "nvim-missing resizing windows"),
    ("C-w +", "nvim-missing resizing windows"),
    ("C-w minus", "nvim-missing resizing windows"),
    ("C-w >", "nvim-missing resizing windows"),
    ("C-w <", "nvim-missing resizing windows"),
    // The leader
    ("space space", "picker-files"),
    ("space /", "picker-global-search"),
    ("space q", "quit"),
    ("space a", "nvim-select-all"),
    ("space Y", "nvim-yank-line-clipboard"),
    ("space P", "nvim-paste-clipboard-before"),
    ("space minus", "nvim-explorer"),
    ("space |", "vsplit"),
    ("space e", "nvim-explorer"),
    ("space E", "nvim-explorer"),
    ("space U", "nvim-missing the undo tree"),
    ("space j", "picker-jumps"),
    ("space d", "picker-workspace-diagnostics"),
    ("space b p", "nvim-missing pinning buffers"),
    ("space b o", "nvim-missing closing the other buffers"),
    ("space b b", "picker-buffers"),
    ("space b d", "close-buffer"),
    ("space m m", "nvim-marks"),
    ("space m c", "nvim-clear-cursors"),
    ("space s s", "picker-symbols"),
    ("space s r", "nvim-substitute"),
    ("space s w", "nvim-substitute-word"),
    ("space r n", "nvim-missing renaming a symbol"),
    ("space f f", "picker-files"),
    ("space f F", "picker-files"),
    ("space f g", "picker-global-search"),
    ("space f l", "nvim-key /"),
    ("space f b", "picker-buffers"),
    ("space f s", "picker-symbols"),
    ("space f S", "picker-workspace-symbols"),
    ("space f r", "picker-buffers"),
    ("space f h", "picker-commands"),
    ("space f k", "picker-commands"),
    ("space f c", "picker-commands"),
    ("space f d", "picker-workspace-diagnostics"),
    ("space f .", "nvim-missing resuming the last picker"),
    (
        "space f n",
        "nvim-missing a picker of the configuration's files",
    ),
    ("space f t", "nvim-run todo"),
    ("space g g", "nvim-run lazygit"),
    ("space g b", "nvim-run git-blame-line"),
    ("space g c", "nvim-run git"),
    ("space g s", "nvim-run git"),
    ("space g d", "nvim-run git"),
    ("space g p", "nvim-run git-hunk-preview"),
    ("space u b", "nvim-run git-blame-toggle"),
    ("space u d", "toggle-diagnostics"),
    ("space u f", "nvim-run format-toggle"),
    ("space u t", "nvim-missing sticky context"),
    ("space u h", "nvim-missing inlay hints"),
    ("space x x", "nvim-run trouble-diagnostics"),
    ("space x b", "nvim-run trouble-buffer"),
    ("space x s", "nvim-run trouble-symbols"),
    ("space x q", "nvim-run qf-panel"),
    ("space x t", "nvim-run trouble-todos"),
    ("space c c", "nvim-compile"),
    ("space c r", "recompile"),
    ("space c k", "compile-stop"),
    ("space c o", "nvim-run qf-panel"),
    (
        "space c d",
        "nvim-missing a float of the line's diagnostics",
    ),
    ("space c S", "nvim-missing signature help"),
    ("space c l", "nvim-missing code lenses"),
    ("space c p r", "nvim-run cp-run"),
    ("space c p v", "nvim-run cp-show"),
    ("space c p a", "nvim-run cp-add"),
    ("space c p s", "nvim-run cp-solutions"),
    ("space c p l", "nvim-run cp-language"),
    ("space c p o", "nvim-run cp-open"),
    ("space c p u", "nvim-run cp-url"),
    ("space c p n", "nvim-run cp-next"),
    ("space c p p", "nvim-run cp-prev"),
    ("space c p i", "nvim-run cp-receive"),
    ("space c p x", "nvim-run cp-receiver-stop"),
    ("space c p ?", "nvim-run cp-receiver-status"),
    ("space c p t", "nvim-run cp-prompt-run"),
    ("space c p e", "nvim-run cp-prompt-edit"),
    ("space c p d", "nvim-run cp-prompt-delete"),
];

/// Visual mode's alone.
const NVIM_EXTEND: &[(&str, &str)] = &[
    ("S", "nvim-key S"),
    ("K", "nvim-key K"),
    ("tab", "nvim-key l"),
];

/// Insert mode's, and replace mode's (`R`).
const NVIM_INSERT: &[(&str, &str)] = &[
    ("esc", "nvim-insert-end"),
    ("C-c", "nvim-insert-end"),
    ("C-[", "nvim-insert-end"),
    ("C-a", "move-line-start"),
    ("C-e", "goto-line-end-newline"),
    ("C-b", "move-left"),
    ("C-f", "move-right"),
    ("C-n", "move-visual-line-down"),
    ("C-p", "move-visual-line-up"),
    ("A-f", "move-word-right"),
    ("A-b", "move-word-left"),
    ("C-w", "delete-word-backward"),
    ("C-u", "nvim-insert-kill"),
    ("C-h", "delete-backward"),
    ("C-j", "insert-newline"),
    ("C-t", "indent"),
    ("C-d", "unindent"),
    ("C-r", "insert-register"),
    ("C-k", "nvim-missing signature help"),
    (
        "C-o",
        "nvim-missing one normal command from insert mode (C-o)",
    ),
];

/// The commands that are keys of the engine, by the names `which-key`
/// shows.
type Actions = &'static [(&'static str, &'static str, &'static str)];

const ACTIONS: Actions = &[
    (
        "nvim-file-start",
        "Go to the first line, or the counted one",
        "g g",
    ),
    ("nvim-prev-word-end", "Back to the end of a word", "g e"),
    (
        "nvim-prev-long-word-end",
        "Back to the end of a WORD",
        "g E",
    ),
    (
        "nvim-last-nonblank",
        "To the line's last character that is not blank",
        "g _",
    ),
    ("nvim-column-1", "To the line's first column", "0"),
    ("nvim-screen-line-down", "Down a line on screen", "g j"),
    ("nvim-screen-line-up", "Up a line on screen", "g k"),
    ("nvim-goto-byte", "To the counted byte", "g o"),
    ("nvim-reselect", "Select what was selected last", "g v"),
    (
        "nvim-select-match",
        "Select the next match of the search",
        "g n",
    ),
    (
        "nvim-select-prev-match",
        "Select the previous match of the search",
        "g N",
    ),
    ("nvim-lower", "Make {motion} lower case", "g u"),
    ("nvim-upper", "Make {motion} upper case", "g U"),
    ("nvim-swap-case", "Swap the case of {motion}", "g ~"),
    ("nvim-rot13", "Rot13 {motion}", "g ?"),
    (
        "nvim-comment",
        "Comment {motion} or take its comments away",
        "g c",
    ),
    ("nvim-reflow", "Wrap the lines of {motion}", "g q"),
    (
        "nvim-reflow-stay",
        "Wrap the lines of {motion}, the cursor staying",
        "g w",
    ),
    ("nvim-join-as-is", "Join lines without a space", "g J"),
    (
        "nvim-search-part",
        "Search on for the word here, in other words too",
        "g *",
    ),
    (
        "nvim-search-part-back",
        "Search back for the word here, in other words too",
        "g #",
    ),
    (
        "nvim-mark-line",
        "To a mark's line, off the jumplist",
        "g '",
    ),
    ("nvim-mark-place", "To a mark, off the jumplist", "g `"),
    (
        "nvim-count-up",
        "Number the cursors, or add ever more to each line",
        "g C-a",
    ),
    (
        "nvim-count-down",
        "Subtract ever more from each line",
        "g C-x",
    ),
    (
        "nvim-view-center",
        "Put this line in the middle of the view",
        "z z",
    ),
    (
        "nvim-view-center-start",
        "Put this line in the middle, the cursor at its start",
        "z .",
    ),
    (
        "nvim-view-top",
        "Put this line at the top of the view",
        "z t",
    ),
    (
        "nvim-view-top-start",
        "Put this line at the top, the cursor at its start",
        "z ret",
    ),
    (
        "nvim-view-bottom",
        "Put this line at the bottom of the view",
        "z b",
    ),
    (
        "nvim-view-bottom-start",
        "Put this line at the bottom, the cursor at its start",
        "z -",
    ),
    (
        "nvim-place-cursors",
        "Put a cursor wherever {motion} stops, or on every match (n)",
        "z q",
    ),
    ("nvim-open-paren", "Back to the ( around this", "[ ("),
    ("nvim-open-brace", "Back to the { around this", "[ {"),
    ("nvim-close-paren", "On to the ) around this", "] )"),
    ("nvim-close-brace", "On to the } around this", "] }"),
    ("nvim-prev-cursor", "To the previous multicursor", "[ C"),
    ("nvim-next-cursor", "To the next multicursor", "] C"),
    ("nvim-save-quit", "Save and quit", "Z Z"),
    ("nvim-quit-force", "Quit without saving", "Z Q"),
    ("nvim-show-character", "Show the character's number", "g a"),
    ("nvim-show-position", "Show where the cursor is", "C-g"),
    (
        "nvim-paste-after-past",
        "Paste after, the cursor past it",
        "g p",
    ),
    (
        "nvim-paste-before-past",
        "Paste before, the cursor past it",
        "g P",
    ),
    (
        "nvim-paste-above-indented",
        "Paste lines above, indented as this one",
        "[ p",
    ),
    (
        "nvim-paste-below-indented",
        "Paste lines below, indented as this one",
        "] p",
    ),
    (
        "nvim-repeat-substitute",
        "Repeat the last substitution on every line",
        "g &",
    ),
    ("nvim-last-change", "To the last change", "g ;"),
    (
        "nvim-restore-cursors",
        "Put the last multicursors back",
        "g Q",
    ),
    ("nvim-next-same-word", "To the next place of this word", "*"),
    (
        "nvim-prev-same-word",
        "To the previous place of this word",
        "#",
    ),
];

/// Commands that are more than keys: their names, docs and numbers.
type Others = &'static [(&'static str, &'static str, u32)];

const OTHERS: Others = &[
    (
        "neovim-mode",
        "Back to normal mode of the Neovim keymap",
        ACTIVATE,
    ),
    ("nvim-key", "A key of the Neovim keymap (the argument)", KEY),
    ("nvim-next", "The next key of a command being typed", NEXT),
    (
        "nvim-zero",
        "To the line's first column, or a count's digit",
        ZERO,
    ),
    ("nvim-each", "The next line of a :global or :normal", EACH),
    ("nvim-insert-end", "Leave insert mode", INSERT_END),
    (
        "nvim-run",
        "Run a command, saying so if its plugin is missing",
        RUN,
    ),
    (
        "nvim-missing",
        "Say that the editor cannot do this yet",
        MISSING,
    ),
    ("nvim-jump", "Jump to a word by its label", JUMP),
    ("nvim-explorer", "Browse files", EXPLORER),
    ("nvim-move-down", "Move the lines down", MOVE_DOWN),
    ("nvim-move-up", "Move the lines up", MOVE_UP),
    ("nvim-move-left", "Move the lines one level left", MOVE_LEFT),
    (
        "nvim-move-right",
        "Move the lines one level right",
        MOVE_RIGHT,
    ),
    (
        "nvim-substitute",
        "Start a substitution, of the selection or the file",
        SUBSTITUTE,
    ),
    (
        "nvim-substitute-word",
        "Start a substitution of the word here",
        SUBSTITUTE_WORD,
    ),
    (
        "nvim-yank-clipboard",
        "Yank {motion} to the clipboard",
        YANK,
    ),
    (
        "nvim-yank-line-clipboard",
        "Yank lines to the clipboard",
        YANK_LINE,
    ),
    ("nvim-paste-clipboard", "Paste the clipboard after", PASTE),
    (
        "nvim-paste-clipboard-before",
        "Paste the clipboard before",
        PASTE_BEFORE,
    ),
    (
        "nvim-grep-word",
        "Search the project for the word or the selection",
        GREP,
    ),
    ("nvim-select-all", "Select the whole file", SELECT_ALL),
    ("nvim-marks", "List the marks", MARKS),
    ("nvim-clear-cursors", "Leave one cursor", CLEAR_CURSORS),
    (
        "nvim-compile",
        "Ask for a command and compile with it",
        COMPILE,
    ),
    (
        "nvim-last-buffer",
        "Show the buffer shown before this one",
        LAST_BUFFER,
    ),
    (
        "nvim-insert-kill",
        "Delete what was typed on the line, or all before the cursor",
        KILL,
    ),
    (
        "nvim-pattern",
        "Take the pattern typed for a command",
        PATTERN,
    ),
];

const ACTIVATE: u32 = 1;
const KEY: u32 = 2;
const NEXT: u32 = 3;
const ZERO: u32 = 4;
const EACH: u32 = 5;
const INSERT_END: u32 = 6;
const RUN: u32 = 7;
const MISSING: u32 = 8;
const JUMP: u32 = 9;
const EXPLORER: u32 = 10;
const MOVE_DOWN: u32 = 11;
const MOVE_UP: u32 = 12;
const MOVE_LEFT: u32 = 13;
const MOVE_RIGHT: u32 = 14;
const SUBSTITUTE: u32 = 15;
const SUBSTITUTE_WORD: u32 = 16;
const YANK: u32 = 17;
const YANK_LINE: u32 = 18;
const PASTE: u32 = 19;
const PASTE_BEFORE: u32 = 20;
const GREP: u32 = 21;
const SELECT_ALL: u32 = 22;
const MARKS: u32 = 23;
const CLEAR_CURSORS: u32 = 24;
const COMPILE: u32 = 25;
const LAST_BUFFER: u32 = 26;
const PATTERN: u32 = 27;
const KILL: u32 = 28;
/// An [`ACTIONS`] row's number is its place after this.
const FIRST_ACTION: u32 = 100;

const EVENT_SELECTION: u32 = 1;
const EVENT_VIEW: u32 = 2;

/// `register_mode` flags: a selection is never empty.
const MIN_GRAPHEME: u32 = 2;

#[unsafe(no_mangle)]
pub extern "C" fn flash_init() -> i32 {
    for &(name, doc, id) in OTHERS {
        d::register_command(name, doc, id);
    }
    for (i, &(name, doc, _)) in ACTIONS.iter().enumerate() {
        d::register_command(name, doc, FIRST_ACTION + i as u32);
    }
    d::register_mode("visual-line", MIN_GRAPHEME, 0);
    d::register_mode("visual-block", MIN_GRAPHEME, 0);
    d::register_mode("replace", 1, 2);
    d::set_option_default("normal-selection", "cursor");
    // An insert session is one undo step however long it pauses.
    d::set_option_default("undo-group-pause-ms", "60000");
    for &(keys, command) in NVIM_SHARED {
        for mode in ["normal", "extend", "visual-line", "visual-block"] {
            d::bind_key(mode, keys, command);
        }
    }
    for &(keys, command) in NVIM_NORMAL {
        d::bind_key("normal", keys, command);
    }
    for &(keys, command) in NVIM_EXTEND {
        for mode in ["extend", "visual-line", "visual-block"] {
            d::bind_key(mode, keys, command);
        }
    }
    for &(keys, command) in NVIM_INSERT {
        d::bind_key("insert", keys, command);
        d::bind_key("replace", keys, command);
    }
    d::bind_key("normal", &ex::EACH_KEY.to_string(), "nvim-each");
    d::whole_keys();
    d::register_command_line();
    d::register_search_syntax();
    d::on_event("selection", EVENT_SELECTION);
    d::on_event("view-focus", EVENT_VIEW);
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn flash_on_command(id: u32, ptr: i32, len: i32) -> i32 {
    let arg = d::read_slice(ptr, len);
    if id >= FIRST_ACTION {
        if let Some(a) = ACTIONS.get((id - FIRST_ACTION) as usize) {
            engine::with(|st| engine::key(st, a.2));
        }
        return 0;
    }
    engine::with(|st| run(st, id, arg));
    0
}

fn run(st: &mut engine::St, id: u32, arg: &str) {
    use engine::say;
    let n = d::command_count();
    match id {
        ACTIVATE => {
            d::set_mode("normal");
            say("Neovim keymap");
        }
        KEY => engine::key(st, arg),
        NEXT => engine::next_key(st, arg),
        // A count goes on: `10j`.
        ZERO => match n {
            Some(_) => {
                d::run_command_with("count", "0", n, d::command_register());
            }
            None => engine::key(st, "0"),
        },
        EACH => ex::each(st),
        INSERT_END => insert::end(st),
        RUN => {
            if let Err(e) = ex::plugin(arg, "") {
                say(&e);
            }
        }
        MISSING => say(&format!("{arg}: not supported by Flash yet")),
        JUMP => {
            d::run_command(
                if d::get_mode() == "normal" {
                    "goto-word"
                } else {
                    "extend-to-word"
                },
                "",
            );
        }
        EXPLORER => {
            if let Err(e) = ex::plugin("explorer", "") {
                say(&e);
            }
        }
        MOVE_DOWN => visual::shift_lines(st, true),
        MOVE_UP => visual::shift_lines(st, false),
        MOVE_LEFT => visual::shift_side(st, false),
        MOVE_RIGHT => visual::shift_side(st, true),
        SUBSTITUTE => {
            let range = leave_visual(st).map_or("%", |_| "'<,'>");
            d::run_command("command-line", &format!("{range}s/\\v"));
        }
        SUBSTITUTE_WORD => {
            if let Some((s, e)) = ops::cursor_word(engine::primary()) {
                let word = pattern::escape(&text::slice(text::off(s), text::off(e)));
                d::run_command("command-line", &format!("%s/\\<{word}\\>/"));
            }
        }
        YANK | PASTE | PASTE_BEFORE => {
            let keys = match id {
                YANK => "y",
                PASTE => "p",
                _ => "P",
            };
            engine::key_with(st, keys, '+');
        }
        YANK_LINE => engine::key_with(st, "y y", '+'),
        GREP => {
            let text = match leave_visual(st) {
                Some(t) => Some(t),
                None => ops::cursor_word(engine::primary())
                    .map(|(s, e)| text::slice(text::off(s), text::off(e))),
            };
            d::run_command("picker-global-search", text.as_deref().unwrap_or("").trim());
        }
        SELECT_ALL => engine::select_all(st),
        MARKS => {
            ex::run(st, "marks");
        }
        CLEAR_CURSORS => multi::clear(st),
        COMPILE => {
            d::run_command("command-line", "make ");
        }
        LAST_BUFFER => engine::last_buffer(st),
        PATTERN => ops::answered(st, arg),
        KILL => insert::kill(st),
        _ => {}
    }
}

/// Ends visual mode; the text it had selected.
fn leave_visual(st: &mut engine::St) -> Option<String> {
    st.sync();
    let (regions, pairs, c, _) = visual::regions(st)?;
    let text = regions[c.primary].text();
    visual::leave(st, &pairs);
    Some(text)
}

#[unsafe(no_mangle)]
pub extern "C" fn flash_on_event(id: u32, _ptr: i32, _len: i32) -> i32 {
    match id {
        EVENT_SELECTION => engine::with(ops::selection_changed),
        EVENT_VIEW => engine::with(engine::St::shown),
        _ => {}
    }
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn flash_on_command_line(ptr: i32, len: i32) -> i32 {
    let line = d::read_slice(ptr, len);
    i32::from(engine::with(|st| ex::run(st, line)))
}

/// A typed search pattern as the editor's kind. The editor is not there
/// to ask: only the plugin's own state.
#[unsafe(no_mangle)]
pub extern "C" fn flash_search_pattern(ptr: i32, len: i32) -> i64 {
    let typed = d::read_slice(ptr, len);
    match engine::search_syntax(typed) {
        Some(re) => d::return_text(re),
        None => 0,
    }
}
