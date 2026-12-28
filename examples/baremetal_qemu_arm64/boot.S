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
    ldr x0, =vectors
    msr vbar_el1, x0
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
#ifdef FARO_BARE_CORES
    mov x0, #0
    bl faro_bare_core
#endif
    /* Enter Faro freestanding kernel_main() */
    bl kernel_main

halt:
    wfe
    b halt

#ifdef FARO_BARE_CORES
/* Asks the firmware (PSCI) to start processor 1. Its caches and memory have to be those of the first one,
 * which QEMU takes care of; on a board the MMU comes first. */
.text
.global start_second
start_second:
    ldr x0, =0xC4000003
    mov x1, #1
    ldr x2, =second_start
    mov x3, #0
    hvc #0
    ret

second_start:
    ldr x0, =__second_stack_top
    mov sp, x0
    mrs x0, cpacr_el1
    orr x0, x0, #(3 << 20)
    msr cpacr_el1, x0
    ldr x0, =vectors
    msr vbar_el1, x0
    isb
    mov x0, #1
    bl faro_bare_core
    bl second_main
    b halt
#endif

/* What the processor runs for an interrupt or a fault: 16 places of 128 bytes. Only the sixth one is used,
 * for an interrupt in the kernel; the others end the program. */
.text
.weak on_interrupt
.balign 2048
vectors:
    .rept 5
    b halt
    .balign 128
    .endr
    b interrupt
    .balign 128
    .rept 10
    b halt
    .balign 128
    .endr

/* Saves what a C function may change, and calls the @interrupt function. */
interrupt:
    sub sp, sp, #672
    stp x0, x1, [sp, #0]
    stp x2, x3, [sp, #16]
    stp x4, x5, [sp, #32]
    stp x6, x7, [sp, #48]
    stp x8, x9, [sp, #64]
    stp x10, x11, [sp, #80]
    stp x12, x13, [sp, #96]
    stp x14, x15, [sp, #112]
    stp x16, x17, [sp, #128]
    stp x18, x30, [sp, #144]
    stp q0, q1, [sp, #160]
    stp q2, q3, [sp, #192]
    stp q4, q5, [sp, #224]
    stp q6, q7, [sp, #256]
    stp q8, q9, [sp, #288]
    stp q10, q11, [sp, #320]
    stp q12, q13, [sp, #352]
    stp q14, q15, [sp, #384]
    stp q16, q17, [sp, #416]
    stp q18, q19, [sp, #448]
    stp q20, q21, [sp, #480]
    stp q22, q23, [sp, #512]
    stp q24, q25, [sp, #544]
    stp q26, q27, [sp, #576]
    stp q28, q29, [sp, #608]
    stp q30, q31, [sp, #640]

    bl on_interrupt

    ldp x0, x1, [sp, #0]
    ldp x2, x3, [sp, #16]
    ldp x4, x5, [sp, #32]
    ldp x6, x7, [sp, #48]
    ldp x8, x9, [sp, #64]
    ldp x10, x11, [sp, #80]
    ldp x12, x13, [sp, #96]
    ldp x14, x15, [sp, #112]
    ldp x16, x17, [sp, #128]
    ldp x18, x30, [sp, #144]
    ldp q0, q1, [sp, #160]
    ldp q2, q3, [sp, #192]
    ldp q4, q5, [sp, #224]
    ldp q6, q7, [sp, #256]
    ldp q8, q9, [sp, #288]
    ldp q10, q11, [sp, #320]
    ldp q12, q13, [sp, #352]
    ldp q14, q15, [sp, #384]
    ldp q16, q17, [sp, #416]
    ldp q18, q19, [sp, #448]
    ldp q20, q21, [sp, #480]
    ldp q22, q23, [sp, #512]
    ldp q24, q25, [sp, #544]
    ldp q26, q27, [sp, #576]
    ldp q28, q29, [sp, #608]
    ldp q30, q31, [sp, #640]
    add sp, sp, #672
    eret
