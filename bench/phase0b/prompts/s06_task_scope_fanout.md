# Problem s06: Structured Concurrency Fan-Out Aggregator

## Goal
Implement a structured-concurrency fan-out aggregator using `task.scope` that fetches per-ID values via `WorkerApi`, performs parallel scaling work, and propagates worker failure cleanly.

## Behavior Requirements
- `FanoutErr` has variant `WorkerFailed`.
- `WorkerApi` capability defines `fn fetch_part(self, id: u64) -> u64 ! FanoutErr uses [Async]`.
- `fanout_sum(ids, scale) -> u64 ! FanoutErr uses [Alloc, Async, WorkerApi]`:
  - Uses `task.scope(|s| { ... }).await` to run:
    - An async task spawned with `s.spawn(|| ...)` for each `id` in `ids` (or iterating `ids` inside spawned async tasks) that calls `WorkerApi.fetch_part(id).await`, adding `val` to a running `raw_sum` on `Ok(val)` and recording `first_err = Some(e)` if `Err(e)` occurs.
    - A CPU-parallel task spawned with `s.spawn_parallel(|| ...)` that computes a scaling adjustment or checksum contribution (e.g., `bonus = scale * u64.from_usize(ids.len())`).
  - After `task.scope(...).await` finishes, if any worker recorded `Err(e)`, fail with `e`; otherwise return `raw_sum + bonus` (`raw_sum + scale * u64.from_usize(ids.len())`).
  - Note: For `ids` empty, returns `0` without errors.

## Faro API Contract
```faro
pub enum FanoutErr {
    WorkerFailed,
}

pub cap WorkerApi {
    fn fetch_part(self, id: u64) -> u64 ! FanoutErr uses [Async]
}

pub fn fanout_sum(ids: Slice<u64>, scale: u64) -> u64 ! FanoutErr uses [Alloc, Async, WorkerApi]
```

## Rust / Zig Baseline Notes
- **Rust**: Collect results from a scoped task group (`std::thread::scope` or `tokio::task::JoinSet`) over `WorkerApi`, short-circuiting or propagating the first `FanoutErr` after scope completion.
- **Zig**: Spawn worker tasks or iterate deterministically with an `errdefer`/status capture, returning `FanoutErr!u64`.
