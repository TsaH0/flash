; JSON highlights for Dragon.
;
; Precedence: when several patterns capture the same node, the LAST one in
; this file wins; an inner node's capture always wins over an outer one's.

(string) @string

; Object keys (after strings, so they win).
(pair
  key: (string) @string.special.key)

(escape_sequence) @escape
(number) @number
[
  (true)
  (false)
] @boolean
(null) @constant.builtin
(comment) @comment

[
  "["
  "]"
  "{"
  "}"
] @punctuation.bracket

[
  ","
  ":"
] @punctuation.delimiter
