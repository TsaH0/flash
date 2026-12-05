; Bash highlights for Dragon.
;
; Precedence: when several patterns capture the same node, the LAST one in
; this file wins; an inner node's capture always wins over an outer one's.
; So general rules come first and specific ones after them.

; Strings and the code inside them

[
  (string)
  (raw_string)
  (ansi_c_string)
  (translated_string)
  (heredoc_body)
] @string
[
  (heredoc_start)
  (heredoc_end)
] @label
(regex) @string.special

; `$(...)`, `${...}`, `<(...)`: code (or a name) inside a string.
[
  (command_substitution)
  (process_substitution)
  (expansion)
  (arithmetic_expansion)
] @embedded

; Commands

(command_name) @function
(function_definition
  name: (word) @function)

; Flags: `-r`, `--force`.
((command
  argument: (word) @constant)
  (#match? @constant "^-"))

; Variables

(variable_name) @property
(special_variable_name) @variable.builtin
(simple_expansion
  "$" @property)
(expansion
  "${" @punctuation.special
  "}" @punctuation.special)
(command_substitution
  [
    "$("
    ")"
  ] @punctuation.special)

; Literals

(number) @number
(file_descriptor) @number
(comment) @comment

; Operators

[
  "!"
  "&&"
  "||"
  "|"
  "|&"
  ";;"
  ">"
  ">>"
  ">&"
  "&>"
  "&>>"
  "<"
  "<<"
  "<<<"
  "<&"
  "="
  "=="
  "!="
  "=~"
  "+="
] @operator

(test_operator) @operator

; Keywords

[
  "case"
  "declare"
  "do"
  "done"
  "elif"
  "else"
  "esac"
  "export"
  "fi"
  "for"
  "function"
  "if"
  "in"
  "local"
  "readonly"
  "select"
  "then"
  "typeset"
  "unset"
  "unsetenv"
  "until"
  "while"
] @keyword

; The shebang (after comments: it is one).
((comment) @keyword.directive
  (#match? @keyword.directive "^#!"))
