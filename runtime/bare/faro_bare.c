/* The runtime for a program that `faroc emit-c --freestanding --heap=N` made: strings, lists and maps in a
 * block of N bytes. It takes the place of faro_rt.c and needs no C library; docs/guide.md shows how to
 * compile it. When the block is full, the `@panic_handler` of the program is called. */
#define FARO_BARE 1

/* GCC would make a call of memset out of the loop in memset. */
#if defined(__GNUC__) && !defined(__clang__)
#pragma GCC optimize("no-tree-loop-distribute-patterns")
#endif

#include "libc.c"
#include "../faro_rt.c"

extern unsigned char faro_heap[];
extern const size_t faro_heap_size;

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

void *malloc(size_t n) {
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

void free(void *p) {
    if (p == NULL) { return; }
    Block *b = (Block *)p - 1;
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
