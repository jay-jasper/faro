# Faro on Bare-Metal RISC-V 64

The kernels of [the example for ARM64](../baremetal_qemu_arm64/) with a heap, with a timer and with two processors, on QEMU's `virt` RISC-V machine.

- `uart.faro`: Writes to the NS16550 UART at `0x10000000`.
- `timer.faro`: Sets the timer of the processor and counts its interrupts in a function with `@interrupt`.
- `boot.S`: Sets up the stack, allows floating-point instructions, clears `.bss` and calls `kernel_main`. For an interrupt it saves the registers and calls the function with `@interrupt`.
- `linker.ld`: Places the program at the start of the memory (`0x80000000`) and reserves a stack of 64 KiB.

With `riscv64-linux-gnu-gcc` and `qemu-system-riscv64`:

```sh
make build/faroc
make -C examples/baremetal_qemu_riscv64 run-heap
make -C examples/baremetal_qemu_riscv64 run-timer
make -C examples/baremetal_qemu_riscv64 run-cores
```

The second one writes:

```text
100 interrupts during the work
100 more while waiting
the timer stopped
```

Exit QEMU with `Ctrl-A` then `X`.
