/* The compiler for the playground, as one WebAssembly module without a libc: the runtime, the C code of
 * tools/site/play.faro with the compiler, and the few library functions that these two call. Built by
 * tools/site/build.py. The browser brings `host_write` and `host_exit`. */
#include <stdarg.h>
#include <stddef.h>
#include <stdint.h>

/* The first data of the module, so that nothing else is at address 0. */
__attribute__((used)) char play_null[1024] = {1};

#include "libc.c"
#include "faro_rt.c"
#define main faro_main
#include PLAY_GEN
#undef main

/* The stack grows down from here, and the heap up. build.py and play.js know the number too. */
#define HEAP_START ((size_t)64 << 20)
#define PAGE ((size_t)65536)

void host_write(int fd, const char *data, size_t len);
_Noreturn void host_exit(int code);
/* Sizes are rounded up to 16, 24, 32, 48, 64, ... and freed blocks wait in a list for each size. */
typedef struct Block { struct Block *next; size_t kind; _Alignas(16) char data[]; } Block;
static Block *free_blocks[64];
static size_t heap_at = HEAP_START;

static size_t kind_of(size_t n, size_t *room) {
    size_t kind = 0;
    size_t size = 16;
    while (size < n) {
        kind++;
        size = kind % 2 == 1 ? size + size / 2 : size / 3 * 4;
    }
    *room = (size + 15u) & ~(size_t)15u;
    return kind;
}
void *malloc(size_t n) {
    if (n > (size_t)1 << 30) { return NULL; }
    size_t room;
    size_t kind = kind_of(n, &room);
    Block *b = free_blocks[kind];
    if (b != NULL) {
        free_blocks[kind] = b->next;
        return b->data;
    }
    size_t end = heap_at + sizeof(Block) + room;
    size_t have = (size_t)__builtin_wasm_memory_size(0) * PAGE;
    if (end > have && __builtin_wasm_memory_grow(0, (end - have + ((size_t)16 << 20)) / PAGE) == (size_t)-1) { return NULL; }
    b = (Block *)heap_at;
    heap_at = end;
    b->kind = kind;
    return b->data;
}
void free(void *p) {
    if (p == NULL) { return; }
    Block *b = (Block *)((char *)p - offsetof(Block, data));
    b->next = free_blocks[b->kind];
    free_blocks[b->kind] = b;
}
void *realloc(void *p, size_t n) {
    if (p == NULL) { return malloc(n); }
    Block *b = (Block *)((char *)p - offsetof(Block, data));
    size_t room;
    if (kind_of(n, &room) <= b->kind) { return p; }
    size_t had = 16;
    for (size_t k = 1; k <= b->kind; k++) { had = k % 2 == 1 ? had + had / 2 : had / 3 * 4; }
    void *q = malloc(n);
    if (q != NULL) {
        memcpy(q, p, had);
        free(p);
    }
    return q;
}

void faro_bare_write(int fd, const char *data, size_t len) { host_write(fd, data, len); }
_Noreturn void exit(int code) { host_exit(code); }
_Noreturn void abort(void) { host_exit(134); }
/* What clang calls for the product of two 128-bit numbers. */
__int128 __multi3(__int128 a, __int128 b) {
    uint64_t x = (uint64_t)a;
    uint64_t y = (uint64_t)b;
    uint64_t xl = x & 0xffffffffu, xh = x >> 32, yl = y & 0xffffffffu, yh = y >> 32;
    uint64_t low = xl * yl;
    uint64_t mid = xh * yl + (low >> 32);
    uint64_t mid2 = xl * yh + (mid & 0xffffffffu);
    uint64_t high = xh * yh + (mid >> 32) + (mid2 >> 32) + x * (uint64_t)(b >> 64) + y * (uint64_t)(a >> 64);
    return (__int128)(((unsigned __int128)high << 64) | ((mid2 << 32) | (low & 0xffffffffu)));
}

/* Text comes in through a buffer from `play_room`. `play_text` returns where the address and the length
 * of the answer are. */
static FaroStr answer;
static char *input;
char *play_room(size_t n) {
    free(input);
    input = malloc(n + 1);
    return input;
}
const char *play_text(const char *what, size_t what_len, const char *src, size_t len) {
    static struct { size_t at; size_t len; } out;
    faro_str_drop(answer);
    answer = faro_fn_play((FaroStr){ .data = what, .len = what_len, .is_heap = false }, (FaroStr){ .data = src, .len = len, .is_heap = false });
    out.at = (size_t)answer.data;
    out.len = answer.len;
    return (const char *)&out;
}
