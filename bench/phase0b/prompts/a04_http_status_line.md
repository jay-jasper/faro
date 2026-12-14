# Problem a04: Zero-Alloc HTTP Status Line Parser

## Goal
Implement a zero-allocation parser for HTTP/1.x response status lines that extracts the minor version, numeric status code, and reason phrase as a borrowed view.

## Behavior Requirements
- `HttpLineErr` has variants `Empty`, `BadVersion`, `BadStatusCode`, and `MissingReason`.
- `StatusLine` is a `view struct` holding `pub minor_ver: u8`, `pub code: u16`, and `pub reason: str`.
- `parse_status_line(line)` operates without heap allocation (`uses []`):
  - Trim leading/trailing ASCII whitespace (space, `\t`, `\r`, `\n`). If empty after trimming, fail with `HttpLineErr.Empty`.
  - Line must start with `"HTTP/1.0 "` (`minor_ver = 0`) or `"HTTP/1.1 "` (`minor_ver = 1`); otherwise fail with `HttpLineErr.BadVersion`.
  - Immediately after the space, parse a 3-digit decimal status code followed by ASCII space (`' '`). The code must consist of exactly 3 ASCII digits in `100..=599`; otherwise fail with `HttpLineErr.BadStatusCode`.
  - After the space following the status code, trim leading/trailing ASCII whitespace from the remainder to obtain `reason`. If `reason` is empty, fail with `HttpLineErr.MissingReason`.
  - Return `StatusLine(minor_ver: ..., code: ..., reason: ...)`.

## Faro API Contract
```faro
pub enum HttpLineErr {
    Empty,
    BadVersion,
    BadStatusCode,
    MissingReason,
}

pub view struct StatusLine {
    pub minor_ver: u8,
    pub code: u16,
    pub reason: str,
}

pub fn parse_status_line(line: str) -> StatusLine ! HttpLineErr
```

## Rust / Zig Baseline Notes
- **Rust**: Define `pub struct StatusLine<'a>` with `reason: &'a str` and parse using byte slicing with zero allocation.
- **Zig**: Define `pub const StatusLine = struct { minor_ver: u8, code: u16, reason: []const u8 };` returning `HttpLineErr!StatusLine`.
