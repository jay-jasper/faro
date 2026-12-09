# Problem p01: Zero-Alloc Key-Value Lexer

## Goal
Implement a zero-allocation key-value lexer that scans whitespace-separated `key=value` pairs from an input string and returns borrowed string views for each token's key and value.

## Behavior Requirements
- Whitespace delimiters are ASCII space (`0x20`), tab (`0x09`), newline (`0x0a`), and carriage return (`0x0d`).
- `KvLexer.next` skips leading whitespace, then scans one whitespace-delimited segment.
- If the segment contains `'='` (`0x3d`) and the substring before the first `'='` is non-empty, return `Some(KvToken)` where `key` is the slice before the first `'='` and `value` is the slice after the first `'='` up to the end of the segment (which may be empty, or may contain additional `'='` characters).
- If a segment has no `'='` or has an empty key (starts with `'='`), skip that malformed segment and continue scanning until a valid token is found or input ends.
- Return `None` when no more valid tokens remain.
- `first_and_last_tokens(input)` scans `input` from start to finish and returns `(first, last)` simultaneously while retaining both borrowed views across repeated `next` calls. If there is only one valid token, both elements are `Some(tok)`. If there are none, return `(None, None)`.

## Constraints
- **Zero allocation**: Do not allocate heap memory (no dynamic `String` or `Vec` allocations or allocator usage).
- **Borrowed views required**: `KvToken` and `KvLexer` MUST hold borrowed string slices matching the target API contract. Returning `(usize, usize)` offset pairs instead of borrowed string slices is forbidden.
- **No `unsafe`**.

## Faro API Contract
```faro
pub view struct KvToken {
    pub key: str,
    pub value: str,
}

pub view struct KvLexer {
    src: str,
    pos: usize,
}

impl KvLexer {
    pub fn new(src: str) -> KvLexer
    pub fn next(inout self) -> Option<KvToken>
}

pub fn first_and_last_tokens(input: str) -> (Option<KvToken>, Option<KvToken>)
```

## Rust API Contract
```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KvToken<'a> {
    pub key: &'a str,
    pub value: &'a str,
}

pub struct KvLexer<'a> {
    src: &'a str,
    pos: usize,
}

impl<'a> KvLexer<'a> {
    pub fn new(src: &'a str) -> Self
    pub fn next(&mut self) -> Option<KvToken<'a>>
}

pub fn first_and_last_tokens<'a>(input: &'a str) -> (Option<KvToken<'a>>, Option<KvToken<'a>>)
```
