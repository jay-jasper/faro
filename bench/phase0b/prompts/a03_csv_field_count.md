# Problem a03: Zero-Alloc CSV Field Counter and Extractor

## Goal
Implement a zero-allocation CSV line field counter and field extractor supporting comma-separated fields and double-quoted fields with doubled-quote (`""`) escapes.

## Behavior Requirements
- `CsvErr` has variants `UnclosedQuote` and `UnexpectedQuote`.
- Both `csv_count_fields(line)` and `csv_nth_field(line, target_idx)` operate without heap allocation (`uses []`).
- CSV field grammar for a single line:
  - An empty string `""` has `0` fields.
  - Non-empty lines consist of one or more comma-separated (`','`) fields (including trailing empty fields after a trailing comma, e.g., `"a,"` has 2 fields: `"a"` and `""`).
  - A field starting with `'"'` is a quoted field: it continues until an unescaped closing `'"'`, where `""` inside quotes represents an escaped literal quote and does not close the field.
  - After the closing `'"'` of a quoted field, the next byte must be either `','` or end-of-input; any other byte fails with `CsvErr.UnexpectedQuote`.
  - If a quoted field reaches end-of-input without a closing `'"'`, fail with `CsvErr.UnclosedQuote`.
  - In an unquoted field, encountering `'"'` fails with `CsvErr.UnexpectedQuote`.
- `csv_count_fields(line)` returns the total number of fields (or fails with `CsvErr`).
- `csv_nth_field(line, target_idx)` validates the entire line (so malformed fields later in the line still report `CsvErr`) and returns `Some(field_slice)` for the 0-based `target_idx`, or `None` if `target_idx >= count`. For a quoted field, `field_slice` is the interior slice between its outer opening and closing quotes.

## Faro API Contract
```faro
pub enum CsvErr {
    UnclosedQuote,
    UnexpectedQuote,
}

pub fn csv_count_fields(line: str) -> usize ! CsvErr

pub fn csv_nth_field(line: str, target_idx: usize) -> Option<str> ! CsvErr
```

## Rust / Zig Baseline Notes
- **Rust**: Use `&str` / `as_bytes()` scanning with zero allocations and return `Result<usize, CsvErr>` / `Result<Option<&'a str>, CsvErr>`.
- **Zig**: Use `[]const u8` byte slicing with zero allocator usage and return `CsvErr!usize` / `CsvErr!?[]const u8`.
