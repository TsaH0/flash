
; C++ additions (appended to c/highlights.scm, whose rules all apply).

; Namespaces and types

(namespace_identifier) @module
((namespace_identifier) @type
  (#match? @type "^[A-Z]"))
(namespace_definition
  name: (namespace_identifier) @module)
(auto) @type.builtin
(placeholder_type_specifier
  (auto) @type.builtin)
(template_type
  name: (type_identifier) @type)
(type_parameter_declaration
  (type_identifier) @type)

; Parameters

(optional_parameter_declaration
  declarator: (identifier) @variable.parameter)
(parameter_declaration
  declarator: (reference_declarator
    (identifier) @variable.parameter))
(optional_parameter_declaration
  declarator: (reference_declarator
    (identifier) @variable.parameter))
(lambda_capture_specifier
  (identifier) @variable.parameter)

; Functions

(call_expression
  function: (qualified_identifier
    name: (identifier) @function))
(call_expression
  function: (qualified_identifier
    name: (qualified_identifier
      name: (identifier) @function)))
(call_expression
  function: (template_function
    name: (identifier) @function))
(call_expression
  function: (field_expression
    field: (template_method
      name: (field_identifier) @function.method)))
(call_expression
  function: (field_expression
    field: (field_identifier) @function.method))

(template_function
  name: (identifier) @function)
(template_method
  name: (field_identifier) @function.method)
(function_declarator
  declarator: (qualified_identifier
    name: (identifier) @function))
(function_declarator
  declarator: (qualified_identifier
    name: (qualified_identifier
      name: (identifier) @function)))
(function_declarator
  declarator: (field_identifier) @function.method)
(function_declarator
  declarator: (destructor_name
    (identifier) @function.method))
(operator_name) @function

; A constructor declared in its class: `Widget();`.
(function_declarator
  declarator: (qualified_identifier
    scope: (namespace_identifier) @type
    name: (identifier) @constructor)
  (#eq? @type @constructor))

; Builtins and literals

(this) @variable.builtin
(raw_string_literal) @string
(user_defined_literal
  (literal_suffix) @type)
(access_specifier) @keyword

; Operators

[
  "<=>"
  "->*"
  ".*"
] @operator

"::" @punctuation.delimiter

; Keywords

[
  "catch"
  "class"
  "co_await"
  "co_return"
  "co_yield"
  "concept"
  "consteval"
  "constexpr"
  "constinit"
  "decltype"
  "delete"
  "explicit"
  "final"
  "friend"
  "mutable"
  "namespace"
  "noexcept"
  "new"
  "operator"
  "override"
  "private"
  "protected"
  "public"
  "requires"
  "static_assert"
  "template"
  "throw"
  "try"
  "typename"
  "using"
  "virtual"
] @keyword

[
  "and"
  "and_eq"
  "bitand"
  "bitor"
  "compl"
  "not"
  "not_eq"
  "or"
  "or_eq"
  "xor"
  "xor_eq"
] @keyword.operator

; `<`/`>` of templates are brackets (after the operators).
(template_argument_list
  [
    "<"
    ">"
  ] @punctuation.bracket)
(template_parameter_list
  [
    "<"
    ">"
  ] @punctuation.bracket)

(null
  "nullptr" @constant.builtin)
