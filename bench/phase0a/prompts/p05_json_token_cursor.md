# Problem p05: Zero-Alloc JSON Token Cursor

## Goal
Implement a zero-allocation streaming JSON lexer that yields borrowed `JsonToken` views with typed errors and retains multiple tokens across `inout self` / `&mut self` calls.

## Behavior Requirements
- `JsonCursor.next` skips ASCII whitespace (`0x20`, `0x09`, `0x0a`, `0x0d`). If at end of input, return `None`.
- Punctuation single-byte tokens:
  - `'{'` -> `JsonTokKind.LBrace`, `'}'` -> `JsonTokKind.RBrace`
  - `'['` -> `JsonTokKind.LBracket`, `']'` -> `JsonTokKind.RBracket`
  - `':'` -> `JsonTokKind.Colon`, `','` -> `JsonTokKind.Comma`
  - `lexeme` is the 1-byte slice of the punctuation character.
- String literal starting with `'"'` (`0x22`):
  - Scan until the closing unescaped `'"'`, skipping escaped pairs (`'\\'` `0x5c` followed by any byte).
  - If input ends before closing `'"'`, fail with `JsonErr.UnterminatedString`.
  - Yield `JsonToken(kind: JsonTokKind.Str, lexeme: inner)` where `lexeme` is the slice inside the outer quotes.
- Number literal starting with `'-'` or ASCII digit `'0'..'9'`:
  - Consume optional `'-'`, one or more ASCII digits (fail with `JsonErr.InvalidLiteral` if `'-'` is not followed by a digit), and optional `'.'` followed by one or more ASCII digits (fail with `JsonErr.InvalidLiteral` if `'.'` has no trailing digits).
  - Yield `JsonToken(kind: JsonTokKind.Number, lexeme: slice)`.
- Keyword literals:
  - `"true"` or `"false"` -> `JsonTokKind.Bool`; `"null"` -> `JsonTokKind.Null` (provided the slice matches the keyword and is not immediately followed by an ASCII identifier/alphanumeric byte, else fail `JsonErr.InvalidLiteral`).
- Any other starting byte fails with `JsonErr.UnexpectedChar`.
- `scan_pair(input)` creates a `JsonCursor`, reads the first token `first = cur.next()?`, reads the separator `sep = cur.next()?`:
  - If `first` is `None` or `sep` is `None`, return `(first, None)`.
  - Otherwise read `second = cur.next()?` and return `(first, second)` while keeping both borrowed `JsonToken` views alive.

## Constraints
- **Zero allocation**: Do not allocate `String` or `Vec`, and do not declare `uses [Alloc]`.
- **Borrowed views required**: `JsonToken` and `JsonCursor` MUST be `view struct`s (`str` in Faro, `&'a str` in Rust). Note that in Faro, `JsonTokKind` must be a fieldless `enum` (user-defined enums cannot store `view` payloads).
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
