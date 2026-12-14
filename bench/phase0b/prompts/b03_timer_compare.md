# Problem b03: Hardware Timer Compare and Oneshot Polling

## Goal
Implement a memory-mapped hardware timer driver that arms a one-shot compare deadline using wrapping 32-bit addition and polls/acknowledges timer expiration.

## Behavior Requirements
- `TimerRegs` is a C-layout (`@repr(C)`) register block of size 16 bytes:
  - Offset 0: `ctrl` (`Volatile<u32>`), bit 0 enables the timer (`0x01`).
  - Offset 4: `count` (`Volatile<u32>`), free-running hardware tick counter.
  - Offset 8: `compare` (`Volatile<u32>`), compare target register.
  - Offset 12: `status` (`Volatile<u32>`), bit 0 (`0x01`) is write-1-to-clear (`W1C`) compare match flag.
- `TimerDev` holds exclusive (`unique`) ownership of `Mmio<TimerRegs>`.
- `TimerDev.map_at(base_addr)` maps `TimerRegs` at `base_addr` using `Hardware.map`.
- `arm_oneshot(inout self, ticks)`:
  - Reads `now = self.regs.count.read()`.
  - Computes `deadline = now.wrapping_add(ticks)` and writes it to `compare`.
  - Clears any stale status flag by writing `1` to `status`.
  - Enables the timer by writing `1` to `ctrl`.
- `poll_expired(inout self) -> bool`:
  - Reads `st = self.regs.status.read()`.
  - If `(st & 1) != 0`, acknowledges the interrupt flag by writing `1` to `status` and returns `true`; otherwise returns `false`.
- `discard(take self)` consumes the unique `TimerDev`.

## Faro API Contract
```faro
@repr(C)
pub struct TimerRegs {
    pub ctrl: Volatile<u32>,
    pub count: Volatile<u32>,
    pub compare: Volatile<u32>,
    pub status: Volatile<u32>,
}

comptime { assert(size_of(TimerRegs) == 16) }

pub unique struct TimerDev {
    regs: Mmio<TimerRegs>,
}

impl TimerDev {
    pub fn map_at(base_addr: usize) -> TimerDev uses [Hardware]
    pub fn arm_oneshot(inout self, ticks: u32) uses [Hardware]
    pub fn poll_expired(inout self) -> bool uses [Hardware]
    pub fn discard(take self)
}
```

## Rust / Zig Baseline Notes
- **Rust**: Use `u32::wrapping_add` for wrap-safe deadline calculation and `core::ptr::{read_volatile, write_volatile}` on the `#[repr(C)]` register block.
- **Zig**: Use `+%` (`@addWithOverflow` / wrapping addition) on `u32` and `*volatile TimerRegs`.
