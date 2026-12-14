# Problem s03: Fixed-Window Rate Limiter with Clock Capability

## Goal
Implement a fixed-window rate limiter using the `Clock` capability with design-by-contract quota bounds and rollback guarantees when a request exceeds the window limit.

## Behavior Requirements
- `RateErr` has variants `InvalidConfig` and `Exceeded`.
- `RateWindow` has `pub limit: u64`, `pub window_ms: u64`, `pub window_start: u64`, and `pub used: u64`.
- `RateWindow.new(limit, window_ms)`:
  - If `limit == 0 || window_ms == 0`, fail with `RateErr.InvalidConfig`.
  - Otherwise return `RateWindow(limit: limit, window_ms: window_ms, window_start: Clock.now(), used: 0)`.
- `RateWindow.allow(inout self, cost) -> u64 ! RateErr uses [Clock]`:
  - Requires `cost > 0`.
  - Reads `now = Clock.now()`.
  - Determines whether the current window has expired (`now >= self.window_start + self.window_ms`).
  - Computes candidate usage: if expired, `next_used = cost` and `next_start = now`; otherwise `next_used = self.used + cost` and `next_start = self.window_start`.
  - If `next_used > self.limit`, fail with `RateErr.Exceeded` **without** mutating `self.used` or `self.window_start` (satisfying `onfail`).
  - Otherwise update `self.window_start = next_start`, `self.used = next_used`, and return remaining quota `self.limit - self.used`.

## Faro API Contract
```faro
pub enum RateErr {
    InvalidConfig,
    Exceeded,
}

pub struct RateWindow {
    pub limit: u64,
    pub window_ms: u64,
    pub window_start: u64,
    pub used: u64,
}

impl RateWindow {
    pub fn new(limit: u64, window_ms: u64) -> RateWindow ! RateErr uses [Clock]

    pub fn allow(inout self, cost: u64) -> u64 ! RateErr uses [Clock]
    contract {
        require cost > 0
        ensure self.used <= self.limit
        ensure result == self.limit - self.used
        onfail self.used == old(self.used)
        onfail self.window_start == old(self.window_start)
    }
}
```

## Rust / Zig Baseline Notes
- **Rust**: Inject a `Clock` trait (`fn now(&self) -> u64`), check `next_used > self.limit` (or `checked_add`) before mutating `self`, and assert invariants in tests.
- **Zig**: Inject a clock source, return `RateErr!RateWindow` / `RateErr!u64`, and guard against integer overflow on `self.used + cost`.
