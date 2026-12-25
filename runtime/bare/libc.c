/* The few functions of the C library that faro_rt.c calls, for programs that have no such library: on bare
 * metal (faro_bare.c) and in the playground (tools/site/play.c). Those two bring malloc, free, realloc and
 * exit, and `faro_bare_write` for what is printed. The headers beside this file declare no more than that. */
#include <errno.h>
#include <limits.h>
#include <stdarg.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

void faro_bare_write(int fd, const char *data, size_t len);

int errno;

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

void *calloc(size_t n, size_t size) {
    if (size != 0 && n > SIZE_MAX / size) { return NULL; }
    void *p = malloc(n * size);
    if (p != NULL) { memset(p, 0, n * size); }
    return p;
}

/* A large whole number: `n` words of 32 bits, the lowest first. 1300 bits are enough for every double times
 * a power of ten that has the size of 1, with 64 bits on top. */
typedef struct Big { uint32_t w[44]; size_t n; } Big;

static void big_mul(Big *b, uint32_t by) {
    uint64_t carry = 0;
    for (size_t i = 0; i < b->n; i++) {
        carry += (uint64_t)b->w[i] * by;
        b->w[i] = (uint32_t)carry;
        carry >>= 32;
    }
    if (carry != 0) { b->w[b->n++] = (uint32_t)carry; }
}

static void big_shift(Big *b, unsigned by) {
    for (; by >= 31; by -= 31) { big_mul(b, UINT32_C(1) << 31); }
    big_mul(b, UINT32_C(1) << by);
}

static int big_bits(const Big *b) {
    size_t n = b->n;
    while (n > 0 && b->w[n - 1] == 0) { n--; }
    int bits = (int)n * 32;
    for (uint32_t top = n > 0 ? b->w[n - 1] : 0; top != 0 && top < UINT32_C(1) << 31; top <<= 1) { bits--; }
    return bits;
}

/* Takes `b` from `a` if that is not less, and says whether it did. */
static bool big_take(Big *a, const Big *b) {
    for (size_t i = a->n > b->n ? a->n : b->n; i-- > 0;) {
        uint32_t x = i < a->n ? a->w[i] : 0;
        uint32_t y = i < b->n ? b->w[i] : 0;
        if (x < y) { return false; }
        if (x > y) { break; }
    }
    uint64_t borrow = 0;
    for (size_t i = 0; i < a->n; i++) {
        uint64_t v = (uint64_t)a->w[i] - (i < b->n ? b->w[i] : 0) - borrow;
        a->w[i] = (uint32_t)v;
        borrow = v >> 63;
    }
    return true;
}

/* digits * 10^ten as the nearest number with `room` bits whose exponent is at least `low`, as the bits of a
 * float or double without its sign. `ten` is between -400 and 400. */
static uint64_t nearest(uint64_t digits, int ten, int room, int low) {
    if (digits == 0) { return 0; }
    Big a = { .w = { (uint32_t)digits, (uint32_t)(digits >> 32) }, .n = 2 };
    Big b = { .w = { 1 }, .n = 1 };
    for (int i = 0; i < ten; i++) { big_mul(&a, 10); }
    for (int i = 0; i > ten; i--) { big_mul(&b, 10); }
    /* 64 bits of a / b, and in `a` what is left. */
    int shift = 63 - (big_bits(&a) - big_bits(&b));
    big_shift(shift > 0 ? &a : &b, (unsigned)(shift > 0 ? shift : -shift));
    big_shift(&b, 63);
    uint64_t q = 0;
    for (int i = 0; i < 64; i++) {
        q = q << 1 | (big_take(&a, &b) ? 1u : 0u);
        big_mul(&a, 2);
    }
    int top = q >> 63 != 0 ? 63 : 62;
    int e = top - shift;
    int high = 1 - low;
    if (e > high) { return (uint64_t)(high - low + 2) << (room - 1); }
    int drop = top + 1 - room + (e < low ? low - e : 0);
    if (drop > 64) { return 0; }
    uint64_t m = drop == 64 ? 0 : q >> drop;
    uint64_t rest = q << (64 - drop);
    bool is_more = big_bits(&a) > 0;
    uint64_t half = UINT64_C(1) << 63;
    if (rest > half || (rest == half && (is_more || (m & 1) != 0))) { m++; }
    /* The highest bit of `m`, which is not kept, makes the exponent one more; so does a carry. */
    return m + ((uint64_t)(e < low ? 0 : e - low) << (room - 1));
}

/* A number as `format` writes it: digits, a point, an exponent. */
static uint64_t read_number(const char *s, int room, int low, bool *is_minus) {
    *is_minus = *s == '-';
    s += *is_minus;
    uint64_t digits = 0;
    int ten = 0;
    for (bool is_behind = false; (*s >= '0' && *s <= '9') || *s == '.'; s++) {
        if (*s == '.') {
            is_behind = true;
        } else {
            digits = digits * 10 + (uint64_t)(*s - '0');
            ten -= is_behind;
        }
    }
    if (*s == 'e') {
        bool is_small = s[1] == '-';
        int e = 0;
        for (s += 2; *s >= '0' && *s <= '9'; s++) { e = e * 10 + (*s - '0'); }
        ten += is_small ? -e : e;
    }
    return nearest(digits, ten, room, low);
}

/* shortcut: they read only what `format` writes, and do not say where the number ends. */
double strtod(const char *s, char **end) {
    (void)end;
    bool is_minus;
    uint64_t bits = read_number(s, 53, -1022, &is_minus);
    double v;
    memcpy(&v, &bits, sizeof(v));
    return is_minus ? -v : v;
}

float strtof(const char *s, char **end) {
    (void)end;
    bool is_minus;
    uint32_t bits = (uint32_t)read_number(s, 24, -126, &is_minus);
    float v;
    memcpy(&v, &bits, sizeof(v));
    return is_minus ? -v : v;
}

/* A finite number like %.<want>g, with `want` between 1 and 17. The result is the length. */
static size_t write_number(char *out, double v, int want) {
    enum { NINE = 1000000000, FIVES = 1220703125 };
    uint64_t bits;
    memcpy(&bits, &v, sizeof(bits));
    char *to = out;
    if (bits >> 63 != 0) { *to++ = '-'; }
    int e = (int)(bits >> 52 & 2047);
    uint64_t m = bits & ((UINT64_C(1) << 52) - 1);
    if (e == 0 && m == 0) {
        *to++ = '0';
        return (size_t)(to - out);
    }
    if (e == 0) { e = 1; } else { m |= UINT64_C(1) << 52; }
    e -= 1075;
    for (; e < 0 && (m & 1) == 0; e++) { m >>= 1; }
    /* All its digits, nine in a word: m * 2^e, or m * 5^-e with the point -e places further left. */
    uint32_t w[90] = { (uint32_t)(m % NINE), (uint32_t)(m / NINE) };
    size_t n = 2;
    for (int left = e < 0 ? -e : e; left > 0;) {
        int k = e < 0 ? (left < 13 ? left : 13) : (left < 29 ? left : 29);
        uint32_t by = e < 0 ? 1 : UINT32_C(1) << k;
        for (int i = 0; e < 0 && i < k; i++) { by *= 5; }
        uint64_t carry = 0;
        for (size_t i = 0; i < n; i++) {
            carry += (uint64_t)w[i] * by;
            w[i] = (uint32_t)(carry % NINE);
            carry /= NINE;
        }
        for (; carry != 0; carry /= NINE) { w[n++] = (uint32_t)(carry % NINE); }
        left -= k;
    }
    /* The first `want` digits, rounded; a tie goes to the even one. */
    char d[18] = { 0 };
    int have = 0;
    int next = 0;
    bool is_more = false;
    int size = 0;
    for (size_t i = n; i-- > 0;) {
        for (uint32_t unit = NINE / 10; unit > 0; unit /= 10) {
            int digit = (int)(w[i] / unit % 10);
            if (size == 0 && digit == 0) { continue; }
            size++;
            if (have < want) { d[have++] = (char)digit; } else if (size == want + 1) { next = digit; } else { is_more = is_more || digit != 0; }
        }
    }
    int point = size - 1 + (e < 0 ? e : 0);
    if (next > 5 || (next == 5 && (is_more || (d[want - 1] & 1) != 0))) {
        int i = want - 1;
        while (i >= 0 && d[i] == 9) { d[i--] = 0; }
        if (i >= 0) {
            d[i]++;
        } else {
            d[0] = 1;
            point++;
        }
    }
    while (have > 1 && d[have - 1] == 0) { have--; }
    bool is_wide = point < -4 || point >= want;
    int before = is_wide ? 1 : point + 1;
    if (before <= 0) {
        *to++ = '0';
        *to++ = '.';
        for (int i = before; i < 0; i++) { *to++ = '0'; }
    }
    for (int i = 0; i < have || i < before; i++) {
        if (i == before && before > 0) { *to++ = '.'; }
        *to++ = (char)('0' + (i < have ? d[i] : 0));
    }
    if (is_wide) {
        *to++ = 'e';
        *to++ = point < 0 ? '-' : '+';
        int x = point < 0 ? -point : point;
        if (x >= 100) { *to++ = (char)('0' + x / 100); }
        *to++ = (char)('0' + x / 10 % 10);
        *to++ = (char)('0' + x % 10);
    }
    return (size_t)(to - out);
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
                len = write_number(buf, va_arg(args, double), digits);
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
    faro_bare_write(file == stderr ? 2 : 1, buf, n < sizeof(buf) ? n : sizeof(buf) - 1);
    return (int)n;
}

size_t fwrite(const void *data, size_t size, size_t n, FILE *file) {
    faro_bare_write(file == stderr ? 2 : 1, data, size * n);
    return n;
}

int fflush(FILE *file) { (void)file; return 0; }
int atexit(void (*fn)(void)) { (void)fn; return 0; }
char *getenv(const char *name) { (void)name; return NULL; }
time_t time(time_t *t) { (void)t; return 0; }
clock_t clock(void) { return 0; }
unsigned long long strtoull(const char *s, char **end, int base) { (void)base; *end = (char *)(uintptr_t)s; return 0; }
/* There are no files and there is no input. */
FILE *fopen(const char *path, const char *mode) { (void)path; (void)mode; errno = ENOENT; return NULL; }
size_t fread(void *out, size_t size, size_t n, FILE *file) { (void)out; (void)size; (void)n; (void)file; return 0; }
int fgetc(FILE *file) { (void)file; return EOF; }
int ferror(FILE *file) { (void)file; return 0; }
void clearerr(FILE *file) { (void)file; }
int fclose(FILE *file) { (void)file; return 0; }
