# Problem p05: Zero-Alloc JSON Token Cursor

## Goal
Implement a zero-allocation streaming JSON lexer that yields borrowed `JsonToken` views with typed errors and retains multiple tokens across repeated mutable cursor calls.

## Behavior Requirements
- `JsonCursor.next` skips ASCII whitespace (`0x20`, `0x09`, `0x0a`, `0x0d`). If at end of input, return `None`.
- Punctuation single-byte tokens:
  - `'{'` -> `LBrace`, `'}'` -> `RBrace`
  - `'['` -> `LBracket`, `']'` -> `RBracket`
  - `':'` -> `Colon`, `','` -> `Comma`
  - `lexeme` is the 1-byte slice of the punctuation character.
- String literal starting with `'"'` (`0x22`):
  - Scan until the closing unescaped `'"'`, skipping escaped pairs (`'\\'` `0x5c` followed by any byte).
  - If input ends before closing `'"'`, fail with `JsonErr`'s `UnterminatedString` variant.
  - Yield a `JsonToken` with kind `Str` and `lexeme` set to the slice inside the outer quotes.
- Number literal starting with `'-'` or ASCII digit `'0'..'9'`:
  - Consume optional `'-'`, one or more ASCII digits (fail with `JsonErr`'s `InvalidLiteral` variant if `'-'` is not followed by a digit), and optional `'.'` followed by one or more ASCII digits (fail with `InvalidLiteral` if `'.'` has no trailing digits).
  - Yield a `JsonToken` with kind `Number` and `lexeme` set to the matched number slice.
- Keyword literals:
  - `"true"` or `"false"` -> `Bool`; `"null"` -> `Null` (provided the slice matches the keyword and is not immediately followed by an ASCII identifier/alphanumeric byte, else fail with `JsonErr`'s `InvalidLiteral` variant).
- Any other starting byte fails with `JsonErr`'s `UnexpectedChar` variant.
- `scan_pair(input)` creates a `JsonCursor`, reads the first token `first = cur.next()?`, reads the separator `sep = cur.next()?`:
  - If `first` is `None` or `sep` is `None`, return `(first, None)`.
  - Otherwise read `second = cur.next()?` and return `(first, second)` while keeping both borrowed `JsonToken` views alive.

## Constraints
- **Zero allocation**: Do not allocate heap memory (no dynamic `String` or `Vec` allocations or allocator usage).
- **Borrowed views required**: `JsonToken` and `JsonCursor` MUST hold borrowed string slices matching the target API contract, and `JsonTokKind` must remain a fieldless enum as declared in the contract.
- **No `unsafe`**.

## Faro API Contract
```faro
pub enum JsonTokKind {
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Colon,
    Comma,
    Str,
    Number,
    Bool,
    Null,
}

pub enum JsonErr {
    UnexpectedChar,
    UnterminatedString,
    InvalidLiteral,
}

pub view struct JsonToken {
    pub kind: JsonTokKind,
    pub lexeme: str,
}

pub view struct JsonCursor {
    src: str,
    pos: usize,
}

impl JsonCursor {
    pub fn new(src: str) -> JsonCursor
    pub fn next(inout self) -> Option<JsonToken> ! JsonErr
}

pub fn scan_pair(input: str) -> (Option<JsonToken>, Option<JsonToken>) ! JsonErr
```

## Rust API Contract
```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsonTokKind {
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Colon,
    Comma,
    Str,
    Number,
    Bool,
    Null,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsonErr {
    UnexpectedChar,
    UnterminatedString,
    InvalidLiteral,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JsonToken<'a> {
    pub kind: JsonTokKind,
    pub lexeme: &'a str,
}

pub struct JsonCursor<'a> {
    src: &'a str,
    pos: usize,
}

impl<'a> JsonCursor<'a> {
    pub fn new(src: &'a str) -> Self
    pub fn next(&mut self) -> Result<Option<JsonToken<'a>>, JsonErr>
}

pub fn scan_pair<'a>(input: &'a str) -> Result<(Option<JsonToken<'a>>, Option<JsonToken<'a>>), JsonErr>
```
