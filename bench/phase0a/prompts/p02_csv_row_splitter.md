# Problem p02: Zero-Alloc CSV Row Splitter

## Goal
Implement a zero-allocation cursor that splits a single CSV row into borrowed field views, supporting quoted fields containing commas without allocating a buffer.

## Behavior Requirements
- Empty input (`""`) yields `None` immediately.
- Each call to `next_field` reads one field starting at the current cursor position:
  - **Quoted field**: If the field begins with `'"'` (`0x22`), advance past the opening quote and scan until the closing `'"'` (or end of input if unclosed). Set `raw` to the borrowed slice between the quotes and `quoted` to `true`. If the closing quote is followed by `','` (`0x2c`), consume the comma and advance to the next field; otherwise advance to end of input.
  - **Unquoted field**: Scan until the next `','` (`0x2c`) or end of input. Set `raw` to the slice before the comma (or end) and `quoted` to `false`. If stopped at `','`, consume the comma.
- If a row ends with a trailing `','` (e.g., `"a,"`), track state cleanly so the trailing empty field is yielded once as a `CsvField` with `raw = ""` and `quoted = false` before returning `None` on subsequent calls.
- `first_two_fields(line)` calls `next_field` twice and returns `(first, second)` simultaneously while keeping the first borrowed `CsvField` alive across the second mutable `next_field` call.

## Constraints
- **Zero allocation**: Do not allocate heap memory (no dynamic `String` or `Vec` allocations or allocator usage).
- **Borrowed views required**: `CsvField` and `CsvCursor` MUST hold borrowed string slices matching the target API contract. Do not return index offsets in place of borrowed string slices.
- **No `unsafe`**.

## Faro API Contract
```faro
pub view struct CsvField {
    pub raw: str,
    pub quoted: bool,
}

pub view struct CsvCursor {
    line: str,
    pos: usize,
    trailing_empty: bool,
}

impl CsvCursor {
    pub fn new(line: str) -> CsvCursor
    pub fn next_field(inout self) -> Option<CsvField>
}

pub fn first_two_fields(line: str) -> (Option<CsvField>, Option<CsvField>)
```

## Rust API Contract
```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CsvField<'a> {
    pub raw: &'a str,
    pub quoted: bool,
}

pub struct CsvCursor<'a> {
    line: &'a str,
    pos: usize,
    trailing_empty: bool,
}

impl<'a> CsvCursor<'a> {
    pub fn new(line: &'a str) -> Self
    pub fn next_field(&mut self) -> Option<CsvField<'a>>
}

pub fn first_two_fields<'a>(line: &'a str) -> (Option<CsvField<'a>>, Option<CsvField<'a>>)
```
