; Rust highlights for Dragon.
;
; Precedence: when several patterns capture the same node, the LAST one in
; this file wins; an inner node's capture always wins over an outer one's.
; So general rules come first and specific ones after them.

; Identifiers (general fallbacks)

(identifier) @variable
(field_identifier) @property
(shorthand_field_identifier) @property
(type_identifier) @type
(primitive_type) @type.builtin

; Lower-case path segments are modules: `std::process::exit`.
(scoped_identifier
  path: (identifier) @module)
(scoped_identifier
  path: (scoped_identifier
    name: (identifier) @module))
(scoped_type_identifier
  path: (identifier) @module)
(scoped_type_identifier
  path: (scoped_identifier
    name: (identifier) @module))
(scoped_use_list
  path: (identifier) @module)
(scoped_use_list
  path: (scoped_identifier
    name: (identifier) @module))
(mod_item
  name: (identifier) @module)
(extern_crate_declaration
  name: (identifier) @module)

; Identifier conventions

; Upper-case names are enum variants or tuple-struct constructors.
((identifier) @constructor
  (#match? @constructor "^[A-Z]"))

; Upper-case names in paths and imports are types: `HashMap::new`,
; `use std::collections::HashMap`.
((scoped_identifier
  path: (identifier) @type)
  (#match? @type "^[A-Z]"))
((scoped_identifier
  path: (scoped_identifier
    name: (identifier) @type))
  (#match? @type "^[A-Z]"))
((scoped_type_identifier
  path: (identifier) @type)
  (#match? @type "^[A-Z]"))
((scoped_type_identifier
  path: (scoped_identifier
    name: (identifier) @type))
  (#match? @type "^[A-Z]"))
((use_declaration
  argument: (scoped_identifier
    name: (identifier) @type))
  (#match? @type "^[A-Z]"))
((use_declaration
  argument: (identifier) @type)
  (#match? @type "^[A-Z]"))
((use_list
  (identifier) @type)
  (#match? @type "^[A-Z]"))
((use_list
  (scoped_identifier
    name: (identifier) @type))
  (#match? @type "^[A-Z]"))
((use_as_clause
  alias: (identifier) @type)
  (#match? @type "^[A-Z]"))

; Qualified names in struct patterns are enum variants (or structs).
(struct_pattern
  type: (scoped_type_identifier
    name: (type_identifier) @constructor))

; All-caps names are constants (after the rules above, so they win).
((identifier) @constant
  (#match? @constant "^[A-Z][A-Z0-9_]+$"))
(const_item
  name: (identifier) @constant)
(static_item
  name: (identifier) @constant)

; Parameters

(parameter
  pattern: (identifier) @variable.parameter)
(parameter
  pattern: (mut_pattern
    (identifier) @variable.parameter))
(closure_parameters
  (identifier) @variable.parameter)

; Functions

(call_expression
  function: (identifier) @function)
(call_expression
  function: (scoped_identifier
    name: (identifier) @function))
(call_expression
  function: (field_expression
    field: (field_identifier) @function.method))

(generic_function
  function: (identifier) @function)
(generic_function
  function: (scoped_identifier
    name: (identifier) @function))
(generic_function
  function: (field_expression
    field: (field_identifier) @function.method))

; A call of an upper-case name constructs a variant: `Some(3)`.
((call_expression
  function: (identifier) @constructor)
  (#match? @constructor "^[A-Z]"))
((call_expression
  function: (scoped_identifier
    name: (identifier) @constructor))
  (#match? @constructor "^[A-Z]"))

(function_item
  name: (identifier) @function)
(function_signature_item
  name: (identifier) @function)

(macro_invocation
  macro: (identifier) @function.macro
  "!" @function.macro)
(macro_invocation
  macro: (scoped_identifier
    name: (identifier) @function.macro)
  "!" @function.macro)
(macro_definition
  name: (identifier) @function.macro)

; Attributes: `#[derive(Debug)]`. The names inside keep the attribute's
; color; types named in the arguments read as types.

(attribute_item) @attribute
(inner_attribute_item) @attribute
(attribute
  (identifier) @attribute)
(attribute
  (scoped_identifier
    name: (identifier) @attribute))
((attribute
  arguments: (token_tree
    (identifier) @type))
  (#match? @type "^[A-Z]"))

; Lifetimes and labels

(lifetime
  "'" @label
  (identifier) @label)
(label
  "'" @label
  (identifier) @label)

; Literals

(char_literal) @string
(string_literal) @string
(raw_string_literal) @string
(escape_sequence) @escape
(boolean_literal) @boolean
(integer_literal) @number
(float_literal) @number

; Comments

(line_comment) @comment
(block_comment) @comment
(line_comment
  (doc_comment)) @comment.documentation
(block_comment
  (doc_comment)) @comment.documentation

; Operators

[
  "!"
  "!="
  "%"
  "%="
  "&"
  "&&"
  "&="
  "*"
  "*="
  "+"
  "+="
  "-"
  "-="
  "->"
  ".."
  "..="
  "/"
  "/="
  "<"
  "<<"
  "<<="
  "<="
  "="
  "=="
  "=>"
  ">"
  ">="
  ">>"
  ">>="
  "?"
  "@"
  "^"
  "^="
  "|"
  "|="
  "||"
] @operator

; Punctuation (after the operators: `<`/`>` of generics are brackets)

[
  "("
  ")"
  "["
  "]"
  "{"
  "}"
] @punctuation.bracket

(type_arguments
  [
    "<"
    ">"
  ] @punctuation.bracket)
(type_parameters
  [
    "<"
    ">"
  ] @punctuation.bracket)

[
  "::"
  ":"
  "."
  ","
  ";"
] @punctuation.delimiter

; Keywords

[
  "as"
  "async"
  "await"
  "break"
  "const"
  "continue"
  "default"
  "dyn"
  "else"
  "enum"
  "extern"
  "fn"
  "for"
  "gen"
  "if"
  "impl"
  "in"
  "let"
  "loop"
  "macro_rules!"
  "match"
  "mod"
  "move"
  "pub"
  "raw"
  "ref"
  "return"
  "static"
  "struct"
  "trait"
  "try"
  "type"
  "union"
  "unsafe"
  "use"
  "where"
  "while"
  "yield"
] @keyword
(crate) @keyword
(super) @keyword
(mutable_specifier) @keyword
(self) @variable.builtin
((identifier) @variable.builtin
  (#eq? @variable.builtin "self"))
((type_identifier) @type.builtin
  (#eq? @type.builtin "Self"))

; The `!` of a macro call is part of its name, not an operator.
(macro_invocation
  "!" @function.macro)
