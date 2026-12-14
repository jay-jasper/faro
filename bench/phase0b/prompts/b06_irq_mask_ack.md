# Problem b06: Interrupt Controller Mask and Acknowledge

## Goal
Implement a memory-mapped 32-line interrupt controller driver that unmasks/masks individual IRQ lines and acknowledges the lowest-numbered enabled pending interrupt.

## Behavior Requirements
- `IrqRegs` is a C-layout (`@repr(C)`) register block of size 12 bytes:
  - Offset 0: `pending` (`Volatile<u32>`), bitmask of pending IRQ lines.
  - Offset 4: `enable` (`Volatile<u32>`), bitmask of unmasked IRQ lines (`1` = enabled).
  - Offset 8: `ack` (`Volatile<u32>`), write-1-to-acknowledge register.
- `IrqCtrl` holds exclusive (`unique`) ownership of `Mmio<IrqRegs>`.
- `IrqCtrl.map_at(base_addr)` maps `IrqRegs` at `base_addr` using `Hardware.map`.
- `unmask(inout self, irq: u8)`: if `irq < 32`, reads `enable` and writes `cur | (1 << u32.from_u8(irq))`. (No-op if `irq >= 32`.)
- `mask(inout self, irq: u8)`: if `irq < 32`, reads `enable` and clears bit `irq` (e.g., `cur & ((1 << u32.from_u8(irq)) ^ 0xffff_ffff)` in Faro). (No-op if `irq >= 32`.)
- `ack_highest_pending(inout self) -> Option<u8>`:
  - Reads `pend = self.regs.pending.read()` and `en = self.regs.enable.read()`.
  - Computes `active = pend & en`. If `active == 0`, returns `None`.
  - Otherwise finds the lowest set bit `bit` in `0..32` where `(active & (1 << bit)) != 0`, writes `1 << bit` to `self.regs.ack`, and returns `Some(u8.from_u32(bit))`.
- `discard(take self)` consumes the unique `IrqCtrl`.

## Faro API Contract
```faro
@repr(C)
pub struct IrqRegs {
    pub pending: Volatile<u32>,
    pub enable: Volatile<u32>,
    pub ack: Volatile<u32>,
}

comptime { assert(size_of(IrqRegs) == 12) }

pub unique struct IrqCtrl {
    regs: Mmio<IrqRegs>,
}

impl IrqCtrl {
    pub fn map_at(base_addr: usize) -> IrqCtrl uses [Hardware]
    pub fn unmask(inout self, irq: u8) uses [Hardware]
    pub fn mask(inout self, irq: u8) uses [Hardware]
    pub fn ack_highest_pending(inout self) -> Option<u8> uses [Hardware]
    pub fn discard(take self)
}
```

## Rust / Zig Baseline Notes
- **Rust**: Guard `irq < 32` before shifting `1u32 << irq` to avoid shift overflow, and iterate `0..32` (or use `active.trailing_zeros()`) to locate the lowest pending bit.
- **Zig**: Guard `irq < 32` and cast `u5` (`@intCast`) for `u32` shifts, or scan `0..32` on `*volatile IrqRegs`.
