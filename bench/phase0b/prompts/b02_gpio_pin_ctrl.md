# Problem b02: Memory-Mapped GPIO Pin Controller

## Goal
Implement a memory-mapped GPIO port driver supporting direction configuration, atomic/masked pin output updates, and input pin state reads over 32-bit volatile registers.

## Behavior Requirements
- `GpioRegs` is a C-layout (`@repr(C)`) register block of size 12 bytes:
  - Offset 0 (4 bytes): `dir` (`Volatile<u32>`), pin direction bitmask (`1` = output, `0` = input).
  - Offset 4 (4 bytes): `out` (`Volatile<u32>`), output latch register.
  - Offset 8 (4 bytes): `input` (`Volatile<u32>`), input state register.
- `GpioPort` holds exclusive (`unique`) ownership of `Mmio<GpioRegs>`.
- `GpioPort.map_at(base_addr)` maps `GpioRegs` at `base_addr` inside `unsafe { Hardware.map(base_addr) }`.
- `set_output_mask(inout self, mask)` reads the current `dir` register and writes `cur | mask`.
- `write_pins(inout self, mask, high)` reads the current `out` register; if `high` is `true`, sets the bits in `mask` (`cur | mask`), otherwise clears the bits in `mask` (e.g., `cur & (mask ^ 0xffff_ffff)` in Faro).
- `read_pins(self)` reads and returns `self.regs.input.read()`.
- `discard(take self)` consumes the unique `GpioPort`.

## Faro API Contract
```faro
@repr(C)
pub struct GpioRegs {
    pub dir: Volatile<u32>,
    pub out: Volatile<u32>,
    pub input: Volatile<u32>,
}

comptime { assert(size_of(GpioRegs) == 12) }

pub unique struct GpioPort {
    regs: Mmio<GpioRegs>,
}

impl GpioPort {
    pub fn map_at(base_addr: usize) -> GpioPort uses [Hardware]
    pub fn set_output_mask(inout self, mask: u32) uses [Hardware]
    pub fn write_pins(inout self, mask: u32, high: bool) uses [Hardware]
    pub fn read_pins(self) -> u32 uses [Hardware]
    pub fn discard(take self)
}
```

## Rust / Zig Baseline Notes
- **Rust**: Use `#[repr(C)]` with `u32` volatile MMIO accessors (`read_volatile`/`write_volatile` on raw pointers inside `unsafe` blocks) and `!mask` bitwise inversion.
- **Zig**: Use `extern struct` with `u32` fields accessed through `*volatile GpioRegs` and bitwise negation `~mask`.
