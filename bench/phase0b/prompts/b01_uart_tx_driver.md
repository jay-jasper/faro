# Problem b01: NS16550 UART TX Driver

## Goal
Implement a memory-mapped NS16550-compatible UART transmit driver that polls the Line Status Register (`LSR`) before writing each byte to the Transmitter Holding Register (`THR`), and emits a string over an abstract UART capability.

## Behavior Requirements
- `UartRegs` is a C-layout (`@repr(C)`) register block of total size 6 bytes:
  - Offset 0 (1 byte): `thr` (`Volatile<u8>`), Transmitter Holding Register.
  - Offsets 1..5 (4 bytes): reserved padding (`[u8; 4]`).
  - Offset 5 (1 byte): `lsr` (`Volatile<u8>`), Line Status Register.
- `UartTx` wraps exclusive ownership (`unique`) of the mapped `Mmio<UartRegs>` handle.
- `UartTx.map_at(base_addr)` maps `UartRegs` at `base_addr` inside an `unsafe` hardware block and returns `UartTx`.
- `UartTx` implements `Uart.write_byte(b)`:
  - Loop reading `self.regs.lsr.read()` until `(lsr & 0x20) != 0` (TX holding register empty).
  - Write `b` via `self.regs.thr.write(b)`.
- `uart_send_str(base_addr, msg)` maps a `UartTx`, binds it via `with { Uart: inout dev }`, writes every byte of `msg.bytes()` via `Uart.write_byte(b)`, and explicitly discards `dev`.
- `UartTx.discard(take self)` consumes the unique driver handle cleanly.

## Faro API Contract
```faro
@repr(C)
pub struct UartRegs {
    pub thr: Volatile<u8>,
    _reserved: [u8; 4],
    pub lsr: Volatile<u8>,
}

comptime { assert(size_of(UartRegs) == 6) }

pub cap Uart {
    fn write_byte(inout self, b: u8)
}

pub unique struct UartTx {
    regs: Mmio<UartRegs>,
}

impl UartTx {
    pub fn map_at(base_addr: usize) -> UartTx uses [Hardware]
    pub fn discard(take self)
}

impl Uart for UartTx uses [Hardware] {
    fn write_byte(inout self, b: u8)
}

pub fn uart_send_str(base_addr: usize, msg: str) uses [Hardware]
```

## Rust / Zig Baseline Notes
- **Rust**: Model `UartRegs` as `#[repr(C)]` with `volatile` / MMIO read-write helpers over `*mut u8`, wrap the register pointer in a non-`Copy` owner struct (`Drop` or explicit `discard`), and pass `&mut dyn Uart` (or generic `U: Uart`) to `uart_send_str`.
- **Zig**: Use `extern struct` with `allowzero` / `volatile` pointer (`*volatile UartRegs`), an inline/comptime `Uart` interface or struct method `writeByte`, and `@sizeOf(UartRegs) == 6` `comptime` assertion.
