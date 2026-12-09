# Problem p03: Zero-Alloc HTTP Header Parser

## Goal
Implement a zero-allocation HTTP header line parser and multi-line header lookup function that returns borrowed `str` / `&'a str` views and typed errors.

## Behavior Requirements
- `parse_header_line(line)` trims leading/trailing ASCII whitespace (including `\r` and `\n`) from `line`:
  - If the trimmed line is empty, fail with `HeaderErr.EmptyLine`.
  - Find the first `':'` (`0x3a`). If no `':'` is present, fail with `HeaderErr.MissingColon`.
  - Slice the substring before the first `':'` and trim whitespace to obtain `name`. If `name` is empty, fail with `HeaderErr.EmptyName`.
  - Slice the substring after the first `':'` and trim whitespace to obtain `value` (may be empty).
  - Return `Header(name: name, value: value)`.
- `find_header_value(block, target_name)` scans `'\n'` (`0x0a`)-delimited lines in `block` without allocating, parses each line with `parse_header_line` (ignoring empty or malformed lines), and returns `Some(h.value)` for the first valid header where `h.name` equals `target_name` (`h.name.eq(target_name)` in Faro, `h.name == target_name` in Rust), or `None` if no match is found.

## Constraints
- **Zero allocation**: Do not allocate `String` or `Vec`, and do not declare `uses [Alloc]`.
- **Borrowed views required**: `Header` MUST be a `view struct` holding `str` in Faro (`&'a str` in Rust). Do not return index pairs instead of slices.
- **Typed errors required**: Use `Header ! HeaderErr` in Faro (`Result<Header<'a>, HeaderErr>` in Rust).
- **No `unsafe`**.

## Faro API Contract
```faro
pub enum HeaderErr {
    EmptyLine,
    MissingColon,
    EmptyName,
}

pub view struct Header {
    pub name: str,
    pub value: str,
}

pub fn parse_header_line(line: str) -> Header ! HeaderErr

pub fn find_header_value(block: str, target_name: str) -> Option<str>
```

## Rust API Contract
```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeaderErr {
    EmptyLine,
    MissingColon,
    EmptyName,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header<'a> {
    pub name: &'a str,
    pub value: &'a str,
}

pub fn parse_header_line<'a>(line: &'a str) -> Result<Header<'a>, HeaderErr>

pub fn find_header_value<'a>(block: &'a str, target_name: &str) -> Option<&'a str>
```
