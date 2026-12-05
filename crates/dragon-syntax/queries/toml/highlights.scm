; TOML highlights for Dragon.
;
; Precedence: when several patterns capture the same node, the LAST one in
; this file wins; an inner node's capture always wins over an outer one's.

; Keys

(bare_key) @property
(quoted_key) @string.special.key

; Table headers: `[package]`, `[[bin]]`, `[a."b".c]`.
(table
  (bare_key) @type)
(table
  (dotted_key
    (bare_key) @type))
(table
  (quoted_key) @type)
(table
  (dotted_key
    (quoted_key) @type))
(table_array_element
  (bare_key) @type)
(table_array_element
  (dotted_key
    (bare_key) @type))
(table_array_element
  (quoted_key) @type)
(table_array_element
  (dotted_key
    (quoted_key) @type))

; Literals

(string) @string
(escape_sequence) @escape
(boolean) @boolean
[
  (integer)
  (float)
] @number
[
  (offset_date_time)
  (local_date_time)
  (local_date)
  (local_time)
] @string.special

(comment) @comment

; Punctuation

[
  "."
  ","
] @punctuation.delimiter

"=" @operator

[
  "["
  "]"
  "[["
  "]]"
  "{"
  "}"
] @punctuation.bracket
