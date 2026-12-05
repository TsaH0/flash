; Python highlights for Dragon.
;
; Precedence: when several patterns capture the same node, the LAST one in
; this file wins; an inner node's capture always wins over an outer one's.
; So general rules come first and specific ones after them.

; Identifiers (general fallbacks)

(identifier) @variable

(attribute
  attribute: (identifier) @property)

; Identifier conventions: CapWords are classes, ALL_CAPS constants.

((identifier) @constructor
  (#match? @constructor "^[A-Z]"))

((identifier) @constant
  (#match? @constant "^_*[A-Z][A-Z0-9_]*$"))

; Modules

(import_statement
  name: (dotted_name
    (identifier) @module))
(import_statement
  name: (aliased_import
    name: (dotted_name
      (identifier) @module)
    alias: (identifier) @module))
(import_from_statement
  module_name: (dotted_name
    (identifier) @module))
(import_from_statement
  module_name: (relative_import
    (dotted_name
      (identifier) @module)))
(future_import_statement
  "__future__" @module)
; Names imported from a module: CapWords ones are classes.
((import_from_statement
  name: (dotted_name
    (identifier) @type))
  (#match? @type "^[A-Z]"))
((import_from_statement
  name: (aliased_import
    name: (dotted_name
      (identifier) @type)))
  (#match? @type "^[A-Z]"))

; Types

(type
  (identifier) @type)
(type
  (attribute
    attribute: (identifier) @type))
(generic_type
  (identifier) @type)
(class_definition
  name: (identifier) @type)
(class_definition
  superclasses: (argument_list
    (identifier) @type))
((type
  (identifier) @type.builtin)
  (#any-of? @type.builtin
    "bool" "bytearray" "bytes" "complex" "dict" "float" "frozenset" "int"
    "list" "memoryview" "object" "set" "str" "tuple" "type"))

; Parameters

(parameters
  (identifier) @variable.parameter)
(lambda_parameters
  (identifier) @variable.parameter)
(typed_parameter
  (identifier) @variable.parameter)
(default_parameter
  name: (identifier) @variable.parameter)
(typed_default_parameter
  name: (identifier) @variable.parameter)
(list_splat_pattern
  (identifier) @variable.parameter)
(dictionary_splat_pattern
  (identifier) @variable.parameter)
(keyword_argument
  name: (identifier) @variable.parameter)

; Functions

(call
  function: (identifier) @function)
(call
  function: (attribute
    attribute: (identifier) @function.method))

; A call of a CapWords name constructs an instance.
((call
  function: (identifier) @constructor)
  (#match? @constructor "^[A-Z]"))
((call
  function: (attribute
    attribute: (identifier) @constructor))
  (#match? @constructor "^[A-Z][a-z]"))

((call
  function: (identifier) @function.builtin)
  (#any-of? @function.builtin
    "abs" "aiter" "all" "anext" "any" "ascii" "bin" "bool" "breakpoint"
    "bytearray" "bytes" "callable" "chr" "classmethod" "compile" "complex"
    "delattr" "dict" "dir" "divmod" "enumerate" "eval" "exec" "filter"
    "float" "format" "frozenset" "getattr" "globals" "hasattr" "hash" "help"
    "hex" "id" "input" "int" "isinstance" "issubclass" "iter" "len" "list"
    "locals" "map" "max" "memoryview" "min" "next" "object" "oct" "open"
    "ord" "pow" "print" "property" "range" "repr" "reversed" "round" "set"
    "setattr" "slice" "sorted" "staticmethod" "str" "sum" "super" "tuple"
    "type" "vars" "zip" "__import__"))

(function_definition
  name: (identifier) @function)

; Decorators: `@property`, `@functools.cache`.
(decorator) @attribute
(decorator
  "@" @attribute)
(decorator
  (identifier) @attribute)
(decorator
  (attribute
    attribute: (identifier) @attribute))
(decorator
  (call
    function: (identifier) @attribute))
(decorator
  (call
    function: (attribute
      attribute: (identifier) @attribute)))

; Builtin variables (after parameters: `self` is a parameter too)

((identifier) @variable.builtin
  (#any-of? @variable.builtin "self" "cls"))

; Literals

(none) @constant.builtin
(ellipsis) @constant.builtin
[
  (true)
  (false)
] @boolean
[
  (integer)
  (float)
] @number

(comment) @comment
(string) @string
(escape_sequence) @escape

; The expressions of an f-string are code, not string.
(interpolation
  "{" @punctuation.special
  "}" @punctuation.special) @embedded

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

(interpolation
  [
    "{"
    "}"
  ] @punctuation.special)

; Operators

[
  "-"
  "-="
  "!="
  "*"
  "**"
  "**="
  "*="
  "/"
  "//"
  "//="
  "/="
  "&"
  "&="
  "%"
  "%="
  "^"
  "^="
  "+"
  "->"
  "+="
  "<"
  "<<"
  "<<="
  "<="
  "<>"
  "="
  ":="
  "=="
  ">"
  ">="
  ">>"
  ">>="
  "|"
  "|="
  "~"
  "@="
] @operator

[
  "and"
  "in"
  "is"
  "not"
  "or"
  "is not"
  "not in"
] @keyword.operator

; Keywords

[
  "as"
  "assert"
  "async"
  "await"
  "break"
  "class"
  "continue"
  "def"
  "del"
  "elif"
  "else"
  "except"
  "exec"
  "finally"
  "for"
  "from"
  "global"
  "if"
  "import"
  "lambda"
  "nonlocal"
  "pass"
  "print"
  "raise"
  "return"
  "try"
  "while"
  "with"
  "yield"
  "match"
  "case"
] @keyword

(type_alias_statement
  "type" @keyword)
