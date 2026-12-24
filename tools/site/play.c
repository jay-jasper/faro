/* The compiler for the playground, as one WebAssembly module without a libc: the runtime, the C code of
 * tools/site/play.faro with the compiler, and the few library functions that these two call. Built by
 * tools/site/build.py. The browser brings `host_write`, `host_exit`, `host_number` and
 * `host_read`. */
#include <stdarg.h>
#include <stddef.h>
#include <stdint.h>

/* The first data of the module, so that nothing else is at address 0. */
__attribute__((used)) char play_null[1024] = {1};

#include "faro_rt.c"
#define main faro_main
#include PLAY_GEN
#undef main

/* The stack grows down from here, and the heap up. build.py and play.js know the number too. */
#define HEAP_START ((size_t)64 << 20)
#define PAGE ((size_t)65536)

void host_write(int fd, const char *data, size_t len);
_Noreturn void host_exit(int code);
/* Writes `value` with `digits` digits like %g, and returns the length. */
size_t host_number(char *out, double value, int digits);
/* The number that a text says. */
double host_read(const char *text, size_t len);

int errno;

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
void *calloc(size_t n, size_t size) {
    if (size != 0 && n > SIZE_MAX / size) { return NULL; }
    void *p = malloc(n * size);
    if (p != NULL) { memset(p, 0, n * size); }
    return p;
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

int memcmp(const void *a, const void *b, size_t n) {
    const unsigned char *x = a;
    const unsigned char *y = b;
    for (size_t i = 0; i < n; i++) {
        if (x[i] != y[i]) { return x[i] < y[i] ? -1 : 1; }
    }
    return 0;
}
void *memchr(const void *a, int c, size_t n) {
    const unsigned char *x = a;
    for (size_t i = 0; i < n; i++) {
        if (x[i] == (unsigned char)c) { return (void *)(uintptr_t)(x + i); }
    }
    return NULL;
}
size_t strlen(const char *s) {
    size_t n = 0;
    while (s[n] != 0) { n++; }
    return n;
}

/* Knows what the runtime uses: %s %c %d %u %lld %llu %zu %.<n>g %.*g. */
static size_t format(char *out, size_t max, const char *f, va_list args) {
    size_t n = 0;
    for (; *f != 0; f++) {
        char buf[64];
        const char *s = f;
        size_t len = 1;
        if (*f == '%') {
            int digits = 6;
            f++;
            if (*f == '.') {
                digits = 0;
                f++;
                if (*f == '*') {
                    digits = va_arg(args, int);
                    f++;
                }
                for (; *f >= '0' && *f <= '9'; f++) { digits = digits * 10 + (*f - '0'); }
            }
            bool is_long = *f == 'l';
            while (*f == 'l') { f++; }
            bool is_size = *f == 'z';
            f += is_size;
            if (*f == 's') {
                s = va_arg(args, const char *);
                len = strlen(s);
            } else if (*f == 'g') {
                len = host_number(buf, va_arg(args, double), digits);
                s = buf;
            } else if (*f == 'd' || *f == 'u') {
                int64_t v = is_long ? va_arg(args, long long) : is_size ? (int64_t)va_arg(args, size_t) : *f == 'd' ? va_arg(args, int) : (int64_t)va_arg(args, unsigned);
                bool is_minus = *f == 'd' && v < 0;
                uint64_t u = is_minus ? 0u - (uint64_t)v : (uint64_t)v;
                char *p = buf + sizeof(buf);
                do { *--p = (char)('0' + u % 10u); u /= 10u; } while (u > 0u);
                if (is_minus) { *--p = '-'; }
                s = p;
                len = (size_t)(buf + sizeof(buf) - p);
            }
        }
        for (size_t i = 0; i < len; i++, n++) {
            if (n + 1 < max) { out[n] = s[i]; }
        }
    }
    if (max > 0) { out[n < max ? n : max - 1] = 0; }
    return n;
}
int snprintf(char *out, size_t max, const char *f, ...) {
    va_list args;
    va_start(args, f);
    size_t n = format(out, max, f, args);
    va_end(args);
    return (int)n;
}
int fprintf(FILE *file, const char *f, ...) {
    char buf[1024];
    va_list args;
    va_start(args, f);
    size_t n = format(buf, sizeof(buf), f, args);
    va_end(args);
    host_write(file == stderr ? 2 : 1, buf, n < sizeof(buf) ? n : sizeof(buf) - 1);
    return (int)n;
}
size_t fwrite(const void *data, size_t size, size_t n, FILE *file) {
    host_write(file == stderr ? 2 : 1, data, size * n);
    return n;
}
int fflush(FILE *file) { (void)file; return 0; }
_Noreturn void exit(int code) { host_exit(code); }
_Noreturn void abort(void) { host_exit(134); }
int atexit(void (*fn)(void)) { (void)fn; return 0; }
char *getenv(const char *name) { (void)name; return NULL; }
time_t time(time_t *t) { (void)t; return 0; }
clock_t clock(void) { return 0; }
double strtod(const char *s, char **end) { (void)end; return host_read(s, strlen(s)); }
float strtof(const char *s, char **end) { return (float)strtod(s, end); }
unsigned long long strtoull(const char *s, char **end, int base) { (void)base; *end = (char *)(uintptr_t)s; return 0; }
/* There are no files and there is no input. */
FILE *fopen(const char *path, const char *mode) { (void)path; (void)mode; errno = ENOENT; return NULL; }
size_t fread(void *out, size_t size, size_t n, FILE *file) { (void)out; (void)size; (void)n; (void)file; return 0; }
int fgetc(FILE *file) { (void)file; return EOF; }
int ferror(FILE *file) { (void)file; return 0; }
void clearerr(FILE *file) { (void)file; }
int fclose(FILE *file) { (void)file; return 0; }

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
