# Stage 11b parity table: Helix 25.07.1's default keymap

Status: **revised after the owner's review (2026-11-21)**. It sets 11b's
scope. Nothing is bound yet.

**The acceptance checklist is the per-key manifest, not this table.**
`docs/reference/helix-25.07.1/parity.tsv` has one line per concrete
binding, keyed by mode and key sequence. Aliases, inherited select
bindings, `space w`, `C-w` and sticky `Z` are all expanded: 322 normal,
322 select and 27 insert bindings, plus 45 approved Flash-only rows, one
owner exception deferred to 11c (`space x`) and 33 removed Flash
bindings. It holds each key's class, its target Flash command, Flash's
binding today, and the gate (11b-1 or 11b-2) after which the key must
be ready.
- **Source:** generated from the pinned file, which is committed for
  offline use (`keymap-default.rs.txt`, sha256 below), by `expand.py`
  and `classify.py` in the same directory.
- **The table test** (11b) parses the pinned file itself. It fails on a
  key missing from the manifest, a duplicate entry, a key that resolves
  to anything but its target, a deferred key that is bound, and an
  approved Flash-only key that is missing.
- **This document** is the readable summary. Where the two disagree, the
  manifest wins.

**Reference.** Helix tag `25.07.1`, commit
`a05c151bb6e8e9c65ec390b0ae2afe7a5efd619b`, file
`helix-term/src/keymap/default.rs` (410 lines, sha256
`6402b183bc77dac8aca6764e8485d56c1e380b74ac67463fcd1830c17dbda220`).
Every key in it has one row below. Keys that share a binding (`"h" |
"left"`) share a row.

**Classes** (PLAN 11b):
- **S (same):** the key ends 11b bound to Helix's behaviour. A key is
  marked same only with a behaviour test; a matching command name is not
  enough.
- **E (owner exception):** the owner's own rule, which wins over Helix.
- **D (deferred):** the missing feature is named, with the stage or
  decision that would add it.

**"Flash today"** says how far the key is from that end state. It is
not verification: a key is verified only by its behaviour test, named in
the stage report.
- ✓ already bound to the target command (not yet verified);
- ~ a command exists but differs (noted);
- ✗ to build in 11b;
- `→` the key moves to another command.

The scope calls marked (?) in the first draft are decided (owner,
2026-11-21; §6).

## 1. Normal mode

| Key | Helix command | Class | Flash today | Note |
|---|---|---|---|---|
| `h` `left` | move_char_left | S | ✓ | |
| `j` `down` | move_visual_line_down | S | ~ file lines | 11b: by visual rows (11a design) |
| `k` `up` | move_visual_line_up | S | ~ file lines | as `j` |
| `l` `right` | move_char_right | S | ✓ | |
| `t` | find_till_char | S | ✗ | |
| `f` | find_next_char | S | ✗ | |
| `T` | till_prev_char | S | ✗ | |
| `F` | find_prev_char | S | ✗ | |
| `r` | replace | S | ✗ | |
| `R` | replace_with_yanked | S | ✗ | needs registers |
| `A-.` | repeat_last_motion | S | ✗ | f/t/F/T and the word motions |
| `~` | switch_case | S | ✗ | |
| `` ` `` | switch_to_lowercase | S | ✗ | |
| ``A-` `` | switch_to_uppercase | S | ✗ | |
| `home` | goto_line_start | S | ✓ | |
| `end` | goto_line_end | S | ✓ | |
| `w` `b` `e` `W` `B` `E` | move_next_word_start … | S | ✓ (11a) | tests exist (11a) |
| `v` | select_mode | S | ✓ | |
| `G` | goto_line | S | ✗ | `5G` to line 5 |
| `:` | command_mode | S | ✓ | |
| `i` | insert_mode | S | ✓ | |
| `I` | insert_at_line_start | S | ~ check | Helix: the first non-blank |
| `a` | append_mode | S | ✓ | |
| `A` | insert_at_line_end | S | ✓ | |
| `o` `O` | open_below / open_above | S | ✓ | |
| `d` | delete_selection | S | ✓ | yanks to the register |
| `A-d` | delete_selection_noyank | S | ✗ | |
| `c` | change_selection | S | ✓ | |
| `A-c` | change_selection_noyank | S | ✗ | |
| `C` | copy_selection_on_next_line | S | ~ add-cursor-below | Helix copies the selection's columns |
| `A-C` | copy_selection_on_prev_line | S | ~ add-cursor-above | as `C` |
| `s` | select_regex | S | ✓ | |
| `A-s` | split_selection_on_newline | S | ✓ | |
| `A-minus` | merge_selections | S | ✗ | owner: in 11b |
| `A-_` | merge_consecutive_selections | S | ✗ | owner: in 11b |
| `S` | split_selection | S | ✓ | |
| `;` | collapse_selection | S | ✓ | |
| `A-;` | flip_selections | S | ✗ | |
| `A-o` `A-up` | expand_selection | D | ~ `A-up` adds a cursor | needs syntax-tree nodes on the main thread (Stage 9 parses on a worker); no stage yet |
| `A-i` `A-down` | shrink_selection | D | ~ `A-down` adds a cursor | as `A-o` |
| `A-I` `A-S-down` | select_all_children | D | ✗ | as `A-o` |
| `A-p` `A-left` | select_prev_sibling | D | ✗ | as `A-o` |
| `A-n` `A-right` | select_next_sibling | D | ✗ | as `A-o` |
| `A-e` | move_parent_node_end | D | ✗ | as `A-o` |
| `A-b` | move_parent_node_start | D | ✗ | as `A-o` |
| `A-a` | select_all_siblings | D | ✗ | as `A-o` |
| `%` | select_all | S | ✓ | |
| `x` | extend_line_below | S | ✓ | (10b #2) |
| `X` | extend_to_line_bounds | **E** | ✗ | owner: lines upward, `x` mirrored |
| `A-x` | shrink_to_line_bounds | S | ✗ | owner: in 11b |
| `m m` | match_brackets | S | ✗ | |
| `m s` / `m r` / `m d` | surround_add / replace / delete | S | ✗ | |
| `m a` / `m i` | select_textobject_around / inner | **E** | ✗ | owner: seek forward on the line (vim `vi"`); the objects are as Helix's |
| `[ d` `] d` | goto_prev/next_diag | S | ✗ | owner: in 11b (the diagnostics markers exist) |
| `[ D` `] D` | goto_first/last_diag | S | ✗ | owner: in 11b |
| `[ g` `] g` `[ G` `] G` | goto_prev/next/first/last_change | D | ✗ | needs version-control diff data; no stage |
| `[ f` `] f` | goto_prev/next_function | S, where the language's textobject query exists; else unbound for it | ✗ | owner: only where the textobject work supplies the query; run on the syntax worker |
| `[ t` `] t` | goto_prev/next_class | as `[ f` | ✗ | as `[ f` |
| `[ a` `] a` | goto_prev/next_parameter | as `[ f` | ✗ | as `[ f` |
| `[ c` `] c` | goto_prev/next_comment | as `[ f` | ✗ | as `[ f` |
| `[ e` `] e` | goto_prev/next_entry | D | ✗ | needs `entry` textobject queries Flash's grammars lack |
| `[ T` `] T` | goto_prev/next_test | D | ✗ | needs `test` textobject queries |
| `[ p` `] p` | goto_prev/next_paragraph | S | ✗ | the paragraph object is in 11b |
| `[ space` `] space` | add_newline_above / below | S | ✗ | small |
| `/` `?` | search / rsearch | S | ✓ | |
| `n` `N` | search_next / search_prev | S | ✓ | |
| `*` | search_selection_detect_word_boundaries | S | ~ search-selection | Helix adds `\b` at word edges |
| `A-*` | search_selection | S | `→` search-selection | Flash's `*` moves here |
| `u` `U` | undo / redo | S | ✓ | |
| `A-u` `A-U` | earlier / later | S | ✗ | owner: in 11b; history by time over the undo tree's `goto` (Stage 5) |
| `y` | yank | S | ✓ | the `"` register |
| `p` `P` | paste_after / paste_before | S | ✓ | |
| `Q` `q` | record_macro / replay_macro | S | ✗ | |
| `>` `<` | indent / unindent | S | ✗ | |
| `=` | format_selections | D | ✗ | LSP formatting is not sent (PLAN) |
| `J` | join_selections | S | ✗ | |
| `A-J` | join_selections_space | S | ✗ | |
| `K` `A-K` | keep / remove_selections | S | ✓ | |
| `,` | keep_primary_selection | S | ✓ | |
| `A-,` | remove_primary_selection | S | ✗ | owner: in 11b |
| `&` | align_selections | S | ✗ | |
| `_` | trim_selections | S | ✗ | |
| `(` `)` | rotate_selections_backward / forward | S | ✓ | |
| `A-(` `A-)` | rotate_selection_contents_* | S | ✗ | owner: in 11b |
| `A-:` | ensure_selections_forward | S | ✗ | owner: in 11b |
| `esc` | normal_mode | S | ~ collapse | Helix leaves the selection alone in normal mode |
| `C-b` `pageup` / `C-f` `pagedown` | page_up / page_down | S | ~ `pageup` / `pagedown` only | |
| `C-u` `C-d` | page_cursor_half_up / down | S | ✗ | |
| `C-c` | toggle_comments | S, with a recorded gap | `→` was copy | line-comment token only. Helix can choose block comments where a language has them; Flash reports a language without a line token instead of guessing (gap recorded, owner) |
| `C-i` `tab` | jump_forward | S | ✗ | the jumplist; `tab` because terminals send `C-i` as Tab |
| `C-o` | jump_backward | S | `→` was open | |
| `C-s` | save_selection | S | `→` was save | |
| `"` | select_register | S | ✗ | |
| `\|` `A-\|` `!` `A-!` `$` | shell_pipe … shell_keep_pipe | D | ✗ | 11c (the runner) |
| `C-z` | suspend | S | ✓ | |
| `C-a` `C-x` | increment / decrement | S | `C-x` `→` was cut | |

### 1.1 Goto (`g`)

| Key | Helix command | Class | Flash today | Note |
|---|---|---|---|---|
| `g g` | goto_file_start | S | ~ document start | Helix: a count is a line number; behaviour test `5 g g` |
| `g \|` | goto_column | S | ✗ | |
| `g e` | goto_last_line | S | ~ document end | Helix: the last line's start; behaviour test: the synthetic row after a final newline is skipped |
| `g f` | goto_file | S for local files; URLs deferred | ✗ | owner: local files in 11b. Helix also opens URLs, so local-file support alone is not full parity (gap recorded) |
| `g h` `g l` | goto_line_start / end | S | ✓ | |
| `g s` | goto_first_nonwhitespace | S | `→` (Flash `H`) | |
| `g d` | goto_definition | S | ✓ | |
| `g D` | goto_declaration | D | ✗ | LSP method not sent |
| `g y` | goto_type_definition | D | ✗ | LSP method not sent |
| `g r` | goto_reference | D | ✗ | 11c (references picker) |
| `g i` | goto_implementation | D | ✗ | LSP method not sent |
| `g t` `g c` `g b` | goto_window_top / center / bottom | S | ✗ | |
| `g a` | goto_last_accessed_file | D | ✗ | owner: a named follow-up after 11b (needs a buffer access order) |
| `g m` | goto_last_modified_file | D | ✗ | owner: the follow-up; needs modification history, not just the access order |
| `g n` `g p` | goto_next / previous_buffer | S | ~ next-view / previous-view | Helix cycles buffers in the view |
| `g k` `g j` | move_line_up / down | S | ~ row-up / row-down | 11b swaps: `g j`/`g k` by file lines (11a design) |
| `g .` | goto_last_modification | S | ✗ | from the history |
| `g w` | goto_word | S | ✗ | jump labels (also `ret`, an owner exception) |

### 1.2 Window (`C-w`, and `space w`, which is identical)

| Key | Helix command | Class | Flash today | Note |
|---|---|---|---|---|
| `C-w` `w` | rotate_view | S | `→` (Flash `space w`) | |
| `C-s` `s` | hsplit | S | `→` (Flash `space s`) | |
| `C-v` `v` | vsplit | S | `→` (Flash `space v`) | |
| `C-t` `t` | transpose_view | D | ✗ | owner: the follow-up |
| `f` `F` | goto_file_hsplit / vsplit | S for local files | ✗ | owner: in 11b, as `g f` |
| `C-q` `q` | wclose | S | `→` (Flash `space q`) | |
| `C-o` `o` | wonly | S | `→` (Flash `space o`) | |
| `C-h` `h` `left`, `C-j` `j` `down`, `C-k` `k` `up`, `C-l` `l` `right` | jump_view_left / down / up / right | S | ✗ | owner: in 11b; focus by tile geometry; every alias is a manifest line |
| `H` `J` `K` `L` | swap_view_* | D | ✗ | owner: the follow-up |
| `n s` `n C-s` / `n v` `n C-v` | hsplit_new / vsplit_new | S | ✗ | a scratch buffer in a split |

### 1.3 Space

| Key | Helix command | Class | Flash today | Note |
|---|---|---|---|---|
| `space f` `space F` | file_picker (in current directory) | D | ✗ | 11c |
| `space e` `space E` | file_explorer | D | ✗ | no file explorer in any stage |
| `space b` | buffer_picker | D | ✗ | 11c |
| `space j` | jumplist_picker | D | ✗ | 11c |
| `space s` `space S` | symbol / workspace_symbol_picker | D | `→` was split | 11c (LSP symbols) |
| `space d` `space D` | diagnostics pickers | D | ✗ | 11c |
| `space g` | changed_file_picker | D | ✗ | needs version-control data; no stage |
| `space a` | code_action | D | ✗ | LSP method not sent (PLAN) |
| `space '` | last_picker | D | ✗ | 11c |
| `space G …` (16 leaf bindings) | dap_* | D | ✗ | no debugger (DAP) in any stage |
| `space w …` | the window keys of §1.2 | as §1.2 | | |
| `space y` `space Y` | yank (main selection) to clipboard | S | ~ `y` already writes OSC 52 | |
| `space p` `space P` `space R` | paste from / replace with clipboard | D | ✗ | reading the system clipboard needs an external command: 11c's runner |
| `space /` | global_search | D | ✗ | 11c |
| `space k` | hover | S | ✓ | |
| `space r` | rename_symbol | D | ✗ | LSP method not sent (PLAN) |
| `space h` | select_references_to_symbol_under_cursor | D | ✗ | LSP method not sent (PLAN) |
| `space c` | toggle_comments | S, with the `C-c` gap | ✗ | as `C-c` |
| `space A-c` | toggle_line_comments | S | ✗ | the line-comment token is the whole of this command |
| `space C` | toggle_block_comments | D | ✗ | needs block-comment tokens per language; no stage |
| `space ?` | command_palette | D | ✗ | 11c |
| `space x` | (unbound in Helix) | **E** | ✗ | owner: shell runner, 11c |
| `space v` | (unbound in Helix) | **E** | `→` was vsplit | owner: substitute, choice A (§4) |

### 1.4 View (`z`, and sticky `Z`)

| Key | Helix command | Class | Flash today | Note |
|---|---|---|---|---|
| `z z` `z c` | align_view_center | S | ✗ | |
| `z t` `z b` `z m` | align_view_top / bottom / middle | S | ✗ | |
| `z k` `z up` / `z j` `z down` | scroll_up / down | S | ✗ | |
| `z C-b` `z pageup` / `z C-f` `z pagedown` | page_up / down | S | ✗ | |
| `z C-u` `z backspace` / `z C-d` `z space` | half pages | S | ✗ | |
| `z /` `z ?` `z n` `z N` | search keys | S | ✗ | as in normal mode |
| `Z …` (the same keys) | the same commands, sticky | S | ✗ | the mode stays until `esc` (a sticky key layer) |

## 2. Select mode (Flash's extend mode)

Helix's select mode is the normal keymap with these keys replaced. Every
normal row above applies to extend mode too, unless it is replaced here.

| Key | Helix command | Class | Flash today | Note |
|---|---|---|---|---|
| `h` `j` `k` `l` and arrows | extend_char_* / extend_visual_line_* | S | ~ `j`/`k` by file lines | as normal `j`/`k` |
| `w` `b` `e` `W` `B` `E` | extend_*_word_* | S | ✓ (11a) | |
| `A-e` `A-b` | extend_parent_node_end / start | D | ✗ | as `A-o` |
| `n` `N` | extend_search_next / prev | S | ✓ | |
| `t` `f` `T` `F` | extend_till_char … | S | ✗ | |
| `home` `end` | extend_to_line_start / end | S | ~ move-line-start | today they move |
| `esc` | exit_select_mode | S | ✓ | |
| `v` | normal_mode | S | ✓ | |
| `g g` `g \|` `g e` | extend_to_file_start / column / last_line | S | ~ | today they move |
| `g k` `g j` | extend_line_up / down | S | ✗ | |
| `g w` | extend_to_word | S | ✗ | |

## 3. Insert mode

| Key | Helix command | Class | Flash today | Note |
|---|---|---|---|---|
| `esc` | normal_mode | S | ✓ | |
| `C-c` | (unbound in Helix) | **E** | ✓ | owner: to normal mode (DECISIONS 060) |
| `C-s` | commit_undo_checkpoint | S | `→` was save | |
| `C-x` | completion | S | `→` was cut | Flash's `C-space` stays (§6) |
| `C-r` | insert_register | S | ✗ | |
| `C-w` `A-backspace` | delete_word_backward | S | `→` (`C-w` was close-view) | |
| `A-d` `A-del` | delete_word_forward | S | ✗ | |
| `C-u` `C-k` | kill_to_line_start / end | S | ✗ | |
| `C-h` `backspace` `S-backspace` | delete_char_backward | S | ~ `backspace` only | |
| `C-d` `del` | delete_char_forward | S | ~ `del` only | |
| `C-j` `ret` | insert_newline | S | ~ `ret` only | |
| `tab` | smart_tab | **E** (PLAN deviation) | ✓ insert-tab | PLAN 11b keeps Flash's insert `tab` (`insert-tab`, and `completion-accept` in the completion layer). Helix's smart_tab can advance a snippet tabstop or move to a parent syntax node's end; that is not matched (recorded deviation) |
| `S-tab` | insert_tab | S | ✗ | |
| `up` `down` | move_visual_line_up / down | S | ~ file lines | |
| `left` `right` | move_char_left / right | S | ✓ | |
| `pageup` `pagedown` | page_up / down | S | ✓ | |
| `home` | goto_line_start | S | ✓ | |
| `end` | goto_line_end_newline | S | ~ check | Helix: after the last char |

## 4. Owner exceptions (all of them)

| Key | Mode | Rule | Replaces |
|---|---|---|---|
| `m i` / `m a` + char | normal, extend | seek: the pair around the cursor, else the next pair after it on the line, never before | Helix: inside only |
| `C-c` | insert | to normal mode | Helix: unbound |
| `X` | normal, extend | the current line, each repeat adds the line above (`x` mirrored) | extend_to_line_bounds |
| `V` | normal, extend | first press: cursor to the end of the line, newline included; each further press selects the whole next line (moves, does not extend) | Helix: unbound |
| `ret` | normal | go-to-word labels (`g w`) | Helix: unbound |
| `space x` | normal | shell runner (11c) | Helix: unbound |
| `space v` | normal | substitute, choice A: prefill `s/` if more than one range or any range longer than one grapheme, else `%s/`; the prompt text at Enter decides | Helix: unbound |

The ambiguous `space v` case, as the owner asked: `x` on a blank line
selects one grapheme (the newline), so `space v` prefills `%s/`. That
case is in 11b's tests, with the prefill for one cursor, one longer
range, two cursors, and two one-grapheme cursors.

## 5. Shared work these rows need

- **Registers:** `"`, `R`, `C-r`, `A-d`, `A-c`, macros.
- **The jumplist:** `C-i`/`tab`, `C-o`, `C-s`, and later 11c's
  `space j`.
- **Comment tokens:** `[languages.<name>] comment-token` in the
  defaults for the bundled languages, for `C-c`, `space c` and
  `space A-c`.
- **Tree-sitter textobject queries** (function, class, parameter,
  comment) for `m a`/`m i` and `[ f`…`] c`. They run on the syntax
  worker like the highlight queries.
- **A sticky key layer** for `Z`.
- **Jump labels** for `g w` and `ret`.

## 6. Owner decisions (2026-11-21)

**Flash-only keys: the proposed list is accepted.**
- **Kept:**
  - `H` and `L` (DECISIONS 060) and the count digits;
  - `C-space` (insert completion, beside Helix's `C-x`);
  - insert mode's navigation and selection keys (`S-` and `C-S-`
    arrows, `C-left`/`C-right`, `C-home`/`C-end`);
  - the owner's additions `V`, `ret`, `space v`, `space x` and insert
    `C-c`.
- **Removed as default bindings:** `A-z` `A-y` `A-Z`, `C-q`, `C-v`,
  insert `C-f` and `C-o`, `C-pageup` `C-pagedown`, `A-up` `A-down` (in
  normal and insert), `space o` `space W` `space q` `space s`, and
  normal `C-left` `C-right` `C-home` `C-end`. Insert `C-z` too
  (owner, later on 2026-11-21: Helix binds nothing there).
  - Select mode's `space v` is `substitute`, as in normal mode (owner,
    later on 2026-11-21).
  - Only the bindings go. The commands stay, so a custom keymap can
    still bind them.
  - Normal-mode `C-f` is Helix's page down; only the old insert `C-f`
    binding goes.
- **Rebound:** insert `C-s`, `C-x` and `C-w` to Helix's insert meanings.

**Scope.**
- **In 11b:**
  - the selection extras (`A-minus`, `A-_`, `A-x`, `A-,`, `A-(`, `A-)`,
    `A-:`);
  - `A-u`/`A-U`;
  - the diagnostic jumps;
  - `g f`, `C-w f` and `C-w F` for local files;
  - directional window focus.
- **Syntax-object jumps** (`[ f` …): only where the textobject work
  already supplies the language's query, run on the syntax worker.
- **A named follow-up after 11b ("11b-follow-up"):** `g a`, `g m`
  (which needs modification history, not just an access order), window
  transpose and the swaps.
- **Recorded parity gaps:**
  - `g f` opens local files; Helix also opens URLs.
  - `C-c` and `space c` use the line-comment token; Helix can choose
    block comments.
  - Insert `tab` keeps Flash's `insert-tab` (the PLAN), not Helix's
    smart_tab.

**Comment token.** An optional `[languages.<name>] comment-token`, with
language-appropriate defaults for the bundled languages. A language
without one gets a status message, never a guessed delimiter.

## 7. Counts (from the manifest)

`parity.tsv` holds 671 Helix bindings, 45 Flash-only rows, `space x`
(an owner exception deferred to 11c, class D) and 33 removed Flash
bindings (class R):

| Class | Keys | Flash today | Gate |
|---|---|---|---|
| S (same) | 482 | 85 bound to the target (unverified), 43 bound to another command, 354 to build | 442 in 11b-1, 40 in 11b-2 |
| P (partial, the missing part named) | 18 | 2 bound to another command (`C-c`, `C-x` in normal mode), 16 to build | 14 in 11b-1, 4 in 11b-2 |
| E (exception or PLAN deviation) | 7 | 1 bound (`insert-tab`), 6 to build | 1 in 11b-1, 6 in 11b-2 |
| D (deferred) | 165 | 161 unbound; 4 bound today and to be removed (`A-up`, `A-down`, `space s` in normal and select) | - |
| F (Flash-only, kept or added) | 45 | 40 bound, 2 bound to another command (`space v` in both modes), 3 to build | 42 in 11b-1, 3 in 11b-2 |
| R (removed binding, command kept) | 33 | all bound today | unbound after 11b-1 |

**Partial rows (P, owner 2026-11-21).** Every key bound to `increment`
or `decrement` (integers only; Helix also does dates and times),
`goto_file`, `goto_file_hsplit`, `goto_file_vsplit` (local files only;
Helix also opens URLs) or `toggle_comments` (line comments only), in
normal and select mode, aliases (`space w f`, `space w F`, `space c`)
included. A P key counts as built only with a behaviour test of the part
that is built.

**Gates.** 11b-2 holds the text objects (`m a`, `m i`), `m m`,
surround, every `[`/`]` jump except `[ space`/`] space`, the jump labels
(`g w`, `ret`), the comment toggles, and `X`, `V`. Every other S, E, P,
F and R row is 11b-1's. `space v` (substitute, both modes) moved to
11b-1 (owner, 2026-11-21): it needs none of 11b-2's machinery, and its
old `vsplit` binding would otherwise stay for the whole gate.

Select mode repeats most normal keys (322 each), so the per-mode counts
are larger than the readable table's rows.
