# Problem s05: Bounded Exponential-Backoff Retry RPC Client

## Goal
Implement an async RPC retry helper using `RpcClient` and `Sleeper` capabilities that retries transient errors with doubling backoff up to `max_attempts`, and aborts immediately on fatal errors.

## Behavior Requirements
- `RpcErr` has variants `Transient`, `Fatal`, and `InvalidConfig`.
- `RpcClient` capability defines `fn send(inout self, payload: u64) -> u64 ! RpcErr uses [Async]`.
- `Sleeper` capability defines `fn sleep_ms(inout self, ms: u64) uses [Async]`.
- `call_with_retry(payload, max_attempts, base_backoff_ms) -> u64 ! RpcErr uses [Async, RpcClient, Sleeper]`:
  - If `max_attempts == 0`, fail immediately with `RpcErr.InvalidConfig`.
  - Attempt up to `max_attempts` calls to `RpcClient.send(payload).await`:
    - On `Ok(v)`, return `v`.
    - On `Err(RpcErr.Fatal)`, fail immediately with `RpcErr.Fatal` without sleeping.
    - On `Err(RpcErr.InvalidConfig)`, fail immediately with `RpcErr.InvalidConfig` without sleeping.
    - On `Err(RpcErr.Transient)`:
      - If this was the final attempt (`attempt + 1 == max_attempts`), fail with `RpcErr.Transient` without sleeping after the last attempt.
      - Otherwise sleep `delay` ms via `Sleeper.sleep_ms(delay).await` (starting at `delay = base_backoff_ms`, doubling `delay = delay * 2` after each sleep) and continue to the next attempt.

## Faro API Contract
```faro
pub enum RpcErr {
    Transient,
    Fatal,
    InvalidConfig,
}

pub cap RpcClient {
    fn send(inout self, payload: u64) -> u64 ! RpcErr uses [Async]
}

pub cap Sleeper {
    fn sleep_ms(inout self, ms: u64) uses [Async]
}

pub fn call_with_retry(
    payload: u64,
    max_attempts: u32,
    base_backoff_ms: u64,
) -> u64 ! RpcErr uses [Async, RpcClient, Sleeper]
```

## Rust / Zig Baseline Notes
- **Rust**: Pass `&mut C` (`RpcClient`) and `&mut S` (`Sleeper`) trait objects or generics and return `Result<u64, RpcErr>`.
- **Zig**: Pass client and sleeper interfaces and return `RpcErr!u64`.
