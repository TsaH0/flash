
; TypeScript additions (appended to ecma/highlights.scm).

; Types

(type_identifier) @type
(predefined_type) @type.builtin

((identifier) @type
  (#match? @type "^[A-Z]"))

; ALL_CAPS names stay constants (after the type rule above).
([
  (identifier)
  (shorthand_property_identifier)
  (shorthand_property_identifier_pattern)
] @constant
  (#match? @constant "^[A-Z_][A-Z0-9_]+$"))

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

; Parameters

(required_parameter
  pattern: (identifier) @variable.parameter)
(optional_parameter
  pattern: (identifier) @variable.parameter)
(required_parameter
  pattern: (object_pattern
    (shorthand_property_identifier_pattern) @variable.parameter))

; Members of interfaces and classes

(property_signature
  name: (property_identifier) @property)
(method_signature
  name: (property_identifier) @function.method)
(abstract_method_signature
  name: (property_identifier) @function.method)

; Keywords

[
  "abstract"
  "declare"
  "enum"
  "export"
  "implements"
  "interface"
  "keyof"
  "namespace"
  "private"
  "protected"
  "public"
  "type"
  "readonly"
  "override"
  "satisfies"
  "is"
  "infer"
  "asserts"
] @keyword
