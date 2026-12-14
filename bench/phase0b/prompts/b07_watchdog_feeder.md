# Problem b07: Watchdog Timer Lock, Arm, and Feed

## Goal
Implement a lock-protected hardware watchdog timer driver that unlocks the register bank with a magic key before loading, kicking (feeding), or disabling the watchdog, and relocks afterward.

## Behavior Requirements
- `WdtRegs` is a C-layout (`@repr(C)`) register block of size 16 bytes:
  - Offset 0: `lock` (`Volatile<u32>`). Writing `0x1ACC_E551` unlocks writes; writing `0` relocks.
  - Offset 4: `load` (`Volatile<u32>`), watchdog reload count.
  - Offset 8: `ctrl` (`Volatile<u32>`), `1` = enabled, `0` = disabled.
  - Offset 12: `feed` (`Volatile<u32>`), writing `0xCAFE_BABE` resets the countdown.
- `WdtErr` has variant `ZeroTimeout`.
- `Watchdog` holds exclusive (`unique`) ownership of `Mmio<WdtRegs>`.
- `Watchdog.enable(base_addr, timeout_ticks)`:
  - If `timeout_ticks == 0`, fail with `WdtErr.ZeroTimeout` before any MMIO writes.
  - Map `WdtRegs` at `base_addr`, write `0x1ACC_E551` to `lock`, write `timeout_ticks` to `load`, write `1` to `ctrl`, then write `0` to `lock`, and return `Watchdog`.
- `kick(inout self)`:
  - Write `0x1ACC_E551` to `lock`, write `0xCAFE_BABE` to `feed`, then write `0` to `lock`.
- `disable(take self)`:
  - Write `0x1ACC_E551` to `lock`, write `0` to `ctrl`, then write `0` to `lock`, and call `self.discard()`.
- `discard(take self)` consumes the unique `Watchdog` handle cleanly.

## Faro API Contract
```faro
@repr(C)
pub struct WdtRegs {
    pub lock: Volatile<u32>,
    pub load: Volatile<u32>,
    pub ctrl: Volatile<u32>,
    pub feed: Volatile<u32>,
}

comptime { assert(size_of(WdtRegs) == 16) }

pub enum WdtErr {
    ZeroTimeout,
}

pub unique struct Watchdog {
    regs: Mmio<WdtRegs>,
}

impl Watchdog {
    pub fn enable(base_addr: usize, timeout_ticks: u32) -> Watchdog ! WdtErr uses [Hardware]
    pub fn kick(inout self) uses [Hardware]
    pub fn disable(take self) uses [Hardware]
    pub fn discard(take self)
}
```

## Rust / Zig Baseline Notes
- **Rust**: Validate `timeout_ticks != 0` before mapping/writing, perform volatile writes in exact `lock -> payload -> relock` order, and consume `self` by value in `disable(self)`.
- **Zig**: Return `WdtErr!Watchdog` from `enable`, and perform ordered volatile writes to `WdtRegs` in `enable`, `kick`, and `disable`.
