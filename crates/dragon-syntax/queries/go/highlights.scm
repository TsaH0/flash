; Go highlights for Dragon.
;
; Precedence: when several patterns capture the same node, the LAST one in
; this file wins; an inner node's capture always wins over an outer one's.
; So general rules come first and specific ones after them.

; Identifiers (general fallbacks)

(identifier) @variable
(field_identifier) @property
(type_identifier) @type
(package_identifier) @module
(label_name) @label

; Exported constants by convention: `MaxSize` is not, `MAX_SIZE` is.
((identifier) @constant
  (#match? @constant "^[A-Z][A-Z0-9_]+$"))
(const_spec
  name: (identifier) @constant)

((type_identifier) @type.builtin
  (#any-of? @type.builtin
    "any" "bool" "byte" "comparable" "complex128" "complex64" "error"
    "float32" "float64" "int" "int16" "int32" "int64" "int8" "rune"
    "string" "uint" "uint16" "uint32" "uint64" "uint8" "uintptr"))

; Parameters

(parameter_declaration
  name: (identifier) @variable.parameter)
(variadic_parameter_declaration
  name: (identifier) @variable.parameter)

; Functions

(call_expression
  function: (identifier) @function)
(call_expression
  function: (selector_expression
    field: (field_identifier) @function.method))
(call_expression
  function: (identifier) @function.builtin
  (#any-of? @function.builtin
    "append" "cap" "clear" "close" "complex" "copy" "delete" "imag" "len"
    "make" "max" "min" "new" "panic" "print" "println" "real" "recover"))

(function_declaration
  name: (identifier) @function)
(method_declaration
  name: (field_identifier) @function.method)
(method_elem
  name: (field_identifier) @function.method)

; Packages

(package_clause
  (package_identifier) @module)
(import_spec
  name: (package_identifier) @module)

; Literals

[
  (interpreted_string_literal)
  (raw_string_literal)
  (rune_literal)
] @string
(escape_sequence) @escape
(import_spec
  path: (interpreted_string_literal) @string.special)
[
  (int_literal)
  (float_literal)
  (imaginary_literal)
] @number
[
  (true)
  (false)
] @boolean
[
  (nil)
  (iota)
] @constant.builtin

(comment) @comment

; Punctuation

[
  "("
  ")"
  "["
  "]"
  "{"
  "}"
] @punctuation.bracket

[
  ","
  "."
  ":"
  ";"
] @punctuation.delimiter

; Operators

[
  "--"
  "-"
  "-="
  ":="
  "!"
  "!="
  "..."
  "*"
  "*="
  "/"
  "/="
  "&"
  "&&"
  "&="
  "&^"
  "&^="
  "%"
  "%="
  "^"
  "^="
  "+"
  "++"
  "+="
  "<-"
  "<"
  "<<"
  "<<="
  "<="
  "="
  "=="
  ">"
  ">="
  ">>"
  ">>="
  "|"
  "|="
  "||"
  "~"
] @operator

; Keywords

[
  "break"
  "case"
  "chan"
  "const"
  "continue"
  "default"
  "defer"
  "else"
  "fallthrough"
  "for"
  "func"
  "go"
  "goto"
  "if"
  "import"
  "interface"
  "map"
  "package"
  "range"
  "return"
  "select"
  "struct"
  "switch"
  "type"
  "var"
] @keyword
