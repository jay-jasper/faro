# Faro Bare-Metal QEMU ARM64 UART Demo

Four freestanding Faro kernels for QEMU's `virt` AArch64 machine, which write to the PL011 UART at `0x09000000`. The first one has no heap. The second one has `String`, `Vec` and `Map` in a block of 64 KiB, the third one also a timer, and the fourth one a second processor. [The example for RISC-V 64](../baremetal_qemu_riscv64/) runs the last three on another board.

## Files

- `uart.faro`: Writes to the UART, with MMIO register access inside `unsafe`.
- `uart_demo.faro`: The kernel without a heap: a `@panic_handler`, and `@export("kernel_main")`.
- `heap_demo.faro`: The kernel with a heap. It counts words, builds and drops 100000 strings, and then fills the heap until the `@panic_handler` is called.
- `timer.faro`: Sets the timer of the processor and counts its interrupts in a function with `@interrupt`.
- `timer_demo.faro`: The kernel with a timer, which interrupts it while it uses the heap.
- `cores_demo.faro`: Two processors, which work with one heap at the same time.
- `boot.S`: Minimal AArch64 `_start` entry point setting up the stack, allowing floating-point instructions, clearing `.bss`, calling `kernel_main`, and halting in `wfe`. For an interrupt it saves the registers and calls the function with `@interrupt`.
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

And `run-timer`:

```text
100 interrupts during the work
100 more while waiting
the timer stopped
```

And `run-cores`:

```text
first: 1380000, second: 1380000
```

Exit QEMU with `Ctrl-A` then `X`.
