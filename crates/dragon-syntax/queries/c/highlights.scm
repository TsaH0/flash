; C highlights for Dragon.
;
; Precedence: when several patterns capture the same node, the LAST one in
; this file wins; an inner node's capture always wins over an outer one's.
; So general rules come first and specific ones after them.

; Identifiers (general fallbacks)

(identifier) @variable
(field_identifier) @property
(statement_identifier) @label
(type_identifier) @type
(primitive_type) @type.builtin
(sized_type_specifier) @type.builtin

; ALL_CAPS names are constants (usually macros).
((identifier) @constant
  (#match? @constant "^[A-Z][A-Z0-9_]*$"))

(enumerator
  name: (identifier) @constant)

; Parameters

(parameter_declaration
  declarator: (identifier) @variable.parameter)
(parameter_declaration
  declarator: (pointer_declarator
    declarator: (identifier) @variable.parameter))
(parameter_declaration
  declarator: (pointer_declarator
    declarator: (pointer_declarator
      declarator: (identifier) @variable.parameter)))
(parameter_declaration
  declarator: (array_declarator
    declarator: (identifier) @variable.parameter))

; Functions

(call_expression
  function: (identifier) @function)
(call_expression
  function: (field_expression
    field: (field_identifier) @function))
(function_declarator
  declarator: (identifier) @function)
(function_declarator
  declarator: (parenthesized_declarator
    (pointer_declarator
      declarator: (identifier) @function)))

; The preprocessor

(preproc_def
  name: (identifier) @constant)
(preproc_function_def
  name: (identifier) @function.macro)
(preproc_params
  (identifier) @variable.parameter)
(preproc_defined
  (identifier) @constant)
(preproc_directive) @keyword
(preproc_include
  path: (string_literal) @string)
(system_lib_string) @string

; Literals

(string_literal) @string
(concatenated_string) @string
(char_literal) @string
(escape_sequence) @escape
(number_literal) @number
[
  (true)
  (false)
] @boolean
(null) @constant.builtin
"nullptr" @constant.builtin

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
  "..."
] @punctuation.delimiter

; Operators

[
  "--"
  "-"
  "-="
  "->"
  "="
  "!"
  "!="
  "*"
  "*="
  "/"
  "/="
  "%"
  "%="
  "&"
  "&&"
  "&="
  "|"
  "||"
  "|="
  "^"
  "^="
  "~"
  "+"
  "++"
  "+="
  "<"
  "<<"
  "<<="
  "<="
  "=="
  ">"
  ">="
  ">>"
  ">>="
  "?"
] @operator

(conditional_expression
  ":" @operator)

; Keywords

[
  "alignas"
  "alignof"
  "asm"
  "break"
  "case"
  "const"
  "constexpr"
  "continue"
  "default"
  "do"
  "else"
  "enum"
  "extern"
  "for"
  "goto"
  "if"
  "inline"
  "long"
  "noreturn"
  "offsetof"
  "register"
  "restrict"
  "return"
  "short"
  "signed"
  "sizeof"
  "static"
  "struct"
  "switch"
  "thread_local"
  "typedef"
  "union"
  "unsigned"
  "volatile"
  "while"
  "_Alignas"
  "_Alignof"
  "_Atomic"
  "_Generic"
  "_Noreturn"
  "__attribute__"
  "__extension__"
  "__inline"
  "__inline__"
  "__restrict__"
  "__thread"
  "__volatile__"
] @keyword

; `auto`, `register`, `static`, ... (C++ makes `auto` a type, so the
; token is not named directly).
(storage_class_specifier) @keyword

[
  "#define"
  "#elif"
  "#elifdef"
  "#elifndef"
  "#else"
  "#endif"
  "#if"
  "#ifdef"
  "#ifndef"
  "#include"
  "defined"
] @keyword.directive

; `NULL` is a keyword token in this grammar.
"NULL" @constant.builtin
