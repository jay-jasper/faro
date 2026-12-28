/* The runtime for a program that `faroc emit-c --freestanding --heap=N` made: strings, lists and maps in a
 * block of N bytes. It takes the place of faro_rt.c and needs no C library; docs/guide.md shows how to
 * compile it. When the block is full, the `@panic_handler` of the program is called. */
#define FARO_BARE 1

/* GCC would make a call of memset out of the loop in memset. */
#if defined(__GNUC__) && !defined(__clang__)
#pragma GCC optimize("no-tree-loop-distribute-patterns")
#endif

#include "libc.c"
#include <stdatomic.h>
#include <stdbool.h>
#include <stdint.h>

extern unsigned char faro_heap[];
extern const size_t faro_heap_size;
/* Whether a function with `@interrupt` uses the heap. */
extern const bool faro_heap_in_interrupts;

/* Turns interrupts off and tells how they were; turns them on again if they were on. With -DFARO_BARE_OWN, and for
 * other processors, the program brings these functions, and `faro_bare_core` too. */
unsigned long faro_bare_irq_off(void);
void faro_bare_irq_back(unsigned long before);
#if !defined(FARO_BARE_OWN) && defined(__aarch64__)
unsigned long faro_bare_irq_off(void) {
    unsigned long before;
    __asm__ volatile("mrs %0, daif\n msr daifset, #3" : "=r"(before) : : "memory");
    return before;
}
void faro_bare_irq_back(unsigned long before) { __asm__ volatile("msr daif, %0" : : "r"(before) : "memory"); }
#elif !defined(FARO_BARE_OWN) && defined(__riscv)
/* In machine mode. */
unsigned long faro_bare_irq_off(void) {
    unsigned long before;
    __asm__ volatile("csrrci %0, mstatus, 8" : "=r"(before) : : "memory");
    return before & 8u;
}
void faro_bare_irq_back(unsigned long before) { __asm__ volatile("csrs mstatus, %0" : : "r"(before) : "memory"); }
#elif !defined(FARO_BARE_OWN) && defined(__ARM_ARCH_PROFILE) && __ARM_ARCH_PROFILE == 'M'
unsigned long faro_bare_irq_off(void) {
    unsigned long before;
    __asm__ volatile("mrs %0, primask\n cpsid i" : "=r"(before) : : "memory");
    return before;
}
void faro_bare_irq_back(unsigned long before) { __asm__ volatile("msr primask, %0" : : "r"(before) : "memory"); }
#elif !defined(FARO_BARE_OWN) && defined(__x86_64__)
unsigned long faro_bare_irq_off(void) {
    unsigned long before;
    __asm__ volatile("pushfq\n popq %0\n cli" : "=r"(before) : : "memory");
    return before & 0x200u;
}
void faro_bare_irq_back(unsigned long before) {
    if (before != 0) { __asm__ volatile("sti" : : : "memory"); }
}
#endif

/* One at a time changes the heap: no interrupt comes meanwhile, and other processors wait. */
#ifdef FARO_BARE_CORES
static atomic_flag heap_is_busy = ATOMIC_FLAG_INIT;
#endif

static unsigned long heap_enter(void) {
    unsigned long before = faro_heap_in_interrupts ? faro_bare_irq_off() : 0;
#ifdef FARO_BARE_CORES
    while (atomic_flag_test_and_set_explicit(&heap_is_busy, memory_order_acquire)) { }
#endif
    return before;
}

static void heap_leave(unsigned long before) {
#ifdef FARO_BARE_CORES
    atomic_flag_clear_explicit(&heap_is_busy, memory_order_release);
#endif
    if (faro_heap_in_interrupts) { faro_bare_irq_back(before); }
}

#include "../faro_rt.c"

#ifdef FARO_BARE_CORES
/* What belongs to one processor alone. The linker script says how much that is: `__tbss_size = SIZEOF(.tbss);`. */
#ifndef FARO_BARE_LOCALS
#define FARO_BARE_LOCALS 1024
#endif
void faro_bare_core(unsigned long n);
#if !defined(FARO_BARE_OWN) && (defined(__aarch64__) || defined(__riscv))
extern unsigned char __tbss_size[];
static _Alignas(64) unsigned char locals[FARO_BARE_CORES][FARO_BARE_LOCALS + 64];
/* The boot code calls this on each processor, with its number from 0 on, before any other C or Faro. */
void faro_bare_core(unsigned long n) {
    if (n >= FARO_BARE_CORES || (uintptr_t)__tbss_size > FARO_BARE_LOCALS) { for (;;) { } }
#if defined(__aarch64__)
    __asm__ volatile("msr tpidr_el0, %0" : : "r"(locals[n]));
#else
    __asm__ volatile("mv tp, %0" : : "r"(locals[n]));
#endif
}
#endif
#endif

void *memcpy(void *to, const void *from, size_t n) {
    unsigned char *a = to;
    const unsigned char *b = from;
    for (size_t i = 0; i < n; i++) { a[i] = b[i]; }
    return to;
}

void *memmove(void *to, const void *from, size_t n) {
    unsigned char *a = to;
    const unsigned char *b = from;
    if ((uintptr_t)a <= (uintptr_t)b) { return memcpy(to, from, n); }
    for (size_t i = n; i-- > 0;) { a[i] = b[i]; }
    return to;
}

void *memset(void *to, int c, size_t n) {
    unsigned char *a = to;
    for (size_t i = 0; i < n; i++) { a[i] = (unsigned char)c; }
    return to;
}

/* What a block has before its bytes. Free blocks are in a list by address, and two that touch become one.
 * shortcut: malloc looks through the list from its start, which is slow once a heap is in many pieces. */
typedef struct Block {
    _Alignas(16) size_t size; /* with this */
    struct Block *next;
} Block;

static Block *free_blocks;
static bool has_heap;

static void *take_block(size_t n) {
    if (!has_heap) {
        has_heap = true;
        if (faro_heap_size >= 2 * sizeof(Block)) {
            free_blocks = (Block *)(void *)faro_heap;
            free_blocks->size = faro_heap_size & ~(size_t)15;
            free_blocks->next = NULL;
        }
    }
    if (n > faro_heap_size) { return NULL; }
    size_t need = sizeof(Block) + ((n + 15) & ~(size_t)15);
    for (Block **at = &free_blocks; *at != NULL; at = &(*at)->next) {
        Block *b = *at;
        if (b->size < need) { continue; }
        if (b->size - need >= 2 * sizeof(Block)) {
            Block *rest = (Block *)(void *)((unsigned char *)b + need);
            rest->size = b->size - need;
            rest->next = b->next;
            *at = rest;
            b->size = need;
        } else {
            *at = b->next;
        }
        return b + 1;
    }
    return NULL;
}

static bool join(Block *a, Block *b) {
    if ((unsigned char *)a + a->size != (unsigned char *)b) { return false; }
    a->size += b->size;
    a->next = b->next;
    return true;
}

static void give_block(Block *b) {
    Block *before = NULL;
    Block *after = free_blocks;
    while (after != NULL && (uintptr_t)after < (uintptr_t)b) {
        before = after;
        after = after->next;
    }
    b->next = after;
    if (after != NULL) { (void)join(b, after); }
    if (before == NULL) {
        free_blocks = b;
    } else if (!join(before, b)) {
        before->next = b;
    }
}

void *malloc(size_t n) {
    unsigned long before = heap_enter();
    void *p = take_block(n);
    heap_leave(before);
    return p;
}

void free(void *p) {
    if (p == NULL) { return; }
    unsigned long before = heap_enter();
    give_block((Block *)p - 1);
    heap_leave(before);
}

void *realloc(void *p, size_t n) {
    if (p == NULL) { return malloc(n); }
    size_t had = ((Block *)p - 1)->size - sizeof(Block);
    if (n <= had) { return p; }
    void *q = malloc(n);
    if (q != NULL) {
        memcpy(q, p, had);
        free(p);
    }
    return q;
}

/* `faroc` refuses programs that print or end here. */
void faro_bare_write(int fd, const char *data, size_t len) { (void)fd; (void)data; (void)len; }
_Noreturn void exit(int code) { (void)code; for (;;) { } }
_Noreturn void abort(void) { faro_trap("abort", "the runtime gave up", __FILE__, (uint32_t)__LINE__); }
