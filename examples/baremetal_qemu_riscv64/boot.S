/* Minimal RISC-V 64 boot stub for QEMU virt machine (RAM base 0x80000000), in machine mode. */
.section .text.boot
.global _start
_start:
    /* All processors start here. */
    csrr t0, mhartid
#ifdef FARO_BARE_CORES
    bnez t0, second_wait
#else
    bnez t0, halt
#endif
    la sp, __stack_top

    /* Allow floating-point instructions */
    li t0, 0x2000
    csrs mstatus, t0
    csrw fcsr, zero

    la t0, trap
    csrw mtvec, t0

    /* Zero-initialize .bss */
    la t0, __bss_start
    la t1, __bss_end
1:
    bgeu t0, t1, 2f
    sd zero, 0(t0)
    addi t0, t0, 8
    j 1b
2:
#ifdef FARO_BARE_CORES
    li a0, 0
    call faro_bare_core
#endif
    call kernel_main

halt:
    wfi
    j halt

#ifdef FARO_BARE_CORES
/* The others wait here until the first one calls start_second. */
second_wait:
    li t1, 1
    bne t0, t1, halt
    la t2, second_may_go
1:
    lw t3, 0(t2)
    beqz t3, 1b
    fence
    la sp, __second_stack_top
    li t0, 0x2000
    csrs mstatus, t0
    csrw fcsr, zero
    la t0, trap
    csrw mtvec, t0
    li a0, 1
    call faro_bare_core
    call second_main
    j halt

.text
.global start_second
start_second:
    la t0, second_may_go
    li t1, 1
    fence
    sw t1, 0(t0)
    ret

/* Not in .bss, which the first processor clears meanwhile. */
.data
.balign 4
second_may_go:
    .word 0
#endif

/* Saves what a C function may change, and calls the @interrupt function. Any other trap ends here. */
.text
.weak on_interrupt
.balign 4
trap:
    addi sp, sp, -288
    sd ra, 0(sp)
    sd t0, 8(sp)
    sd t1, 16(sp)
    sd t2, 24(sp)
    sd t3, 32(sp)
    sd t4, 40(sp)
    sd t5, 48(sp)
    sd t6, 56(sp)
    sd a0, 64(sp)
    sd a1, 72(sp)
    sd a2, 80(sp)
    sd a3, 88(sp)
    sd a4, 96(sp)
    sd a5, 104(sp)
    sd a6, 112(sp)
    sd a7, 120(sp)
    fsd ft0, 128(sp)
    fsd ft1, 136(sp)
    fsd ft2, 144(sp)
    fsd ft3, 152(sp)
    fsd ft4, 160(sp)
    fsd ft5, 168(sp)
    fsd ft6, 176(sp)
    fsd ft7, 184(sp)
    fsd ft8, 192(sp)
    fsd ft9, 200(sp)
    fsd ft10, 208(sp)
    fsd ft11, 216(sp)
    fsd fa0, 224(sp)
    fsd fa1, 232(sp)
    fsd fa2, 240(sp)
    fsd fa3, 248(sp)
    fsd fa4, 256(sp)
    fsd fa5, 264(sp)
    fsd fa6, 272(sp)
    fsd fa7, 280(sp)

    csrr t0, mcause
    bgez t0, halt
    call on_interrupt

    ld ra, 0(sp)
    ld t0, 8(sp)
    ld t1, 16(sp)
    ld t2, 24(sp)
    ld t3, 32(sp)
    ld t4, 40(sp)
    ld t5, 48(sp)
    ld t6, 56(sp)
    ld a0, 64(sp)
    ld a1, 72(sp)
    ld a2, 80(sp)
    ld a3, 88(sp)
    ld a4, 96(sp)
    ld a5, 104(sp)
    ld a6, 112(sp)
    ld a7, 120(sp)
    fld ft0, 128(sp)
    fld ft1, 136(sp)
    fld ft2, 144(sp)
    fld ft3, 152(sp)
    fld ft4, 160(sp)
    fld ft5, 168(sp)
    fld ft6, 176(sp)
    fld ft7, 184(sp)
    fld ft8, 192(sp)
    fld ft9, 200(sp)
    fld ft10, 208(sp)
    fld ft11, 216(sp)
    fld fa0, 224(sp)
    fld fa1, 232(sp)
    fld fa2, 240(sp)
    fld fa3, 248(sp)
    fld fa4, 256(sp)
    fld fa5, 264(sp)
    fld fa6, 272(sp)
    fld fa7, 280(sp)
    addi sp, sp, 288
    mret
