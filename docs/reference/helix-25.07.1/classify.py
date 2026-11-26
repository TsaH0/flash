#!/usr/bin/env python3
"""Joins keys.tsv (expand.py) with Stage 11b's classes and Flash's current
default keymap into parity.tsv, the per-key acceptance manifest:

mode  keys  helix-command  class  target  today  gate  note

class: S (same: bound to Helix's behaviour by the end of 11b), E (owner
exception or a PLAN deviation), D (deferred: unbound in 11b, reason in note),
P (partial: built in part, the missing part named in note; owner
2026-11-21), F (Flash-only: kept or added by the owner), R (removed: a
Flash default binding today with no Helix row; unbound after 11b, its
command kept).
target: the Flash command the key must resolve to (S, E, P, F), "-" for
D, R.
today: Flash's default binding now: "bound" (already to the target; not yet
verified by a behaviour test), "rebind" (bound to another command),
"build" (unbound), "remove" (a D or R key Flash binds today), "unbound".
gate: the gate after which the key must resolve to its target or be
unbound: 11b-1 or 11b-2 (owner 2026-11-21: 11b is split), 11c-1 (the
shell runner, Stage 11c-1), "-" for D rows.
Verification is not recorded here: a key counts as same only with a
behaviour test (PLAN 11b), named in the stage report.
Empty fields are written "-" (owner 2026-11-21: git diff --check).
The script fails if a default binding in normal, extend or insert mode has
no row (the inventory check, one direction; the table test checks both).
Run: python3 -I classify.py > parity.tsv
"""
import sys
import tomllib
from pathlib import Path

HERE = Path(__file__).parent
CONFIG = HERE.parents[2] / "crates/flash-core/src/editor/default-config.toml"

# Deferred commands and why (owner decisions of 2026-11-21 included).
NODES = "syntax-tree nodes on the main thread (Stage 9 parses on a worker); no stage"
LSP = "LSP method not sent by the client (PLAN 11b)"
DEFER = {
    **{c: NODES for c in [
        "expand_selection", "shrink_selection", "select_all_children", "select_prev_sibling",
        "select_next_sibling", "move_parent_node_end", "move_parent_node_start",
        "select_all_siblings", "extend_parent_node_end", "extend_parent_node_start"]},
    **{c: "needs version-control diff data; no stage" for c in [
        "goto_prev_change", "goto_next_change", "goto_first_change", "goto_last_change",
        "changed_file_picker"]},
    **{c: LSP for c in [
        "format_selections", "goto_declaration", "goto_type_definition", "goto_implementation",
        "rename_symbol", "code_action", "select_references_to_symbol_under_cursor"]},
    **{c: "11c (pickers)" for c in [
        "goto_reference", "file_picker", "file_picker_in_current_directory",
        "symbol_picker", "workspace_symbol_picker", "global_search"]},
    **{c: "no file explorer in any stage" for c in [
        "file_explorer", "file_explorer_in_current_buffer_directory"]},
    **{c: "reading the system clipboard needs an external command: 11c's runner" for c in [
        "paste_clipboard_after", "paste_clipboard_before", "replace_selections_with_clipboard"]},
    "toggle_block_comments": "needs block-comment tokens per language; no stage",
    **{c: "owner 2026-11-21: a named follow-up after 11b (11b-follow-up)" for c in [
        "goto_last_accessed_file", "goto_last_modified_file", "transpose_view",
        "swap_view_left", "swap_view_right", "swap_view_up", "swap_view_down"]},
}
DEFER.update({c: "no debugger (DAP) in any stage" for c in []})

# Helix's pickers built in Stage 11c-2 (DECISIONS 103), Helix command ->
# Flash command; their keys are gated 11c-2.
PICKERS = {
    "buffer_picker": "picker-buffers", "jumplist_picker": "picker-jumps",
    "diagnostics_picker": "picker-diagnostics",
    "workspace_diagnostics_picker": "picker-workspace-diagnostics",
    "command_palette": "picker-commands", "last_picker": "picker-last",
}
# Helix's query can name a column (`%path foo`); Flash matches the label
# only (DECISIONS 103 decision 3).
COLUMNS = "Helix's %column filters are deferred (DECISIONS 103)"

# Existing Flash commands whose behaviour is meant to match Helix's. Any
# other Helix command targets a new Flash command named after it.
EXISTING = {
    **PICKERS,
    "move_char_left": "move-left", "move_char_right": "move-right",
    "extend_char_left": "extend-left", "extend_char_right": "extend-right",
    "select_mode": "extend-mode", "command_mode": "command-line",
    "insert_mode": "insert-mode", "append_mode": "append-mode",
    "insert_at_line_end": "append-line-end", "open_below": "open-below", "open_above": "open-above",
    "delete_selection": "delete-selection", "change_selection": "change-selection",
    "select_regex": "select-regex", "split_selection_on_newline": "split-lines",
    "split_selection": "split-regex", "collapse_selection": "collapse", "select_all": "select-all",
    "extend_line_below": "select-line", "search": "search", "rsearch": "search-backward",
    "search_next": "search-next", "search_prev": "search-previous",
    "extend_search_next": "extend-search-next", "extend_search_prev": "extend-search-previous",
    "search_selection": "search-selection", "undo": "undo", "redo": "redo", "yank": "copy",
    "paste_after": "paste-after", "paste_before": "paste-before",
    "keep_selections": "keep-matching", "remove_selections": "remove-matching",
    "keep_primary_selection": "keep-primary",
    "rotate_selections_backward": "rotate-primary-backward",
    "rotate_selections_forward": "rotate-primary-forward",
    "goto_line_start": "move-line-start",
    # Helix's line end is the last char, as Flash's `L` (11b-1 T3); Flash's
    # `move-line-end` (after it) stays for insert mode's keep-list keys.
    "goto_line_end": "move-line-last-char",
    "extend_to_line_start": "extend-line-start", "extend_to_line_end": "extend-line-last-char",
    "goto_definition": "goto-definition", "hover": "hover", "suspend": "suspend",
    "vsplit": "vsplit", "hsplit": "split", "wclose": "close-view", "wonly": "only",
    "rotate_view": "next-tile", "normal_mode": "normal-mode", "exit_select_mode": "normal-mode",
    "insert_newline": "insert-newline", "delete_char_backward": "delete-backward",
    "delete_char_forward": "delete-forward", "completion": "complete",
    # Flash's `replace` is the regex replace in the selections (`:replace
    # /a/b/`); Helix's `replace` (`r`) is `replace-char` here (11b-1 T1).
    "replace": "replace-char",
    **{h: "move-" + h.replace("move_", "").replace("_", "-") for h in [
        "move_next_word_start", "move_prev_word_start", "move_next_word_end",
        "move_next_long_word_start", "move_prev_long_word_start", "move_next_long_word_end"]},
    **{h: h.replace("_", "-") for h in [
        "extend_next_word_start", "extend_prev_word_start", "extend_next_word_end",
        "extend_next_long_word_start", "extend_prev_long_word_start", "extend_next_long_word_end"]},
}

# Helix's selection filters, built in Stage 11c-1 (DECISIONS 095).
SHELL_FILTERS = ["shell_pipe", "shell_pipe_to", "shell_insert_output", "shell_append_output",
                 "shell_keep_pipe"]

# Partial parity (class P, owner 2026-11-21): built in part; every key
# bound to these commands, aliases included, takes the class.
PARTIAL = {
    "increment": "integers only; Helix also increments dates and times",
    "decrement": "integers only; Helix also decrements dates and times",
    "goto_file": "local files only; Helix also opens URLs",
    "goto_file_hsplit": "local files only; Helix also opens URLs",
    "goto_file_vsplit": "local files only; Helix also opens URLs",
    "toggle_comments": "line comments only; Helix can choose block comments where a language has them",
    # Owner 2026-11-21 (11b-2 plan, decision 1).
    "match_brackets": "plain-text matching; Helix uses the syntax tree where it has one, so brackets inside strings and comments count here",
    # Stage 11c-1 (DECISIONS 092 decision 3, 095): Helix substitutes
    # stderr when it is non-empty.
    **{c: "stdout only; a non-zero exit fails (DECISIONS 092)" for c in SHELL_FILTERS},
    **{c: COLUMNS for c in [
        "buffer_picker", "jumplist_picker", "diagnostics_picker", "command_palette"]},
    "workspace_diagnostics_picker": "open documents only: Flash keeps no diagnostics for files "
        "that are not open (DECISIONS 103); " + COLUMNS,
}

NOTES = {
    "goto_file_start": "a count is a line number: 5 g g (behaviour test)",
    "goto_last_line": "the synthetic row after a final newline is skipped (behaviour test)",
}

# Keys whose class is set by key, not command: (mode, keys) -> (class, target, note).
BY_KEY = {
    ("normal", "X"): ("E", "select-line-upward", "owner: lines upward, x mirrored"),
    ("select", "X"): ("E", "select-line-upward", "owner: lines upward, x mirrored"),
    ("normal", "m a"): ("E", "select-textobject-around", "owner: seek forward on the line"),
    ("normal", "m i"): ("E", "select-textobject-inner", "owner: seek forward on the line"),
    ("select", "m a"): ("E", "select-textobject-around", "owner: seek forward on the line"),
    ("select", "m i"): ("E", "select-textobject-inner", "owner: seek forward on the line"),
    # Stage 11c-1 (DECISIONS 092 decision 8, 095).
    ("normal", "esc"): ("P", "filter-stop", "stops a running filter first, else `normal-mode` (DECISIONS 092)"),
    ("insert", "tab"): ("E", "insert-tab", "PLAN 11b: Flash keeps insert-tab (the completion layer keeps tab); smart_tab (snippet tabstops, parent node end) is not matched"),
}

# Flash-only bindings kept after 11b (owner 2026-11-21): mode, keys, command.
FLASH_ONLY = [
    ("normal", "H", "move-line-first-nonblank"), ("normal", "L", "move-line-last-char"),
    *[(m, d, f"count {d}") for m in ("normal", "select") for d in "1234567890"],
    ("insert", "C-space", "complete"), ("insert", "C-c", "normal-mode"),
    # Insert navigation and selection keys (owner 2026-11-21, keep list).
    ("insert", "C-left", "move-word-left"), ("insert", "C-right", "move-word-right"),
    ("insert", "S-left", "extend-left"), ("insert", "S-right", "extend-right"),
    ("insert", "S-up", "extend-up"), ("insert", "S-down", "extend-down"),
    ("insert", "C-S-left", "extend-word-left"), ("insert", "C-S-right", "extend-word-right"),
    ("insert", "S-home", "extend-line-start"), ("insert", "S-end", "extend-line-end"),
    ("insert", "C-home", "move-document-start"), ("insert", "C-end", "move-document-end"),
    ("insert", "C-S-home", "extend-document-start"), ("insert", "C-S-end", "extend-document-end"),
    ("insert", "S-pageup", "extend-page-up"), ("insert", "S-pagedown", "extend-page-down"),
    # Owner exceptions.
    ("normal", "V", "select-line-by-word-rule"), ("select", "V", "select-line-by-word-rule"),
    ("normal", "ret", "goto-word"), ("normal", "space v", "substitute"),
    ("select", "space v", "substitute"),  # owner 2026-11-21: as normal mode
    # Owner exception: the shell runner, like Emacs's M-x compile (PLAN
    # 11c), built in 11c-1 (DECISIONS 093).
    ("normal", "space x", "compile"),
    # The next and previous error of the last compile, from any pane
    # (DECISIONS 092 decision 1, 094; free in Helix 25.07.1).
    ("normal", "] q", "next-error"), ("normal", "[ q", "previous-error"),
    ("select", "] q", "next-error"), ("select", "[ q", "previous-error"),
]

# Flash default bindings that go (owner 2026-11-21; insert C-z decided the
# same day). Only the binding goes; the command stays. (mode, keys): note.
REMOVED_NOTE = "owner 2026-11-21: binding removed, command kept"
PREFIX_NOTE = "becomes Helix's window prefix; command kept"
REMOVED = {
    **{("normal", k): REMOVED_NOTE for k in [
        "C-left", "C-right", "C-home", "C-end", "space o", "space W", "space q",
        "A-z", "A-y", "A-Z", "C-q", "C-v", "C-pageup", "C-pagedown"]},
    ("normal", "C-w"): PREFIX_NOTE, ("normal", "space w"): PREFIX_NOTE,
    ("select", "space w"): PREFIX_NOTE,
    **{("select", k): REMOVED_NOTE for k in ["space o", "space W", "space q", "C-q"]},
    **{("insert", k): REMOVED_NOTE for k in [
        "C-f", "A-up", "A-down", "A-z", "A-y", "A-Z", "C-o", "C-q", "C-v",
        "C-pageup", "C-pagedown"]},
    ("insert", "C-z"): "owner 2026-11-21: binding removed (Helix has none in insert), command kept",
}

# Helix commands built in the second gate (owner 2026-11-21, design §6/§8):
# text objects, surround, m m, the [ ] jumps, jump labels, comments.
GATE2 = {
    "goto_word", "extend_to_word", "match_brackets", "surround_add", "surround_replace",
    "surround_delete", "select_textobject_around", "select_textobject_inner",
    "toggle_comments", "toggle_line_comments",
    *[f"goto_{d}_{o}" for d in ("prev", "next")
      for o in ("diag", "function", "class", "parameter", "comment", "paragraph",
                # Owner 2026-11-21 (11b-2 plan, decision 2): the ported
                # queries have entry and test captures.
                "entry", "test")],
    "goto_first_diag", "goto_last_diag",
}
# `space v` (substitute) moved to 11b-1 (owner 2026-11-21): it needs none
# of 11b-2's machinery, and its old vsplit binding would linger otherwise.
GATE2_KEYS = {("normal", "X"), ("select", "X"), ("normal", "V"), ("select", "V"),
              ("normal", "ret")}
# Keys built in Stage 11c-1 (the runner).
GATE_11C1_KEYS = {("normal", "space x"), ("normal", "] q"), ("normal", "[ q"),
                  ("select", "] q"), ("select", "[ q"), ("normal", "esc")}

FLASH_MODE = {"normal": "normal", "select": "extend", "insert": "insert"}


def flash_bindings():
    """The default config's command bindings by mode, and its sticky
    prefix declarations (`Z = { sticky = true }`), which bind no command."""
    keys = tomllib.loads(CONFIG.read_text())["keys"]
    bound, sticky = {}, set()
    for m in FLASH_MODE:
        bound[m] = {}
        for k, v in keys.get(FLASH_MODE[m], {}).items():
            if isinstance(v, dict) and v.get("sticky") is True:
                sticky.add((m, k))
            else:
                bound[m][k] = v
    return bound, sticky


def gate(mode, keys, cmd, cls):
    if cls == "D":
        return "-"
    if (mode, keys) in GATE_11C1_KEYS or cmd in SHELL_FILTERS:
        return "11c-1"
    if cmd in PICKERS:
        return "11c-2"
    return "11b-2" if cmd in GATE2 or (mode, keys) in GATE2_KEYS else "11b-1"


def main():
    bound, sticky = flash_bindings()
    rows = [l.split("\t") for l in (HERE / "keys.tsv").read_text().splitlines()[1:]]
    # A sticky declaration must be a prefix Helix makes sticky too: some
    # row under it carries keys.tsv's sticky mark.
    helix_sticky = {(m, k) for m, k, _c, st in rows if st == "sticky"}
    lone = sorted(
        (m, p) for m, p in sticky
        if not any(m == hm and hk.startswith(p + " ") for hm, hk in helix_sticky)
    )
    if lone:
        sys.exit(f"sticky prefixes Helix does not make sticky: {lone}")
    out = ["# mode\tkeys\thelix-command\tclass\ttarget\ttoday\tgate\tnote"]
    seen = set()

    def emit(mode, keys, cmd, cls, target, today, note):
        assert (mode, keys) not in seen, (mode, keys)
        seen.add((mode, keys))
        out.append("\t".join([mode, keys, cmd, cls, target, today,
                              gate(mode, keys, cmd, cls), note or "-"]))

    for mode, keys, cmd, _sticky in rows:
        now = bound[mode].get(keys)
        if (mode, keys) in BY_KEY:
            cls, target, note = BY_KEY[(mode, keys)]
        elif cmd in PARTIAL:
            cls, target, note = "P", EXISTING.get(cmd, cmd.replace("_", "-")), PARTIAL[cmd]
        elif cmd in DEFER or cmd.startswith("dap_"):
            cls, target = "D", "-"
            note = DEFER.get(cmd, "no debugger (DAP) in any stage")
        else:
            cls, target, note = "S", EXISTING.get(cmd, cmd.replace("_", "-")), NOTES.get(cmd, "")
        if cls == "D":
            today = "remove" if now else "unbound"
        else:
            today = "bound" if now == target else ("rebind" if now else "build")
        emit(mode, keys, cmd, cls, target, today, note)
    out.append("# flash-only (kept or added; owner decisions)")
    for mode, keys, cmd in FLASH_ONLY:
        now = bound[mode].get(keys)
        emit(mode, keys, "-", "F", cmd, "bound" if now == cmd else ("rebind" if now else "build"), "")
    out.append("# removed (Flash default bindings today with no Helix row)")
    for (mode, keys), note in REMOVED.items():
        emit(mode, keys, "-", "R", "-", "remove" if bound[mode].get(keys) else "unbound", note)
    missing = [(m, k) for m in bound for k in bound[m] if (m, k) not in seen]
    if missing:
        sys.exit(f"default bindings without a manifest row: {missing}")
    print("\n".join(out))


main()
