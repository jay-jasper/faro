# Problem s08: Unique Lease Guard with Deterministic LIFO Unwind

## Goal
Implement a linear `unique` resource lease whose `discard` method logs release events via a `LeaseLog` capability, guaranteeing deterministic LIFO cleanup on both normal exit and error propagation.

## Behavior Requirements
- `LeaseErr` has variants `AcquireFailed` and `StepFailed`.
- `LeaseLog` capability defines `fn record_release(inout self, id: u64)`.
- `ResourceLease` is a `unique struct` holding `pub id: u64`.
- `ResourceLease.acquire(id)`:
  - If `id == 0`, fail with `LeaseErr.AcquireFailed`.
  - Otherwise return `ResourceLease(id: id)`.
- `ResourceLease.discard(take self) uses [LeaseLog]`:
  - Calls `LeaseLog.record_release(self.id)`.
- `with_two_leases(id1, id2, fail_step) -> u64 ! LeaseErr uses [LeaseLog]`:
  - Acquires `l1 = ResourceLease.acquire(id1)?`.
  - Acquires `l2 = ResourceLease.acquire(id2)?` (note: if `id2 == 0` fails here, `l1` must still be discarded automatically!).
  - If `fail_step` is `true`, fail with `LeaseErr.StepFailed` (discarding `l2` then `l1` in LIFO order).
  - Otherwise explicitly call `l2.discard()`, then `l1.discard()`, and return `id1 + id2`.

## Faro API Contract
```faro
pub enum LeaseErr {
    AcquireFailed,
    StepFailed,
}

pub cap LeaseLog {
    fn record_release(inout self, id: u64)
}

pub unique struct ResourceLease {
    pub id: u64,
}

impl ResourceLease {
    pub fn acquire(id: u64) -> ResourceLease ! LeaseErr
    pub fn discard(take self) uses [LeaseLog]
}

pub fn with_two_leases(id1: u64, id2: u64, fail_step: bool) -> u64 ! LeaseErr uses [LeaseLog]
```

## Rust / Zig Baseline Notes
- **Rust**: Because `Drop::drop(&mut self)` cannot carry a `&mut LeaseLog` capability without storing a reference/Rc in the guard, explicitly call `discard` or model a scoped guard holding `&mut dyn LeaseLog` (or `RefCell`).
- **Zig**: Use `defer l1.discard(log)` and `defer l2.discard(log)` so LIFO cleanup runs deterministically on both `return` and `try` error unwinds.
