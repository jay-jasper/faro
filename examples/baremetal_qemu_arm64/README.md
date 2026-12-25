# Faro Bare-Metal QEMU ARM64 UART Demo

Two freestanding Faro kernels for QEMU's `virt` AArch64 machine, which write to the PL011 UART at `0x09000000`. The first one has no heap. The second one has `String`, `Vec` and `Map` in a block of 64 KiB.

## Files

- `uart.faro`: Writes to the UART, with MMIO register access inside `unsafe`.
- `uart_demo.faro`: The kernel without a heap: a `@panic_handler`, and `@export("kernel_main")`.
- `heap_demo.faro`: The kernel with a heap. It counts words, builds and drops 100000 strings, and then fills the heap until the `@panic_handler` is called.
- `boot.S`: Minimal AArch64 `_start` entry point setting up the stack, allowing floating-point instructions, clearing `.bss`, calling `kernel_main`, and halting in `wfe`.
- `linker.ld`: Linker script placing `.text.boot` at QEMU `virt` RAM (`0x40000000`) and reserving a 64 KiB kernel stack.
- `Makefile`: Build, cross-compile, link, and QEMU run targets.

## Build & Run

### 1. Emit freestanding C11 with Faro

```sh
make build/faroc
./build/faroc check examples/baremetal_qemu_arm64/uart.faro examples/baremetal_qemu_arm64/uart_demo.faro
./build/faroc emit-c --freestanding -o build/uart_demo.c examples/baremetal_qemu_arm64/uart.faro examples/baremetal_qemu_arm64/uart_demo.faro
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

`make -C examples/baremetal_qemu_arm64 run-heap` runs the other kernel:

```text
the: 3
and: 2
cat: 1
half: 0.5, lines: 100
panic: out of memory
```

Exit QEMU with `Ctrl-A` then `X`.
