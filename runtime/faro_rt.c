#if defined(__APPLE__)
#ifndef _DARWIN_C_SOURCE
#define _DARWIN_C_SOURCE 1
#endif
#elif defined(__linux__)
#ifndef _POSIX_C_SOURCE
#define _POSIX_C_SOURCE 200809L
#endif
#endif

#include "faro_rt.h"

#include <errno.h>
#include <inttypes.h>
#include <math.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#if !defined(__wasm__) && (defined(__APPLE__) || defined(__FreeBSD__) || defined(__OpenBSD__) || defined(__NetBSD__))
#define FARO_HOST_POSIX 1
#define FARO_REACTOR_KQUEUE 1
#include <arpa/inet.h>
#include <dirent.h>
#include <fcntl.h>
#include <netdb.h>
#include <netinet/in.h>
#include <poll.h>
#include <pthread.h>
#include <sched.h>
#include <spawn.h>
#include <sys/event.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/time.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>
#elif !defined(__wasm__) && defined(__linux__)
#define FARO_HOST_POSIX 1
#define FARO_REACTOR_EPOLL 1
#include <arpa/inet.h>
#include <dirent.h>
#include <fcntl.h>
#include <netdb.h>
#include <netinet/in.h>
#include <poll.h>
#include <pthread.h>
#include <sched.h>
#include <spawn.h>
#include <sys/epoll.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/time.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>
#else
#define FARO_HOST_POSIX 0
#endif

_Static_assert(sizeof(_Atomic int64_t) == sizeof(int64_t), "atomic int64_t size mismatch");
_Static_assert((sizeof(FaroRcHeader) % 16u) == 0u, "FaroRcHeader must preserve 16-byte payload alignment");

static _Atomic int64_t faro_g_live_allocs = 0;
static _Atomic size_t faro_g_live_heap_bytes = 0;
static size_t faro_g_max_heap_bytes = 0u;
static uint64_t faro_g_hash_seed = 0u;

#if FARO_HOST_POSIX
static pthread_once_t faro_g_rt_init_once = PTHREAD_ONCE_INIT;
static bool faro_read_urandom(uint8_t *dst, size_t len);
#else
static atomic_int faro_g_rt_init_state = 0;
#endif

static uint64_t faro_mix64(uint64_t x) {
    x ^= x >> 33;
    x *= UINT64_C(0xff51afd7ed558ccd);
    x ^= x >> 33;
    x *= UINT64_C(0xc4ceb9fe1a85ec53);
    x ^= x >> 33;
    return x;
}

static size_t faro_parse_heap_limit_env(void) {
    const char *env = getenv("FARO_MAX_HEAP_BYTES");
    if (env == NULL || env[0] == '\0') {
        return 0u;
    }
    /* Reject negative signs or leading non-digits. */
    if (env[0] < '0' || env[0] > '9') {
        return 0u;
    }
    errno = 0;
    char *end = NULL;
    unsigned long long val = strtoull(env, &end, 10);
    if (errno == ERANGE || end == env || *end != '\0' || val == 0ULL) {
        return 0u;
    }
    if (val > (unsigned long long)SIZE_MAX) {
        return SIZE_MAX;
    }
    return (size_t)val;
}

static uint64_t faro_init_hash_seed_value(void) {
    uint64_t seed = 0u;
#if FARO_HOST_POSIX && (defined(__APPLE__) || defined(__FreeBSD__) || defined(__OpenBSD__) || defined(__NetBSD__))
    arc4random_buf(&seed, sizeof(seed));
#elif FARO_HOST_POSIX
    if (!faro_read_urandom((uint8_t *)&seed, sizeof(seed))) {
        uint64_t t = (uint64_t)time(NULL);
        uint64_t c = (uint64_t)clock();
        uint64_t p = (uint64_t)getpid();
        uint64_t a = (uint64_t)(uintptr_t)&seed;
        seed = faro_mix64(t ^ (c << 21) ^ (p << 42) ^ a);
    }
#else
    uint64_t t = (uint64_t)time(NULL);
    uint64_t c = (uint64_t)clock();
    uint64_t a = (uint64_t)(uintptr_t)&seed;
    seed = faro_mix64(t ^ (c << 21) ^ a);
#endif
    if (seed == 0u) {
        seed = UINT64_C(0x9e3779b97f4a7c15);
    }
    return seed;
}

/* Texts of one byte, which need no block of their own. */
static char faro_g_byte_texts[256][2];

static void faro_rt_init_once_impl(void) {
    for (int b = 0; b < 256; b += 1) {
        faro_g_byte_texts[b][0] = (char)(unsigned char)b;
    }
    faro_g_max_heap_bytes = faro_parse_heap_limit_env();
    faro_g_hash_seed = faro_init_hash_seed_value();
}

static inline void faro_rt_ensure_init(void) {
#if FARO_HOST_POSIX
    pthread_once(&faro_g_rt_init_once, faro_rt_init_once_impl);
#else
    int state = atomic_load_explicit(&faro_g_rt_init_state, memory_order_acquire);
    if (state == 2) {
        return;
    }
    int expected = 0;
    if (atomic_compare_exchange_strong_explicit(
            &faro_g_rt_init_state, &expected, 1,
            memory_order_acq_rel, memory_order_acquire)) {
        faro_rt_init_once_impl();
        atomic_store_explicit(&faro_g_rt_init_state, 2, memory_order_release);
    } else {
        while (atomic_load_explicit(&faro_g_rt_init_state, memory_order_acquire) != 2) {
            faro_hw_pause();
        }
    }
#endif
}

static inline void faro_heap_reserve(size_t bytes) {
    faro_rt_ensure_init();
    size_t limit = faro_g_max_heap_bytes;
    if (limit == 0u) {
        atomic_fetch_add_explicit(&faro_g_live_heap_bytes, bytes, memory_order_relaxed);
        return;
    }
    size_t cur = atomic_load_explicit(&faro_g_live_heap_bytes, memory_order_relaxed);
    for (;;) {
        if (bytes > limit || cur > limit - bytes) {
            faro_trap("oom", "heap limit exceeded", __FILE__, (uint32_t)__LINE__);
        }
        if (atomic_compare_exchange_weak_explicit(
                &faro_g_live_heap_bytes, &cur, cur + bytes,
                memory_order_relaxed, memory_order_relaxed)) {
            return;
        }
    }
}

static inline void faro_heap_release(size_t bytes) {
    atomic_fetch_sub_explicit(&faro_g_live_heap_bytes, bytes, memory_order_relaxed);
}

void faro_secure_zero(void *ptr, size_t len) {
    if (ptr == NULL || len == 0u) {
        return;
    }
    volatile unsigned char *p = (volatile unsigned char *)ptr;
    while (len > 0u) {
        *p = 0u;
        p += 1;
        len -= 1u;
    }
}

static inline FaroRcHeader *faro_rc_hdr_mut(void *payload) {
    return (FaroRcHeader *)((char *)payload - sizeof(FaroRcHeader));
}

static inline const FaroRcHeader *faro_rc_hdr_const(const void *payload) {
    return (const FaroRcHeader *)((const char *)payload - sizeof(FaroRcHeader));
}

FARO_COLD_NORETURN void faro_trap(const char *kind, const char *msg, const char *file, uint32_t offset) {
    fprintf(stderr, "faro trap [%s]: %s at %s:%u\n",
            kind ? kind : "unknown",
            msg ? msg : "",
            file ? file : "<unknown>",
            offset);
    fflush(stderr);
    exit(101);
}

/* Freed blocks of up to FARO_BLOCK_MAX bytes wait here, by size, for the next object of the same
 * thread. The sanitizers and `--hardened` need every block to go through malloc and free. */
#if defined(__has_feature)
#if __has_feature(address_sanitizer) || __has_feature(thread_sanitizer) || __has_feature(memory_sanitizer)
#define FARO_NO_BLOCK_CACHE 1
#endif
#endif
#if defined(__SANITIZE_ADDRESS__) || defined(__SANITIZE_THREAD__) || !FARO_HOST_POSIX
#define FARO_NO_BLOCK_CACHE 1
#endif

#ifdef FARO_NO_BLOCK_CACHE
static inline size_t faro_block_size(size_t total) {
    return total;
}

static inline void *faro_block_get(size_t total) {
    return malloc(total);
}

static inline void faro_block_put(void *block, size_t total) {
    (void)total;
    free(block);
}
#else
#define FARO_BLOCK_MAX 256u
#define FARO_BLOCK_KEEP 64u

typedef struct FaroBlock {
    struct FaroBlock *next;
} FaroBlock;

typedef struct FaroBlockCache {
    FaroBlock *free[FARO_BLOCK_MAX / 16u + 1u];
    uint32_t count[FARO_BLOCK_MAX / 16u + 1u];
} FaroBlockCache;

/* Only a pointer: thread-local memory can be gone before faro_blocks_drop runs. */
static FARO_THREAD_LOCAL FaroBlockCache *faro_t_blocks;

/* What to ask malloc for, so that the block fits every object of its size class later. */
static inline size_t faro_block_size(size_t total) {
    return total <= FARO_BLOCK_MAX ? (total + 15u) / 16u * 16u : total;
}
static pthread_key_t faro_g_blocks_key;
static pthread_once_t faro_g_blocks_once = PTHREAD_ONCE_INIT;
static bool faro_g_blocks_ok = false;

static void faro_blocks_drop(void *arg) {
    FaroBlockCache *c = (FaroBlockCache *)arg;
    faro_t_blocks = NULL;
    for (size_t i = 0u; i < sizeof(c->free) / sizeof(c->free[0]); i += 1u) {
        FaroBlock *b = c->free[i];
        while (b != NULL) {
            FaroBlock *next = b->next;
            free(b);
            b = next;
        }
    }
    free(c);
}

static void faro_blocks_make_key(void) {
    faro_g_blocks_ok = pthread_key_create(&faro_g_blocks_key, faro_blocks_drop) == 0;
}

static FaroBlockCache *faro_blocks_new(void) {
    pthread_once(&faro_g_blocks_once, faro_blocks_make_key);
    FaroBlockCache *c = faro_g_blocks_ok ? (FaroBlockCache *)calloc(1u, sizeof(FaroBlockCache)) : NULL;
    if (c != NULL && pthread_setspecific(faro_g_blocks_key, c) != 0) {
        free(c);
        c = NULL;
    }
    faro_t_blocks = c;
    return c;
}

static inline void *faro_block_get(size_t total) {
    size_t size = faro_block_size(total);
    if (size > FARO_BLOCK_MAX) {
        return malloc(size);
    }
    size_t cls = size / 16u;
    FaroBlockCache *c = faro_t_blocks;
    FaroBlock *b = c != NULL ? c->free[cls] : NULL;
    if (b == NULL) {
        return malloc(size);
    }
    c->free[cls] = b->next;
    c->count[cls] -= 1u;
    return b;
}

static inline void faro_block_put(void *block, size_t total) {
    size_t cls = (total + 15u) / 16u;
    FaroBlockCache *c = faro_t_blocks;
    if (c == NULL && total <= FARO_BLOCK_MAX) {
        c = faro_blocks_new();
    }
    if (total > FARO_BLOCK_MAX || c == NULL || c->count[cls] >= FARO_BLOCK_KEEP) {
        free(block);
        return;
    }
    FaroBlock *b = (FaroBlock *)block;
    b->next = c->free[cls];
    c->free[cls] = b;
    c->count[cls] += 1u;
}
#endif

void *faro_rc_alloc(size_t payload_size, uint32_t tag, FaroDropFn drop_fn) {
    if (payload_size > SIZE_MAX - sizeof(FaroRcHeader)) {
        faro_trap("overflow", "allocation size overflow", __FILE__, (uint32_t)__LINE__);
    }
    size_t total = sizeof(FaroRcHeader) + payload_size;
    faro_heap_reserve(total);
    FaroRcHeader *hdr = (FaroRcHeader *)faro_block_get(total);
    if (hdr == NULL) {
        faro_heap_release(total);
        faro_trap("oom", "out of memory", __FILE__, (uint32_t)__LINE__);
    }
    hdr->rc = 1;
    hdr->flags = 0u;
    hdr->tag = tag;
    hdr->alloc_size = payload_size;
    hdr->drop_fn = drop_fn;
    atomic_fetch_add_explicit(&faro_g_live_allocs, 1, memory_order_relaxed);
    return (void *)((char *)hdr + sizeof(FaroRcHeader));
}

static void faro_rc_free(void *payload) {
    FaroRcHeader *hdr = faro_rc_hdr_mut(payload);
    size_t total = sizeof(FaroRcHeader) + hdr->alloc_size;
    if (hdr->drop_fn != NULL) {
        hdr->drop_fn(payload);
    }
    atomic_fetch_sub_explicit(&faro_g_live_allocs, 1, memory_order_relaxed);
    faro_heap_release(total);
    faro_block_put(hdr, total);
}

_Atomic bool faro_g_threads = false;

static inline bool faro_rc_is_shared(const FaroRcHeader *hdr) {
    return (hdr->flags & FARO_RC_MT) != 0u || atomic_load_explicit(&faro_g_threads, memory_order_relaxed);
}

void faro_rc_inc(void *payload) {
    if (payload == NULL) {
        return;
    }
    FaroRcHeader *hdr = (FaroRcHeader *)((char *)payload - sizeof(FaroRcHeader));
    if (!faro_rc_is_shared(hdr)) {
        hdr->rc += 1;
    } else {
        atomic_fetch_add_explicit(&hdr->atomic_rc, 1, memory_order_relaxed);
    }
}

void faro_rc_dec(void *payload) {
    if (payload == NULL) {
        return;
    }
    FaroRcHeader *hdr = (FaroRcHeader *)((char *)payload - sizeof(FaroRcHeader));
    if (!faro_rc_is_shared(hdr)) {
        hdr->rc -= 1;
        if (hdr->rc != 0) {
            return;
        }
    } else if (atomic_fetch_sub_explicit(&hdr->atomic_rc, 1, memory_order_acq_rel) != 1) {
        return;
    }
    faro_rc_free(payload);
}

bool faro_rc_is_unique(const void *payload) {
    if (payload == NULL) {
        return false;
    }
    const FaroRcHeader *hdr = faro_rc_hdr_const(payload);
    if (!faro_rc_is_shared(hdr)) {
        return hdr->rc == 1;
    }
    /* Cast away const for C11 atomic_load_explicit (C11 accepts non-const, some headers differ). */
    const _Atomic int64_t *ap = &hdr->atomic_rc;
    return atomic_load_explicit((_Atomic int64_t *)ap, memory_order_acquire) == 1;
}

void *faro_rc_reset_reuse(void *payload, size_t new_size, uint32_t tag, FaroDropFn drop_fn) {
    if (payload != NULL && faro_rc_is_unique(payload)) {
        FaroRcHeader *hdr = faro_rc_hdr_mut(payload);
        if (hdr->alloc_size >= new_size) {
            /* Object is uniquely owned; drop old payload children, then reset to RC=1 in-place. */
            if (hdr->drop_fn != NULL) {
                hdr->drop_fn(payload);
            }
            hdr->flags = 0u;
            hdr->rc = 1;
            hdr->tag = tag;
            hdr->drop_fn = drop_fn;
            return payload;
        }
    }
    if (payload != NULL) {
        faro_rc_dec(payload);
    }
    return faro_rc_alloc(new_size, tag, drop_fn);
}

void faro_rc_mark_mt(void *payload) {
    if (payload == NULL) {
        return;
    }
    FaroRcHeader *hdr = faro_rc_hdr_mut(payload);
    if ((hdr->flags & FARO_RC_MT) == 0u) {
        int64_t cur = hdr->rc;
        atomic_init(&hdr->atomic_rc, cur);
        hdr->flags |= FARO_RC_MT;
    }
}

int64_t faro_rt_live_allocs(void) {
    return atomic_load_explicit(&faro_g_live_allocs, memory_order_seq_cst);
}

size_t faro_rt_live_heap_bytes(void) {
    return atomic_load_explicit(&faro_g_live_heap_bytes, memory_order_seq_cst);
}

void faro_rt_reset_stats(void) {
    atomic_store_explicit(&faro_g_live_allocs, 0, memory_order_seq_cst);
    atomic_store_explicit(&faro_g_live_heap_bytes, 0, memory_order_seq_cst);
}

/* Strings */
FaroStr faro_str_static(const char *lit, size_t len) {
    if (lit == NULL && len > 0u) {
        faro_trap("null", "null pointer with non-zero string length", __FILE__, (uint32_t)__LINE__);
    }
    FaroStr s;
    s.data = lit ? lit : "";
    s.len = len;
    s.is_heap = false;
    return s;
}

FaroStr faro_str_from_bytes(const char *bytes, size_t len) {
    if (bytes == NULL && len > 0u) {
        faro_trap("null", "null pointer with non-zero string length", __FILE__, (uint32_t)__LINE__);
    }
    if (len == SIZE_MAX) {
        faro_trap("overflow", "string length overflow", __FILE__, (uint32_t)__LINE__);
    }
    if (len < 2u) {
        faro_rt_ensure_init();
        return faro_str_static(len == 0u ? "" : faro_g_byte_texts[(unsigned char)bytes[0]], len);
    }
    char *buf = (char *)faro_rc_alloc(len + 1u, FARO_TAG_STR, NULL);
    if (len > 0u && bytes != NULL) {
        memcpy(buf, bytes, len);
    }
    buf[len] = '\0';
    FaroStr s;
    s.data = buf;
    s.len = len;
    s.is_heap = true;
    return s;
}

bool faro_str_eq(FaroStr a, FaroStr b) {
    if (a.len != b.len) {
        return false;
    }
    if (a.len == 0u || a.data == b.data) {
        return true;
    }
    return memcmp(a.data, b.data, a.len) == 0;
}

FaroStr faro_str_concat(FaroStr a, FaroStr b) {
    if (b.len >= SIZE_MAX || a.len > SIZE_MAX - 1u - b.len) {
        faro_trap("overflow", "string concat length overflow", __FILE__, (uint32_t)__LINE__);
    }
    size_t total = a.len + b.len;
    char *buf = (char *)faro_rc_alloc(total + 1u, FARO_TAG_STR, NULL);
    if (a.len > 0u && a.data != NULL) {
        memcpy(buf, a.data, a.len);
    }
    if (b.len > 0u && b.data != NULL) {
        memcpy(buf + a.len, b.data, b.len);
    }
    buf[total] = '\0';
    FaroStr s;
    s.data = buf;
    s.len = total;
    s.is_heap = true;
    return s;
}

FaroStr faro_str_slice(FaroStr s, size_t start, size_t end, const char *file, uint32_t offset) {
    if (start > end || end > s.len ||
        (start < s.len && (((uint8_t)s.data[start] & 0xC0u) == 0x80u)) ||
        (end < s.len && (((uint8_t)s.data[end] & 0xC0u) == 0x80u))) {
        faro_trap("bounds", "string slice out of bounds", file, offset);
    }
    size_t slice_len = end - start;
    const char *src = slice_len == 0u ? "" : (s.data + start);
    return faro_str_from_bytes(src, slice_len);
}

bool faro_str_is_empty(FaroStr s) {
    return s.len == 0u;
}

uint8_t faro_str_byte_at(FaroStr s, size_t idx, const char *file, uint32_t offset) {
    if (idx >= s.len) {
        faro_trap("bounds", "str.byte_at index out of bounds", file, offset);
    }
    return (uint8_t)s.data[idx];
}

bool faro_str_contains(FaroStr hay, FaroStr needle) {
    if (needle.len == 0u) {
        return true;
    }
    if (needle.len > hay.len) {
        return false;
    }
    size_t limit = hay.len - needle.len;
    for (size_t i = 0u; i <= limit; i += 1u) {
        if (memcmp(hay.data + i, needle.data, needle.len) == 0) {
            return true;
        }
    }
    return false;
}

bool faro_str_starts_with(FaroStr s, FaroStr prefix) {
    if (prefix.len > s.len) {
        return false;
    }
    if (prefix.len == 0u) {
        return true;
    }
    return memcmp(s.data, prefix.data, prefix.len) == 0;
}

bool faro_str_ends_with(FaroStr s, FaroStr suffix) {
    if (suffix.len > s.len) {
        return false;
    }
    if (suffix.len == 0u) {
        return true;
    }
    return memcmp(s.data + (s.len - suffix.len), suffix.data, suffix.len) == 0;
}

FaroSlice faro_slice_part(FaroSlice s, size_t start, size_t end, size_t elem_size) {
    if (start > end || end > s.len) {
        faro_trap("bounds", "slice range out of bounds", __FILE__, (uint32_t)__LINE__);
    }
    FaroSlice out;
    out.len = end - start;
    out.ptr = (out.len == 0u) ? NULL : (const void *)((const char *)s.ptr + start * elem_size);
    out.owner = s.owner;
    return out;
}

FaroSlice faro_str_as_bytes(FaroStr s) {
    FaroSlice out;
    out.ptr = (s.len == 0u) ? NULL : (const void *)s.data;
    out.len = s.len;
    out.owner = s.is_heap ? (void *)(uintptr_t)s.data : NULL;
    return out;
}

static bool faro_is_ascii_ws(uint8_t b) {
    return b == (uint8_t)' ' || b == (uint8_t)'\t' || b == (uint8_t)'\n' ||
           b == (uint8_t)'\r' || b == (uint8_t)'\v' || b == (uint8_t)'\f';
}

FaroStr faro_str_trim(FaroStr s) {
    size_t start = 0u;
    size_t end = s.len;
    while (start < end && faro_is_ascii_ws((uint8_t)s.data[start])) {
        start += 1u;
    }
    while (end > start && faro_is_ascii_ws((uint8_t)s.data[end - 1u])) {
        end -= 1u;
    }
    if (start == end) {
        return faro_str_from_bytes("", 0u);
    }
    return faro_str_from_bytes(s.data + start, end - start);
}

FaroStr faro_str_from_i64(int64_t val) {
    char buf[32];
    int n = snprintf(buf, sizeof(buf), "%" PRId64, val);
    if (n < 0) {
        faro_trap("format", "failed to format i64", __FILE__, (uint32_t)__LINE__);
    }
    return faro_str_from_bytes(buf, (size_t)n);
}

FaroStr faro_str_from_u64(uint64_t val) {
    char buf[32];
    int n = snprintf(buf, sizeof(buf), "%" PRIu64, val);
    if (n < 0) {
        faro_trap("format", "failed to format u64", __FILE__, (uint32_t)__LINE__);
    }
    return faro_str_from_bytes(buf, (size_t)n);
}

FaroStr faro_str_from_char(uint32_t cp) {
    char buf[4];
    size_t len = 0u;
    if (cp <= 0x7Fu) {
        buf[0] = (char)cp;
        len = 1u;
    } else if (cp <= 0x7FFu) {
        buf[0] = (char)(0xC0u | (cp >> 6u));
        buf[1] = (char)(0x80u | (cp & 0x3Fu));
        len = 2u;
    } else if (cp <= 0xFFFFu) {
        buf[0] = (char)(0xE0u | (cp >> 12u));
        buf[1] = (char)(0x80u | ((cp >> 6u) & 0x3Fu));
        buf[2] = (char)(0x80u | (cp & 0x3Fu));
        len = 3u;
    } else if (cp <= 0x10FFFFu) {
        buf[0] = (char)(0xF0u | (cp >> 18u));
        buf[1] = (char)(0x80u | ((cp >> 12u) & 0x3Fu));
        buf[2] = (char)(0x80u | ((cp >> 6u) & 0x3Fu));
        buf[3] = (char)(0x80u | (cp & 0x3Fu));
        len = 4u;
    } else {
        /* Replacement character U+FFFD */
        buf[0] = (char)0xEFu;
        buf[1] = (char)0xBFu;
        buf[2] = (char)0xBDu;
        len = 3u;
    }
    return faro_str_from_bytes(buf, len);
}

FaroStr faro_str_from_f32(float val) {
    if (isnan(val)) {
        return faro_str_static("NaN", 3u);
    }
    if (isinf(val)) {
        return val < 0.0f ? faro_str_static("-inf", 4u) : faro_str_static("inf", 3u);
    }
    char buf[64];
    int n = snprintf(buf, sizeof(buf), "%.7g", (double)val);
    if (n < 0) {
        faro_trap("format", "failed to format f32", __FILE__, (uint32_t)__LINE__);
    }
    return faro_str_from_bytes(buf, (size_t)n);
}

FaroStr faro_str_from_f64(double val) {
    if (isnan(val)) {
        return faro_str_static("NaN", 3u);
    }
    if (isinf(val)) {
        return val < 0.0 ? faro_str_static("-inf", 4u) : faro_str_static("inf", 3u);
    }
    char buf[64];
    int n = snprintf(buf, sizeof(buf), "%.15g", val);
    if (n < 0) {
        faro_trap("format", "failed to format f64", __FILE__, (uint32_t)__LINE__);
    }
    return faro_str_from_bytes(buf, (size_t)n);
}

bool faro_str_parse_u64(FaroStr s, uint64_t *out) {
    if (s.len == 0u || s.data == NULL) {
        return false;
    }
    size_t i = 0u;
    if (s.data[i] == '+') {
        i += 1u;
    }
    if (i >= s.len) {
        return false;
    }
    uint64_t acc = 0u;
    for (; i < s.len; i += 1u) {
        uint8_t ch = (uint8_t)s.data[i];
        if (ch < (uint8_t)'0' || ch > (uint8_t)'9') {
            return false;
        }
        uint64_t d = (uint64_t)(ch - (uint8_t)'0');
        if (acc > (UINT64_MAX - d) / UINT64_C(10)) {
            return false;
        }
        acc = acc * UINT64_C(10) + d;
    }
    if (out != NULL) {
        *out = acc;
    }
    return true;
}

bool faro_str_parse_i64(FaroStr s, int64_t *out) {
    if (s.len == 0u || s.data == NULL) {
        return false;
    }
    size_t i = 0u;
    bool neg = false;
    if (s.data[i] == '-') {
        neg = true;
        i += 1u;
    } else if (s.data[i] == '+') {
        i += 1u;
    }
    if (i >= s.len) {
        return false;
    }
    uint64_t limit = neg ? ((uint64_t)INT64_MAX + UINT64_C(1)) : (uint64_t)INT64_MAX;
    uint64_t acc = 0u;
    for (; i < s.len; i += 1u) {
        uint8_t ch = (uint8_t)s.data[i];
        if (ch < (uint8_t)'0' || ch > (uint8_t)'9') {
            return false;
        }
        uint64_t d = (uint64_t)(ch - (uint8_t)'0');
        if (acc > (limit - d) / UINT64_C(10)) {
            return false;
        }
        acc = acc * UINT64_C(10) + d;
    }
    if (out != NULL) {
        if (neg) {
            *out = (acc == (uint64_t)INT64_MAX + UINT64_C(1)) ? INT64_MIN : -(int64_t)acc;
        } else {
            *out = (int64_t)acc;
        }
    }
    return true;
}

FaroStr faro_str_concat_slice(FaroSlice parts) {
    if (parts.ptr == NULL && parts.len > 0u) {
        faro_trap("null", "null slice pointer with non-zero length", __FILE__, (uint32_t)__LINE__);
    }
    const FaroStr *arr = (const FaroStr *)parts.ptr;
    size_t total = 0u;
    for (size_t i = 0u; i < parts.len; i += 1u) {
        if (arr[i].data == NULL && arr[i].len > 0u) {
            faro_trap("null", "null pointer with non-zero string length", __FILE__, (uint32_t)__LINE__);
        }
        if (arr[i].len > SIZE_MAX - 1u - total) {
            faro_trap("overflow", "string concat length overflow", __FILE__, (uint32_t)__LINE__);
        }
        total += arr[i].len;
    }
    char *buf = (char *)faro_rc_alloc(total + 1u, FARO_TAG_STR, NULL);
    size_t pos = 0u;
    for (size_t i = 0u; i < parts.len; i += 1u) {
        if (arr[i].len > 0u && arr[i].data != NULL) {
            memcpy(buf + pos, arr[i].data, arr[i].len);
            pos += arr[i].len;
        }
    }
    buf[total] = '\0';
    FaroStr s;
    s.data = buf;
    s.len = total;
    s.is_heap = true;
    return s;
}

FaroStr faro_str_fmt(FaroStr tmpl, FaroSlice args) {
    if (tmpl.data == NULL && tmpl.len > 0u) {
        faro_trap("null", "null template pointer with non-zero string length", __FILE__, (uint32_t)__LINE__);
    }
    if (args.ptr == NULL && args.len > 0u) {
        faro_trap("null", "null args slice pointer with non-zero length", __FILE__, (uint32_t)__LINE__);
    }
    const FaroStr *arr = (const FaroStr *)args.ptr;
    size_t total = 0u;
    size_t arg_idx = 0u;
    size_t i = 0u;
    while (i < tmpl.len) {
        if (i + 1u < tmpl.len && tmpl.data[i] == '{' && tmpl.data[i + 1u] == '}' &&
            arg_idx < args.len) {
            if (arr[arg_idx].data == NULL && arr[arg_idx].len > 0u) {
                faro_trap("null", "null arg pointer with non-zero string length", __FILE__, (uint32_t)__LINE__);
            }
            size_t alen = arr[arg_idx].len;
            if (alen > SIZE_MAX - 1u - total) {
                faro_trap("overflow", "string fmt length overflow", __FILE__, (uint32_t)__LINE__);
            }
            total += alen;
            arg_idx += 1u;
            i += 2u;
        } else {
            if (total >= SIZE_MAX - 1u) {
                faro_trap("overflow", "string fmt length overflow", __FILE__, (uint32_t)__LINE__);
            }
            total += 1u;
            i += 1u;
        }
    }
    char *buf = (char *)faro_rc_alloc(total + 1u, FARO_TAG_STR, NULL);
    size_t pos = 0u;
    arg_idx = 0u;
    i = 0u;
    while (i < tmpl.len) {
        if (i + 1u < tmpl.len && tmpl.data[i] == '{' && tmpl.data[i + 1u] == '}' &&
            arg_idx < args.len) {
            FaroStr a = arr[arg_idx];
            if (a.len > 0u && a.data != NULL) {
                memcpy(buf + pos, a.data, a.len);
                pos += a.len;
            }
            arg_idx += 1u;
            i += 2u;
        } else {
            buf[pos] = tmpl.data[i];
            pos += 1u;
            i += 1u;
        }
    }
    buf[total] = '\0';
    FaroStr out;
    out.data = buf;
    out.len = total;
    out.is_heap = true;
    return out;
}

/* Slices */
typedef struct FaroHeapHdr {
    _Alignas(max_align_t) size_t size;
} FaroHeapHdr;

/* Internal overflow-checked tracked heap allocation helpers */
static size_t faro_rt_mul_size(size_t a, size_t b) {
    if (b != 0u && a > SIZE_MAX / b) {
        faro_trap("overflow", "allocation size overflow", __FILE__, (uint32_t)__LINE__);
    }
    return a * b;
}

static void *faro_rt_malloc(size_t size) {
    if (size == 0u) {
        return NULL;
    }
    if (size > SIZE_MAX - sizeof(FaroHeapHdr)) {
        faro_trap("overflow", "allocation size overflow", __FILE__, (uint32_t)__LINE__);
    }
    size_t total = sizeof(FaroHeapHdr) + size;
    faro_heap_reserve(total);
    FaroHeapHdr *hdr = (FaroHeapHdr *)faro_block_get(total);
    if (hdr == NULL) {
        faro_heap_release(total);
        faro_trap("oom", "out of memory", __FILE__, (uint32_t)__LINE__);
    }
    hdr->size = size;
    atomic_fetch_add_explicit(&faro_g_live_allocs, 1, memory_order_relaxed);
    return (void *)(hdr + 1);
}

static void *faro_rt_calloc(size_t count, size_t elem_size) {
    size_t payload = faro_rt_mul_size(count, elem_size);
    if (payload == 0u) {
        return NULL;
    }
    if (payload > SIZE_MAX - sizeof(FaroHeapHdr)) {
        faro_trap("overflow", "allocation size overflow", __FILE__, (uint32_t)__LINE__);
    }
    size_t total = sizeof(FaroHeapHdr) + payload;
    faro_heap_reserve(total);
    FaroHeapHdr *hdr = (FaroHeapHdr *)calloc(1u, faro_block_size(total));
    if (hdr == NULL) {
        faro_heap_release(total);
        faro_trap("oom", "out of memory", __FILE__, (uint32_t)__LINE__);
    }
    hdr->size = payload;
    atomic_fetch_add_explicit(&faro_g_live_allocs, 1, memory_order_relaxed);
    return (void *)(hdr + 1);
}

static void faro_rt_free(void *ptr) {
    if (ptr != NULL) {
        FaroHeapHdr *hdr = ((FaroHeapHdr *)ptr) - 1;
        size_t total = sizeof(FaroHeapHdr) + hdr->size;
        atomic_fetch_sub_explicit(&faro_g_live_allocs, 1, memory_order_relaxed);
        faro_heap_release(total);
        faro_block_put(hdr, total);
    }
}

static void *faro_rt_realloc(void *ptr, size_t new_size) {
    if (new_size == 0u) {
        faro_rt_free(ptr);
        return NULL;
    }
    if (ptr == NULL) {
        return faro_rt_malloc(new_size);
    }
    if (new_size > SIZE_MAX - sizeof(FaroHeapHdr)) {
        faro_trap("overflow", "allocation size overflow", __FILE__, (uint32_t)__LINE__);
    }
    FaroHeapHdr *hdr = ((FaroHeapHdr *)ptr) - 1;
    size_t old_size = hdr->size;
    if (new_size > old_size) {
        faro_heap_reserve(new_size - old_size);
    }
    FaroHeapHdr *nhdr = (FaroHeapHdr *)realloc(hdr, faro_block_size(sizeof(FaroHeapHdr) + new_size));
    if (nhdr == NULL) {
        if (new_size > old_size) {
            faro_heap_release(new_size - old_size);
        }
        faro_trap("oom", "out of memory", __FILE__, (uint32_t)__LINE__);
    }
    nhdr->size = new_size;
    if (new_size < old_size) {
        faro_heap_release(old_size - new_size);
    }
    return (void *)(nhdr + 1);
}

/* Keyed FNV-1a 64-bit hash (HashDoS protection) & FaroElemOps helpers */
static uint64_t faro_fnv1a64(const void *data, size_t len) {
    faro_rt_ensure_init();
    uint64_t seed = faro_g_hash_seed;
    uint64_t h = UINT64_C(14695981039346656037) ^ seed;
    const uint8_t *bytes = (const uint8_t *)data;
    for (size_t i = 0u; i < len; i += 1u) {
        h ^= (uint64_t)bytes[i];
        h *= UINT64_C(1099511628211);
    }
    return faro_mix64(h ^ seed);
}

static inline void faro_elem_move(size_t elem_size, void *dst, const void *src) {
    if (elem_size > 0u) {
        memcpy(dst, src, elem_size);
    }
}

static inline void faro_elem_dup(const FaroElemOps *ops, void *dst, const void *src) {
    if (ops->dup_elem != NULL) {
        ops->dup_elem(dst, src);
    } else if (ops->elem_size > 0u) {
        memcpy(dst, src, ops->elem_size);
    }
}

static inline void faro_elem_drop(const FaroElemOps *ops, void *elem) {
    if (ops->drop_elem != NULL) {
        ops->drop_elem(elem);
    }
}

static inline bool faro_elem_eq(const FaroElemOps *ops, const void *a, const void *b) {
    if (ops->eq_elem != NULL) {
        return ops->eq_elem(a, b);
    }
    if (ops->elem_size == 0u) {
        return true;
    }
    return memcmp(a, b, ops->elem_size) == 0;
}

static inline uint64_t faro_elem_hash(const FaroElemOps *ops, const void *elem) {
    if (ops->hash_elem != NULL) {
        uint64_t h = ops->hash_elem(elem);
        if (ops->hash_elem != faro_str_elem_hash) {
            faro_rt_ensure_init();
            h = faro_mix64(h ^ faro_g_hash_seed);
        }
        return h;
    }
    if (ops->elem_size == 0u) {
        return faro_fnv1a64(NULL, 0u);
    }
    return faro_fnv1a64(elem, ops->elem_size);
}

void faro_str_elem_dup(void *dst, const void *src) {
    if (dst == NULL || src == NULL) {
        faro_trap("null", "null pointer in faro_str_elem_dup", __FILE__, (uint32_t)__LINE__);
    }
    FaroStr s;
    memcpy(&s, src, sizeof(FaroStr));
    FaroStr dup = faro_str_dup(s);
    memcpy(dst, &dup, sizeof(FaroStr));
}

void faro_str_elem_drop(void *elem) {
    if (elem == NULL) {
        return;
    }
    FaroStr s;
    memcpy(&s, elem, sizeof(FaroStr));
    faro_str_drop(s);
}

bool faro_str_elem_eq(const void *a, const void *b) {
    if (a == NULL || b == NULL) {
        return a == b;
    }
    FaroStr sa;
    FaroStr sb;
    memcpy(&sa, a, sizeof(FaroStr));
    memcpy(&sb, b, sizeof(FaroStr));
    return faro_str_eq(sa, sb);
}

uint64_t faro_str_elem_hash(const void *elem) {
    if (elem == NULL) {
        return faro_fnv1a64(NULL, 0u);
    }
    FaroStr s;
    memcpy(&s, elem, sizeof(FaroStr));
    return faro_fnv1a64(s.data, s.len);
}

void faro_str_elem_mark_mt(void *elem) {
    if (elem == NULL) {
        return;
    }
    FaroStr s;
    memcpy(&s, elem, sizeof(FaroStr));
    faro_str_mark_mt(s);
}

const FaroElemOps FARO_ELEM_OPS_STR = {
    sizeof(FaroStr),
    faro_str_elem_dup,
    faro_str_elem_drop,
    faro_str_elem_eq,
    faro_str_elem_hash,
    faro_str_elem_mark_mt
};

/* FaroVec: RC-managed dynamic array with FBIP unique-in-place / CoW mutation */
static void faro_vec_inner_drop(void *payload) {
    FaroVecInner *vec = (FaroVecInner *)payload;
    if (vec->ops.drop_elem != NULL) {
        for (size_t i = 0u; i < vec->len; i += 1u) {
            void *slot = vec->ops.elem_size > 0u
                ? (void *)(vec->data + i * vec->ops.elem_size)
                : (void *)&vec->zero_dummy;
            vec->ops.drop_elem(slot);
        }
    }
    faro_rt_free(vec->data);
    vec->data = NULL;
    vec->len = 0u;
    vec->cap = 0u;
}

static FaroVecInner *faro_vec_alloc_inner(FaroElemOps ops) {
    FaroVecInner *inner = (FaroVecInner *)faro_rc_alloc(
        sizeof(FaroVecInner), FARO_TAG_VEC, faro_vec_inner_drop);
    inner->ops = ops;
    inner->len = 0u;
    inner->cap = 0u;
    inner->data = NULL;
    inner->zero_dummy = 0u;
    return inner;
}

static FaroVecInner *faro_vec_ensure_unique(FaroVec *v) {
    if (v == NULL || v->inner == NULL) {
        faro_trap("null", "null FaroVec", __FILE__, (uint32_t)__LINE__);
    }
    if (!faro_rc_is_unique(v->inner)) {
        FaroVec cloned = faro_vec_copy(*v);
        faro_vec_drop(*v);
        *v = cloned;
    }
    return v->inner;
}

FaroVec faro_vec_new(FaroElemOps ops) {
    FaroVec v;
    v.inner = faro_vec_alloc_inner(ops);
    return v;
}

FaroVec faro_vec_with_capacity(FaroElemOps ops, size_t cap) {
    FaroVecInner *inner = faro_vec_alloc_inner(ops);
    if (cap > 0u) {
        if (ops.elem_size > 0u) {
            size_t bytes = faro_rt_mul_size(cap, ops.elem_size);
            inner->data = (char *)faro_rt_malloc(bytes);
        }
        inner->cap = cap;
    }
    FaroVec v;
    v.inner = inner;
    return v;
}

FaroVec faro_vec_dup(FaroVec v) {
    faro_rc_inc(v.inner);
    return v;
}

void faro_vec_drop(FaroVec v) {
    faro_rc_dec(v.inner);
}

FaroVec faro_vec_copy(FaroVec v) {
    if (v.inner == NULL) {
        FaroVec empty = { NULL };
        return empty;
    }
    const FaroVecInner *src = v.inner;
    FaroVecInner *dst = faro_vec_alloc_inner(src->ops);
    if (src->len > 0u) {
        if (src->ops.elem_size > 0u) {
            size_t bytes = faro_rt_mul_size(src->len, src->ops.elem_size);
            dst->data = (char *)faro_rt_malloc(bytes);
            if (src->ops.dup_elem == NULL) {
                memcpy(dst->data, src->data, bytes);
            } else {
                for (size_t i = 0u; i < src->len; i += 1u) {
                    size_t off = i * src->ops.elem_size;
                    src->ops.dup_elem(dst->data + off, src->data + off);
                }
            }
        } else if (src->ops.dup_elem != NULL) {
            for (size_t i = 0u; i < src->len; i += 1u) {
                src->ops.dup_elem(&dst->zero_dummy, &src->zero_dummy);
            }
        }
        dst->len = src->len;
        dst->cap = src->len;
    }
    FaroVec out;
    out.inner = dst;
    return out;
}

bool faro_vec_is_empty(FaroVec v) {
    return v.inner == NULL || v.inner->len == 0u;
}

void faro_vec_push(FaroVec *v, const void *elem) {
    FaroVecInner *vec = faro_vec_ensure_unique(v);
    if (vec->ops.elem_size > 0u && elem == NULL) {
        faro_trap("null", "null element pointer in faro_vec_push", __FILE__, (uint32_t)__LINE__);
    }
    if (vec->len == vec->cap) {
        size_t new_cap;
        if (vec->cap == 0u) {
            new_cap = 8u;
        } else if (vec->cap > SIZE_MAX / 2u) {
            faro_trap("overflow", "vec capacity overflow", __FILE__, (uint32_t)__LINE__);
        } else {
            new_cap = vec->cap * 2u;
        }
        if (vec->ops.elem_size > 0u) {
            size_t new_bytes = faro_rt_mul_size(new_cap, vec->ops.elem_size);
            char *new_data = (char *)faro_rt_malloc(new_bytes);
            if (vec->len > 0u && vec->data != NULL) {
                memcpy(new_data, vec->data, vec->len * vec->ops.elem_size);
            }
            /* Copy *elem before freeing old vec->data in case elem aliases into vec->data. */
            faro_elem_move(vec->ops.elem_size, new_data + vec->len * vec->ops.elem_size, elem);
            faro_rt_free(vec->data);
            vec->data = new_data;
        }
        vec->cap = new_cap;
        vec->len += 1u;
        return;
    }
    if (vec->ops.elem_size > 0u) {
        faro_elem_move(vec->ops.elem_size, vec->data + vec->len * vec->ops.elem_size, elem);
    }
    vec->len += 1u;
}

bool faro_vec_pop(FaroVec *v, void *out_elem) {
    if (v == NULL) {
        faro_trap("null", "null FaroVec pointer", __FILE__, (uint32_t)__LINE__);
    }
    if (v->inner == NULL || v->inner->len == 0u) {
        return false;
    }
    FaroVecInner *vec = faro_vec_ensure_unique(v);
    vec->len -= 1u;
    void *slot = vec->ops.elem_size > 0u
        ? (void *)(vec->data + vec->len * vec->ops.elem_size)
        : (void *)&vec->zero_dummy;
    if (out_elem != NULL) {
        faro_elem_move(vec->ops.elem_size, out_elem, slot);
    } else {
        faro_elem_drop(&vec->ops, slot);
    }
    return true;
}

const void *faro_vec_get(FaroVec v, size_t idx, const char *file, uint32_t offset) {
    size_t len = faro_vec_len(v);
    faro_slice_bounds_check(idx, len, file, offset);
    if (v.inner->ops.elem_size == 0u) {
        return &v.inner->zero_dummy;
    }
    return (const void *)(v.inner->data + idx * v.inner->ops.elem_size);
}

#define FARO_SIM_PAGES 64u
#define FARO_SIM_PAGE_SIZE 4096u

volatile void *faro_sim_mmio(size_t addr);

volatile void *faro_sim_mmio(size_t addr) {
    static struct {
        bool used;
        size_t page;
        _Alignas(8) unsigned char bytes[FARO_SIM_PAGE_SIZE];
    } sim[FARO_SIM_PAGES];
    size_t page = addr / FARO_SIM_PAGE_SIZE;
    for (size_t i = 0u; i < FARO_SIM_PAGES; i++) {
        if (!sim[i].used) {
            sim[i].used = true;
            sim[i].page = page;
        }
        if (sim[i].page == page) {
            return sim[i].bytes + addr % FARO_SIM_PAGE_SIZE;
        }
    }
    faro_trap("mmio", "a test can use at most 64 simulated pages of registers", __FILE__, (uint32_t)__LINE__);
}

void faro_cell_set(FaroVec cell, const void *elem) {
    FaroVecInner *vec = cell.inner;
    if (vec == NULL || vec->len != 1u) {
        faro_trap("signal", "write to a value that was disposed", __FILE__, (uint32_t)__LINE__);
    }
    size_t size = vec->ops.elem_size;
    if (size == 0u) {
        return;
    }
    /* Dropping the old value may run code that reads the cell, so put the new one in first. */
    char *old = (char *)faro_rt_malloc(size);
    memcpy(old, vec->data, size);
    memcpy(vec->data, elem, size);
    if (vec->ops.drop_elem != NULL) {
        vec->ops.drop_elem(old);
    }
    faro_rt_free(old);
}

void faro_cell_clear(FaroVec cell) {
    FaroVecInner *vec = cell.inner;
    if (vec != NULL && vec->len == 1u) {
        vec->len = 0u;
        if (vec->ops.drop_elem != NULL) {
            vec->ops.drop_elem(vec->data);
        }
    }
}

void *faro_vec_get_mut(FaroVec *v, size_t idx, const char *file, uint32_t offset) {
    if (v == NULL || v->inner == NULL) {
        faro_trap("null", "null FaroVec", file, offset);
    }
    faro_slice_bounds_check(idx, v->inner->len, file, offset);
    FaroVecInner *vec = faro_vec_ensure_unique(v);
    if (vec->ops.elem_size == 0u) {
        return &vec->zero_dummy;
    }
    return (void *)(vec->data + idx * vec->ops.elem_size);
}

void faro_vec_take_at(FaroVec *v, size_t idx, void *out_elem, const char *file, uint32_t offset) {
    if (v == NULL || v->inner == NULL) {
        faro_trap("null", "null FaroVec", file, offset);
    }
    faro_slice_bounds_check(idx, v->inner->len, file, offset);
    FaroVecInner *vec = faro_vec_ensure_unique(v);
    if (vec->ops.elem_size > 0u) {
        char *slot = vec->data + idx * vec->ops.elem_size;
        if (out_elem != NULL) {
            memcpy(out_elem, slot, vec->ops.elem_size);
        } else {
            faro_elem_drop(&vec->ops, slot);
        }
        size_t tail = vec->len - 1u - idx;
        if (tail > 0u) {
            memmove(slot, slot + vec->ops.elem_size, tail * vec->ops.elem_size);
        }
    } else if (out_elem == NULL) {
        faro_elem_drop(&vec->ops, &vec->zero_dummy);
    }
    vec->len -= 1u;
}

void faro_vec_swap(FaroVec *v, size_t i, size_t j, const char *file, uint32_t offset) {
    if (v == NULL || v->inner == NULL) {
        faro_trap("null", "null FaroVec", file, offset);
    }
    faro_slice_bounds_check(i, v->inner->len, file, offset);
    faro_slice_bounds_check(j, v->inner->len, file, offset);
    FaroVecInner *vec = faro_vec_ensure_unique(v);
    if (i == j || vec->ops.elem_size == 0u) {
        return;
    }
    char *a = vec->data + i * vec->ops.elem_size;
    char *b = vec->data + j * vec->ops.elem_size;
    uint8_t buf[256];
    size_t rem = vec->ops.elem_size;
    size_t off = 0u;
    while (rem > 0u) {
        size_t chunk = rem < sizeof(buf) ? rem : sizeof(buf);
        memcpy(buf, a + off, chunk);
        memcpy(a + off, b + off, chunk);
        memcpy(b + off, buf, chunk);
        off += chunk;
        rem -= chunk;
    }
}

void faro_vec_set(FaroVec *v, size_t idx, const void *elem, const char *file, uint32_t offset) {
    if (v == NULL || v->inner == NULL) {
        faro_trap("null", "null FaroVec", file, offset);
    }
    faro_slice_bounds_check(idx, v->inner->len, file, offset);
    FaroVecInner *vec = faro_vec_ensure_unique(v);
    if (vec->ops.elem_size > 0u && elem == NULL) {
        faro_trap("null", "null element pointer in faro_vec_set", file, offset);
    }
    void *slot = vec->ops.elem_size > 0u
        ? (void *)(vec->data + idx * vec->ops.elem_size)
        : (void *)&vec->zero_dummy;
    if (slot == elem) {
        return;
    }
    faro_elem_drop(&vec->ops, slot);
    faro_elem_move(vec->ops.elem_size, slot, elem);
}

void faro_vec_clear(FaroVec *v) {
    if (v == NULL) {
        faro_trap("null", "null FaroVec pointer", __FILE__, (uint32_t)__LINE__);
    }
    if (v->inner == NULL || v->inner->len == 0u) {
        return;
    }
    if (!faro_rc_is_unique(v->inner)) {
        FaroVec fresh = faro_vec_new(v->inner->ops);
        faro_vec_drop(*v);
        *v = fresh;
        return;
    }
    FaroVecInner *vec = v->inner;
    if (vec->ops.drop_elem != NULL) {
        for (size_t i = 0u; i < vec->len; i += 1u) {
            void *slot = vec->ops.elem_size > 0u
                ? (void *)(vec->data + i * vec->ops.elem_size)
                : (void *)&vec->zero_dummy;
            vec->ops.drop_elem(slot);
        }
    }
    vec->len = 0u;
}

FaroSlice faro_vec_as_slice(FaroVec v) {
    FaroSlice s;
    s.owner = NULL;
    if (v.inner == NULL || v.inner->len == 0u) {
        s.ptr = NULL;
        s.len = 0u;
        return s;
    }
    s.ptr = v.inner->ops.elem_size == 0u
        ? (const void *)&v.inner->zero_dummy
        : (const void *)v.inner->data;
    s.len = v.inner->len;
    return s;
}

FaroSlice faro_vec_as_mut_slice(FaroVec *v) {
    FaroVecInner *vec = faro_vec_ensure_unique(v);
    FaroVec view;
    view.inner = vec;
    return faro_vec_as_slice(view);
}

void faro_vec_mark_mt(FaroVec v) {
    if (v.inner == NULL) {
        return;
    }
    faro_rc_mark_mt((void *)v.inner);
    if (v.inner->ops.mark_mt_elem != NULL) {
        for (size_t i = 0u; i < v.inner->len; i += 1u) {
            void *slot = v.inner->ops.elem_size > 0u
                ? (void *)(v.inner->data + i * v.inner->ops.elem_size)
                : (void *)&v.inner->zero_dummy;
            v.inner->ops.mark_mt_elem(slot);
        }
    }
}

/* FaroMap: RC-managed open-addressed hash table with linear probing and tombstones */
enum {
    FARO_MAP_EMPTY = 0,
    FARO_MAP_OCCUPIED = 1,
    FARO_MAP_TOMBSTONE = 2
};

struct FaroMapInner {
    FaroElemOps key_ops;
    FaroElemOps val_ops;
    size_t len;
    size_t tombstones;
    size_t cap;
    uint8_t *states;
    char *keys;
    char *vals;
    uint8_t zero_dummy;
};

static inline void *faro_map_key_slot(FaroMapInner *map, size_t idx) {
    return map->key_ops.elem_size > 0u
        ? (void *)(map->keys + idx * map->key_ops.elem_size)
        : (void *)&map->zero_dummy;
}

static inline const void *faro_map_key_slot_const(const FaroMapInner *map, size_t idx) {
    return map->key_ops.elem_size > 0u
        ? (const void *)(map->keys + idx * map->key_ops.elem_size)
        : (const void *)&map->zero_dummy;
}

static inline void *faro_map_val_slot(FaroMapInner *map, size_t idx) {
    return map->val_ops.elem_size > 0u
        ? (void *)(map->vals + idx * map->val_ops.elem_size)
        : (void *)&map->zero_dummy;
}

static inline const void *faro_map_val_slot_const(const FaroMapInner *map, size_t idx) {
    return map->val_ops.elem_size > 0u
        ? (const void *)(map->vals + idx * map->val_ops.elem_size)
        : (const void *)&map->zero_dummy;
}

static void faro_map_inner_drop(void *payload) {
    FaroMapInner *map = (FaroMapInner *)payload;
    if (map->states != NULL) {
        for (size_t i = 0u; i < map->cap; i += 1u) {
            if (map->states[i] == FARO_MAP_OCCUPIED) {
                faro_elem_drop(&map->key_ops, faro_map_key_slot(map, i));
                faro_elem_drop(&map->val_ops, faro_map_val_slot(map, i));
            }
        }
    }
    faro_rt_free(map->states);
    faro_rt_free(map->keys);
    faro_rt_free(map->vals);
    map->states = NULL;
    map->keys = NULL;
    map->vals = NULL;
    map->len = 0u;
    map->tombstones = 0u;
    map->cap = 0u;
}

static FaroMapInner *faro_map_alloc_inner(FaroElemOps key_ops, FaroElemOps val_ops) {
    FaroMapInner *inner = (FaroMapInner *)faro_rc_alloc(
        sizeof(FaroMapInner), FARO_TAG_MAP, faro_map_inner_drop);
    inner->key_ops = key_ops;
    inner->val_ops = val_ops;
    inner->len = 0u;
    inner->tombstones = 0u;
    inner->cap = 0u;
    inner->states = NULL;
    inner->keys = NULL;
    inner->vals = NULL;
    inner->zero_dummy = 0u;
    return inner;
}

static bool faro_map_needs_rehash(size_t len, size_t tombstones, size_t cap) {
    if (cap == 0u) {
        return true;
    }
    size_t used_next = len + tombstones + 1u;
    size_t num = (cap / 10u) * 7u + ((cap % 10u) * 7u) / 10u;
    size_t rem = ((cap % 10u) * 7u) % 10u;
    return rem == 0u ? (used_next >= num) : (used_next > num);
}

static void faro_map_rehash(FaroMapInner *map, size_t new_cap) {
    uint8_t *new_states = (uint8_t *)faro_rt_calloc(new_cap, sizeof(uint8_t));
    char *new_keys = map->key_ops.elem_size > 0u
        ? (char *)faro_rt_malloc(faro_rt_mul_size(new_cap, map->key_ops.elem_size))
        : NULL;
    char *new_vals = map->val_ops.elem_size > 0u
        ? (char *)faro_rt_malloc(faro_rt_mul_size(new_cap, map->val_ops.elem_size))
        : NULL;

    size_t mask = new_cap - 1u;
    if (map->states != NULL) {
        for (size_t i = 0u; i < map->cap; i += 1u) {
            if (map->states[i] == FARO_MAP_OCCUPIED) {
                const void *k = faro_map_key_slot_const(map, i);
                const void *v = faro_map_val_slot_const(map, i);
                uint64_t h = faro_elem_hash(&map->key_ops, k);
                size_t idx = (size_t)(h & (uint64_t)mask);
                while (new_states[idx] == FARO_MAP_OCCUPIED) {
                    idx = (idx + 1u) & mask;
                }
                new_states[idx] = FARO_MAP_OCCUPIED;
                if (map->key_ops.elem_size > 0u) {
                    faro_elem_move(map->key_ops.elem_size, new_keys + idx * map->key_ops.elem_size, k);
                }
                if (map->val_ops.elem_size > 0u) {
                    faro_elem_move(map->val_ops.elem_size, new_vals + idx * map->val_ops.elem_size, v);
                }
            }
        }
    }

    faro_rt_free(map->states);
    faro_rt_free(map->keys);
    faro_rt_free(map->vals);
    map->states = new_states;
    map->keys = new_keys;
    map->vals = new_vals;
    map->cap = new_cap;
    map->tombstones = 0u;
}

static bool faro_map_find_slot(const FaroMapInner *map, const void *key, size_t *out_idx) {
    if (map == NULL || map->len == 0u || map->cap == 0u) {
        return false;
    }
    uint64_t h = faro_elem_hash(&map->key_ops, key);
    size_t mask = map->cap - 1u;
    size_t idx = (size_t)(h & (uint64_t)mask);
    for (size_t step = 0u; step < map->cap; step += 1u) {
        uint8_t st = map->states[idx];
        if (st == FARO_MAP_EMPTY) {
            return false;
        }
        if (st == FARO_MAP_OCCUPIED &&
            faro_elem_eq(&map->key_ops, faro_map_key_slot_const(map, idx), key)) {
            *out_idx = idx;
            return true;
        }
        idx = (idx + 1u) & mask;
    }
    return false;
}

static FaroMapInner *faro_map_ensure_unique(FaroMap *m) {
    if (m == NULL || m->inner == NULL) {
        faro_trap("null", "null FaroMap", __FILE__, (uint32_t)__LINE__);
    }
    if (!faro_rc_is_unique(m->inner)) {
        FaroMap cloned = faro_map_copy(*m);
        faro_map_drop(*m);
        *m = cloned;
    }
    return m->inner;
}

FaroMap faro_map_new(FaroElemOps key_ops, FaroElemOps val_ops) {
    FaroMap m;
    m.inner = faro_map_alloc_inner(key_ops, val_ops);
    return m;
}

FaroMap faro_map_dup(FaroMap m) {
    faro_rc_inc(m.inner);
    return m;
}

void faro_map_drop(FaroMap m) {
    faro_rc_dec(m.inner);
}

FaroMap faro_map_copy(FaroMap m) {
    if (m.inner == NULL) {
        FaroMap empty = { NULL };
        return empty;
    }
    const FaroMapInner *src = m.inner;
    FaroMapInner *dst = faro_map_alloc_inner(src->key_ops, src->val_ops);
    if (src->len > 0u) {
        size_t new_cap = 16u;
        while (faro_map_needs_rehash(src->len, 0u, new_cap)) {
            if (new_cap > SIZE_MAX / 2u) {
                faro_trap("overflow", "map capacity overflow", __FILE__, (uint32_t)__LINE__);
            }
            new_cap *= 2u;
        }
        dst->states = (uint8_t *)faro_rt_calloc(new_cap, sizeof(uint8_t));
        dst->keys = src->key_ops.elem_size > 0u
            ? (char *)faro_rt_malloc(faro_rt_mul_size(new_cap, src->key_ops.elem_size))
            : NULL;
        dst->vals = src->val_ops.elem_size > 0u
            ? (char *)faro_rt_malloc(faro_rt_mul_size(new_cap, src->val_ops.elem_size))
            : NULL;
        dst->cap = new_cap;

        size_t mask = new_cap - 1u;
        for (size_t i = 0u; i < src->cap; i += 1u) {
            if (src->states[i] == FARO_MAP_OCCUPIED) {
                const void *k = faro_map_key_slot_const(src, i);
                const void *v = faro_map_val_slot_const(src, i);
                uint64_t h = faro_elem_hash(&src->key_ops, k);
                size_t idx = (size_t)(h & (uint64_t)mask);
                while (dst->states[idx] == FARO_MAP_OCCUPIED) {
                    idx = (idx + 1u) & mask;
                }
                dst->states[idx] = FARO_MAP_OCCUPIED;
                faro_elem_dup(&dst->key_ops, faro_map_key_slot(dst, idx), k);
                faro_elem_dup(&dst->val_ops, faro_map_val_slot(dst, idx), v);
                dst->len += 1u;
            }
        }
    }
    FaroMap out;
    out.inner = dst;
    return out;
}

size_t faro_map_len(FaroMap m) {
    return m.inner != NULL ? m.inner->len : 0u;
}

bool faro_map_contains(FaroMap m, const void *key) {
    if (m.inner == NULL || m.inner->len == 0u) {
        return false;
    }
    if (m.inner->key_ops.elem_size > 0u && key == NULL) {
        faro_trap("null", "null key pointer in faro_map_contains", __FILE__, (uint32_t)__LINE__);
    }
    size_t idx = 0u;
    return faro_map_find_slot(m.inner, key, &idx);
}

const void *faro_map_get(FaroMap m, const void *key) {
    if (m.inner == NULL || m.inner->len == 0u) {
        return NULL;
    }
    if (m.inner->key_ops.elem_size > 0u && key == NULL) {
        faro_trap("null", "null key pointer in faro_map_get", __FILE__, (uint32_t)__LINE__);
    }
    size_t idx = 0u;
    if (!faro_map_find_slot(m.inner, key, &idx)) {
        return NULL;
    }
    return faro_map_val_slot_const(m.inner, idx);
}

bool faro_map_insert(FaroMap *m, const void *key, const void *val) {
    return faro_map_insert_old(m, key, val, NULL);
}

bool faro_map_insert_old(FaroMap *m, const void *key, const void *val, void *out_old) {
    FaroMapInner *map = faro_map_ensure_unique(m);
    if ((map->key_ops.elem_size > 0u && key == NULL) ||
        (map->val_ops.elem_size > 0u && val == NULL)) {
        faro_trap("null", "null key/value pointer in faro_map_insert", __FILE__, (uint32_t)__LINE__);
    }
    if (faro_map_needs_rehash(map->len, map->tombstones, map->cap)) {
        size_t new_cap;
        if (map->cap == 0u) {
            new_cap = 16u;
        } else if ((map->len + 1u) > (map->cap / 2u)) {
            if (map->cap > SIZE_MAX / 2u) {
                faro_trap("overflow", "map capacity overflow", __FILE__, (uint32_t)__LINE__);
            }
            new_cap = map->cap * 2u;
        } else {
            new_cap = map->cap;
        }
        faro_map_rehash(map, new_cap);
    }

    uint64_t h = faro_elem_hash(&map->key_ops, key);
    size_t mask = map->cap - 1u;
    size_t idx = (size_t)(h & (uint64_t)mask);
    size_t first_tombstone = SIZE_MAX;

    for (size_t step = 0u; step < map->cap; step += 1u) {
        uint8_t st = map->states[idx];
        if (st == FARO_MAP_EMPTY) {
            size_t target = (first_tombstone != SIZE_MAX) ? first_tombstone : idx;
            if (target == first_tombstone) {
                map->tombstones -= 1u;
            }
            map->states[target] = FARO_MAP_OCCUPIED;
            faro_elem_move(map->key_ops.elem_size, faro_map_key_slot(map, target), key);
            faro_elem_move(map->val_ops.elem_size, faro_map_val_slot(map, target), val);
            map->len += 1u;
            return true;
        }
        if (st == FARO_MAP_TOMBSTONE) {
            if (first_tombstone == SIZE_MAX) {
                first_tombstone = idx;
            }
        } else if (faro_elem_eq(&map->key_ops, faro_map_key_slot_const(map, idx), key)) {
            void *old_slot = faro_map_val_slot(map, idx);
            if (out_old != NULL) {
                faro_elem_move(map->val_ops.elem_size, out_old, old_slot);
            } else {
                faro_elem_drop(&map->val_ops, old_slot);
            }
            faro_elem_drop(&map->key_ops, (void *)key);
            faro_elem_move(map->val_ops.elem_size, old_slot, val);
            return false;
        }
        idx = (idx + 1u) & mask;
    }

    if (first_tombstone != SIZE_MAX) {
        map->tombstones -= 1u;
        map->states[first_tombstone] = FARO_MAP_OCCUPIED;
        faro_elem_move(map->key_ops.elem_size, faro_map_key_slot(map, first_tombstone), key);
        faro_elem_move(map->val_ops.elem_size, faro_map_val_slot(map, first_tombstone), val);
        map->len += 1u;
        return true;
    }
    faro_trap("internal", "unreachable full FaroMap", __FILE__, (uint32_t)__LINE__);
}

bool faro_map_remove(FaroMap *m, const void *key, void *out_val) {
    if (m == NULL) {
        faro_trap("null", "null FaroMap pointer", __FILE__, (uint32_t)__LINE__);
    }
    if (m->inner == NULL || m->inner->len == 0u) {
        return false;
    }
    if (m->inner->key_ops.elem_size > 0u && key == NULL) {
        faro_trap("null", "null key pointer in faro_map_remove", __FILE__, (uint32_t)__LINE__);
    }
    if (!faro_map_contains(*m, key)) {
        return false;
    }
    FaroMapInner *map = faro_map_ensure_unique(m);
    size_t idx = 0u;
    if (!faro_map_find_slot(map, key, &idx)) {
        return false;
    }
    faro_elem_drop(&map->key_ops, faro_map_key_slot(map, idx));
    void *val_slot = faro_map_val_slot(map, idx);
    if (out_val != NULL) {
        faro_elem_move(map->val_ops.elem_size, out_val, val_slot);
    } else {
        faro_elem_drop(&map->val_ops, val_slot);
    }
    map->states[idx] = FARO_MAP_TOMBSTONE;
    map->len -= 1u;
    map->tombstones += 1u;
    return true;
}

void faro_map_mark_mt(FaroMap m) {
    if (m.inner == NULL) {
        return;
    }
    faro_rc_mark_mt((void *)m.inner);
    if (m.inner->states != NULL &&
        (m.inner->key_ops.mark_mt_elem != NULL || m.inner->val_ops.mark_mt_elem != NULL)) {
        for (size_t i = 0u; i < m.inner->cap; i += 1u) {
            if (m.inner->states[i] == FARO_MAP_OCCUPIED) {
                if (m.inner->key_ops.mark_mt_elem != NULL) {
                    m.inner->key_ops.mark_mt_elem(faro_map_key_slot(m.inner, i));
                }
                if (m.inner->val_ops.mark_mt_elem != NULL) {
                    m.inner->val_ops.mark_mt_elem(faro_map_val_slot(m.inner, i));
                }
            }
        }
    }
}

/* FaroStore: RC-managed generational arena */
struct FaroStoreInner {
    FaroElemOps ops;
    size_t live_len;
    size_t total_slots;
    size_t slot_cap;
    uint32_t *gens;
    uint8_t *occupied;
    char *elems;
    uint32_t *freelist;
    size_t free_len;
    size_t free_cap;
    uint64_t total_inserts;
    uint64_t total_removes;
    uint8_t zero_dummy;
};

static void faro_store_inner_drop(void *payload) {
    FaroStoreInner *store = (FaroStoreInner *)payload;
    if (store->ops.drop_elem != NULL) {
        for (size_t i = 0u; i < store->total_slots; i += 1u) {
            if (store->occupied[i] != 0u) {
                void *slot = store->ops.elem_size > 0u
                    ? (void *)(store->elems + i * store->ops.elem_size)
                    : (void *)&store->zero_dummy;
                store->ops.drop_elem(slot);
            }
        }
    }
    faro_rt_free(store->gens);
    faro_rt_free(store->occupied);
    faro_rt_free(store->elems);
    faro_rt_free(store->freelist);
    store->gens = NULL;
    store->occupied = NULL;
    store->elems = NULL;
    store->freelist = NULL;
    store->live_len = 0u;
    store->total_slots = 0u;
    store->slot_cap = 0u;
    store->free_len = 0u;
    store->free_cap = 0u;
}

static bool faro_store_handle_valid(const FaroStoreInner *store, FaroHandle h) {
    if (store == NULL || h.gen == 0u || (size_t)h.index >= store->total_slots) {
        return false;
    }
    return store->occupied[h.index] != 0u && store->gens[h.index] == h.gen;
}

FaroStore faro_store_new(FaroElemOps ops) {
    FaroStoreInner *inner = (FaroStoreInner *)faro_rc_alloc(
        sizeof(FaroStoreInner), FARO_TAG_STORE, faro_store_inner_drop);
    inner->ops = ops;
    inner->live_len = 0u;
    inner->total_slots = 0u;
    inner->slot_cap = 0u;
    inner->gens = NULL;
    inner->occupied = NULL;
    inner->elems = NULL;
    inner->freelist = NULL;
    inner->free_len = 0u;
    inner->free_cap = 0u;
    inner->total_inserts = 0u;
    inner->total_removes = 0u;
    inner->zero_dummy = 0u;
    FaroStore s;
    s.inner = inner;
    return s;
}

FaroStore faro_store_dup(FaroStore s) {
    faro_rc_inc(s.inner);
    return s;
}

void faro_store_drop(FaroStore s) {
    faro_rc_dec(s.inner);
}

FaroHandle faro_store_insert(FaroStore *s, const void *elem) {
    if (s == NULL || s->inner == NULL) {
        faro_trap("null", "null FaroStore", __FILE__, (uint32_t)__LINE__);
    }
    FaroStoreInner *store = s->inner;
    if (store->ops.elem_size > 0u && elem == NULL) {
        faro_trap("null", "null element pointer in faro_store_insert", __FILE__, (uint32_t)__LINE__);
    }

    uint32_t idx;
    uint32_t gen;
    if (store->free_len > 0u) {
        store->free_len -= 1u;
        idx = store->freelist[store->free_len];
        gen = store->gens[idx];
    } else {
        if (store->total_slots >= (size_t)UINT32_MAX) {
            faro_trap("overflow", "store slot index overflow", __FILE__, (uint32_t)__LINE__);
        }
        if (store->total_slots == store->slot_cap) {
            size_t new_cap;
            if (store->slot_cap == 0u) {
                new_cap = 16u;
            } else if (store->slot_cap > (size_t)UINT32_MAX / 2u) {
                new_cap = (size_t)UINT32_MAX;
            } else {
                new_cap = store->slot_cap * 2u;
            }
            store->gens = (uint32_t *)faro_rt_realloc(
                store->gens, faro_rt_mul_size(new_cap, sizeof(uint32_t)));
            store->occupied = (uint8_t *)faro_rt_realloc(
                store->occupied, faro_rt_mul_size(new_cap, sizeof(uint8_t)));
            if (store->ops.elem_size > 0u) {
                store->elems = (char *)faro_rt_realloc(
                    store->elems, faro_rt_mul_size(new_cap, store->ops.elem_size));
            }
            store->slot_cap = new_cap;
        }
        idx = (uint32_t)store->total_slots;
        store->total_slots += 1u;
        gen = 1u;
        store->gens[idx] = gen;
    }

    store->occupied[idx] = 1u;
    if (store->ops.elem_size > 0u) {
        faro_elem_move(store->ops.elem_size, store->elems + (size_t)idx * store->ops.elem_size, elem);
    }
    store->live_len += 1u;
    store->total_inserts += 1u;

    FaroHandle h;
    h.index = idx;
    h.gen = gen;
    return h;
}

const void *faro_store_get(FaroStore s, FaroHandle h) {
    if (!faro_store_handle_valid(s.inner, h)) {
        return NULL;
    }
    if (s.inner->ops.elem_size == 0u) {
        return &s.inner->zero_dummy;
    }
    return (const void *)(s.inner->elems + (size_t)h.index * s.inner->ops.elem_size);
}

void *faro_store_get_mut(FaroStore *s, FaroHandle h) {
    if (s == NULL || !faro_store_handle_valid(s->inner, h)) {
        return NULL;
    }
    if (s->inner->ops.elem_size == 0u) {
        return &s->inner->zero_dummy;
    }
    return (void *)(s->inner->elems + (size_t)h.index * s->inner->ops.elem_size);
}

bool faro_store_remove(FaroStore *s, FaroHandle h, void *out_elem) {
    if (s == NULL) {
        faro_trap("null", "null FaroStore pointer", __FILE__, (uint32_t)__LINE__);
    }
    if (!faro_store_handle_valid(s->inner, h)) {
        return false;
    }
    FaroStoreInner *store = s->inner;
    void *slot = store->ops.elem_size > 0u
        ? (void *)(store->elems + (size_t)h.index * store->ops.elem_size)
        : (void *)&store->zero_dummy;
    if (out_elem != NULL) {
        faro_elem_move(store->ops.elem_size, out_elem, slot);
    } else {
        faro_elem_drop(&store->ops, slot);
    }

    store->occupied[h.index] = 0u;
    uint32_t next_gen = store->gens[h.index] + 1u;
    if (next_gen == 0u) {
        next_gen = 1u;
    }
    store->gens[h.index] = next_gen;

    if (store->free_len == store->free_cap) {
        size_t new_cap;
        if (store->free_cap == 0u) {
            new_cap = 16u;
        } else if (store->free_cap > SIZE_MAX / 2u) {
            faro_trap("overflow", "store freelist capacity overflow", __FILE__, (uint32_t)__LINE__);
        } else {
            new_cap = store->free_cap * 2u;
        }
        store->freelist = (uint32_t *)faro_rt_realloc(
            store->freelist, faro_rt_mul_size(new_cap, sizeof(uint32_t)));
        store->free_cap = new_cap;
    }
    store->freelist[store->free_len] = h.index;
    store->free_len += 1u;
    store->live_len -= 1u;
    store->total_removes += 1u;
    return true;
}

size_t faro_store_len(FaroStore s) {
    return s.inner != NULL ? s.inner->live_len : 0u;
}

FaroVec faro_store_handles(FaroStore s, FaroElemOps handle_ops) {
    size_t cap = (s.inner != NULL) ? s.inner->live_len : 0u;
    FaroVec out = faro_vec_with_capacity(handle_ops, cap);
    if (s.inner != NULL) {
        const FaroStoreInner *store = s.inner;
        for (size_t i = 0u; i < store->total_slots; i += 1u) {
            if (store->occupied[i] != 0u) {
                FaroHandle h;
                h.index = (uint32_t)i;
                h.gen = store->gens[i];
                faro_vec_push(&out, &h);
            }
        }
    }
    return out;
}

FaroStoreStats faro_store_stats(FaroStore s) {
    FaroStoreStats stats = { 0u, 0u, 0u, 0u, 0u };
    if (s.inner != NULL) {
        stats.live_len = s.inner->live_len;
        stats.total_slots = s.inner->total_slots;
        stats.free_slots = s.inner->free_len;
        stats.total_inserts = s.inner->total_inserts;
        stats.total_removes = s.inner->total_removes;
    }
    return stats;
}

void faro_store_mark_mt(FaroStore s) {
    if (s.inner == NULL) {
        return;
    }
    faro_rc_mark_mt((void *)s.inner);
    if (s.inner->ops.mark_mt_elem != NULL) {
        for (size_t i = 0u; i < s.inner->total_slots; i += 1u) {
            if (s.inner->occupied[i] != 0u) {
                void *slot = s.inner->ops.elem_size > 0u
                    ? (void *)(s.inner->elems + i * s.inner->ops.elem_size)
                    : (void *)&s.inner->zero_dummy;
                s.inner->ops.mark_mt_elem(slot);
            }
        }
    }
}

/* Shared<T> heap payload helpers */
void *faro_shared_new(const void *val, size_t size, FaroDropFn drop_fn) {
    size_t alloc_size = size > 0u ? size : 1u;
    void *payload = faro_rc_alloc(alloc_size, FARO_TAG_SHARED, drop_fn);
    if (size > 0u && val != NULL) {
        memcpy(payload, val, size);
    }
    return payload;
}

const void *faro_shared_get(const void *ptr) {
    if (ptr == NULL) {
        faro_trap("null", "null Shared pointer", __FILE__, (uint32_t)__LINE__);
    }
    return ptr;
}

bool faro_shared_is_unique(const void *ptr) {
    return faro_rc_is_unique(ptr);
}

/* Hosted structured concurrency: FaroReactor (kqueue/epoll), owned-buffer I/O, and FaroTaskScope */
#if FARO_HOST_POSIX

#if defined(FARO_REACTOR_KQUEUE)
struct FaroReactor {
    int kq;
};

FaroReactor *faro_reactor_new(void) {
    int kq = kqueue();
    if (kq < 0) {
        faro_trap("io", "kqueue creation failed", __FILE__, (uint32_t)__LINE__);
    }
    FaroReactor *r = (FaroReactor *)faro_rt_malloc(sizeof(FaroReactor));
    r->kq = kq;
    return r;
}

void faro_reactor_drop(FaroReactor *r) {
    if (r == NULL) {
        return;
    }
    if (r->kq >= 0) {
        close(r->kq);
        r->kq = -1;
    }
    faro_rt_free(r);
}

int faro_reactor_wait_readable(FaroReactor *r, int fd, int timeout_ms) {
    if (r == NULL || r->kq < 0 || fd < 0) {
        return -1;
    }
    struct kevent ev;
    EV_SET(&ev, (uintptr_t)fd, EVFILT_READ, EV_ADD | EV_ONESHOT, 0, 0, NULL);
    struct kevent out_ev;
    struct timespec ts;
    struct timespec *ts_ptr = NULL;
    if (timeout_ms >= 0) {
        ts.tv_sec = (time_t)(timeout_ms / 1000);
        ts.tv_nsec = (long)(timeout_ms % 1000) * 1000000L;
        ts_ptr = &ts;
    }
    int n = 0;
    do {
        n = kevent(r->kq, &ev, 1, &out_ev, 1, ts_ptr);
    } while (n < 0 && errno == EINTR);

    if (n <= 0) {
        struct kevent del_ev;
        EV_SET(&del_ev, (uintptr_t)fd, EVFILT_READ, EV_DELETE, 0, 0, NULL);
        (void)kevent(r->kq, &del_ev, 1, NULL, 0, NULL);
        return (n == 0) ? 0 : -1;
    }
    if ((out_ev.flags & EV_ERROR) != 0u && out_ev.data != 0) {
        return -1;
    }
    return 1;
}
#elif defined(FARO_REACTOR_EPOLL)
struct FaroReactor {
    int epfd;
};

FaroReactor *faro_reactor_new(void) {
    int epfd = epoll_create1(EPOLL_CLOEXEC);
    if (epfd < 0) {
        faro_trap("io", "epoll_create1 failed", __FILE__, (uint32_t)__LINE__);
    }
    FaroReactor *r = (FaroReactor *)faro_rt_malloc(sizeof(FaroReactor));
    r->epfd = epfd;
    return r;
}

void faro_reactor_drop(FaroReactor *r) {
    if (r == NULL) {
        return;
    }
    if (r->epfd >= 0) {
        close(r->epfd);
        r->epfd = -1;
    }
    faro_rt_free(r);
}

int faro_reactor_wait_readable(FaroReactor *r, int fd, int timeout_ms) {
    if (r == NULL || r->epfd < 0 || fd < 0) {
        return -1;
    }
    struct epoll_event ev;
    memset(&ev, 0, sizeof(ev));
    ev.events = EPOLLIN | EPOLLONESHOT;
    ev.data.fd = fd;
    if (epoll_ctl(r->epfd, EPOLL_CTL_ADD, fd, &ev) < 0) {
        if (errno != EEXIST || epoll_ctl(r->epfd, EPOLL_CTL_MOD, fd, &ev) < 0) {
            return -1;
        }
    }
    struct epoll_event out_ev;
    int n = 0;
    do {
        n = epoll_wait(r->epfd, &out_ev, 1, timeout_ms);
    } while (n < 0 && errno == EINTR);
    (void)epoll_ctl(r->epfd, EPOLL_CTL_DEL, fd, NULL);
    if (n < 0) {
        return -1;
    }
    if (n == 0) {
        return 0;
    }
    if ((out_ev.events & EPOLLERR) != 0u && (out_ev.events & (EPOLLIN | EPOLLHUP)) == 0u) {
        return -1;
    }
    return 1;
}
#endif

size_t faro_io_read_owned(int fd, FaroVec *buf, size_t max_bytes) {
    if (buf == NULL) {
        faro_trap("null", "null FaroVec pointer in faro_io_read_owned", __FILE__, (uint32_t)__LINE__);
    }
    if (fd < 0 || max_bytes == 0u) {
        return 0u;
    }
    if (buf->inner == NULL || buf->inner->ops.elem_size != sizeof(uint8_t)) {
        faro_trap("type", "faro_io_read_owned expects Vec<u8>", __FILE__, (uint32_t)__LINE__);
    }
    uint8_t stack_buf[4096];
    uint8_t *tmp = stack_buf;
    bool heap_tmp = false;
    if (max_bytes > sizeof(stack_buf)) {
        tmp = (uint8_t *)faro_rt_malloc(max_bytes);
        heap_tmp = true;
    }
    ssize_t n = 0;
    do {
        n = read(fd, tmp, max_bytes);
    } while (n < 0 && errno == EINTR);
    size_t read_len = 0u;
    if (n > 0) {
        read_len = (size_t)n;
        for (size_t i = 0u; i < read_len; i += 1u) {
            uint8_t b = tmp[i];
            faro_vec_push(buf, &b);
        }
    }
    if (heap_tmp) {
        faro_rt_free(tmp);
    }
    return read_len;
}

size_t faro_io_write_owned(int fd, FaroVec buf) {
    if (buf.inner == NULL) {
        return 0u;
    }
    if (buf.inner->ops.elem_size != sizeof(uint8_t)) {
        faro_vec_drop(buf);
        faro_trap("type", "faro_io_write_owned expects Vec<u8>", __FILE__, (uint32_t)__LINE__);
    }
    FaroSlice slice = faro_vec_as_slice(buf);
    size_t written = 0u;
    if (fd >= 0 && slice.ptr != NULL) {
        while (written < slice.len) {
            ssize_t n = write(fd, (const char *)slice.ptr + written, slice.len - written);
            if (n < 0) {
                if (errno == EINTR) {
                    continue;
                }
                break;
            }
            if (n == 0) {
                break;
            }
            written += (size_t)n;
        }
    }
    faro_vec_drop(buf);
    return written;
}

typedef struct FaroCoopTask {
    FaroTaskFn fn;
    void *env;
} FaroCoopTask;

typedef struct FaroParallelArg {
    FaroTaskFn fn;
    void *env;
} FaroParallelArg;

struct FaroTaskScope {
    pthread_mutex_t mu;
    FaroCoopTask *coop_tasks;
    size_t coop_head;
    size_t coop_len;
    size_t coop_cap;
    pthread_t *threads;
    size_t thread_head;
    size_t thread_len;
    size_t thread_cap;
    _Atomic bool cancelled;
};

/* New threads take the signal mask of the thread that makes them. */
static void faro_prof_allow(bool is_on) {
    sigset_t set;
    (void)sigemptyset(&set);
    (void)sigaddset(&set, SIGPROF);
    (void)pthread_sigmask(is_on ? SIG_UNBLOCK : SIG_BLOCK, &set, NULL);
}

static void *faro_parallel_worker(void *raw) {
    FaroParallelArg arg = *(FaroParallelArg *)raw;
    faro_rt_free(raw);
    /* The first use of thread-local memory may allocate, and the profile timer must not do that. */
    faro_prof_top = NULL;
    faro_prof_allow(true);
    arg.fn(arg.env);
    if (arg.env != NULL) {
        faro_rc_dec(arg.env);
    }
    return NULL;
}

FaroTaskScope *faro_task_scope_begin(void) {
    FaroTaskScope *scope = (FaroTaskScope *)faro_rt_malloc(sizeof(FaroTaskScope));
    if (pthread_mutex_init(&scope->mu, NULL) != 0) {
        faro_rt_free(scope);
        faro_trap("thread", "pthread_mutex_init failed", __FILE__, (uint32_t)__LINE__);
    }
    scope->coop_tasks = NULL;
    scope->coop_head = 0u;
    scope->coop_len = 0u;
    scope->coop_cap = 0u;
    scope->threads = NULL;
    scope->thread_head = 0u;
    scope->thread_len = 0u;
    scope->thread_cap = 0u;
    atomic_init(&scope->cancelled, false);
    return scope;
}

void faro_task_scope_spawn(FaroTaskScope *scope, FaroTaskFn fn, void *env) {
    if (scope == NULL || fn == NULL) {
        if (env != NULL) {
            faro_rc_dec(env);
        }
        faro_trap("null", "null scope or task fn in faro_task_scope_spawn", __FILE__, (uint32_t)__LINE__);
    }
    pthread_mutex_lock(&scope->mu);
    if (scope->coop_len == scope->coop_cap) {
        size_t new_cap = 0u;
        if (scope->coop_cap == 0u) {
            new_cap = 8u;
        } else if (scope->coop_cap > SIZE_MAX / 2u) {
            pthread_mutex_unlock(&scope->mu);
            if (env != NULL) {
                faro_rc_dec(env);
            }
            faro_trap("overflow", "cooperative task queue capacity overflow", __FILE__, (uint32_t)__LINE__);
        } else {
            new_cap = scope->coop_cap * 2u;
        }
        scope->coop_tasks = (FaroCoopTask *)faro_rt_realloc(
            scope->coop_tasks, faro_rt_mul_size(new_cap, sizeof(FaroCoopTask)));
        scope->coop_cap = new_cap;
    }
    scope->coop_tasks[scope->coop_len].fn = fn;
    scope->coop_tasks[scope->coop_len].env = env;
    scope->coop_len += 1u;
    pthread_mutex_unlock(&scope->mu);
}

void faro_rt_yield(void) {
    (void)sched_yield();
}

void faro_task_scope_spawn_parallel(FaroTaskScope *scope, FaroTaskFn fn, void *env) {
    if (scope == NULL || fn == NULL) {
        if (env != NULL) {
            faro_rc_dec(env);
        }
        faro_trap("null", "null scope or task fn in faro_task_scope_spawn_parallel", __FILE__, (uint32_t)__LINE__);
    }
    /* Before pthread_create, which makes it visible to the new thread. */
    atomic_store_explicit(&faro_g_threads, true, memory_order_relaxed);
    FaroParallelArg *arg = (FaroParallelArg *)faro_rt_malloc(sizeof(FaroParallelArg));
    arg->fn = fn;
    arg->env = env;

    pthread_t tid;
    faro_prof_allow(false);
    int made = pthread_create(&tid, NULL, faro_parallel_worker, arg);
    faro_prof_allow(true);
    if (made != 0) {
        faro_rt_free(arg);
        if (env != NULL) {
            faro_rc_dec(env);
        }
        faro_trap("thread", "pthread_create failed in faro_task_scope_spawn_parallel", __FILE__, (uint32_t)__LINE__);
    }

    pthread_mutex_lock(&scope->mu);
    if (scope->thread_len == scope->thread_cap) {
        size_t new_cap = 0u;
        if (scope->thread_cap == 0u) {
            new_cap = 8u;
        } else if (scope->thread_cap > SIZE_MAX / 2u) {
            pthread_mutex_unlock(&scope->mu);
            (void)pthread_join(tid, NULL);
            faro_trap("overflow", "thread array capacity overflow", __FILE__, (uint32_t)__LINE__);
        } else {
            new_cap = scope->thread_cap * 2u;
        }
        scope->threads = (pthread_t *)faro_rt_realloc(
            scope->threads, faro_rt_mul_size(new_cap, sizeof(pthread_t)));
        scope->thread_cap = new_cap;
    }
    scope->threads[scope->thread_len] = tid;
    scope->thread_len += 1u;
    pthread_mutex_unlock(&scope->mu);
}

void faro_task_scope_cancel(FaroTaskScope *scope) {
    if (scope == NULL) {
        return;
    }
    atomic_store_explicit(&scope->cancelled, true, memory_order_release);
}

bool faro_task_scope_is_cancelled(const FaroTaskScope *scope) {
    if (scope == NULL) {
        return false;
    }
    const _Atomic bool *cp = &scope->cancelled;
    return atomic_load_explicit((_Atomic bool *)cp, memory_order_acquire);
}

void faro_task_scope_end(FaroTaskScope *scope) {
    if (scope == NULL) {
        return;
    }
    for (;;) {
        for (;;) {
            if (faro_task_scope_is_cancelled(scope)) {
                break;
            }
            FaroCoopTask task = { NULL, NULL };
            bool has_task = false;
            pthread_mutex_lock(&scope->mu);
            if (scope->coop_head < scope->coop_len) {
                task = scope->coop_tasks[scope->coop_head];
                scope->coop_head += 1u;
                has_task = true;
            }
            pthread_mutex_unlock(&scope->mu);
            if (!has_task) {
                break;
            }
            task.fn(task.env);
            if (task.env != NULL) {
                faro_rc_dec(task.env);
            }
        }

        pthread_t tid;
        bool has_thread = false;
        pthread_mutex_lock(&scope->mu);
        if (scope->thread_head < scope->thread_len) {
            tid = scope->threads[scope->thread_head];
            scope->thread_head += 1u;
            has_thread = true;
        }
        pthread_mutex_unlock(&scope->mu);
        if (has_thread) {
            (void)pthread_join(tid, NULL);
            continue;
        }

        bool more_work = false;
        if (!faro_task_scope_is_cancelled(scope)) {
            pthread_mutex_lock(&scope->mu);
            more_work = (scope->coop_head < scope->coop_len);
            pthread_mutex_unlock(&scope->mu);
        }
        if (!more_work) {
            break;
        }
    }

    for (size_t i = scope->coop_head; i < scope->coop_len; i += 1u) {
        if (scope->coop_tasks[i].env != NULL) {
            faro_rc_dec(scope->coop_tasks[i].env);
            scope->coop_tasks[i].env = NULL;
        }
    }

    pthread_mutex_destroy(&scope->mu);
    faro_rt_free(scope->coop_tasks);
    faro_rt_free(scope->threads);
    faro_rt_free(scope);
}

#else /* !FARO_HOST_POSIX (e.g. wasm32 -nostdlib) */

struct FaroReactor {
    uint8_t _unused;
};

struct FaroTaskScope {
    _Atomic bool cancelled;
    void *coop_tasks;
    size_t coop_head;
    size_t coop_len;
    size_t coop_cap;
};

typedef struct FaroCoopTaskStub {
    FaroTaskFn fn;
    void *env;
} FaroCoopTaskStub;

FaroReactor *faro_reactor_new(void) {
    faro_trap("unsupported", "FaroReactor requires a POSIX host", __FILE__, (uint32_t)__LINE__);
}

void faro_reactor_drop(FaroReactor *r) {
    (void)r;
}

int faro_reactor_wait_readable(FaroReactor *r, int fd, int timeout_ms) {
    (void)r;
    (void)fd;
    (void)timeout_ms;
    return -1;
}

size_t faro_io_read_owned(int fd, FaroVec *buf, size_t max_bytes) {
    (void)fd;
    (void)buf;
    (void)max_bytes;
    return 0u;
}

size_t faro_io_write_owned(int fd, FaroVec buf) {
    (void)fd;
    faro_vec_drop(buf);
    return 0u;
}

FaroTaskScope *faro_task_scope_begin(void) {
    FaroTaskScope *scope = (FaroTaskScope *)faro_rt_malloc(sizeof(FaroTaskScope));
    atomic_init(&scope->cancelled, false);
    scope->coop_tasks = NULL;
    scope->coop_head = 0u;
    scope->coop_len = 0u;
    scope->coop_cap = 0u;
    return scope;
}

void faro_task_scope_spawn(FaroTaskScope *scope, FaroTaskFn fn, void *env) {
    if (scope == NULL || fn == NULL) {
        if (env != NULL) {
            faro_rc_dec(env);
        }
        faro_trap("null", "null scope or task fn", __FILE__, (uint32_t)__LINE__);
    }
    FaroCoopTaskStub *tasks = (FaroCoopTaskStub *)scope->coop_tasks;
    if (scope->coop_len == scope->coop_cap) {
        size_t new_cap = (scope->coop_cap == 0u) ? 8u : scope->coop_cap * 2u;
        tasks = (FaroCoopTaskStub *)faro_rt_realloc(
            tasks, faro_rt_mul_size(new_cap, sizeof(FaroCoopTaskStub)));
        scope->coop_tasks = tasks;
        scope->coop_cap = new_cap;
    }
    tasks[scope->coop_len].fn = fn;
    tasks[scope->coop_len].env = env;
    scope->coop_len += 1u;
}

/* Without threads nobody else can hold a lock. */
void faro_rt_yield(void) {
}

void faro_task_scope_spawn_parallel(FaroTaskScope *scope, FaroTaskFn fn, void *env) {
    faro_task_scope_spawn(scope, fn, env);
}

void faro_task_scope_cancel(FaroTaskScope *scope) {
    if (scope != NULL) {
        atomic_store_explicit(&scope->cancelled, true, memory_order_release);
    }
}

bool faro_task_scope_is_cancelled(const FaroTaskScope *scope) {
    if (scope == NULL) {
        return false;
    }
    const _Atomic bool *cp = &scope->cancelled;
    return atomic_load_explicit((_Atomic bool *)cp, memory_order_acquire);
}

void faro_task_scope_end(FaroTaskScope *scope) {
    if (scope == NULL) {
        return;
    }
    FaroCoopTaskStub *tasks = (FaroCoopTaskStub *)scope->coop_tasks;
    while (scope->coop_head < scope->coop_len && !faro_task_scope_is_cancelled(scope)) {
        FaroCoopTaskStub t = tasks[scope->coop_head];
        scope->coop_head += 1u;
        t.fn(t.env);
        if (t.env != NULL) {
            faro_rc_dec(t.env);
        }
    }
    for (size_t i = scope->coop_head; i < scope->coop_len; i += 1u) {
        if (tasks[i].env != NULL) {
            faro_rc_dec(tasks[i].env);
        }
    }
    faro_rt_free(tasks);
    faro_rt_free(scope);
}

#endif /* FARO_HOST_POSIX */

/* ======================================================================== */
/* Synchronization Primitives: AtomicI64, MutexI64, ChanI64                 */
/* ======================================================================== */

struct FaroAtomicI64Inner {
    _Atomic int64_t value;
};

FaroAtomicI64 faro_atomic_i64_new(int64_t val) {
    FaroAtomicI64Inner *inner = (FaroAtomicI64Inner *)faro_rc_alloc(
        sizeof(FaroAtomicI64Inner), FARO_TAG_ATOMIC_I64, NULL);
    atomic_init(&inner->value, val);
    faro_rc_mark_mt((void *)inner);
    FaroAtomicI64 a;
    a.inner = inner;
    return a;
}

FaroAtomicI64 faro_atomic_i64_dup(FaroAtomicI64 a) {
    faro_rc_inc(a.inner);
    return a;
}

void faro_atomic_i64_drop(FaroAtomicI64 a) {
    faro_rc_dec(a.inner);
}

int64_t faro_atomic_i64_load(FaroAtomicI64 a) {
    if (a.inner == NULL) {
        faro_trap("null", "null FaroAtomicI64", __FILE__, (uint32_t)__LINE__);
    }
    return atomic_load_explicit(&a.inner->value, memory_order_seq_cst);
}

void faro_atomic_i64_store(FaroAtomicI64 a, int64_t val) {
    if (a.inner == NULL) {
        faro_trap("null", "null FaroAtomicI64", __FILE__, (uint32_t)__LINE__);
    }
    atomic_store_explicit(&a.inner->value, val, memory_order_seq_cst);
}

int64_t faro_atomic_i64_fetch_add(FaroAtomicI64 a, int64_t delta) {
    if (a.inner == NULL) {
        faro_trap("null", "null FaroAtomicI64", __FILE__, (uint32_t)__LINE__);
    }
    return atomic_fetch_add_explicit(&a.inner->value, delta, memory_order_seq_cst);
}

bool faro_atomic_i64_cas(FaroAtomicI64 a, int64_t expected, int64_t desired) {
    if (a.inner == NULL) {
        faro_trap("null", "null FaroAtomicI64", __FILE__, (uint32_t)__LINE__);
    }
    int64_t exp = expected;
    return atomic_compare_exchange_strong_explicit(
        &a.inner->value, &exp, desired, memory_order_seq_cst, memory_order_seq_cst);
}

#if FARO_HOST_POSIX

struct FaroMutexI64Inner {
    pthread_mutex_t mu;
    int64_t value;
};

static void faro_mutex_i64_inner_drop(void *payload) {
    FaroMutexI64Inner *inner = (FaroMutexI64Inner *)payload;
    pthread_mutex_destroy(&inner->mu);
}

FaroMutexI64 faro_mutex_i64_new(int64_t val) {
    FaroMutexI64Inner *inner = (FaroMutexI64Inner *)faro_rc_alloc(
        sizeof(FaroMutexI64Inner), FARO_TAG_MUTEX_I64, faro_mutex_i64_inner_drop);
    if (pthread_mutex_init(&inner->mu, NULL) != 0) {
        faro_rc_hdr_mut(inner)->drop_fn = NULL;
        faro_rc_dec(inner);
        faro_trap("thread", "pthread_mutex_init failed in faro_mutex_i64_new", __FILE__, (uint32_t)__LINE__);
    }
    inner->value = val;
    faro_rc_mark_mt((void *)inner);
    FaroMutexI64 m;
    m.inner = inner;
    return m;
}

FaroMutexI64 faro_mutex_i64_dup(FaroMutexI64 m) {
    faro_rc_inc(m.inner);
    return m;
}

void faro_mutex_i64_drop(FaroMutexI64 m) {
    faro_rc_dec(m.inner);
}

int64_t faro_mutex_i64_get(FaroMutexI64 m) {
    if (m.inner == NULL) {
        faro_trap("null", "null FaroMutexI64", __FILE__, (uint32_t)__LINE__);
    }
    pthread_mutex_lock(&m.inner->mu);
    int64_t val = m.inner->value;
    pthread_mutex_unlock(&m.inner->mu);
    return val;
}

void faro_mutex_i64_set(FaroMutexI64 m, int64_t val) {
    if (m.inner == NULL) {
        faro_trap("null", "null FaroMutexI64", __FILE__, (uint32_t)__LINE__);
    }
    pthread_mutex_lock(&m.inner->mu);
    m.inner->value = val;
    pthread_mutex_unlock(&m.inner->mu);
}

int64_t faro_mutex_i64_add(FaroMutexI64 m, int64_t delta) {
    if (m.inner == NULL) {
        faro_trap("null", "null FaroMutexI64", __FILE__, (uint32_t)__LINE__);
    }
    pthread_mutex_lock(&m.inner->mu);
    int64_t cur = m.inner->value;
    if ((delta > 0 && cur > INT64_MAX - delta) || (delta < 0 && cur < INT64_MIN - delta)) {
        pthread_mutex_unlock(&m.inner->mu);
        faro_trap("overflow", "integer addition overflow in faro_mutex_i64_add", __FILE__, (uint32_t)__LINE__);
    }
    int64_t next = cur + delta;
    m.inner->value = next;
    pthread_mutex_unlock(&m.inner->mu);
    return next;
}

struct FaroChanI64Inner {
    pthread_mutex_t mu;
    pthread_cond_t not_empty;
    int64_t *buf;
    size_t head;
    size_t tail;
    size_t len;
    size_t cap;
    bool closed;
};

static void faro_chan_i64_inner_drop(void *payload) {
    FaroChanI64Inner *inner = (FaroChanI64Inner *)payload;
    faro_rt_free(inner->buf);
    inner->buf = NULL;
    inner->head = 0u;
    inner->tail = 0u;
    inner->len = 0u;
    inner->cap = 0u;
    pthread_cond_destroy(&inner->not_empty);
    pthread_mutex_destroy(&inner->mu);
}

FaroChanI64 faro_chan_i64_new(void) {
    FaroChanI64Inner *inner = (FaroChanI64Inner *)faro_rc_alloc(
        sizeof(FaroChanI64Inner), FARO_TAG_CHAN_I64, faro_chan_i64_inner_drop);
    if (pthread_mutex_init(&inner->mu, NULL) != 0) {
        faro_rc_hdr_mut(inner)->drop_fn = NULL;
        faro_rc_dec(inner);
        faro_trap("thread", "pthread_mutex_init failed in faro_chan_i64_new", __FILE__, (uint32_t)__LINE__);
    }
    if (pthread_cond_init(&inner->not_empty, NULL) != 0) {
        pthread_mutex_destroy(&inner->mu);
        faro_rc_hdr_mut(inner)->drop_fn = NULL;
        faro_rc_dec(inner);
        faro_trap("thread", "pthread_cond_init failed in faro_chan_i64_new", __FILE__, (uint32_t)__LINE__);
    }
    inner->buf = NULL;
    inner->head = 0u;
    inner->tail = 0u;
    inner->len = 0u;
    inner->cap = 0u;
    inner->closed = false;
    faro_rc_mark_mt((void *)inner);
    FaroChanI64 c;
    c.inner = inner;
    return c;
}

FaroChanI64 faro_chan_i64_dup(FaroChanI64 c) {
    faro_rc_inc(c.inner);
    return c;
}

void faro_chan_i64_drop(FaroChanI64 c) {
    faro_rc_dec(c.inner);
}

bool faro_chan_i64_send(FaroChanI64 c, int64_t val) {
    if (c.inner == NULL) {
        faro_trap("null", "null FaroChanI64", __FILE__, (uint32_t)__LINE__);
    }
    pthread_mutex_lock(&c.inner->mu);
    if (c.inner->closed) {
        pthread_mutex_unlock(&c.inner->mu);
        return false;
    }
    if (c.inner->len == c.inner->cap) {
        size_t new_cap = 0u;
        if (c.inner->cap == 0u) {
            new_cap = 8u;
        } else if (c.inner->cap > SIZE_MAX / 2u) {
            pthread_mutex_unlock(&c.inner->mu);
            faro_trap("overflow", "channel capacity overflow", __FILE__, (uint32_t)__LINE__);
        } else {
            new_cap = c.inner->cap * 2u;
        }
        int64_t *new_buf = (int64_t *)faro_rt_malloc(faro_rt_mul_size(new_cap, sizeof(int64_t)));
        for (size_t i = 0u; i < c.inner->len; i += 1u) {
            size_t idx = (c.inner->head + i) % c.inner->cap;
            new_buf[i] = c.inner->buf[idx];
        }
        faro_rt_free(c.inner->buf);
        c.inner->buf = new_buf;
        c.inner->head = 0u;
        c.inner->tail = c.inner->len;
        c.inner->cap = new_cap;
    }
    c.inner->buf[c.inner->tail] = val;
    c.inner->tail = (c.inner->tail + 1u) % c.inner->cap;
    c.inner->len += 1u;
    pthread_cond_signal(&c.inner->not_empty);
    pthread_mutex_unlock(&c.inner->mu);
    return true;
}

bool faro_chan_i64_try_recv(FaroChanI64 c, int64_t *out) {
    if (c.inner == NULL) {
        faro_trap("null", "null FaroChanI64", __FILE__, (uint32_t)__LINE__);
    }
    pthread_mutex_lock(&c.inner->mu);
    if (c.inner->len == 0u) {
        pthread_mutex_unlock(&c.inner->mu);
        return false;
    }
    int64_t val = c.inner->buf[c.inner->head];
    c.inner->head = (c.inner->head + 1u) % c.inner->cap;
    c.inner->len -= 1u;
    pthread_mutex_unlock(&c.inner->mu);
    if (out != NULL) {
        *out = val;
    }
    return true;
}

bool faro_chan_i64_recv(FaroChanI64 c, int64_t *out) {
    if (c.inner == NULL) {
        faro_trap("null", "null FaroChanI64", __FILE__, (uint32_t)__LINE__);
    }
    pthread_mutex_lock(&c.inner->mu);
    while (c.inner->len == 0u && !c.inner->closed) {
        pthread_cond_wait(&c.inner->not_empty, &c.inner->mu);
    }
    if (c.inner->len == 0u) {
        pthread_mutex_unlock(&c.inner->mu);
        return false;
    }
    int64_t val = c.inner->buf[c.inner->head];
    c.inner->head = (c.inner->head + 1u) % c.inner->cap;
    c.inner->len -= 1u;
    pthread_mutex_unlock(&c.inner->mu);
    if (out != NULL) {
        *out = val;
    }
    return true;
}

void faro_chan_i64_close(FaroChanI64 c) {
    if (c.inner == NULL) {
        faro_trap("null", "null FaroChanI64", __FILE__, (uint32_t)__LINE__);
    }
    pthread_mutex_lock(&c.inner->mu);
    c.inner->closed = true;
    pthread_cond_broadcast(&c.inner->not_empty);
    pthread_mutex_unlock(&c.inner->mu);
}

size_t faro_chan_i64_len(FaroChanI64 c) {
    if (c.inner == NULL) {
        faro_trap("null", "null FaroChanI64", __FILE__, (uint32_t)__LINE__);
    }
    pthread_mutex_lock(&c.inner->mu);
    size_t n = c.inner->len;
    pthread_mutex_unlock(&c.inner->mu);
    return n;
}

struct FaroChanStrInner {
    pthread_mutex_t mu;
    pthread_cond_t not_empty;
    FaroStr *buf;
    size_t head;
    size_t tail;
    size_t len;
    size_t cap;
    bool closed;
};

static void faro_chan_str_inner_drop(void *payload) {
    FaroChanStrInner *inner = (FaroChanStrInner *)payload;
    for (size_t i = 0u; i < inner->len; i += 1u) {
        size_t idx = (inner->head + i) % inner->cap;
        faro_str_drop(inner->buf[idx]);
    }
    faro_rt_free(inner->buf);
    inner->buf = NULL;
    inner->head = 0u;
    inner->tail = 0u;
    inner->len = 0u;
    inner->cap = 0u;
    pthread_cond_destroy(&inner->not_empty);
    pthread_mutex_destroy(&inner->mu);
}

FaroChanStr faro_chan_str_new(void) {
    FaroChanStrInner *inner = (FaroChanStrInner *)faro_rc_alloc(
        sizeof(FaroChanStrInner), FARO_TAG_CHAN_STR, faro_chan_str_inner_drop);
    if (pthread_mutex_init(&inner->mu, NULL) != 0) {
        faro_rc_hdr_mut(inner)->drop_fn = NULL;
        faro_rc_dec(inner);
        faro_trap("thread", "pthread_mutex_init failed in faro_chan_str_new", __FILE__, (uint32_t)__LINE__);
    }
    if (pthread_cond_init(&inner->not_empty, NULL) != 0) {
        pthread_mutex_destroy(&inner->mu);
        faro_rc_hdr_mut(inner)->drop_fn = NULL;
        faro_rc_dec(inner);
        faro_trap("thread", "pthread_cond_init failed in faro_chan_str_new", __FILE__, (uint32_t)__LINE__);
    }
    inner->buf = NULL;
    inner->head = 0u;
    inner->tail = 0u;
    inner->len = 0u;
    inner->cap = 0u;
    inner->closed = false;
    faro_rc_mark_mt((void *)inner);
    FaroChanStr c;
    c.inner = inner;
    return c;
}

FaroChanStr faro_chan_str_dup(FaroChanStr c) {
    faro_rc_inc(c.inner);
    return c;
}

void faro_chan_str_drop(FaroChanStr c) {
    faro_rc_dec(c.inner);
}

bool faro_chan_str_send(FaroChanStr c, FaroStr val) {
    if (c.inner == NULL) {
        faro_trap("null", "null FaroChanStr", __FILE__, (uint32_t)__LINE__);
    }
    faro_str_mark_mt(val);
    pthread_mutex_lock(&c.inner->mu);
    if (c.inner->closed) {
        pthread_mutex_unlock(&c.inner->mu);
        faro_str_drop(val);
        return false;
    }
    if (c.inner->len == c.inner->cap) {
        size_t new_cap = 0u;
        if (c.inner->cap == 0u) {
            new_cap = 8u;
        } else if (c.inner->cap > SIZE_MAX / 2u) {
            pthread_mutex_unlock(&c.inner->mu);
            faro_str_drop(val);
            faro_trap("overflow", "channel capacity overflow", __FILE__, (uint32_t)__LINE__);
        } else {
            new_cap = c.inner->cap * 2u;
        }
        FaroStr *new_buf = (FaroStr *)faro_rt_malloc(faro_rt_mul_size(new_cap, sizeof(FaroStr)));
        for (size_t i = 0u; i < c.inner->len; i += 1u) {
            size_t idx = (c.inner->head + i) % c.inner->cap;
            new_buf[i] = c.inner->buf[idx];
        }
        faro_rt_free(c.inner->buf);
        c.inner->buf = new_buf;
        c.inner->head = 0u;
        c.inner->tail = c.inner->len;
        c.inner->cap = new_cap;
    }
    c.inner->buf[c.inner->tail] = val;
    c.inner->tail = (c.inner->tail + 1u) % c.inner->cap;
    c.inner->len += 1u;
    pthread_cond_signal(&c.inner->not_empty);
    pthread_mutex_unlock(&c.inner->mu);
    return true;
}

bool faro_chan_str_try_recv(FaroChanStr c, FaroStr *out) {
    if (c.inner == NULL) {
        faro_trap("null", "null FaroChanStr", __FILE__, (uint32_t)__LINE__);
    }
    pthread_mutex_lock(&c.inner->mu);
    if (c.inner->len == 0u) {
        pthread_mutex_unlock(&c.inner->mu);
        return false;
    }
    FaroStr val = c.inner->buf[c.inner->head];
    c.inner->head = (c.inner->head + 1u) % c.inner->cap;
    c.inner->len -= 1u;
    pthread_mutex_unlock(&c.inner->mu);
    if (out != NULL) {
        *out = val;
    } else {
        faro_str_drop(val);
    }
    return true;
}

bool faro_chan_str_recv(FaroChanStr c, FaroStr *out) {
    if (c.inner == NULL) {
        faro_trap("null", "null FaroChanStr", __FILE__, (uint32_t)__LINE__);
    }
    pthread_mutex_lock(&c.inner->mu);
    while (c.inner->len == 0u && !c.inner->closed) {
        pthread_cond_wait(&c.inner->not_empty, &c.inner->mu);
    }
    if (c.inner->len == 0u) {
        pthread_mutex_unlock(&c.inner->mu);
        return false;
    }
    FaroStr val = c.inner->buf[c.inner->head];
    c.inner->head = (c.inner->head + 1u) % c.inner->cap;
    c.inner->len -= 1u;
    pthread_mutex_unlock(&c.inner->mu);
    if (out != NULL) {
        *out = val;
    } else {
        faro_str_drop(val);
    }
    return true;
}

void faro_chan_str_close(FaroChanStr c) {
    if (c.inner == NULL) {
        faro_trap("null", "null FaroChanStr", __FILE__, (uint32_t)__LINE__);
    }
    pthread_mutex_lock(&c.inner->mu);
    c.inner->closed = true;
    pthread_cond_broadcast(&c.inner->not_empty);
    pthread_mutex_unlock(&c.inner->mu);
}

size_t faro_chan_str_len(FaroChanStr c) {
    if (c.inner == NULL) {
        faro_trap("null", "null FaroChanStr", __FILE__, (uint32_t)__LINE__);
    }
    pthread_mutex_lock(&c.inner->mu);
    size_t n = c.inner->len;
    pthread_mutex_unlock(&c.inner->mu);
    return n;
}

#else /* !FARO_HOST_POSIX */

struct FaroMutexI64Inner {
    int64_t value;
};

FaroMutexI64 faro_mutex_i64_new(int64_t val) {
    FaroMutexI64Inner *inner = (FaroMutexI64Inner *)faro_rc_alloc(
        sizeof(FaroMutexI64Inner), FARO_TAG_MUTEX_I64, NULL);
    inner->value = val;
    faro_rc_mark_mt((void *)inner);
    FaroMutexI64 m;
    m.inner = inner;
    return m;
}

FaroMutexI64 faro_mutex_i64_dup(FaroMutexI64 m) {
    faro_rc_inc(m.inner);
    return m;
}

void faro_mutex_i64_drop(FaroMutexI64 m) {
    faro_rc_dec(m.inner);
}

int64_t faro_mutex_i64_get(FaroMutexI64 m) {
    if (m.inner == NULL) {
        faro_trap("null", "null FaroMutexI64", __FILE__, (uint32_t)__LINE__);
    }
    return m.inner->value;
}

void faro_mutex_i64_set(FaroMutexI64 m, int64_t val) {
    if (m.inner == NULL) {
        faro_trap("null", "null FaroMutexI64", __FILE__, (uint32_t)__LINE__);
    }
    m.inner->value = val;
}

int64_t faro_mutex_i64_add(FaroMutexI64 m, int64_t delta) {
    if (m.inner == NULL) {
        faro_trap("null", "null FaroMutexI64", __FILE__, (uint32_t)__LINE__);
    }
    int64_t cur = m.inner->value;
    if ((delta > 0 && cur > INT64_MAX - delta) || (delta < 0 && cur < INT64_MIN - delta)) {
        faro_trap("overflow", "integer addition overflow in faro_mutex_i64_add", __FILE__, (uint32_t)__LINE__);
    }
    m.inner->value = cur + delta;
    return m.inner->value;
}

struct FaroChanI64Inner {
    int64_t *buf;
    size_t head;
    size_t tail;
    size_t len;
    size_t cap;
    bool closed;
};

static void faro_chan_i64_inner_drop(void *payload) {
    FaroChanI64Inner *inner = (FaroChanI64Inner *)payload;
    faro_rt_free(inner->buf);
    inner->buf = NULL;
    inner->head = 0u;
    inner->tail = 0u;
    inner->len = 0u;
    inner->cap = 0u;
}

FaroChanI64 faro_chan_i64_new(void) {
    FaroChanI64Inner *inner = (FaroChanI64Inner *)faro_rc_alloc(
        sizeof(FaroChanI64Inner), FARO_TAG_CHAN_I64, faro_chan_i64_inner_drop);
    inner->buf = NULL;
    inner->head = 0u;
    inner->tail = 0u;
    inner->len = 0u;
    inner->cap = 0u;
    inner->closed = false;
    faro_rc_mark_mt((void *)inner);
    FaroChanI64 c;
    c.inner = inner;
    return c;
}

FaroChanI64 faro_chan_i64_dup(FaroChanI64 c) {
    faro_rc_inc(c.inner);
    return c;
}

void faro_chan_i64_drop(FaroChanI64 c) {
    faro_rc_dec(c.inner);
}

bool faro_chan_i64_send(FaroChanI64 c, int64_t val) {
    if (c.inner == NULL) {
        faro_trap("null", "null FaroChanI64", __FILE__, (uint32_t)__LINE__);
    }
    if (c.inner->closed) {
        return false;
    }
    if (c.inner->len == c.inner->cap) {
        size_t new_cap = (c.inner->cap == 0u) ? 8u : (c.inner->cap * 2u);
        int64_t *new_buf = (int64_t *)faro_rt_malloc(faro_rt_mul_size(new_cap, sizeof(int64_t)));
        for (size_t i = 0u; i < c.inner->len; i += 1u) {
            size_t idx = (c.inner->head + i) % c.inner->cap;
            new_buf[i] = c.inner->buf[idx];
        }
        faro_rt_free(c.inner->buf);
        c.inner->buf = new_buf;
        c.inner->head = 0u;
        c.inner->tail = c.inner->len;
        c.inner->cap = new_cap;
    }
    c.inner->buf[c.inner->tail] = val;
    c.inner->tail = (c.inner->tail + 1u) % c.inner->cap;
    c.inner->len += 1u;
    return true;
}

bool faro_chan_i64_try_recv(FaroChanI64 c, int64_t *out) {
    if (c.inner == NULL) {
        faro_trap("null", "null FaroChanI64", __FILE__, (uint32_t)__LINE__);
    }
    if (c.inner->len == 0u) {
        return false;
    }
    int64_t val = c.inner->buf[c.inner->head];
    c.inner->head = (c.inner->head + 1u) % c.inner->cap;
    c.inner->len -= 1u;
    if (out != NULL) {
        *out = val;
    }
    return true;
}

bool faro_chan_i64_recv(FaroChanI64 c, int64_t *out) {
    if (c.inner == NULL) {
        faro_trap("null", "null FaroChanI64", __FILE__, (uint32_t)__LINE__);
    }
    if (c.inner->len == 0u) {
        return false;
    }
    return faro_chan_i64_try_recv(c, out);
}

void faro_chan_i64_close(FaroChanI64 c) {
    if (c.inner == NULL) {
        faro_trap("null", "null FaroChanI64", __FILE__, (uint32_t)__LINE__);
    }
    c.inner->closed = true;
}

size_t faro_chan_i64_len(FaroChanI64 c) {
    if (c.inner == NULL) {
        faro_trap("null", "null FaroChanI64", __FILE__, (uint32_t)__LINE__);
    }
    return c.inner->len;
}

struct FaroChanStrInner {
    FaroStr *buf;
    size_t head;
    size_t tail;
    size_t len;
    size_t cap;
    bool closed;
};

static void faro_chan_str_inner_drop(void *payload) {
    FaroChanStrInner *inner = (FaroChanStrInner *)payload;
    for (size_t i = 0u; i < inner->len; i += 1u) {
        size_t idx = (inner->head + i) % inner->cap;
        faro_str_drop(inner->buf[idx]);
    }
    faro_rt_free(inner->buf);
    inner->buf = NULL;
    inner->head = 0u;
    inner->tail = 0u;
    inner->len = 0u;
    inner->cap = 0u;
}

FaroChanStr faro_chan_str_new(void) {
    FaroChanStrInner *inner = (FaroChanStrInner *)faro_rc_alloc(
        sizeof(FaroChanStrInner), FARO_TAG_CHAN_STR, faro_chan_str_inner_drop);
    inner->buf = NULL;
    inner->head = 0u;
    inner->tail = 0u;
    inner->len = 0u;
    inner->cap = 0u;
    inner->closed = false;
    faro_rc_mark_mt((void *)inner);
    FaroChanStr c;
    c.inner = inner;
    return c;
}

FaroChanStr faro_chan_str_dup(FaroChanStr c) {
    faro_rc_inc(c.inner);
    return c;
}

void faro_chan_str_drop(FaroChanStr c) {
    faro_rc_dec(c.inner);
}

bool faro_chan_str_send(FaroChanStr c, FaroStr val) {
    if (c.inner == NULL) {
        faro_trap("null", "null FaroChanStr", __FILE__, (uint32_t)__LINE__);
    }
    if (c.inner->closed) {
        faro_str_drop(val);
        return false;
    }
    if (c.inner->len == c.inner->cap) {
        size_t new_cap = (c.inner->cap == 0u) ? 8u : (c.inner->cap * 2u);
        FaroStr *new_buf = (FaroStr *)faro_rt_malloc(faro_rt_mul_size(new_cap, sizeof(FaroStr)));
        for (size_t i = 0u; i < c.inner->len; i += 1u) {
            size_t idx = (c.inner->head + i) % c.inner->cap;
            new_buf[i] = c.inner->buf[idx];
        }
        faro_rt_free(c.inner->buf);
        c.inner->buf = new_buf;
        c.inner->head = 0u;
        c.inner->tail = c.inner->len;
        c.inner->cap = new_cap;
    }
    c.inner->buf[c.inner->tail] = val;
    c.inner->tail = (c.inner->tail + 1u) % c.inner->cap;
    c.inner->len += 1u;
    return true;
}

bool faro_chan_str_try_recv(FaroChanStr c, FaroStr *out) {
    if (c.inner == NULL) {
        faro_trap("null", "null FaroChanStr", __FILE__, (uint32_t)__LINE__);
    }
    if (c.inner->len == 0u) {
        return false;
    }
    FaroStr val = c.inner->buf[c.inner->head];
    c.inner->head = (c.inner->head + 1u) % c.inner->cap;
    c.inner->len -= 1u;
    if (out != NULL) {
        *out = val;
    } else {
        faro_str_drop(val);
    }
    return true;
}

bool faro_chan_str_recv(FaroChanStr c, FaroStr *out) {
    if (c.inner == NULL) {
        faro_trap("null", "null FaroChanStr", __FILE__, (uint32_t)__LINE__);
    }
    if (c.inner->len == 0u) {
        return false;
    }
    return faro_chan_str_try_recv(c, out);
}

void faro_chan_str_close(FaroChanStr c) {
    if (c.inner == NULL) {
        faro_trap("null", "null FaroChanStr", __FILE__, (uint32_t)__LINE__);
    }
    c.inner->closed = true;
}

size_t faro_chan_str_len(FaroChanStr c) {
    if (c.inner == NULL) {
        faro_trap("null", "null FaroChanStr", __FILE__, (uint32_t)__LINE__);
    }
    return c.inner->len;
}

#endif

/* ======================================================================== */
/* FaroStringBuilder                                                        */
/* ======================================================================== */

static const FaroElemOps FARO_ELEM_OPS_U8 = {
    sizeof(uint8_t),
    NULL,
    NULL,
    NULL,
    NULL,
    NULL
};

FaroStringBuilder faro_sb_new(void) {
    FaroStringBuilder sb;
    sb.bytes = faro_vec_new(FARO_ELEM_OPS_U8);
    return sb;
}

FaroStringBuilder faro_sb_dup(FaroStringBuilder sb) {
    FaroStringBuilder out;
    out.bytes = faro_vec_dup(sb.bytes);
    return out;
}

void faro_sb_drop(FaroStringBuilder sb) {
    faro_vec_drop(sb.bytes);
}

void faro_sb_mark_mt(FaroStringBuilder sb) {
    faro_vec_mark_mt(sb.bytes);
}

void faro_sb_push_str(FaroStringBuilder *sb, FaroStr s) {
    if (sb == NULL || sb->bytes.inner == NULL) {
        faro_trap("null", "null FaroStringBuilder", __FILE__, (uint32_t)__LINE__);
    }
    if (s.len == 0u) {
        return;
    }
    if (s.data == NULL) {
        faro_trap("null", "null string data in faro_sb_push_str", __FILE__, (uint32_t)__LINE__);
    }
    FaroVecInner *vec = faro_vec_ensure_unique(&sb->bytes);
    if (s.len > SIZE_MAX - vec->len) {
        faro_trap("overflow", "StringBuilder length overflow", __FILE__, (uint32_t)__LINE__);
    }
    size_t needed = vec->len + s.len;
    if (needed > vec->cap) {
        size_t new_cap = (vec->cap == 0u) ? 64u : vec->cap;
        while (new_cap < needed) {
            if (new_cap > SIZE_MAX / 2u) {
                new_cap = needed;
                break;
            }
            new_cap *= 2u;
        }
        vec->data = (char *)faro_rt_realloc(vec->data, new_cap);
        vec->cap = new_cap;
    }
    memcpy(vec->data + vec->len, s.data, s.len);
    vec->len = needed;
}

void faro_sb_push_byte(FaroStringBuilder *sb, uint8_t b) {
    if (sb == NULL) {
        faro_trap("null", "null FaroStringBuilder", __FILE__, (uint32_t)__LINE__);
    }
    faro_vec_push(&sb->bytes, &b);
}

size_t faro_sb_len(FaroStringBuilder sb) {
    return faro_vec_len(sb.bytes);
}

bool faro_sb_is_empty(FaroStringBuilder sb) {
    return faro_vec_is_empty(sb.bytes);
}

FaroStr faro_sb_finish(FaroStringBuilder sb) {
    FaroSlice slice = faro_vec_as_slice(sb.bytes);
    const char *ptr = (slice.len > 0u && slice.ptr != NULL) ? (const char *)slice.ptr : "";
    FaroStr out = faro_str_from_bytes(ptr, slice.len);
    faro_vec_drop(sb.bytes);
    return out;
}

/* ======================================================================== */
/* Hosted OS Helpers: Env, Fs, Io, Process                                  */
/* ======================================================================== */

static int faro_g_argc = 0;
static char **faro_g_argv = NULL;

void faro_rt_set_args(int argc, char **argv) {
    faro_g_argc = (argc > 0 && argv != NULL) ? argc : 0;
    faro_g_argv = argv;
}

/* Converts FaroStr to a NUL-terminated C string (returns NULL on embedded NUL or NULL data). */
static char *faro_str_to_cstr(FaroStr s, char *stack_buf, size_t stack_cap, bool *out_is_heap) {
    *out_is_heap = false;
    if (s.len > 0u && s.data == NULL) {
        return NULL;
    }
    if (s.len > 0u && memchr(s.data, '\0', s.len) != NULL) {
        return NULL;
    }
    if (s.len < stack_cap) {
        if (s.len > 0u) {
            memcpy(stack_buf, s.data, s.len);
        }
        stack_buf[s.len] = '\0';
        return stack_buf;
    }
    if (s.len == SIZE_MAX) {
        faro_trap("overflow", "C string length overflow", __FILE__, (uint32_t)__LINE__);
    }
    char *buf = (char *)faro_rt_malloc(s.len + 1u);
    memcpy(buf, s.data, s.len);
    buf[s.len] = '\0';
    *out_is_heap = true;
    return buf;
}

static int32_t faro_errno_to_io_err(int err) {
    switch (err) {
        case ENOENT:
            return 0; /* IoErr.NotFound */
        case EACCES:
        case EPERM:
            return 1; /* IoErr.PermissionDenied */
        case EEXIST:
            return 2; /* IoErr.AlreadyExists */
        case EINVAL:
            return 3; /* IoErr.InvalidInput */
        default:
            return 4; /* IoErr.Other */
    }
}

FaroVec faro_env_args(void) {
    size_t count = faro_g_argc > 0 ? (size_t)faro_g_argc : 0u;
    FaroVec v = faro_vec_with_capacity(FARO_ELEM_OPS_STR, count);
    for (size_t i = 0u; i < count; i += 1u) {
        const char *arg = faro_g_argv[i] != NULL ? faro_g_argv[i] : "";
        FaroStr s = faro_str_from_bytes(arg, strlen(arg));
        faro_vec_push(&v, &s);
    }
    return v;
}

bool faro_env_var(FaroStr key, FaroStr *out) {
    if (key.len == 0u) {
        return false;
    }
    char stack_buf[256];
    bool is_heap = false;
    char *ckey = faro_str_to_cstr(key, stack_buf, sizeof(stack_buf), &is_heap);
    if (ckey == NULL) {
        return false;
    }
    const char *val = getenv(ckey);
    if (is_heap) {
        faro_rt_free(ckey);
    }
    if (val == NULL) {
        return false;
    }
    if (out != NULL) {
        *out = faro_str_from_bytes(val, strlen(val));
    }
    return true;
}

FaroStr faro_env_temp_dir(void) {
    const char *td = getenv("TMPDIR");
    if (td != NULL && td[0] != '\0') {
        return faro_str_from_bytes(td, strlen(td));
    }
    return faro_str_static("/tmp", 4u);
}

bool faro_env_current_dir(FaroStr *out, int32_t *err_code) {
#if FARO_HOST_POSIX
    size_t cap = 1024u;
    char *buf = (char *)faro_rt_malloc(cap);
    for (;;) {
        if (getcwd(buf, cap) != NULL) {
            if (out != NULL) {
                *out = faro_str_from_bytes(buf, strlen(buf));
            }
            faro_rt_free(buf);
            return true;
        }
        int saved_errno = errno;
        if (saved_errno == ERANGE && cap <= SIZE_MAX / 2u) {
            cap *= 2u;
            buf = (char *)faro_rt_realloc(buf, cap);
            continue;
        }
        faro_rt_free(buf);
        if (err_code != NULL) {
            *err_code = faro_errno_to_io_err(saved_errno);
        }
        return false;
    }
#else
    (void)out;
    if (err_code != NULL) {
        *err_code = 4; /* Other */
    }
    return false;
#endif
}

bool faro_fs_read_to_string(FaroStr path, FaroStr *out, int32_t *err_code) {
    char stack_buf[512];
    bool is_heap = false;
    char *cpath = faro_str_to_cstr(path, stack_buf, sizeof(stack_buf), &is_heap);
    if (cpath == NULL) {
        if (err_code != NULL) {
            *err_code = 3; /* InvalidInput */
        }
        return false;
    }
    FILE *f = fopen(cpath, "rb");
    int saved_errno = errno;
    if (is_heap) {
        faro_rt_free(cpath);
    }
    if (f == NULL) {
        if (err_code != NULL) {
            *err_code = faro_errno_to_io_err(saved_errno);
        }
        return false;
    }

    size_t cap = 4096u;
    size_t len = 0u;
    char *buf = (char *)faro_rt_malloc(cap);
    for (;;) {
        if (len == cap) {
            if (cap > SIZE_MAX / 2u) {
                fclose(f);
                faro_rt_free(buf);
                faro_trap("overflow", "file size overflow", __FILE__, (uint32_t)__LINE__);
            }
            cap *= 2u;
            buf = (char *)faro_rt_realloc(buf, cap);
        }
        size_t avail = cap - len;
        size_t n = fread(buf + len, 1u, avail, f);
        len += n;
        if (n < avail) {
            if (ferror(f)) {
                int rd_errno = errno;
                fclose(f);
                faro_rt_free(buf);
                if (err_code != NULL) {
                    *err_code = faro_errno_to_io_err(rd_errno);
                }
                return false;
            }
            break;
        }
    }
    fclose(f);
    if (out != NULL) {
        *out = faro_str_from_bytes(buf, len);
    }
    faro_rt_free(buf);
    return true;
}

bool faro_fs_write(FaroStr path, FaroStr content, int32_t *err_code) {
    char stack_buf[512];
    bool is_heap = false;
    char *cpath = faro_str_to_cstr(path, stack_buf, sizeof(stack_buf), &is_heap);
    if (cpath == NULL) {
        if (err_code != NULL) {
            *err_code = 3; /* InvalidInput */
        }
        return false;
    }
    FILE *f = fopen(cpath, "wb");
    int saved_errno = errno;
    if (is_heap) {
        faro_rt_free(cpath);
    }
    if (f == NULL) {
        if (err_code != NULL) {
            *err_code = faro_errno_to_io_err(saved_errno);
        }
        return false;
    }
    size_t written = 0u;
    while (written < content.len) {
        size_t n = fwrite(content.data + written, 1u, content.len - written, f);
        if (n == 0u) {
            int wr_errno = errno;
            fclose(f);
            if (err_code != NULL) {
                *err_code = faro_errno_to_io_err(wr_errno);
            }
            return false;
        }
        written += n;
    }
    if (fclose(f) != 0) {
        int cl_errno = errno;
        if (err_code != NULL) {
            *err_code = faro_errno_to_io_err(cl_errno);
        }
        return false;
    }
    return true;
}

bool faro_fs_append(FaroStr path, FaroStr content, int32_t *err_code) {
#if FARO_HOST_POSIX
    char stack_buf[512];
    bool is_heap = false;
    char *cpath = faro_str_to_cstr(path, stack_buf, sizeof(stack_buf), &is_heap);
    if (cpath == NULL) {
        if (err_code != NULL) {
            *err_code = 3; /* InvalidInput */
        }
        return false;
    }
    int fd = open(cpath, O_WRONLY | O_CREAT | O_APPEND, 0644);
    int saved_errno = errno;
    if (is_heap) {
        faro_rt_free(cpath);
    }
    if (fd < 0) {
        if (err_code != NULL) {
            *err_code = faro_errno_to_io_err(saved_errno);
        }
        return false;
    }
    size_t written = 0u;
    while (written < content.len) {
        ssize_t n = write(fd, content.data + written, content.len - written);
        if (n > 0) {
            written += (size_t)n;
        } else if (n < 0 && errno == EINTR) {
            continue;
        } else {
            int wr_errno = (n < 0) ? errno : EIO;
            (void)close(fd);
            if (err_code != NULL) {
                *err_code = faro_errno_to_io_err(wr_errno);
            }
            return false;
        }
    }
    if (close(fd) != 0) {
        int cl_errno = errno;
        if (err_code != NULL) {
            *err_code = faro_errno_to_io_err(cl_errno);
        }
        return false;
    }
    return true;
#else
    (void)path;
    (void)content;
    if (err_code != NULL) {
        *err_code = 4; /* Other */
    }
    return false;
#endif
}

bool faro_fs_rename(FaroStr src, FaroStr dst, int32_t *err_code) {
#if FARO_HOST_POSIX
    char src_stack[512];
    bool src_heap = false;
    char *csrc = faro_str_to_cstr(src, src_stack, sizeof(src_stack), &src_heap);
    if (csrc == NULL) {
        if (err_code != NULL) {
            *err_code = 3; /* InvalidInput */
        }
        return false;
    }
    char dst_stack[512];
    bool dst_heap = false;
    char *cdst = faro_str_to_cstr(dst, dst_stack, sizeof(dst_stack), &dst_heap);
    if (cdst == NULL) {
        if (src_heap) {
            faro_rt_free(csrc);
        }
        if (err_code != NULL) {
            *err_code = 3; /* InvalidInput */
        }
        return false;
    }
    int rc = rename(csrc, cdst);
    int saved_errno = errno;
    if (src_heap) {
        faro_rt_free(csrc);
    }
    if (dst_heap) {
        faro_rt_free(cdst);
    }
    if (rc != 0) {
        if (err_code != NULL) {
            *err_code = faro_errno_to_io_err(saved_errno);
        }
        return false;
    }
    return true;
#else
    (void)src;
    (void)dst;
    if (err_code != NULL) {
        *err_code = 4; /* Other */
    }
    return false;
#endif
}

bool faro_fs_file_size(FaroStr path, int64_t *out_size, int32_t *err_code) {
#if FARO_HOST_POSIX
    char stack_buf[512];
    bool is_heap = false;
    char *cpath = faro_str_to_cstr(path, stack_buf, sizeof(stack_buf), &is_heap);
    if (cpath == NULL) {
        if (err_code != NULL) {
            *err_code = 3; /* InvalidInput */
        }
        return false;
    }
    struct stat st;
    int rc = stat(cpath, &st);
    int saved_errno = errno;
    if (is_heap) {
        faro_rt_free(cpath);
    }
    if (rc != 0) {
        if (err_code != NULL) {
            *err_code = faro_errno_to_io_err(saved_errno);
        }
        return false;
    }
    if (out_size != NULL) {
        *out_size = (int64_t)st.st_size;
    }
    return true;
#else
    (void)path;
    (void)out_size;
    if (err_code != NULL) {
        *err_code = 4; /* Other */
    }
    return false;
#endif
}

bool faro_fs_exists(FaroStr path) {
#if FARO_HOST_POSIX
    char stack_buf[512];
    bool is_heap = false;
    char *cpath = faro_str_to_cstr(path, stack_buf, sizeof(stack_buf), &is_heap);
    if (cpath == NULL) {
        return false;
    }
    struct stat st;
    bool ok = (stat(cpath, &st) == 0);
    if (is_heap) {
        faro_rt_free(cpath);
    }
    return ok;
#else
    (void)path;
    return false;
#endif
}

bool faro_fs_is_dir(FaroStr path) {
#if FARO_HOST_POSIX
    char stack_buf[512];
    bool is_heap = false;
    char *cpath = faro_str_to_cstr(path, stack_buf, sizeof(stack_buf), &is_heap);
    if (cpath == NULL) {
        return false;
    }
    struct stat st;
    bool ok = (stat(cpath, &st) == 0 && S_ISDIR(st.st_mode));
    if (is_heap) {
        faro_rt_free(cpath);
    }
    return ok;
#else
    (void)path;
    return false;
#endif
}

#if FARO_HOST_POSIX
static int faro_cmp_cstr_ptr(const void *a, const void *b) {
    const char *sa = *(const char *const *)a;
    const char *sb = *(const char *const *)b;
    return strcmp(sa, sb);
}
#endif

bool faro_fs_read_dir(FaroStr path, FaroVec *out_names, int32_t *err_code) {
#if FARO_HOST_POSIX
    char stack_buf[512];
    bool is_heap = false;
    char *cpath = faro_str_to_cstr(path, stack_buf, sizeof(stack_buf), &is_heap);
    if (cpath == NULL) {
        if (err_code != NULL) {
            *err_code = 3; /* InvalidInput */
        }
        return false;
    }
    DIR *dir = opendir(cpath);
    int saved_errno = errno;
    if (is_heap) {
        faro_rt_free(cpath);
    }
    if (dir == NULL) {
        if (err_code != NULL) {
            *err_code = faro_errno_to_io_err(saved_errno);
        }
        return false;
    }

    char **names = NULL;
    size_t count = 0u;
    size_t cap = 0u;
    for (;;) {
        errno = 0;
        struct dirent *ent = readdir(dir);
        if (ent == NULL) {
            int rd_errno = errno;
            if (rd_errno != 0) {
                closedir(dir);
                for (size_t i = 0u; i < count; i += 1u) {
                    faro_rt_free(names[i]);
                }
                faro_rt_free(names);
                if (err_code != NULL) {
                    *err_code = faro_errno_to_io_err(rd_errno);
                }
                return false;
            }
            break;
        }
        if (strcmp(ent->d_name, ".") == 0 || strcmp(ent->d_name, "..") == 0) {
            continue;
        }
        if (count == cap) {
            size_t new_cap = (cap == 0u) ? 16u : (cap <= SIZE_MAX / 2u ? cap * 2u : SIZE_MAX);
            if (new_cap == count || new_cap > SIZE_MAX / sizeof(char *)) {
                closedir(dir);
                for (size_t i = 0u; i < count; i += 1u) {
                    faro_rt_free(names[i]);
                }
                faro_rt_free(names);
                faro_trap("overflow", "directory entry count overflow", __FILE__, (uint32_t)__LINE__);
            }
            names = (char **)faro_rt_realloc(names, new_cap * sizeof(char *));
            cap = new_cap;
        }
        size_t nlen = strlen(ent->d_name);
        char *copy = (char *)faro_rt_malloc(nlen + 1u);
        memcpy(copy, ent->d_name, nlen + 1u);
        names[count] = copy;
        count += 1u;
    }
    closedir(dir);

    if (count > 1u) {
        qsort(names, count, sizeof(char *), faro_cmp_cstr_ptr);
    }

    FaroVec vec = faro_vec_with_capacity(FARO_ELEM_OPS_STR, count);
    for (size_t i = 0u; i < count; i += 1u) {
        FaroStr s = faro_str_from_bytes(names[i], strlen(names[i]));
        faro_vec_push(&vec, &s);
        faro_rt_free(names[i]);
    }
    faro_rt_free(names);

    if (out_names != NULL) {
        *out_names = vec;
    } else {
        faro_vec_drop(vec);
    }
    return true;
#else
    (void)path;
    (void)out_names;
    if (err_code != NULL) {
        *err_code = 4; /* Other */
    }
    return false;
#endif
}

bool faro_fs_create_dir_all(FaroStr path, int32_t *err_code) {
#if FARO_HOST_POSIX
    if (path.len == 0u) {
        if (err_code != NULL) {
            *err_code = 3; /* InvalidInput */
        }
        return false;
    }
    char stack_buf[512];
    bool is_heap = false;
    char *cpath = faro_str_to_cstr(path, stack_buf, sizeof(stack_buf), &is_heap);
    if (cpath == NULL) {
        if (err_code != NULL) {
            *err_code = 3; /* InvalidInput */
        }
        return false;
    }

    size_t len = strlen(cpath);
    while (len > 1u && cpath[len - 1u] == '/') {
        cpath[len - 1u] = '\0';
        len -= 1u;
    }

    if (len == 1u && cpath[0] == '/') {
        struct stat st;
        bool ok = (stat("/", &st) == 0 && S_ISDIR(st.st_mode));
        int saved_errno = errno;
        if (is_heap) {
            faro_rt_free(cpath);
        }
        if (!ok && err_code != NULL) {
            *err_code = faro_errno_to_io_err(saved_errno);
        }
        return ok;
    }

    for (size_t i = 1u; i < len; i += 1u) {
        if (cpath[i] == '/' && cpath[i - 1u] != '/') {
            cpath[i] = '\0';
            if (mkdir(cpath, 0755) != 0) {
                int mk_errno = errno;
                if (mk_errno == EEXIST) {
                    struct stat st;
                    if (stat(cpath, &st) != 0 || !S_ISDIR(st.st_mode)) {
                        if (is_heap) {
                            faro_rt_free(cpath);
                        }
                        if (err_code != NULL) {
                            *err_code = 2; /* AlreadyExists */
                        }
                        return false;
                    }
                } else {
                    if (is_heap) {
                        faro_rt_free(cpath);
                    }
                    if (err_code != NULL) {
                        *err_code = faro_errno_to_io_err(mk_errno);
                    }
                    return false;
                }
            }
            cpath[i] = '/';
        }
    }

    bool ok = true;
    if (mkdir(cpath, 0755) != 0) {
        int mk_errno = errno;
        if (mk_errno == EEXIST) {
            struct stat st;
            if (stat(cpath, &st) != 0 || !S_ISDIR(st.st_mode)) {
                ok = false;
                if (err_code != NULL) {
                    *err_code = 2; /* AlreadyExists */
                }
            }
        } else {
            ok = false;
            if (err_code != NULL) {
                *err_code = faro_errno_to_io_err(mk_errno);
            }
        }
    }
    if (is_heap) {
        faro_rt_free(cpath);
    }
    return ok;
#else
    (void)path;
    if (err_code != NULL) {
        *err_code = 4; /* Other */
    }
    return false;
#endif
}

bool faro_fs_remove_file(FaroStr path, int32_t *err_code) {
#if FARO_HOST_POSIX
    char stack_buf[512];
    bool is_heap = false;
    char *cpath = faro_str_to_cstr(path, stack_buf, sizeof(stack_buf), &is_heap);
    if (cpath == NULL) {
        if (err_code != NULL) {
            *err_code = 3; /* InvalidInput */
        }
        return false;
    }
    int rc = unlink(cpath);
    int saved_errno = errno;
    if (is_heap) {
        faro_rt_free(cpath);
    }
    if (rc != 0) {
        if (err_code != NULL) {
            *err_code = faro_errno_to_io_err(saved_errno);
        }
        return false;
    }
    return true;
#else
    (void)path;
    if (err_code != NULL) {
        *err_code = 4; /* Other */
    }
    return false;
#endif
}

bool faro_fs_remove_dir(FaroStr path, int32_t *err_code) {
#if FARO_HOST_POSIX
    char stack_buf[512];
    bool is_heap = false;
    char *cpath = faro_str_to_cstr(path, stack_buf, sizeof(stack_buf), &is_heap);
    if (cpath == NULL) {
        if (err_code != NULL) {
            *err_code = 3; /* InvalidInput */
        }
        return false;
    }
    int rc = rmdir(cpath);
    int saved_errno = errno;
    if (is_heap) {
        faro_rt_free(cpath);
    }
    if (rc != 0) {
        if (err_code != NULL) {
            *err_code = faro_errno_to_io_err(saved_errno);
        }
        return false;
    }
    return true;
#else
    (void)path;
    if (err_code != NULL) {
        *err_code = 4; /* Other */
    }
    return false;
#endif
}

void faro_io_print(FaroStr s) {
    if (s.len > 0u && s.data != NULL) {
        (void)fwrite(s.data, 1u, s.len, stdout);
    }
    (void)fflush(stdout);
}

void faro_io_eprint(FaroStr s) {
    if (s.len > 0u && s.data != NULL) {
        (void)fwrite(s.data, 1u, s.len, stderr);
    }
    (void)fflush(stderr);
}

bool faro_io_read_line(FaroStr *out) {
    size_t cap = 256u;
    size_t len = 0u;
    char *buf = (char *)faro_rt_malloc(cap);
    int ch;
    for (;;) {
        ch = fgetc(stdin);
        if (ch == EOF && ferror(stdin) && errno == EINTR) {
            clearerr(stdin);
            continue;
        }
        break;
    }
    if (ch == EOF) {
        faro_rt_free(buf);
        if (out != NULL) {
            *out = faro_str_static("", 0u);
        }
        return false;
    }
    while (ch != EOF) {
        if (ch == '\n') {
            break;
        }
        if (len >= cap) {
            if (cap > SIZE_MAX / 2u) {
                faro_rt_free(buf);
                faro_trap("overflow", "stdin line length overflow", __FILE__, (uint32_t)__LINE__);
            }
            cap *= 2u;
            buf = (char *)faro_rt_realloc(buf, cap);
        }
        buf[len++] = (char)(unsigned char)ch;
        for (;;) {
            ch = fgetc(stdin);
            if (ch == EOF && ferror(stdin) && errno == EINTR) {
                clearerr(stdin);
                continue;
            }
            break;
        }
    }
    if (len > 0u && buf[len - 1u] == '\r') {
        len -= 1u;
    }
    if (out != NULL) {
        *out = faro_str_from_bytes(buf, len);
    }
    faro_rt_free(buf);
    return true;
}

bool faro_io_read_exact(size_t n, FaroStr *out) {
    if (n == 0u) {
        if (out != NULL) {
            *out = faro_str_from_bytes("", 0u);
        }
        return true;
    }
    char *buf = (char *)faro_rt_malloc(n);
    size_t total = 0u;
    while (total < n) {
        size_t got = fread(buf + total, 1u, n - total, stdin);
        if (got == 0u) {
            if (ferror(stdin) && errno == EINTR) {
                clearerr(stdin);
                continue;
            }
            faro_rt_free(buf);
            if (out != NULL) {
                *out = faro_str_static("", 0u);
            }
            return false;
        }
        total += got;
    }
    if (out != NULL) {
        *out = faro_str_from_bytes(buf, n);
    }
    faro_rt_free(buf);
    return true;
}

_Noreturn void faro_io_exit(int32_t code) {
    exit((int)code);
}

#if FARO_HOST_POSIX
static void faro_append_pipe_bytes(int fd, char **buf, size_t *len, size_t *cap, bool *eof) {
    uint8_t tmp[4096];
    ssize_t n = read(fd, tmp, sizeof(tmp));
    if (n > 0) {
        size_t chunk = (size_t)n;
        if (chunk > SIZE_MAX - *len) {
            faro_trap("overflow", "process output size overflow", __FILE__, (uint32_t)__LINE__);
        }
        size_t needed = *len + chunk;
        if (needed > *cap) {
            size_t new_cap = (*cap == 0u) ? 4096u : *cap;
            while (new_cap < needed) {
                if (new_cap > SIZE_MAX / 2u) {
                    new_cap = needed;
                    break;
                }
                new_cap *= 2u;
            }
            *buf = (char *)faro_rt_realloc(*buf, new_cap);
            *cap = new_cap;
        }
        memcpy(*buf + *len, tmp, chunk);
        *len = needed;
    } else if (n == 0) {
        *eof = true;
    } else if (errno != EINTR && errno != EAGAIN && errno != EWOULDBLOCK) {
        *eof = true;
    }
}
#endif

#if FARO_HOST_POSIX
extern char **environ;

static void faro_argv_free(char **argv) {
    for (size_t i = 0u; argv[i] != NULL; i += 1u) {
        faro_rt_free(argv[i]);
    }
    faro_rt_free(argv);
}

/* A program and its arguments as C strings; NULL if one of them holds a zero byte. */
static char **faro_argv_new(FaroStr prog, FaroSlice args) {
    if (args.len > SIZE_MAX - 2u) {
        faro_trap("overflow", "argv length overflow", __FILE__, (uint32_t)__LINE__);
    }
    char **argv = (char **)faro_rt_calloc(args.len + 2u, sizeof(char *));
    for (size_t i = 0u; i <= args.len; i += 1u) {
        FaroStr a = i == 0u ? prog : ((const FaroStr *)args.ptr)[i - 1u];
        if (a.len > 0u && (a.data == NULL || memchr(a.data, '\0', a.len) != NULL)) {
            faro_argv_free(argv);
            return NULL;
        }
        argv[i] = (char *)faro_rt_malloc(a.len + 1u);
        if (a.len > 0u) {
            memcpy(argv[i], a.data, a.len);
        }
        argv[i][a.len] = '\0';
    }
    return argv;
}
#endif

/* Runs a program on the terminal of this one, and waits for it. */
bool faro_process_run(FaroStr prog, FaroSlice args, int32_t *out_code, int32_t *err_code) {
#if FARO_HOST_POSIX
    char **argv = faro_argv_new(prog, args);
    if (argv == NULL) {
        *err_code = 3; /* InvalidInput */
        return false;
    }
    fflush(stdout);
    /* Ctrl-C is for the program that runs, as in a shell. */
    void (*old_int)(int) = signal(SIGINT, SIG_IGN);
    void (*old_quit)(int) = signal(SIGQUIT, SIG_IGN);
    sigset_t defaults;
    (void)sigemptyset(&defaults);
    (void)sigaddset(&defaults, SIGINT);
    (void)sigaddset(&defaults, SIGQUIT);
    posix_spawnattr_t attr;
    pid_t pid = -1;
    int status = 0;
    int err = posix_spawnattr_init(&attr);
    if (err == 0) {
        (void)posix_spawnattr_setsigdefault(&attr, &defaults);
        (void)posix_spawnattr_setflags(&attr, POSIX_SPAWN_SETSIGDEF);
        err = posix_spawnp(&pid, argv[0], NULL, &attr, argv, environ);
        (void)posix_spawnattr_destroy(&attr);
    }
    if (err == 0) {
        pid_t done = -1;
        do {
            done = waitpid(pid, &status, 0);
        } while (done < 0 && errno == EINTR);
    }
    (void)signal(SIGINT, old_int);
    (void)signal(SIGQUIT, old_quit);
    faro_argv_free(argv);
    if (err != 0) {
        *err_code = faro_errno_to_io_err(err);
        return false;
    }
    *out_code = WIFSIGNALED(status) ? 128 + (int32_t)WTERMSIG(status) : (int32_t)WEXITSTATUS(status);
    return true;
#else
    (void)prog;
    (void)args;
    (void)out_code;
    *err_code = 4; /* Other */
    return false;
#endif
}

bool faro_process_exec(
    FaroStr prog,
    FaroSlice args,
    int32_t *out_code,
    FaroStr *out_stdout,
    FaroStr *out_stderr,
    int32_t *err_code) {
#if FARO_HOST_POSIX
    char **argv = faro_argv_new(prog, args);
    if (argv == NULL) {
        if (err_code != NULL) {
            *err_code = 3; /* InvalidInput */
        }
        return false;
    }

    int out_pipe[2] = { -1, -1 };
    int err_pipe[2] = { -1, -1 };
    int exec_pipe[2] = { -1, -1 };
    if (pipe(out_pipe) != 0 || pipe(err_pipe) != 0 || pipe(exec_pipe) != 0) {
        int p_errno = errno;
        for (size_t j = 0u; j < 2u; j += 1u) {
            if (out_pipe[j] >= 0) { close(out_pipe[j]); }
            if (err_pipe[j] >= 0) { close(err_pipe[j]); }
            if (exec_pipe[j] >= 0) { close(exec_pipe[j]); }
        }
        faro_argv_free(argv);
        if (err_code != NULL) {
            *err_code = faro_errno_to_io_err(p_errno);
        }
        return false;
    }
    /* A process that another thread starts must not keep these open. */
    for (size_t j = 0u; j < 2u; j += 1u) {
        (void)fcntl(out_pipe[j], F_SETFD, FD_CLOEXEC);
        (void)fcntl(err_pipe[j], F_SETFD, FD_CLOEXEC);
        (void)fcntl(exec_pipe[j], F_SETFD, FD_CLOEXEC);
    }

    pid_t pid = fork();
    if (pid < 0) {
        int f_errno = errno;
        close(out_pipe[0]); close(out_pipe[1]);
        close(err_pipe[0]); close(err_pipe[1]);
        close(exec_pipe[0]); close(exec_pipe[1]);
        faro_argv_free(argv);
        if (err_code != NULL) {
            *err_code = faro_errno_to_io_err(f_errno);
        }
        return false;
    }

    if (pid == 0) {
        close(out_pipe[0]);
        close(err_pipe[0]);
        close(exec_pipe[0]);
        (void)dup2(out_pipe[1], STDOUT_FILENO);
        (void)dup2(err_pipe[1], STDERR_FILENO);
        close(out_pipe[1]);
        close(err_pipe[1]);
        execvp(argv[0], argv);
        int e = errno;
        ssize_t ignored = write(exec_pipe[1], &e, sizeof(e));
        (void)ignored;
        close(exec_pipe[1]);
        _exit(127);
    }

    close(out_pipe[1]);
    close(err_pipe[1]);
    close(exec_pipe[1]);

    int child_errno = 0;
    bool exec_failed = false;
    {
        size_t got = 0u;
        char *ep = (char *)&child_errno;
        while (got < sizeof(child_errno)) {
            ssize_t n = read(exec_pipe[0], ep + got, sizeof(child_errno) - got);
            if (n > 0) {
                got += (size_t)n;
            } else if (n == 0) {
                break;
            } else if (errno != EINTR) {
                break;
            }
        }
        if (got == sizeof(child_errno)) {
            exec_failed = true;
        }
    }
    close(exec_pipe[0]);

    char *out_buf = NULL;
    size_t out_len = 0u;
    size_t out_cap = 0u;
    char *err_buf = NULL;
    size_t err_len = 0u;
    size_t err_cap = 0u;
    bool out_eof = false;
    bool err_eof = false;

    while (!out_eof || !err_eof) {
        struct pollfd fds[2];
        nfds_t nfds = 0u;
        int out_idx = -1;
        int err_idx = -1;
        if (!out_eof) {
            out_idx = (int)nfds;
            fds[nfds].fd = out_pipe[0];
            fds[nfds].events = POLLIN;
            fds[nfds].revents = 0;
            nfds += 1u;
        }
        if (!err_eof) {
            err_idx = (int)nfds;
            fds[nfds].fd = err_pipe[0];
            fds[nfds].events = POLLIN;
            fds[nfds].revents = 0;
            nfds += 1u;
        }
        int pr = poll(fds, nfds, -1);
        if (pr < 0) {
            if (errno == EINTR) {
                continue;
            }
            break;
        }
        if (out_idx >= 0 && (fds[out_idx].revents & (POLLIN | POLLHUP | POLLERR)) != 0) {
            faro_append_pipe_bytes(out_pipe[0], &out_buf, &out_len, &out_cap, &out_eof);
        }
        if (err_idx >= 0 && (fds[err_idx].revents & (POLLIN | POLLHUP | POLLERR)) != 0) {
            faro_append_pipe_bytes(err_pipe[0], &err_buf, &err_len, &err_cap, &err_eof);
        }
    }
    close(out_pipe[0]);
    close(err_pipe[0]);

    int status = 0;
    pid_t wp = -1;
    do {
        wp = waitpid(pid, &status, 0);
    } while (wp < 0 && errno == EINTR);

    faro_argv_free(argv);

    if (exec_failed) {
        faro_rt_free(out_buf);
        faro_rt_free(err_buf);
        if (err_code != NULL) {
            *err_code = faro_errno_to_io_err(child_errno);
        }
        return false;
    }

    if (out_code != NULL) {
        *out_code = (wp >= 0 && WIFEXITED(status)) ? (int32_t)WEXITSTATUS(status) : -1;
    }
    if (out_stdout != NULL) {
        *out_stdout = faro_str_from_bytes(out_buf != NULL ? out_buf : "", out_len);
    }
    if (out_stderr != NULL) {
        *out_stderr = faro_str_from_bytes(err_buf != NULL ? err_buf : "", err_len);
    }
    faro_rt_free(out_buf);
    faro_rt_free(err_buf);
    return true;
#else
    (void)prog;
    (void)args;
    (void)out_code;
    (void)out_stdout;
    (void)out_stderr;
    if (err_code != NULL) {
        *err_code = 4; /* Other */
    }
    return false;
#endif
}

/* Coverage: the program counts how often each statement runs, and writes `line, count, file`. */
static const char *faro_cov_out;
static const _Atomic uint64_t *faro_cov_hits;
static const FaroCovSite *faro_cov_sites;
static size_t faro_cov_len;

static void faro_cov_write(void) {
    FILE *f = fopen(faro_cov_out, "w");
    if (f == NULL) {
        fprintf(stderr, "faro: cannot write %s\n", faro_cov_out);
        return;
    }
    for (size_t i = 0u; i < faro_cov_len; i += 1u) {
        const FaroCovSite *s = &faro_cov_sites[i];
        uint64_t n = atomic_load_explicit(&faro_cov_hits[s->id], memory_order_relaxed);
        fprintf(f, "%" PRIu32 "\t%" PRIu64 "\t%s\n", s->line, n, s->file);
    }
    (void)fclose(f);
}

void faro_cov_start(const char *out, const _Atomic uint64_t *hits, const FaroCovSite *sites, size_t len) {
    faro_cov_out = out;
    faro_cov_hits = hits;
    faro_cov_sites = sites;
    faro_cov_len = len;
    (void)atexit(faro_cov_write);
}

/* Profile: each function keeps a frame while it runs, and a timer looks at the frames of the thread
 * that uses the processor, once in a millisecond. A sample is its length and the functions, the
 * innermost first. */
_Thread_local FaroProfFrame *volatile faro_prof_top = NULL;

#if FARO_HOST_POSIX
#define FARO_PROF_CAP ((size_t)1u << 24)
#define FARO_PROF_DEPTH 256u
static const char *faro_prof_out;
static const char *const *faro_prof_names;
static uint32_t *faro_prof_buf;
static atomic_size_t faro_prof_used;
static atomic_size_t faro_prof_lost;

static void faro_prof_tick(int sig) {
    (void)sig;
    uint32_t n = 0u;
    uint32_t ids[FARO_PROF_DEPTH];
    for (const FaroProfFrame *f = faro_prof_top; f != NULL && n < FARO_PROF_DEPTH; f = f->prev) {
        ids[n] = f->id;
        n += 1u;
    }
    size_t at = atomic_fetch_add_explicit(&faro_prof_used, (size_t)n + 1u, memory_order_relaxed);
    if (at >= FARO_PROF_CAP || FARO_PROF_CAP - at < (size_t)n + 1u) {
        if (at < FARO_PROF_CAP) {
            faro_prof_buf[at] = UINT32_MAX;
        }
        (void)atomic_fetch_add_explicit(&faro_prof_lost, 1u, memory_order_relaxed);
        return;
    }
    faro_prof_buf[at] = n;
    for (uint32_t i = 0u; i < n; i += 1u) {
        faro_prof_buf[at + 1u + i] = ids[i];
    }
}

static int faro_prof_cmp(const void *a, const void *b) {
    const uint32_t *x = &faro_prof_buf[*(const size_t *)a];
    const uint32_t *y = &faro_prof_buf[*(const size_t *)b];
    if (x[0] != y[0]) {
        return x[0] < y[0] ? -1 : 1;
    }
    return memcmp(x + 1, y + 1, x[0] * sizeof(uint32_t));
}

/* Writes `outer;inner count` lines, which flame graph tools read. */
static void faro_prof_write(void) {
    struct itimerval off;
    memset(&off, 0, sizeof(off));
    (void)setitimer(ITIMER_PROF, &off, NULL);
    (void)signal(SIGPROF, SIG_IGN);
    size_t used = atomic_load(&faro_prof_used);
    size_t end = used < FARO_PROF_CAP ? used : FARO_PROF_CAP;
    size_t count = 0u;
    for (size_t at = 0u; at < end && faro_prof_buf[at] != UINT32_MAX; at += (size_t)faro_prof_buf[at] + 1u) {
        count += 1u;
    }
    size_t *starts = (size_t *)calloc(count + 1u, sizeof(size_t));
    FILE *f = fopen(faro_prof_out, "w");
    if (f == NULL || starts == NULL) {
        fprintf(stderr, "faro: cannot write %s\n", faro_prof_out);
        if (f != NULL) {
            (void)fclose(f);
        }
        free(starts);
        return;
    }
    size_t next = 0u;
    for (size_t i = 0u; i < count; i += 1u) {
        starts[i] = next;
        next += (size_t)faro_prof_buf[next] + 1u;
    }
    qsort(starts, count, sizeof(size_t), faro_prof_cmp);
    for (size_t i = 0u; i < count;) {
        size_t same = 1u;
        while (i + same < count && faro_prof_cmp(&starts[i], &starts[i + same]) == 0) {
            same += 1u;
        }
        const uint32_t *s = &faro_prof_buf[starts[i]];
        for (uint32_t k = s[0]; k > 0u; k -= 1u) {
            fprintf(f, "%s%s", faro_prof_names[s[k]], k > 1u ? ";" : "");
        }
        fprintf(f, "%s %zu\n", s[0] == 0u ? "(runtime)" : "", same);
        i += same;
    }
    (void)fclose(f);
    free(starts);
    free(faro_prof_buf);
    size_t lost = atomic_load(&faro_prof_lost);
    if (lost > 0u) {
        fprintf(stderr, "faro: the profile is full; the last %zu samples are missing\n", lost);
    }
}

void faro_prof_start(const char *out, const char *const *names) {
    faro_prof_out = out;
    faro_prof_names = names;
    faro_prof_buf = (uint32_t *)calloc(FARO_PROF_CAP, sizeof(uint32_t));
    if (faro_prof_buf == NULL) {
        faro_trap("oom", "no memory for the profile", __FILE__, (uint32_t)__LINE__);
    }
    struct sigaction act;
    memset(&act, 0, sizeof(act));
    act.sa_handler = faro_prof_tick;
    act.sa_flags = SA_RESTART;
    (void)sigemptyset(&act.sa_mask);
    (void)sigaction(SIGPROF, &act, NULL);
    (void)atexit(faro_prof_write);
    struct itimerval every;
    every.it_interval.tv_sec = 0;
    every.it_interval.tv_usec = 1000;
    every.it_value = every.it_interval;
    (void)setitimer(ITIMER_PROF, &every, NULL);
}
#else
void faro_prof_start(const char *out, const char *const *names) {
    (void)out;
    (void)names;
}
#endif

static volatile sig_atomic_t g_faro_should_exit = 0;

static void faro_sig_handler(int sig) {
    (void)sig;
    g_faro_should_exit = 1;
}

void faro_process_install_sigint_handler(void) {
#if FARO_HOST_POSIX
    (void)signal(SIGINT, faro_sig_handler);
    (void)signal(SIGTERM, faro_sig_handler);
#endif
}

bool faro_process_should_exit(void) {
    return g_faro_should_exit != 0;
}

/* ======================================================================== */
/* Clock, Rand (CSPRNG), Net (POSIX TCP)                                    */
/* ======================================================================== */

int64_t faro_clock_now_unix_ms(void) {
#if FARO_HOST_POSIX
    struct timespec ts;
    if (clock_gettime(CLOCK_REALTIME, &ts) != 0) {
        return 0;
    }
    return (int64_t)ts.tv_sec * 1000LL + (int64_t)(ts.tv_nsec / 1000000L);
#else
    return 0;
#endif
}

int64_t faro_clock_monotonic_ns(void) {
#if FARO_HOST_POSIX
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts) != 0) {
        return 0;
    }
    return (int64_t)ts.tv_sec * 1000000000LL + (int64_t)ts.tv_nsec;
#else
    return 0;
#endif
}

void faro_clock_sleep_ms(int64_t ms) {
#if FARO_HOST_POSIX
    if (ms <= 0) {
        return;
    }
    struct timespec req;
    req.tv_sec = (time_t)(ms / 1000LL);
    req.tv_nsec = (long)((ms % 1000LL) * 1000000LL);
    struct timespec rem;
    while (nanosleep(&req, &rem) == -1 && errno == EINTR) {
        req = rem;
    }
#else
    (void)ms;
#endif
}

#if FARO_HOST_POSIX
static bool faro_read_urandom(uint8_t *dst, size_t len) {
    if (len == 0u) {
        return true;
    }
    int fd = open("/dev/urandom", O_RDONLY);
    if (fd < 0) {
        return false;
    }
    size_t got = 0u;
    while (got < len) {
        ssize_t n = read(fd, dst + got, len - got);
        if (n > 0) {
            got += (size_t)n;
        } else if (n < 0 && errno == EINTR) {
            continue;
        } else {
            close(fd);
            return false;
        }
    }
    close(fd);
    return true;
}
#endif

FaroVec faro_rand_bytes(size_t len) {
    FaroElemOps ops = { 1u, NULL, NULL, NULL, NULL, NULL };
    FaroVec v = faro_vec_with_capacity(ops, len);
#if FARO_HOST_POSIX
    if (len > 0u) {
        if (!faro_read_urandom((uint8_t *)v.inner->data, len)) {
            faro_vec_drop(v);
            faro_trap("io", "failed to read /dev/urandom", __FILE__, (uint32_t)__LINE__);
        }
        v.inner->len = len;
    }
    return v;
#else
    (void)len;
    faro_vec_drop(v);
    faro_trap("unsupported", "CSPRNG unavailable on this target", __FILE__, (uint32_t)__LINE__);
#endif
}

uint64_t faro_rand_u64(void) {
#if FARO_HOST_POSIX
    uint8_t buf[8];
    if (!faro_read_urandom(buf, sizeof(buf))) {
        faro_trap("io", "failed to read /dev/urandom", __FILE__, (uint32_t)__LINE__);
    }
    uint64_t val = 0u;
    memcpy(&val, buf, sizeof(val));
    faro_secure_zero(buf, sizeof(buf));
    return val;
#else
    faro_trap("unsupported", "CSPRNG unavailable on this target", __FILE__, (uint32_t)__LINE__);
#endif
}

bool faro_net_tcp_listen(FaroStr host, int32_t port, int32_t *out_fd, int32_t *err_code) {
#if FARO_HOST_POSIX
    if (port < 0 || port > 65535) {
        if (err_code != NULL) {
            *err_code = 3; /* InvalidInput */
        }
        return false;
    }
    char stack_buf[128];
    bool is_heap = false;
    char *chost = faro_str_to_cstr(host, stack_buf, sizeof(stack_buf), &is_heap);
    if (chost == NULL) {
        if (err_code != NULL) {
            *err_code = 3; /* InvalidInput */
        }
        return false;
    }
    struct sockaddr_in addr;
    memset(&addr, 0, sizeof(addr));
    addr.sin_family = AF_INET;
    addr.sin_port = htons((uint16_t)port);
    int pton_rc = inet_pton(AF_INET, chost, &addr.sin_addr);
    if (is_heap) {
        faro_rt_free(chost);
    }
    if (pton_rc != 1) {
        if (err_code != NULL) {
            *err_code = 3; /* InvalidInput */
        }
        return false;
    }

    int fd = socket(AF_INET, SOCK_STREAM, 0);
    if (fd < 0) {
        if (err_code != NULL) {
            *err_code = faro_errno_to_io_err(errno);
        }
        return false;
    }
    int yes = 1;
    (void)setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &yes, (socklen_t)sizeof(yes));

    if (bind(fd, (const struct sockaddr *)&addr, (socklen_t)sizeof(addr)) != 0) {
        int saved_errno = errno;
        close(fd);
        if (err_code != NULL) {
            *err_code = faro_errno_to_io_err(saved_errno);
        }
        return false;
    }
    if (listen(fd, 64) != 0) {
        int saved_errno = errno;
        close(fd);
        if (err_code != NULL) {
            *err_code = faro_errno_to_io_err(saved_errno);
        }
        return false;
    }
    if (out_fd != NULL) {
        *out_fd = (int32_t)fd;
    } else {
        close(fd);
    }
    return true;
#else
    (void)host;
    (void)port;
    (void)out_fd;
    if (err_code != NULL) {
        *err_code = 4; /* Other */
    }
    return false;
#endif
}

int32_t faro_net_tcp_local_port(int32_t fd) {
#if FARO_HOST_POSIX
    if (fd < 0) {
        return -1;
    }
    struct sockaddr_in addr;
    memset(&addr, 0, sizeof(addr));
    socklen_t len = (socklen_t)sizeof(addr);
    if (getsockname((int)fd, (struct sockaddr *)&addr, &len) != 0) {
        return -1;
    }
    if (addr.sin_family != AF_INET) {
        return -1;
    }
    return (int32_t)ntohs(addr.sin_port);
#else
    (void)fd;
    return -1;
#endif
}

bool faro_net_tcp_accept(int32_t listener_fd, int32_t *out_fd, int32_t *err_code) {
#if FARO_HOST_POSIX
    if (listener_fd < 0) {
        if (err_code != NULL) {
            *err_code = 3; /* InvalidInput */
        }
        return false;
    }
    int cfd = -1;
    do {
        cfd = accept((int)listener_fd, NULL, NULL);
    } while (cfd < 0 && errno == EINTR);
    if (cfd < 0) {
        if (err_code != NULL) {
            *err_code = faro_errno_to_io_err(errno);
        }
        return false;
    }
    if (out_fd != NULL) {
        *out_fd = (int32_t)cfd;
    } else {
        close(cfd);
    }
    return true;
#else
    (void)listener_fd;
    (void)out_fd;
    if (err_code != NULL) {
        *err_code = 4; /* Other */
    }
    return false;
#endif
}

bool faro_net_tcp_connect(FaroStr host, int32_t port, int32_t *out_fd, int32_t *err_code) {
#if FARO_HOST_POSIX
    if (port < 0 || port > 65535 || host.len == 0u) {
        if (err_code != NULL) {
            *err_code = 3; /* InvalidInput */
        }
        return false;
    }
    char stack_buf[256];
    bool is_heap = false;
    char *chost = faro_str_to_cstr(host, stack_buf, sizeof(stack_buf), &is_heap);
    if (chost == NULL) {
        if (err_code != NULL) {
            *err_code = 3; /* InvalidInput */
        }
        return false;
    }

    char port_str[16];
    snprintf(port_str, sizeof(port_str), "%d", (int)port);

    struct addrinfo hints;
    memset(&hints, 0, sizeof(hints));
    hints.ai_family = AF_INET;
    hints.ai_socktype = SOCK_STREAM;

    struct addrinfo *res = NULL;
    int gai_rc = getaddrinfo(chost, port_str, &hints, &res);
    if (is_heap) {
        faro_rt_free(chost);
    }
    if (gai_rc != 0 || res == NULL) {
        if (res != NULL) {
            freeaddrinfo(res);
        }
        if (err_code != NULL) {
            *err_code = (gai_rc == EAI_MEMORY) ? 4 : 3;
        }
        return false;
    }

    int fd = -1;
    int last_errno = ECONNREFUSED;
    for (struct addrinfo *rp = res; rp != NULL; rp = rp->ai_next) {
        int cand = socket(rp->ai_family, rp->ai_socktype, rp->ai_protocol);
        if (cand < 0) {
            last_errno = errno;
            continue;
        }
        int rc = 0;
        do {
            rc = connect(cand, rp->ai_addr, rp->ai_addrlen);
        } while (rc < 0 && errno == EINTR);
        if (rc == 0) {
            fd = cand;
            break;
        }
        last_errno = errno;
        close(cand);
    }
    freeaddrinfo(res);

    if (fd < 0) {
        if (err_code != NULL) {
            *err_code = faro_errno_to_io_err(last_errno);
        }
        return false;
    }
    if (out_fd != NULL) {
        *out_fd = (int32_t)fd;
    } else {
        close(fd);
    }
    return true;
#else
    (void)host;
    (void)port;
    (void)out_fd;
    if (err_code != NULL) {
        *err_code = 4; /* Other */
    }
    return false;
#endif
}

bool faro_net_tcp_set_timeout_ms(int32_t fd, int64_t timeout_ms, int32_t *err_code) {
#if FARO_HOST_POSIX
    if (fd < 0 || timeout_ms < 0) {
        if (err_code != NULL) {
            *err_code = 3; /* InvalidInput */
        }
        return false;
    }
    struct timeval tv;
    tv.tv_sec = (time_t)(timeout_ms / 1000LL);
    tv.tv_usec = (suseconds_t)((timeout_ms % 1000LL) * 1000LL);
    if (setsockopt((int)fd, SOL_SOCKET, SO_RCVTIMEO, &tv, (socklen_t)sizeof(tv)) != 0) {
        if (err_code != NULL) {
            *err_code = faro_errno_to_io_err(errno);
        }
        return false;
    }
    if (setsockopt((int)fd, SOL_SOCKET, SO_SNDTIMEO, &tv, (socklen_t)sizeof(tv)) != 0) {
        if (err_code != NULL) {
            *err_code = faro_errno_to_io_err(errno);
        }
        return false;
    }
    return true;
#else
    (void)fd;
    (void)timeout_ms;
    if (err_code != NULL) {
        *err_code = 4; /* Other */
    }
    return false;
#endif
}

bool faro_net_tcp_read(int32_t fd, size_t max_bytes, FaroStr *out_data, int32_t *err_code) {
#if FARO_HOST_POSIX
    if (fd < 0) {
        if (err_code != NULL) {
            *err_code = 3; /* InvalidInput */
        }
        return false;
    }
    if (max_bytes == 0u) {
        if (out_data != NULL) {
            *out_data = faro_str_static("", 0u);
        }
        return true;
    }
    char stack_buf[4096];
    char *buf = stack_buf;
    bool heap_buf = false;
    if (max_bytes > sizeof(stack_buf)) {
        buf = (char *)faro_rt_malloc(max_bytes);
        heap_buf = true;
    }
    ssize_t n = 0;
    do {
        n = read((int)fd, buf, max_bytes);
    } while (n < 0 && errno == EINTR);
    if (n < 0) {
        int saved_errno = errno;
        if (heap_buf) {
            faro_rt_free(buf);
        }
        if (err_code != NULL) {
            *err_code = faro_errno_to_io_err(saved_errno);
        }
        return false;
    }
    if (n == 0) {
        if (heap_buf) {
            faro_rt_free(buf);
        }
        if (out_data != NULL) {
            *out_data = faro_str_static("", 0u);
        }
        return true;
    }
    if (out_data != NULL) {
        *out_data = faro_str_from_bytes(buf, (size_t)n);
    }
    if (heap_buf) {
        faro_rt_free(buf);
    }
    return true;
#else
    (void)fd;
    (void)max_bytes;
    (void)out_data;
    if (err_code != NULL) {
        *err_code = 4; /* Other */
    }
    return false;
#endif
}

bool faro_net_tcp_write(int32_t fd, FaroStr data, int64_t *out_written, int32_t *err_code) {
#if FARO_HOST_POSIX
    if (fd < 0 || (data.len > 0u && data.data == NULL)) {
        if (err_code != NULL) {
            *err_code = 3; /* InvalidInput */
        }
        return false;
    }
    size_t written = 0u;
    while (written < data.len) {
        ssize_t n = write((int)fd, data.data + written, data.len - written);
        if (n > 0) {
            written += (size_t)n;
        } else if (n < 0 && errno == EINTR) {
            continue;
        } else {
            int saved_errno = (n < 0) ? errno : EPIPE;
            if (err_code != NULL) {
                *err_code = faro_errno_to_io_err(saved_errno);
            }
            return false;
        }
    }
    if (out_written != NULL) {
        *out_written = (int64_t)written;
    }
    return true;
#else
    (void)fd;
    (void)data;
    (void)out_written;
    if (err_code != NULL) {
        *err_code = 4; /* Other */
    }
    return false;
#endif
}

void faro_net_tcp_close(int32_t fd) {
#if FARO_HOST_POSIX
    if (fd >= 0) {
        (void)close((int)fd);
    }
#else
    (void)fd;
#endif
}
