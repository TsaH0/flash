# Stage 11b parity table: Helix 25.07.1's default keymap

Status: **draft for the owner's review** (PLAN 11b, first deliverable: it
sets 11b's scope). Nothing is bound yet.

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

**"Flash today"** says how far the key is from that end state:
- ✓ already bound to a command believed to match; 11b adds the
  behaviour test;
- ~ a command exists but differs (noted);
- ✗ to build in 11b;
- `→` the key moves to another command.

Items marked **(?)** are scope calls where PLAN 11b is silent. They carry
my recommendation and are the owner's to confirm (§6).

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
| `A-minus` | merge_selections | S **(?)** | ✗ | small |
| `A-_` | merge_consecutive_selections | S **(?)** | ✗ | small |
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
| `A-x` | shrink_to_line_bounds | S **(?)** | ✗ | small |
| `m m` | match_brackets | S | ✗ | |
| `m s` / `m r` / `m d` | surround_add / replace / delete | S | ✗ | |
| `m a` / `m i` | select_textobject_around / inner | **E** | ✗ | owner: seek forward on the line (vim `vi"`); the objects are as Helix's |
| `[ d` `] d` | goto_prev/next_diag | S **(?)** | ✗ | the diagnostics markers exist (Stage 10) |
| `[ D` `] D` | goto_first/last_diag | S **(?)** | ✗ | as above |
| `[ g` `] g` `[ G` `] G` | goto_prev/next/first/last_change | D | ✗ | needs version-control diff data; no stage |
| `[ f` `] f` | goto_prev/next_function | S **(?)** | ✗ | the same Tree-sitter textobject queries as `m a f` (worker query) |
| `[ t` `] t` | goto_prev/next_class | S **(?)** | ✗ | as `[ f` |
| `[ a` `] a` | goto_prev/next_parameter | S **(?)** | ✗ | as `[ f` |
| `[ c` `] c` | goto_prev/next_comment | S **(?)** | ✗ | as `[ f` |
| `[ e` `] e` | goto_prev/next_entry | D | ✗ | needs `entry` textobject queries Flash's grammars lack |
| `[ T` `] T` | goto_prev/next_test | D | ✗ | needs `test` textobject queries |
| `[ p` `] p` | goto_prev/next_paragraph | S | ✗ | the paragraph object is in 11b |
| `[ space` `] space` | add_newline_above / below | S | ✗ | small |
| `/` `?` | search / rsearch | S | ✓ | |
| `n` `N` | search_next / search_prev | S | ✓ | |
| `*` | search_selection_detect_word_boundaries | S | ~ search-selection | Helix adds `\b` at word edges |
| `A-*` | search_selection | S | `→` search-selection | Flash's `*` moves here |
| `u` `U` | undo / redo | S | ✓ | |
| `A-u` `A-U` | earlier / later | S **(?)** | ✗ | history by time; the undo tree has `goto` (Stage 5) |
| `y` | yank | S | ✓ | the `"` register |
| `p` `P` | paste_after / paste_before | S | ✓ | |
| `Q` `q` | record_macro / replay_macro | S | ✗ | |
| `>` `<` | indent / unindent | S | ✗ | |
| `=` | format_selections | D | ✗ | LSP formatting is not sent (PLAN) |
| `J` | join_selections | S | ✗ | |
| `A-J` | join_selections_space | S | ✗ | |
| `K` `A-K` | keep / remove_selections | S | ✓ | |
| `,` | keep_primary_selection | S | ✓ | |
| `A-,` | remove_primary_selection | S | ✗ | small |
| `&` | align_selections | S | ✗ | |
| `_` | trim_selections | S | ✗ | |
| `(` `)` | rotate_selections_backward / forward | S | ✓ | |
| `A-(` `A-)` | rotate_selection_contents_* | S **(?)** | ✗ | small |
| `A-:` | ensure_selections_forward | S **(?)** | ✗ | small |
| `esc` | normal_mode | S | ~ collapse | Helix leaves the selection alone in normal mode |
| `C-b` `pageup` / `C-f` `pagedown` | page_up / page_down | S | ~ `pageup` / `pagedown` only | |
| `C-u` `C-d` | page_cursor_half_up / down | S | ✗ | |
| `C-c` | toggle_comments | S | `→` was copy | needs each language's comment token (§5) |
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
| `g g` | goto_file_start | S | ✓ | with a count: line *n* |
| `g \|` | goto_column | S | ✗ | |
| `g e` | goto_last_line | S | ~ document end | Helix: the last line's start |
| `g f` | goto_file | S **(?)** | ✗ | open the path under the selection (the I/O request exists) |
| `g h` `g l` | goto_line_start / end | S | ✓ | |
| `g s` | goto_first_nonwhitespace | S | `→` (Flash `H`) | |
| `g d` | goto_definition | S | ✓ | |
| `g D` | goto_declaration | D | ✗ | LSP method not sent |
| `g y` | goto_type_definition | D | ✗ | LSP method not sent |
| `g r` | goto_reference | D | ✗ | 11c (references picker) |
| `g i` | goto_implementation | D | ✗ | LSP method not sent |
| `g t` `g c` `g b` | goto_window_top / center / bottom | S | ✗ | |
| `g a` | goto_last_accessed_file | S **(?)** | ✗ | needs a buffer access order |
| `g m` | goto_last_modified_file | S **(?)** | ✗ | as `g a` |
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
| `C-t` `t` | transpose_view | S **(?)** | ✗ | the tiling tree flips a split |
| `f` `F` | goto_file_hsplit / vsplit | S **(?)** | ✗ | with `g f` |
| `C-q` `q` | wclose | S | `→` (Flash `space q`) | |
| `C-o` `o` | wonly | S | `→` (Flash `space o`) | |
| `C-h` `h` `left` (and `j` `k` `l`) | jump_view_left … right | S **(?)** | ✗ | focus by tile geometry |
| `H` `J` `K` `L` | swap_view_* | S **(?)** | ✗ | |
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
| `space G …` (17 keys) | dap_* | D | ✗ | no debugger (DAP) in any stage |
| `space w …` | the window keys of §1.2 | as §1.2 | | |
| `space y` `space Y` | yank (main selection) to clipboard | S | ~ `y` already writes OSC 52 | |
| `space p` `space P` `space R` | paste from / replace with clipboard | D | ✗ | reading the system clipboard needs an external command: 11c's runner |
| `space /` | global_search | D | ✗ | 11c |
| `space k` | hover | S | ✓ | |
| `space r` | rename_symbol | D | ✗ | LSP method not sent (PLAN) |
| `space h` | select_references_to_symbol_under_cursor | D | ✗ | LSP method not sent (PLAN) |
| `space c` `space A-c` | toggle_comments / toggle_line_comments | S | ✗ | the comment token (§5) |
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
| `tab` | smart_tab | S | ~ insert-tab | Helix: indents, or moves past an auto-pair; the completion layer keeps `tab` |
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

## 6. Flash keys not in Helix, and the scope calls

**Flash-only keys.** Proposed actions; the owner decides.

| Key | Mode | Today | Proposal |
|---|---|---|---|
| `H` `L` | normal | first non-blank, last char (DECISIONS 060, owner) | keep: owner's, Helix leaves them free |
| digits | normal, extend | count | keep: Helix has counts too |
| `C-left` `C-right` `C-home` `C-end` | normal, insert | word, document | keep in insert (11a's insertion points); remove from normal |
| `S-` arrows and `C-S-` keys | insert | extend | keep (common editing keys; Helix leaves them free) |
| `C-space` | insert | complete | keep, beside Helix's `C-x` |
| `A-z` `A-y` `A-Z` | normal, insert | undo/redo (Stage 6) | remove: `u`/`U` |
| `C-q` | normal, extend, insert | quit | remove: the owner's rule is `:q` |
| `C-v` | normal, insert | paste | remove: `p`/`P` |
| `C-o` `C-w` `C-x` `C-s` | insert | open, close, cut, save | rebind to Helix's insert meanings where Helix has one (`C-s`, `C-x`, `C-w`), remove `C-o` |
| `C-f` | insert | search | remove |
| `C-pageup` `C-pagedown` | normal, insert | previous/next view | remove: `g p`/`g n` and `C-w w` |
| `A-up` `A-down` | normal, insert | add a cursor | remove: Helix's meaning is deferred, `C`/`A-C` add cursors |
| `space o` `space W` `space q` | normal, extend | only, previous tile, close | remove: they move to `C-w o`, `C-w w`, `C-w q` |

**Scope calls (?)**, in rows where PLAN 11b is silent. Recommended in
11b because each is small or reuses existing parts:
- `A-minus`, `A-_`, `A-x`, `A-,`, `A-(`, `A-)`, `A-:`;
- `A-u`/`A-U` (the history exists);
- `[ d` `] d` `[ D` `] D` (the diagnostics markers exist);
- `[ f` `] f` `[ t` `] t` `[ a` `] a` `[ c` `] c` (the same queries as
  the text objects);
- `g f` and `C-w f`/`F`;
- `g a`/`g m` (a buffer access order);
- the window extras `C-w t`, `h` `j` `k` `l` and `H` `J` `K` `L`.

The alternative for any of them is deferred, with the reason "not in
PLAN 11b".

## 7. Counts (computed from the tables above)

- **The pinned file:** 279 `=>` lines in the normal keymap (submode
  openers and every alias included), 29 in the select overrides and 21
  in insert mode.
- **This table:** 182 rows in §1–§3, one per key or alias group, plus
  one row pointing `space w` to §1.2.
  - **S:** 142, of which 40 are bound today (✓), 21 differ (~), 14 move
    to another command (`→`) and 67 are to build (✗).
  - **D:** 34.
  - **E:** 5 rows for keys Helix binds or leaves free in its own
    keymap. `V` and `ret` have no Helix row, and §4 lists all 7
    exceptions.

The table test (PLAN 11b) checks that every key in the pinned file
resolves to its row's command, or is unbound if deferred, and that no
key lacks a row.
