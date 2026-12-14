# Problem a05: Verified Bounded Ring Buffer

## Goal
Implement a fixed-capacity FIFO ring buffer of `i64` values backed by a pre-allocated `Vec<i64>` with design-by-contract pre/postconditions and rollback invariants on failure.

## Behavior Requirements
- `RingErr` has variants `Full` and `Empty`.
- `RingBuf` stores `data: Vec<i64>`, `head: usize`, `len: usize`, and `cap: usize`.
- `RingBuf.new(cap)`:
  - Requires `cap > 0`.
  - Pre-populates `data` with `cap` zero entries so `push` and `pop` do not allocate.
  - Ensures `result.len() == 0 && result.capacity() == cap`.
- `len(self)` returns the current number of stored elements.
- `capacity(self)` returns `self.cap`.
- `push(inout self, val)`:
  - If `self.len == self.cap`, fail with `RingErr.Full` leaving `self.len` unchanged (`onfail self.len() == old(self.len())`).
  - Otherwise write `val` at `(self.head + self.len) % self.cap`, increment `self.len` by `1`, and ensure `self.len() == old(self.len()) + 1`.
- `pop(inout self) -> i64 ! RingErr`:
  - If `self.len == 0`, fail with `RingErr.Empty` leaving `self.len` unchanged (`onfail self.len() == old(self.len())`).
  - Otherwise read `val = self.data[self.head]`, advance `self.head = (self.head + 1) % self.cap`, decrement `self.len` by `1`, ensure `self.len() == old(self.len()) - 1`, and return `val`.

## Faro API Contract
```faro
pub enum RingErr {
    Full,
    Empty,
}

pub struct RingBuf {
    data: Vec<i64>,
    head: usize,
    len: usize,
    cap: usize,
}

impl RingBuf {
    pub fn new(cap: usize) -> RingBuf uses [Alloc]
    contract {
        require cap > 0
        ensure result.len() == 0 && result.capacity() == cap
    }

    pub fn len(self) -> usize

    pub fn capacity(self) -> usize

    pub fn push(inout self, val: i64) -> () ! RingErr
    contract {
        ensure self.len() == old(self.len()) + 1
        onfail self.len() == old(self.len())
    }

    pub fn pop(inout self) -> i64 ! RingErr
    contract {
        ensure self.len() == old(self.len()) - 1
        onfail self.len() == old(self.len())
    }
}
```

## Rust / Zig Baseline Notes
- **Rust**: Use a `Vec<i64>` initialized to length `cap` with `0i64`, `debug_assert!` for contract checks, and `Result<(), RingErr>` / `Result<i64, RingErr>`.
- **Zig**: Allocate a fixed slice `[]i64` of length `cap` via `Allocator` in `init` and return `RingErr!void` / `RingErr!i64` from `push` / `pop`.
