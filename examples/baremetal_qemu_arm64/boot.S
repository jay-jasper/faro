/* Minimal AArch64 boot stub for QEMU virt machine (RAM base 0x40000000). */
.section .text.boot
.global _start
_start:
    /* Set up 16-byte aligned kernel stack */
    ldr x0, =__stack_top
    mov sp, x0

    /* Allow floating-point and vector instructions */
    mrs x0, cpacr_el1
    orr x0, x0, #(3 << 20)
    msr cpacr_el1, x0
    isb

    /* Zero-initialize .bss */
    ldr x1, =__bss_start
    ldr x2, =__bss_end
1:
    cmp x1, x2
    b.ge 2f
    str xzr, [x1], #8
    b 1b
2:
    /* Enter Faro freestanding kernel_main() */
    bl kernel_main

halt:
    wfe
    b halt
