# Problem a08: Bracket Balance and Nesting Depth Validator

## Goal
Implement a bracket validator for `()`, `[]`, and `{}` delimiters that reports whether the input string is balanced and records the maximum valid nesting depth reached.

## Behavior Requirements
- `BalanceReport` has `pub balanced: bool` and `pub max_depth: usize`.
- `check_brackets(input)` scans `input.bytes()` using a stack (`Vec<u8>`):
  - Non-bracket bytes are ignored.
  - On `'('` (`0x28`), `'['` (`0x5b`), or `'{'` (`0x7b`), push the opening byte onto the stack and update `max_depth` if `stack.len() > max_depth`.
  - On `')'` (`0x29`), `']'` (`0x5d`), or `'}'` (`0x7d`), pop the top of the stack: if the stack is empty or the popped byte is not the matching opener, return `BalanceReport(balanced: false, max_depth: max_depth)` immediately.
  - After scanning all bytes, return `BalanceReport(balanced: stack.is_empty(), max_depth: max_depth)`.

## Faro API Contract
```faro
pub struct BalanceReport {
    pub balanced: bool,
    pub max_depth: usize,
}

pub fn check_brackets(input: str) -> BalanceReport uses [Alloc]
```

## Rust / Zig Baseline Notes
- **Rust**: Use a `Vec<u8>` stack over `input.as_bytes()`.
- **Zig**: Use `std.ArrayList(u8)` (or `ArrayListUnmanaged(u8)`) with an explicit `Allocator`.
