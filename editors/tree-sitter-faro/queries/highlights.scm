; Comments
(line_comment) @comment
(block_comment) @comment

; Strings & characters
(string_literal) @string
(char_literal) @string
(escape_sequence) @string.escape

; Numbers & booleans
(integer_literal) @number
(float_literal) @number
(boolean_literal) @boolean

; Attributes
(attribute_item
  "@" @attribute
  name: (identifier) @attribute)

; Keywords & modifiers
(visibility_modifier) @keyword
(mutable_specifier) @keyword
(parameter_modifier) @keyword
(struct_modifier) @keyword

[
  "fn"
  "let"
  "struct"
  "enum"
  "trait"
  "impl"
  "cap"
  "type"
  "const"
  "static"
  "extern"
  "use"
  "mod"
  "module"
  "import"
  "comptime"
  "unsafe"
  "if"
  "else"
  "while"
  "for"
  "in"
  "loop"
  "match"
  "return"
  "break"
  "continue"
  "fail"
  "defer"
  "await"
  "uses"
  "with"
  "contract"
  "require"
  "ensure"
  "invariant"
  "decreases"
  "onfail"
  "inout"
  "as"
] @keyword

; Built-in types, standard generics & capabilities
((type_identifier) @type.builtin
  (#any-of? @type.builtin
    "i8" "i16" "i32" "i64" "i128" "isize"
    "u8" "u16" "u32" "u64" "u128" "usize"
    "f32" "f64" "bool" "char" "str" "Never"
    "String" "StringBuilder" "Vec" "Map" "Store" "Handle" "Shared"
    "Option" "Result" "Slice" "MutSlice" "Ref" "MutRef"
    "Signal" "Mmio" "Volatile" "Atomic" "AtomicI64" "MutexI64" "ChanI64"
    "Ptr" "MutPtr" "Ordering" "AllocErr" "IoErr" "ProcessOutput" "PanicInfo"
    "Alloc" "Fs" "Env" "Io" "Process" "Clock" "Rand" "Net" "Hardware" "Async" "Ui" "Log" "Global" "RawMem" "Ffi"))

((identifier) @type.builtin
  (#any-of? @type.builtin
    "i8" "i16" "i32" "i64" "i128" "isize"
    "u8" "u16" "u32" "u64" "u128" "usize"
    "f32" "f64" "bool" "char" "str" "Never"
    "String" "StringBuilder" "Vec" "Map" "Store" "Handle" "Shared"
    "Option" "Result" "Slice" "MutSlice" "Ref" "MutRef"
    "Signal" "Mmio" "Volatile" "Atomic" "AtomicI64" "MutexI64" "ChanI64"
    "Ptr" "MutPtr" "Ordering" "AllocErr" "IoErr" "ProcessOutput" "PanicInfo"
    "Alloc" "Fs" "Env" "Io" "Process" "Clock" "Rand" "Net" "Hardware" "Async" "Ui" "Log" "Global" "RawMem" "Ffi"))

; Predeclared functions & variants
((identifier) @function.builtin
  (#any-of? @function.builtin "old" "forall" "exists" "assert" "size_of" "align_of"))

((identifier) @constant.builtin
  (#any-of? @constant.builtin "Some" "None" "Ok" "Err"))

((identifier) @variable.special
  (#any-of? @variable.special "result" "err"))

(self) @variable.special
(wildcard_pattern) @variable.builtin

; Types & definitions
(type_identifier) @type
(struct_item name: (identifier) @type)
(enum_item name: (identifier) @type)
(trait_item name: (identifier) @type)
(cap_item name: (identifier) @type)
(type_item name: (identifier) @type)

(associated_type name: (identifier) @type)
(enum_variant name: (identifier) @constant)
(const_item name: (identifier) @constant)
(static_item name: (identifier) @constant)
(struct_literal name: (identifier) @type)
(struct_literal name: (field_expression field: (identifier) @type))

; Functions & methods
(function_item name: (identifier) @function)
(function_signature_item name: (identifier) @function)
(call_expression function: (identifier) @function)
(call_expression function: (field_expression field: (identifier) @function.method))

; Fields & parameters
(field_declaration name: (identifier) @property)
(field_initializer name: (identifier) @property)
(named_argument name: (identifier) @property)
(field_expression field: (identifier) @property)
(field_expression field: (tuple_index) @property)
(loop_label) @label
(parameter pattern: (identifier) @variable.parameter)
(closure_parameter pattern: (identifier) @variable.parameter)

; Operators & punctuation
[
  "+" "-" "*" "/" "%"
  "==" "!=" "<" "<=" ">" ">="
  "&&" "||" "!" "&" "|" "^" "<<" ">>"
  "=" "+=" "-=" "*=" "/=" "%="
  "->" "=>" ".." "..=" "?"
] @operator

["(" ")" "[" "]" "{" "}"] @punctuation.bracket
(type_parameters ["<" ">"] @punctuation.bracket)
(type_arguments ["<" ">"] @punctuation.bracket)
["," ";" ":" "." "@"] @punctuation.delimiter
