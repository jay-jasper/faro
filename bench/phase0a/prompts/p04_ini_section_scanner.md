# Problem p04: Zero-Alloc INI Section & Key Scanner

## Goal
Implement a zero-allocation line-by-line INI scanner that tracks the active `[section]` header and yields borrowed `IniEntry` views containing `(section, key, value)`.

## Behavior Requirements
- `IniScanner.new(src)` initializes `pos` to `0` and `section` to `""`.
- `IniScanner.next_entry` scans `'\n'` (`0x0a`)-delimited lines from `src`, trimming leading/trailing whitespace (including `'\r'`) on each line:
  - Skip empty lines and comment lines starting with `'#'` (`0x23`) or `';'` (`0x3b`).
  - If a trimmed line starts with `'['` (`0x5b`) and ends with `']'` (`0x5d`) with length >= 2, update `self.section` to the trimmed inner section name and continue scanning.
  - If a trimmed line contains `'='` (`0x3d`), split at the first `'='`: trim both `key` and `value`. If `key` is non-empty, yield `Some` containing an `IniEntry` with the active `section`, `key`, and `value`.
  - Malformed lines without `'='` or with empty keys are skipped.
- Return `None` at end of input.
- `first_and_last_entry(src)` scans all entries and returns `(first, last)` simultaneously while retaining both borrowed `IniEntry` views across repeated `next_entry` calls.

## Constraints
- **Zero allocation**: Do not allocate heap memory (no dynamic `String` or `Vec` allocations or allocator usage).
- **Borrowed views required**: `IniEntry` and `IniScanner` MUST hold borrowed string slices matching the target API contract. Returning index offsets instead of borrowed slices is forbidden.
- **No `unsafe`**.

## Faro API Contract
```faro
pub view struct IniEntry {
    pub section: str,
    pub key: str,
    pub value: str,
}

pub view struct IniScanner {
    src: str,
    pos: usize,
    section: str,
}

impl IniScanner {
    pub fn new(src: str) -> IniScanner
    pub fn next_entry(inout self) -> Option<IniEntry>
}

pub fn first_and_last_entry(src: str) -> (Option<IniEntry>, Option<IniEntry>)
```

## Rust API Contract
```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IniEntry<'a> {
    pub section: &'a str,
    pub key: &'a str,
    pub value: &'a str,
}

pub struct IniScanner<'a> {
    src: &'a str,
    pos: usize,
    section: &'a str,
}

impl<'a> IniScanner<'a> {
    pub fn new(src: &'a str) -> Self
    pub fn next_entry(&mut self) -> Option<IniEntry<'a>>
}

pub fn first_and_last_entry<'a>(src: &'a str) -> (Option<IniEntry<'a>>, Option<IniEntry<'a>>)
```
