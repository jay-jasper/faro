# Problem a05: Verified Bounded Ring Buffer

## Goal
Implement a fixed-capacity FIFO ring buffer of `i64` values backed by a pre-allocated `Vec<i64>` with design-by-contract pre/postconditions and rollback invariants on failure.

## Behavior Requirements
- `RingErr` has variants `Full` and `Empty`.
- `RingBuf` stores `data: Vec<i64>`, `head: usize`, `len: usize`, and `limit: usize` with structural invariants `limit > 0`, `data.len() == limit`, `head < limit`, and `len <= limit`.
- `RingBuf.new(limit)`:
  - Requires `limit > 0`.
  - Pre-populates `data` with `limit` zero entries so `push` and `pop` do not allocate.
  - Ensures `result.len() == 0 && result.capacity() == limit`.
- `len(self)` returns the current number of stored elements.
- `capacity(self)` returns `self.limit`.
- `push(inout self, val)`:
  - If `self.len == self.limit`, fail with `RingErr.Full` leaving `self.len` unchanged (`onfail self.len() == old(self.len())`).
  - Otherwise write `val` at `(self.head + self.len) % self.limit`, increment `self.len` by `1`, and ensure `self.len() == old(self.len()) + 1`.
- `pop(inout self) -> i64 ! RingErr`:
  - If `self.len == 0`, fail with `RingErr.Empty` leaving `self.len` unchanged (`onfail self.len() == old(self.len())`).
  - Otherwise read `val = self.data[self.head]`, advance `self.head = (self.head + 1) % self.limit`, decrement `self.len` by `1`, ensure `self.len() == old(self.len()) - 1`, and return `val`.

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
    limit: usize,
    invariant limit > 0
    invariant data.len() == limit
    invariant head < limit
    invariant len <= limit
}

impl RingBuf {
    pub fn new(limit: usize) -> RingBuf uses [Alloc]
    contract {
        require limit > 0
        ensure result.len() == 0 && result.capacity() == limit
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
- **Rust**: Use a `Vec<i64>` initialized to length `limit` with `0i64`, `debug_assert!` for contract/invariant checks, and `Result<(), RingErr>` / `Result<i64, RingErr>`.
- **Zig**: Allocate a fixed slice `[]i64` of length `limit` via `Allocator` in `init` and return `RingErr!void` / `RingErr!i64` from `push` / `pop`.
