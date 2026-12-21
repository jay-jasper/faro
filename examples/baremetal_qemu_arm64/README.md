# Faro Bare-Metal QEMU ARM64 UART Demo

This example boots a freestanding Faro kernel on QEMU's `virt` AArch64 machine and writes `"FARO ARM64 OK\n"` to the PL011 UART at `0x0900_0000`.

## Files

- `uart_demo.faro`: Freestanding Faro kernel defining `Pl011Regs` (`Mmio<Pl011Regs>` + `Volatile<u32>`), a `Uart` capability, `@panic_handler`, and `@export("kernel_main")`.
- `boot.S`: Minimal AArch64 `_start` entry point setting up the stack, clearing `.bss`, calling `kernel_main`, and halting in `wfe`.
- `linker.ld`: Linker script placing `.text.boot` at QEMU `virt` RAM (`0x40000000`) and reserving a 64 KiB kernel stack.
- `Makefile`: Build, cross-compile, link, and QEMU run targets.

## Build & Run

### 1. Emit freestanding C11 with Faro

```sh
cargo run -p faro-cli -- check examples/baremetal_qemu_arm64/uart_demo.faro
cargo run -p faro-cli -- build --freestanding --emit=c examples/baremetal_qemu_arm64/uart_demo.faro -o /tmp/uart_demo.c
```

### 2. Cross-compile & run in QEMU (`aarch64-linux-gnu-gcc` + `qemu-system-aarch64`)

On Linux (e.g. Ubuntu with `gcc-aarch64-linux-gnu` and `qemu-system-arm`):

```sh
make -C examples/baremetal_qemu_arm64
make -C examples/baremetal_qemu_arm64 run
```

Expected serial output:

```text
FARO ARM64 OK
```

Exit QEMU with `Ctrl-A` then `X`.
