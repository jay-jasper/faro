# Problem s07: Stateful Circuit Breaker with Clock Cooldown

## Goal
Implement a `Closed` / `Open` / `HalfOpen` circuit breaker using `Clock` and `Downstream` capabilities with design-by-contract postconditions on successful calls.

## Behavior Requirements
- `BreakerState` has variants `Closed`, `Open`, `HalfOpen`.
- `BreakerErr` has variants `CircuitOpen`, `CallFailed`, and `InvalidConfig`.
- `CircuitBreaker` has fields:
  - `pub state: BreakerState`
  - `pub failures: u32`
  - `pub failure_threshold: u32`
  - `pub open_until_ms: u64`
  - `pub cooldown_ms: u64`
- `Downstream` capability defines `fn invoke(inout self, req: u64) -> u64 ! BreakerErr`.
- `CircuitBreaker.new(failure_threshold, cooldown_ms)`:
  - If `failure_threshold == 0 || cooldown_ms == 0`, fail with `BreakerErr.InvalidConfig`.
  - Otherwise return `CircuitBreaker` initialized to `state: BreakerState.Closed`, `failures: 0`, `open_until_ms: 0`.
- `CircuitBreaker.call(inout self, req) -> u64 ! BreakerErr uses [Clock, Downstream]`:
  - Read `now = Clock.now()`.
  - If `self.state == BreakerState.Open`:
    - If `now < self.open_until_ms`, fail immediately with `BreakerErr.CircuitOpen` without invoking `Downstream`.
    - Otherwise transition `self.state = BreakerState.HalfOpen` before calling `Downstream`.
  - Invoke `Downstream.invoke(req)`:
    - On `Ok(v)`: reset `self.state = BreakerState.Closed`, `self.failures = 0`, `self.open_until_ms = 0`, and return `v` (satisfying `ensure`).
    - On `Err(_)`:
      - If previously `HalfOpen` or `self.failures + 1 >= self.failure_threshold`: set `self.state = BreakerState.Open`, `self.failures = self.failures + 1`, `self.open_until_ms = now + self.cooldown_ms`, and fail with `BreakerErr.CallFailed`.
      - Otherwise increment `self.failures = self.failures + 1` and fail with `BreakerErr.CallFailed`.

## Faro API Contract
```faro
pub enum BreakerState {
    Closed,
    Open,
    HalfOpen,
}

pub enum BreakerErr {
    CircuitOpen,
    CallFailed,
    InvalidConfig,
}

pub struct CircuitBreaker {
    pub state: BreakerState,
    pub failures: u32,
    pub failure_threshold: u32,
    pub open_until_ms: u64,
    pub cooldown_ms: u64,
}

pub cap Downstream {
    fn invoke(inout self, req: u64) -> u64 ! BreakerErr
}

impl CircuitBreaker {
    pub fn new(failure_threshold: u32, cooldown_ms: u64) -> CircuitBreaker ! BreakerErr

    pub fn call(inout self, req: u64) -> u64 ! BreakerErr uses [Clock, Downstream]
    contract {
        ensure self.state == BreakerState.Closed
        ensure self.failures == 0
    }
}
```

## Rust / Zig Baseline Notes
- **Rust**: Derive `PartialEq, Eq, Clone, Copy` on `BreakerState`, pass `&Clock` and `&mut Downstream`, and assert the success postconditions in tests.
- **Zig**: Use an enum `BreakerState`, return `BreakerErr!u64`, and update state transitions before returning errors.
