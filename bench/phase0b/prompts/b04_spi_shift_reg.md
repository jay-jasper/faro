# Problem b04: SPI Master Shift-Register Transfer

## Goal
Implement a memory-mapped SPI master byte-transfer driver that waits for TX-empty before writing an outgoing byte and waits for RX-ready before reading the shifted-in byte.

## Behavior Requirements
- `SpiRegs` is a C-layout (`@repr(C)`) register block of size 16 bytes:
  - Offset 0: `ctrl` (`Volatile<u32>`).
  - Offset 4: `status` (`Volatile<u32>`), bit 0 (`0x01`) = `TX_EMPTY`, bit 1 (`0x02`) = `RX_READY`.
  - Offset 8: `tx` (`Volatile<u32>`), transmit data register (low 8 bits).
  - Offset 12: `rx` (`Volatile<u32>`), receive data register (low 8 bits).
- `SpiMaster` holds exclusive (`unique`) ownership of `Mmio<SpiRegs>`.
- `SpiMaster.map_at(base_addr)` maps `SpiRegs` at `base_addr` using `Hardware.map`.
- `transfer_byte(inout self, out_byte: u8) -> u8`:
  - Poll `self.regs.status.read()` until `(st & 0x01) != 0`.
  - Write `u32.from_u8(out_byte)` to `self.regs.tx`.
  - Poll `self.regs.status.read()` until `(st & 0x02) != 0`.
  - Read `raw = self.regs.rx.read()` and return `u8.from_u32(raw & 0xff)`.
- `discard(take self)` consumes the unique `SpiMaster`.

## Faro API Contract
```faro
@repr(C)
pub struct SpiRegs {
    pub ctrl: Volatile<u32>,
    pub status: Volatile<u32>,
    pub tx: Volatile<u32>,
    pub rx: Volatile<u32>,
}

comptime { assert(size_of(SpiRegs) == 16) }

pub unique struct SpiMaster {
    regs: Mmio<SpiRegs>,
}

impl SpiMaster {
    pub fn map_at(base_addr: usize) -> SpiMaster uses [Hardware]
    pub fn transfer_byte(inout self, out_byte: u8) -> u8 uses [Hardware]
    pub fn discard(take self)
}
```

## Rust / Zig Baseline Notes
- **Rust**: Convert `out_byte as u32` when writing `tx` and `(raw & 0xff) as u8` when reading `rx`, using volatile MMIO reads/writes.
- **Zig**: Widen `out_byte` via `@as(u32, out_byte)` and narrow `rx` via `@truncate(u8, raw & 0xff)` on `*volatile SpiRegs`.
