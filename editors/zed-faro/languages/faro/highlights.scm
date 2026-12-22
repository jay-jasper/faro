; Comments
(line_comment) @comment
(block_comment) @comment

; Strings & characters
(string_literal) @string
(raw_string_literal) @string
(char_literal) @string
(escape_sequence) @string.escape

; Numbers & booleans
(integer_literal) @number
(float_literal) @number
(boolean_literal) @boolean

; Core keywords
(mutable_specifier) @keyword
(visibility_modifier) @keyword

[
  "fn"
  "let"
  "struct"
  "enum"
  "trait"
  "impl"
  "type"
  "const"
  "static"
  "use"
  "mod"
  "extern"
  "as"
  "in"
  "if"
  "else"
  "while"
  "for"
  "loop"
  "match"
  "return"
  "break"
  "continue"
] @keyword

; Faro-specific keywords parsed as identifiers by the base grammar
((identifier) @keyword
  (#any-of? @keyword
    "uses"
    "with"
    "contract"
    "require"
    "ensure"
    "invariant"
    "decreases"
    "onfail"
    "defer"
    "inout"
    "take"
    "cap"
    "view"
    "unique"
    "comptime"
    "module"
    "import"))

; Built-in capabilities & standard types
((identifier) @type.builtin
  (#any-of? @type.builtin
    "i8" "i16" "i32" "i64" "isize"
    "u8" "u16" "u32" "u64" "usize"
    "f32" "f64" "bool" "char" "str"
    "String" "StringBuilder" "Vec" "Map" "Store" "Handle"
    "Option" "Result" "Slice" "IoErr" "ProcessOutput"
    "AtomicI64" "MutexI64" "ChanI64"
    "Alloc" "Fs" "Env" "Io" "Process" "Clock" "Rand" "Net" "Hardware" "Async" "Ui" "Log"))

((type_identifier) @type.builtin
  (#any-of? @type.builtin
    "i8" "i16" "i32" "i64" "isize"
    "u8" "u16" "u32" "u64" "usize"
    "f32" "f64" "bool" "char" "str"
    "String" "StringBuilder" "Vec" "Map" "Store" "Handle"
    "Option" "Result" "Slice" "IoErr" "ProcessOutput"
    "AtomicI64" "MutexI64" "ChanI64"
    "Alloc" "Fs" "Env" "Io" "Process" "Clock" "Rand" "Net" "Hardware" "Async" "Ui" "Log"))

(primitive_type) @type.builtin
(type_identifier) @type
(self) @variable.special

; Functions & methods
(function_item name: (identifier) @function)
(call_expression function: (identifier) @function)
(call_expression function: (field_expression field: (field_identifier) @function.method))
(field_identifier) @property

; Operators & punctuation
[
  "+" "-" "*" "/" "%"
  "==" "!=" "<" "<=" ">" ">="
  "&&" "||" "!" "&" "|" "^" "<<" ">>"
  "=" "+=" "-=" "*=" "/="
  "->" "=>" ".." "..=" "?"
] @operator

["(" ")" "[" "]" "{" "}"] @punctuation.bracket
["," ";" ":" "."] @punctuation.delimiter
