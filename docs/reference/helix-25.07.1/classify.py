#!/usr/bin/env python3
"""Joins keys.tsv (expand.py) with Stage 11b's classes and Flash's current
default keymap into parity.tsv, the per-key acceptance manifest:

mode  keys  helix-command  class  target  today  note

class: S (same: bound to Helix's behaviour by the end of 11b), E (owner
exception or a PLAN deviation), D (deferred: unbound in 11b, reason in note).
target: the Flash command the key must resolve to (S, E), "-" for D.
today: Flash's default binding now: "bound" (already to the target; not yet
verified by a behaviour test), "rebind" (bound to another command),
"build" (unbound), "remove" (a deferred key Flash binds today), "unbound".
Verification is not recorded here: a key counts as same only with a
behaviour test (PLAN 11b), named in the stage report.
Run: python3 -I classify.py > parity.tsv
"""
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
    **{c: "needs textobject queries Flash's grammars lack" for c in [
        "goto_prev_entry", "goto_next_entry", "goto_prev_test", "goto_next_test"]},
    **{c: LSP for c in [
        "format_selections", "goto_declaration", "goto_type_definition", "goto_implementation",
        "rename_symbol", "code_action", "select_references_to_symbol_under_cursor"]},
    **{c: "11c (the shell runner)" for c in [
        "shell_pipe", "shell_pipe_to", "shell_insert_output", "shell_append_output",
        "shell_keep_pipe"]},
    **{c: "11c (pickers)" for c in [
        "goto_reference", "file_picker", "file_picker_in_current_directory", "buffer_picker",
        "jumplist_picker", "symbol_picker", "workspace_symbol_picker", "diagnostics_picker",
        "workspace_diagnostics_picker", "last_picker", "global_search", "command_palette"]},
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

# Existing Flash commands whose behaviour is meant to match Helix's. Any
# other Helix command targets a new Flash command named after it.
EXISTING = {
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
    "goto_line_start": "move-line-start", "goto_line_end": "move-line-end",
    "extend_to_line_start": "extend-line-start", "extend_to_line_end": "extend-line-end",
    "goto_definition": "goto-definition", "hover": "hover", "suspend": "suspend",
    "vsplit": "vsplit", "hsplit": "split", "wclose": "close-view", "wonly": "only",
    "rotate_view": "next-tile", "normal_mode": "normal-mode", "exit_select_mode": "normal-mode",
    "insert_newline": "insert-newline", "delete_char_backward": "delete-backward",
    "delete_char_forward": "delete-forward", "completion": "complete",
    **{h: "move-" + h.replace("move_", "").replace("_", "-") for h in [
        "move_next_word_start", "move_prev_word_start", "move_next_word_end",
        "move_next_long_word_start", "move_prev_long_word_start", "move_next_long_word_end"]},
    **{h: h.replace("_", "-") for h in [
        "extend_next_word_start", "extend_prev_word_start", "extend_next_word_end",
        "extend_next_long_word_start", "extend_prev_long_word_start", "extend_next_long_word_end"]},
}

NOTES = {
    "goto_file": "local files only; Helix also opens URLs (gap recorded, owner 2026-11-21)",
    "goto_file_hsplit": "local files only (as g f)",
    "goto_file_vsplit": "local files only (as g f)",
    "toggle_comments": "line-comment token only: Helix can choose block comments where a language has them (gap recorded)",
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
    ("insert", "tab"): ("E", "insert-tab", "PLAN 11b: Flash keeps insert-tab (the completion layer keeps tab); smart_tab (snippet tabstops, parent node end) is not matched"),
}

# Flash-only bindings kept after 11b (owner 2026-11-21): mode, keys, command.
FLASH_ONLY = [
    ("normal", "H", "move-line-first-nonblank"), ("normal", "L", "move-line-last-char"),
    ("insert", "C-space", "complete"), ("insert", "C-c", "normal-mode"),
    ("normal", "V", "select-line-by-word-rule"), ("select", "V", "select-line-by-word-rule"),
    ("normal", "ret", "goto-word"), ("normal", "space v", "substitute"),
    ("normal", "space x", "run-shell (11c)"),
]

FLASH_MODE = {"normal": "normal", "select": "extend", "insert": "insert"}


def flash_bindings():
    keys = tomllib.loads(CONFIG.read_text())["keys"]
    return {m: {k: v for k, v in keys.get(FLASH_MODE[m], {}).items()} for m in FLASH_MODE}


def main():
    bound = flash_bindings()
    rows = [l.split("\t") for l in (HERE / "keys.tsv").read_text().splitlines()[1:]]
    out = ["# mode\tkeys\thelix-command\tclass\ttarget\ttoday\tnote"]
    for mode, keys, cmd, _sticky in rows:
        now = bound[mode].get(keys)
        if (mode, keys) in BY_KEY:
            cls, target, note = BY_KEY[(mode, keys)]
        elif cmd in DEFER or cmd.startswith("dap_"):
            cls, target = "D", "-"
            note = DEFER.get(cmd, "no debugger (DAP) in any stage")
        else:
            cls, target, note = "S", EXISTING.get(cmd, cmd.replace("_", "-")), NOTES.get(cmd, "")
        if cls == "D":
            today = "remove" if now else "unbound"
        else:
            today = "bound" if now == target else ("rebind" if now else "build")
        out.append("\t".join([mode, keys, cmd, cls, target, today, note]))
    out.append("# flash-only (kept or added; owner decisions)")
    for mode, keys, cmd in FLASH_ONLY:
        out.append("\t".join([mode, keys, "-", "F", cmd, "bound" if bound[mode].get(keys) == cmd else "build", ""]))
    print("\n".join(out))


main()
