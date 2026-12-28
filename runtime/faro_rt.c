#if defined(__APPLE__)
#ifndef _DARWIN_C_SOURCE
#define _DARWIN_C_SOURCE 1
#endif
#elif defined(__linux__)
#ifndef _POSIX_C_SOURCE
#define _POSIX_C_SOURCE 200809L
#endif
/* For MAP_ANON. */
#ifndef _DEFAULT_SOURCE
#define _DEFAULT_SOURCE 1
#endif
#endif

#include "faro_rt.h"

#include <errno.h>
#include <inttypes.h>
#include <limits.h>
#include <math.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#if !defined(__wasm__) && !defined(FARO_BARE) && (defined(__APPLE__) || defined(__FreeBSD__) || defined(__OpenBSD__) || defined(__NetBSD__))
#define FARO_HOST_POSIX 1
#define FARO_REACTOR_KQUEUE 1
#include <arpa/inet.h>
#include <dirent.h>
#include <fcntl.h>
#include <netdb.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <poll.h>
#include <pthread.h>
#include <sched.h>
#include <spawn.h>
#include <sys/mman.h>
#include <sys/resource.h>
#include <sys/event.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/time.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>
#elif !defined(__wasm__) && !defined(FARO_BARE) && defined(__linux__)
#define FARO_HOST_POSIX 1
#define FARO_REACTOR_EPOLL 1
#include <arpa/inet.h>
#include <dirent.h>
#include <fcntl.h>
#include <netdb.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <poll.h>
#include <pthread.h>
#include <sched.h>
#include <spawn.h>
#include <sys/mman.h>
#include <sys/resource.h>
#include <sys/epoll.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/time.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>
#elif defined(_WIN32) && !defined(FARO_BARE)
#define FARO_HOST_POSIX 1
#include "faro_rt_windows.h"
#else
#define FARO_HOST_POSIX 0
#include <time.h>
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
    const char *env = getenv("FARO_MAX_HEAP_BYTES"); /* only digits, so this is right on Windows too */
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
#if defined(FARO_BARE)
    /* An interrupt here must not wait for what it interrupted. */
    unsigned long before = heap_enter();
    if (atomic_load_explicit(&faro_g_rt_init_state, memory_order_relaxed) != 2) {
        faro_rt_init_once_impl();
        atomic_store_explicit(&faro_g_rt_init_state, 2, memory_order_release);
    }
    heap_leave(before);
#else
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

void (*faro_trap_hook)(const char *kind, const char *msg, const char *file, uint32_t offset) = NULL;

FARO_COLD_NORETURN void faro_trap(const char *kind, const char *msg, const char *file, uint32_t offset) {
#if defined(FARO_BARE)
    (void)kind;
    faro_user_panic_handler((FaroPanicInfo){
        .message = { .data = msg, .len = strlen(msg), .is_heap = false },
        .file = { .data = file, .len = strlen(file), .is_heap = false },
        .line = offset,
    });
#else
    if (faro_trap_hook != NULL) {
        faro_trap_hook(kind ? kind : "unknown", msg ? msg : "", file ? file : "<unknown>", offset);
    }
    if (file != NULL && file[0] == '\0') {
        /* A function that the compiler wrote itself. */
        fprintf(stderr, "faro trap [%s]: %s\n", kind ? kind : "unknown", msg ? msg : "");
    } else {
        fprintf(stderr, "faro trap [%s]: %s at %s:%u\n",
                kind ? kind : "unknown",
                msg ? msg : "",
                file ? file : "<unknown>",
                offset);
    }
    fflush(stderr);
    exit(101);
#endif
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

/* A block can own a block that owns a block, a million times over, as in a linked list. Below this
 * depth blocks wait in a list, linked through their counts, for the outermost call to free them. */
#define FARO_DROP_DEPTH 64u
static FARO_THREAD_LOCAL uint32_t faro_t_drops = 0u;
static FARO_THREAD_LOCAL void *faro_t_waiting = NULL;

static void faro_rc_free(void *payload) {
    FaroRcHeader *hdr = faro_rc_hdr_mut(payload);
    size_t total = sizeof(FaroRcHeader) + hdr->alloc_size;
    if (hdr->drop_fn != NULL) {
        if (faro_t_drops == FARO_DROP_DEPTH) {
            hdr->rc = (int64_t)(intptr_t)faro_t_waiting;
            faro_t_waiting = payload;
            return;
        }
        faro_t_drops += 1u;
        hdr->drop_fn(payload);
        while (faro_t_drops == 1u && faro_t_waiting != NULL) {
            void *next = faro_t_waiting;
            faro_t_waiting = (void *)(intptr_t)faro_rc_hdr_mut(next)->rc;
            faro_rc_free(next);
        }
        faro_t_drops -= 1u;
    }
    atomic_fetch_sub_explicit(&faro_g_live_allocs, 1, memory_order_relaxed);
    faro_heap_release(total);
    faro_block_put(hdr, total);
}

/* Whether counts change on several threads, or on several processors. */
#ifdef FARO_BARE_CORES
_Atomic bool faro_g_threads = true;
#else
_Atomic bool faro_g_threads = false;
#endif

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

/* Whether `at` is between the bytes of one character. A byte that only looks like the middle of one, because
 * nothing before it starts one, is data like any other: whoever sends it must not stop the program. */
static bool faro_str_cuts_char(FaroStr s, size_t at) {
    if (at >= s.len || ((uint8_t)s.data[at] & 0xC0u) != 0x80u) {
        return false;
    }
    for (size_t k = 1u; k <= 3u && k <= at; k += 1u) {
        uint8_t b = (uint8_t)s.data[at - k];
        if ((b & 0xC0u) != 0x80u) {
            return (b >= 0xF0u ? 4u : b >= 0xE0u ? 3u : b >= 0xC0u ? 2u : 1u) > k;
        }
    }
    return false;
}

FaroStr faro_str_slice(FaroStr s, size_t start, size_t end, const char *file, uint32_t offset) {
    if (start > end || end > s.len || faro_str_cuts_char(s, start) || faro_str_cuts_char(s, end)) {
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

FaroStr faro_str_from_f32(float val) {
    if (isnan(val)) {
        return faro_str_static("NaN", 3u);
    }
    if (isinf(val)) {
        return val < 0.0f ? faro_str_static("-inf", 4u) : faro_str_static("inf", 3u);
    }
    char buf[64];
    int n = snprintf(buf, sizeof(buf), "%.7g", (double)val);
    /* More digits where these do not give the same number back. */
    for (int p = 8; p <= 9 && n >= 0 && strtof(buf, NULL) != val; p += 1) {
        n = snprintf(buf, sizeof(buf), "%.*g", p, (double)val);
    }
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
    for (int p = 16; p <= 17 && n >= 0 && strtod(buf, NULL) != val; p += 1) {
        n = snprintf(buf, sizeof(buf), "%.*g", p, val);
    }
    if (n < 0) {
        faro_trap("format", "failed to format f64", __FILE__, (uint32_t)__LINE__);
    }
    return faro_str_from_bytes(buf, (size_t)n);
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

/*
 * FaroMap: the entries lie one after the other in the order in which they came, so that a loop over a
 * map is the same on every run. When one is removed, the last one takes its place. `cells` is a hash
 * table with linear probing that says where the entry of a key is: 0 for nothing, or the upper half
 * of the hash and the number of the entry plus one.
 */
struct FaroMapInner {
    FaroElemOps key_ops;
    FaroElemOps val_ops;
    size_t len;
    size_t slots;
    size_t cap;
    uint64_t *cells;
    char *keys;
    char *vals;
    uint8_t zero_dummy;
};

#define FARO_MAP_ENTRY(cell) ((size_t)((cell) & UINT64_C(0xffffffff)) - 1u)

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
    for (size_t i = 0u; i < map->len; i += 1u) {
        faro_elem_drop(&map->key_ops, faro_map_key_slot(map, i));
        faro_elem_drop(&map->val_ops, faro_map_val_slot(map, i));
    }
    faro_rt_free(map->cells);
    faro_rt_free(map->keys);
    faro_rt_free(map->vals);
    map->cells = NULL;
    map->keys = NULL;
    map->vals = NULL;
    map->len = 0u;
    map->slots = 0u;
    map->cap = 0u;
}

static FaroMapInner *faro_map_alloc_inner(FaroElemOps key_ops, FaroElemOps val_ops) {
    FaroMapInner *inner = (FaroMapInner *)faro_rc_alloc(
        sizeof(FaroMapInner), FARO_TAG_MAP, faro_map_inner_drop);
    inner->key_ops = key_ops;
    inner->val_ops = val_ops;
    inner->len = 0u;
    inner->slots = 0u;
    inner->cap = 0u;
    inner->cells = NULL;
    inner->keys = NULL;
    inner->vals = NULL;
    inner->zero_dummy = 0u;
    return inner;
}

/* The part of a hash that a cell keeps, which also says where the search for it begins. */
static inline uint64_t faro_map_hash(const FaroMapInner *map, const void *key) {
    uint64_t h = faro_elem_hash(&map->key_ops, key);
    return (h ^ (h >> 32u)) & UINT64_C(0xffffffff);
}

static void faro_map_grow(FaroMapInner *map) {
    const size_t new_cap = map->cap == 0u ? 8u : faro_rt_mul_size(map->cap, 2u);
    const size_t slots = new_cap / 4u * 3u;
    if (slots >= (size_t)UINT32_MAX) {
        faro_trap("overflow", "map capacity overflow", __FILE__, (uint32_t)__LINE__);
    }
    uint64_t *cells = (uint64_t *)faro_rt_calloc(new_cap, sizeof(uint64_t));
    const size_t mask = new_cap - 1u;
    for (size_t i = 0u; i < map->cap; i += 1u) {
        const uint64_t cell = map->cells[i];
        if (cell != 0u) {
            size_t at = (size_t)(cell >> 32u) & mask;
            while (cells[at] != 0u) {
                at = (at + 1u) & mask;
            }
            cells[at] = cell;
        }
    }
    faro_rt_free(map->cells);
    map->cells = cells;
    if (map->key_ops.elem_size > 0u) {
        map->keys = (char *)faro_rt_realloc(map->keys, faro_rt_mul_size(slots, map->key_ops.elem_size));
    }
    if (map->val_ops.elem_size > 0u) {
        map->vals = (char *)faro_rt_realloc(map->vals, faro_rt_mul_size(slots, map->val_ops.elem_size));
    }
    map->slots = slots;
    map->cap = new_cap;
}

/* The cell of a key, or the empty one where it would go. The map has cells. */
static size_t faro_map_cell(const FaroMapInner *map, const void *key, uint64_t hash) {
    const size_t mask = map->cap - 1u;
    size_t at = (size_t)hash & mask;
    while (map->cells[at] != 0u) {
        if (map->cells[at] >> 32u == hash &&
            faro_elem_eq(&map->key_ops, faro_map_key_slot_const(map, FARO_MAP_ENTRY(map->cells[at])), key)) {
            return at;
        }
        at = (at + 1u) & mask;
    }
    return at;
}

/* The number of the entry of a key, or SIZE_MAX. */
static size_t faro_map_find(FaroMap m, const void *key) {
    if (m.inner == NULL || m.inner->len == 0u) {
        return SIZE_MAX;
    }
    if (m.inner->key_ops.elem_size > 0u && key == NULL) {
        faro_trap("null", "null key pointer in FaroMap", __FILE__, (uint32_t)__LINE__);
    }
    const uint64_t cell = m.inner->cells[faro_map_cell(m.inner, key, faro_map_hash(m.inner, key))];
    return cell == 0u ? SIZE_MAX : FARO_MAP_ENTRY(cell);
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
    FaroMap out = { NULL };
    if (m.inner == NULL) {
        return out;
    }
    const FaroMapInner *src = m.inner;
    FaroMapInner *dst = faro_map_alloc_inner(src->key_ops, src->val_ops);
    out.inner = dst;
    if (src->len == 0u) {
        return out;
    }
    dst->cells = (uint64_t *)faro_rt_malloc(faro_rt_mul_size(src->cap, sizeof(uint64_t)));
    memcpy(dst->cells, src->cells, src->cap * sizeof(uint64_t));
    if (src->key_ops.elem_size > 0u) {
        dst->keys = (char *)faro_rt_malloc(faro_rt_mul_size(src->slots, src->key_ops.elem_size));
    }
    if (src->val_ops.elem_size > 0u) {
        dst->vals = (char *)faro_rt_malloc(faro_rt_mul_size(src->slots, src->val_ops.elem_size));
    }
    dst->cap = src->cap;
    dst->slots = src->slots;
    for (; dst->len < src->len; dst->len += 1u) {
        faro_elem_dup(&dst->key_ops, faro_map_key_slot(dst, dst->len), faro_map_key_slot_const(src, dst->len));
        faro_elem_dup(&dst->val_ops, faro_map_val_slot(dst, dst->len), faro_map_val_slot_const(src, dst->len));
    }
    return out;
}

size_t faro_map_len(FaroMap m) {
    return m.inner != NULL ? m.inner->len : 0u;
}

bool faro_map_contains(FaroMap m, const void *key) {
    return faro_map_find(m, key) != SIZE_MAX;
}

const void *faro_map_get(FaroMap m, const void *key) {
    const size_t at = faro_map_find(m, key);
    return at == SIZE_MAX ? NULL : faro_map_val_slot_const(m.inner, at);
}

const void *faro_map_key_at(FaroMap m, size_t i) {
    if (i >= faro_map_len(m)) {
        faro_trap("bounds", "map entry out of bounds", __FILE__, (uint32_t)__LINE__);
    }
    return faro_map_key_slot_const(m.inner, i);
}

const void *faro_map_val_at(FaroMap m, size_t i) {
    if (i >= faro_map_len(m)) {
        faro_trap("bounds", "map entry out of bounds", __FILE__, (uint32_t)__LINE__);
    }
    return faro_map_val_slot_const(m.inner, i);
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
    if (map->len == map->slots) {
        faro_map_grow(map);
    }
    const uint64_t hash = faro_map_hash(map, key);
    const size_t at = faro_map_cell(map, key, hash);
    if (map->cells[at] == 0u) {
        faro_elem_move(map->key_ops.elem_size, faro_map_key_slot(map, map->len), key);
        faro_elem_move(map->val_ops.elem_size, faro_map_val_slot(map, map->len), val);
        map->len += 1u;
        map->cells[at] = (hash << 32u) | (uint64_t)map->len;
        return true;
    }
    void *old_slot = faro_map_val_slot(map, FARO_MAP_ENTRY(map->cells[at]));
    if (out_old != NULL) {
        faro_elem_move(map->val_ops.elem_size, out_old, old_slot);
    } else {
        faro_elem_drop(&map->val_ops, old_slot);
    }
    faro_elem_drop(&map->key_ops, (void *)key);
    faro_elem_move(map->val_ops.elem_size, old_slot, val);
    return false;
}

bool faro_map_remove(FaroMap *m, const void *key, void *out_val) {
    if (m == NULL) {
        faro_trap("null", "null FaroMap pointer", __FILE__, (uint32_t)__LINE__);
    }
    if (!faro_map_contains(*m, key)) {
        return false;
    }
    FaroMapInner *map = faro_map_ensure_unique(m);
    const size_t mask = map->cap - 1u;
    size_t hole = faro_map_cell(map, key, faro_map_hash(map, key));
    const size_t gone = FARO_MAP_ENTRY(map->cells[hole]);
    const size_t last = map->len - 1u;
    if (gone != last) {
        const void *last_key = faro_map_key_slot_const(map, last);
        const size_t at = faro_map_cell(map, last_key, faro_map_hash(map, last_key));
        map->cells[at] = (map->cells[at] & ~UINT64_C(0xffffffff)) | (uint64_t)(gone + 1u);
    }
    /* The cells after the hole move up, if the search for them passes it. */
    for (size_t i = (hole + 1u) & mask; map->cells[i] != 0u; i = (i + 1u) & mask) {
        const size_t home = (size_t)(map->cells[i] >> 32u) & mask;
        if (((i - home) & mask) >= ((i - hole) & mask)) {
            map->cells[hole] = map->cells[i];
            hole = i;
        }
    }
    map->cells[hole] = 0u;
    /* `key` may be the one in the map, so nothing reads it from here on. */
    faro_elem_drop(&map->key_ops, faro_map_key_slot(map, gone));
    if (out_val != NULL) {
        faro_elem_move(map->val_ops.elem_size, out_val, faro_map_val_slot(map, gone));
    } else {
        faro_elem_drop(&map->val_ops, faro_map_val_slot(map, gone));
    }
    if (gone != last) {
        faro_elem_move(map->key_ops.elem_size, faro_map_key_slot(map, gone), faro_map_key_slot(map, last));
        faro_elem_move(map->val_ops.elem_size, faro_map_val_slot(map, gone), faro_map_val_slot(map, last));
    }
    map->len = last;
    return true;
}

void faro_map_clear(FaroMap *m) {
    if (m == NULL || m->inner == NULL) {
        faro_trap("null", "null FaroMap", __FILE__, (uint32_t)__LINE__);
    }
    /* Copies keep what they have. */
    FaroMap old = *m;
    *m = faro_map_new(old.inner->key_ops, old.inner->val_ops);
    faro_map_drop(old);
}

void faro_map_mark_mt(FaroMap m) {
    if (m.inner == NULL) {
        return;
    }
    faro_rc_mark_mt((void *)m.inner);
    for (size_t i = 0u; i < m.inner->len; i += 1u) {
        if (m.inner->key_ops.mark_mt_elem != NULL) {
            m.inner->key_ops.mark_mt_elem(faro_map_key_slot(m.inner, i));
        }
        if (m.inner->val_ops.mark_mt_elem != NULL) {
            m.inner->val_ops.mark_mt_elem(faro_map_val_slot(m.inner, i));
        }
    }
}

/* Structured concurrency */
#if FARO_HOST_POSIX

/*
 * Tasks that wait together on one thread. Each has a stack of its own. Where one has to wait for a
 * socket, a time, a channel or a lock, the next one goes on; between such places nothing else runs on
 * the thread. A thread has a loop from its first task to the end of the scope of its last one.
 */
#if defined(__aarch64__) || defined(__x86_64__) || defined(_WIN32)
#define FARO_FIBERS 1
#else
#define FARO_FIBERS 0
#endif

#if defined(__has_feature)
#if __has_feature(address_sanitizer)
#define FARO_ASAN 1
#endif
#if __has_feature(thread_sanitizer)
#define FARO_TSAN 1
#endif
#endif
#if defined(__SANITIZE_ADDRESS__)
#define FARO_ASAN 1
#endif
#if defined(__SANITIZE_THREAD__)
#define FARO_TSAN 1
#endif
#if defined(FARO_ASAN)
void __sanitizer_start_switch_fiber(void **save, const void *bottom, size_t size);
void __sanitizer_finish_switch_fiber(void *save, const void **bottom_old, size_t *size_old);
void __asan_unpoison_memory_region(const volatile void *addr, size_t size);
#endif
#if defined(FARO_TSAN)
void *__tsan_get_current_fiber(void);
void *__tsan_create_fiber(unsigned flags);
void __tsan_destroy_fiber(void *fiber);
void __tsan_switch_to_fiber(void *fiber, unsigned flags);
#endif

/* Only the pages that a task touches use memory. */
#define FARO_FIBER_STACK ((size_t)1024u * 1024u)
#define FARO_FIBER_SPARE 64u
#define FARO_NO_TIMER SIZE_MAX

typedef enum FaroWake { FARO_WAKE_READY, FARO_WAKE_LATE, FARO_WAKE_CLOSED } FaroWake;

typedef struct FaroFiber {
    void *sp;
    /* The mapping with the guard page at its start; NULL for the stack of the thread. */
    char *map;
    struct FaroFiber *next;
    /* All tasks of the thread that have not ended. */
    struct FaroFiber *live_next;
    struct FaroFiber **live_at;
    FaroTaskScope *scope;
    FaroTaskFn fn;
    void *env;
    FaroProfFrame *prof;
    /* The channel that it waits for. */
    struct FaroWaiter **queue;
    pthread_mutex_t *queue_mu;
    int fd;
    bool is_write;
#if defined(_WIN32)
    /* Whether faro_socks counts it. */
    bool is_known;
#endif
    FaroWake wake;
    unsigned yields;
    int64_t until;
    size_t timer;
#if defined(FARO_ASAN)
    void *fake;
    const void *bottom;
    size_t size;
#endif
#if defined(FARO_TSAN)
    void *tsan;
#endif
} FaroFiber;

typedef struct FaroLoop {
    FaroFiber main;
    FaroFiber *cur;
    FaroFiber *ready;
    FaroFiber *ready_last;
    FaroFiber *dead;
    FaroFiber *spare;
    size_t spare_len;
    size_t live;
    FaroFiber *live_first;
    /* How often a task ended or began to wait, not counting looks at what another thread does. */
    uint64_t steps;
    /* A heap with the earliest first. */
    FaroFiber **timers;
    size_t timer_len;
    size_t timer_cap;
    /* For each descriptor, the tasks that wait for it. */
    FaroFiber **waits;
    size_t waits_len;
#if defined(_WIN32)
    HANDLE poller;
    HANDLE devices[FARO_AFD_DEVICES];
    /* What this thread asked the driver, for each descriptor. */
    FaroAfdWait **asks;
    /* Waits that the port has not given back, and others for later. */
    size_t afd_out;
    FaroAfdWait *afd_free;
    /* A window that wants to hear about it when a task can go on. */
    HWND window;
    UINT message;
    struct pollfd *polls;
    size_t polls_cap;
    /* Whether the thread became a fiber for this. */
    bool is_fiber;
    struct FaroLoop *next_bell;
#else
    int poller;
    int wake_in;
    int wake_out;
#endif
    unsigned turns;
    /* Calls to the network since something else ran. */
    unsigned busy;
    /* Tasks that other threads made ready; a pipe or a message to the port ends the waiting then. */
    pthread_mutex_t mu;
    FaroFiber *inbox;
    bool has_bell;
} FaroLoop;

/* A task in the queue of a channel. It is on the stack of the task. */
typedef struct FaroWaiter {
    FaroLoop *loop;
    FaroFiber *fiber;
    struct FaroWaiter *next;
} FaroWaiter;

static FARO_THREAD_LOCAL FaroLoop *faro_loop = NULL;

/*
 * Saves what a called function has to keep, and the stack, in *from; goes on with `to`.
 * A new task starts with a stack that "returns" into faro_fiber_main.
 */
#if defined(_WIN32)
/* The fibers of Windows, whose stacks grow and end as those of threads do. */
#define faro_ctx_swap(FROM, TO) SwitchToFiber(TO)
#elif FARO_FIBERS
void faro_ctx_swap(void **from, void *to);
#if defined(__APPLE__)
#define FARO_ASM_NAME "_faro_ctx_swap"
#define FARO_ASM_END ""
#else
#define FARO_ASM_NAME "faro_ctx_swap"
#define FARO_ASM_END ".type faro_ctx_swap, %function\n.size faro_ctx_swap, .-faro_ctx_swap\n"
#endif
#if defined(__aarch64__)
#define FARO_CTX_WORDS 20u
#define FARO_CTX_ENTRY 11u
__asm__(
    ".text\n.globl " FARO_ASM_NAME "\n.p2align 2\n" FARO_ASM_NAME ":\n"
    "    sub sp, sp, #160\n"
    "    stp x19, x20, [sp]\n    stp x21, x22, [sp, #16]\n    stp x23, x24, [sp, #32]\n"
    "    stp x25, x26, [sp, #48]\n    stp x27, x28, [sp, #64]\n    stp x29, x30, [sp, #80]\n"
    "    stp d8, d9, [sp, #96]\n    stp d10, d11, [sp, #112]\n    stp d12, d13, [sp, #128]\n"
    "    stp d14, d15, [sp, #144]\n"
    "    mov x9, sp\n    str x9, [x0]\n    mov sp, x1\n"
    "    ldp x19, x20, [sp]\n    ldp x21, x22, [sp, #16]\n    ldp x23, x24, [sp, #32]\n"
    "    ldp x25, x26, [sp, #48]\n    ldp x27, x28, [sp, #64]\n    ldp x29, x30, [sp, #80]\n"
    "    ldp d8, d9, [sp, #96]\n    ldp d10, d11, [sp, #112]\n    ldp d12, d13, [sp, #128]\n"
    "    ldp d14, d15, [sp, #144]\n"
    "    add sp, sp, #160\n    ret\n" FARO_ASM_END);
#else
/* Six registers, the address to return to, and a word so that the stack is aligned as after a call. */
#define FARO_CTX_WORDS 8u
#define FARO_CTX_ENTRY 6u
__asm__(
    ".text\n.globl " FARO_ASM_NAME "\n.p2align 4\n" FARO_ASM_NAME ":\n"
    "    pushq %rbp\n    pushq %rbx\n    pushq %r12\n    pushq %r13\n    pushq %r14\n    pushq %r15\n"
    "    movq %rsp, (%rdi)\n    movq %rsi, %rsp\n"
    "    popq %r15\n    popq %r14\n    popq %r13\n    popq %r12\n    popq %rbx\n    popq %rbp\n"
    "    ret\n" FARO_ASM_END);
#endif
#endif

static int64_t faro_now_ns(void) {
    struct timespec ts;
    (void)clock_gettime(CLOCK_MONOTONIC, &ts);
    return (int64_t)ts.tv_sec * 1000000000LL + (int64_t)ts.tv_nsec;
}

static void faro_loop_ready(FaroLoop *l, FaroFiber *f) {
    f->next = NULL;
    if (l->ready == NULL) {
        l->ready = f;
    } else {
        l->ready_last->next = f;
    }
    l->ready_last = f;
}

static void faro_timer_put(FaroLoop *l, size_t at, FaroFiber *f) {
    l->timers[at] = f;
    f->timer = at;
}

/* Moves `f` from the free place `at` to where it belongs. */
static void faro_timer_fix(FaroLoop *l, size_t at, FaroFiber *f) {
    while (at > 0u && l->timers[(at - 1u) / 2u]->until > f->until) {
        faro_timer_put(l, at, l->timers[(at - 1u) / 2u]);
        at = (at - 1u) / 2u;
    }
    for (;;) {
        size_t kid = at * 2u + 1u;
        if (kid + 1u < l->timer_len && l->timers[kid + 1u]->until < l->timers[kid]->until) {
            kid += 1u;
        }
        if (kid >= l->timer_len || l->timers[kid]->until >= f->until) {
            break;
        }
        faro_timer_put(l, at, l->timers[kid]);
        at = kid;
    }
    faro_timer_put(l, at, f);
}

static void faro_timer_add(FaroLoop *l, FaroFiber *f, int64_t ns) {
    if (l->timer_len == l->timer_cap) {
        l->timer_cap = l->timer_cap == 0u ? 16u : l->timer_cap * 2u;
        l->timers = (FaroFiber **)faro_rt_realloc(l->timers, faro_rt_mul_size(l->timer_cap, sizeof(FaroFiber *)));
    }
    int64_t now = faro_now_ns();
    f->until = ns > INT64_MAX - now ? INT64_MAX : now + ns;
    l->timer_len += 1u;
    /* The free place must not be read before `f` is there. */
    l->timers[l->timer_len - 1u] = f;
    faro_timer_fix(l, l->timer_len - 1u, f);
}

static void faro_timer_drop(FaroLoop *l, FaroFiber *f) {
    if (f->timer == FARO_NO_TIMER) {
        return;
    }
    size_t at = f->timer;
    f->timer = FARO_NO_TIMER;
    l->timer_len -= 1u;
    FaroFiber *last = l->timers[l->timer_len];
    if (last != f) {
        faro_timer_fix(l, at, last);
    }
}

#if defined(_WIN32)
/* All loops that can be woken. */
static pthread_mutex_t faro_bells_mu = PTHREAD_MUTEX_INITIALIZER;
static FaroLoop *faro_bells;

/* The driver has one wait for each socket, so threads that wait for the same one share it: how many
 * tasks of all threads wait, and for what (1 to read, 2 to write). Lives as long as the program. */
typedef struct {
    uint32_t len;
    uint32_t want;
} FaroSock;

static pthread_mutex_t faro_socks_mu = PTHREAD_MUTEX_INITIALIZER;
static FaroSock *faro_socks;
static size_t faro_socks_cap;

/* With faro_socks_mu locked. Numbers of sockets are multiples of 4. */
static FaroSock *faro_sock(int fd) {
    size_t at = (size_t)fd / 4u;
    if (at >= faro_socks_cap) {
        size_t cap = (at + 1u) * 2u;
        FaroSock *more = (FaroSock *)realloc(faro_socks, cap * sizeof(FaroSock));
        if (more == NULL) {
            faro_trap("oom", "out of memory", __FILE__, (uint32_t)__LINE__);
        }
        memset(more + faro_socks_cap, 0, (cap - faro_socks_cap) * sizeof(FaroSock));
        faro_socks = more;
        faro_socks_cap = cap;
    }
    return &faro_socks[at];
}
#endif

#if defined(_WIN32)
static void faro_loop_open_poller(FaroLoop *l) {
    if (l->poller != NULL) {
        return;
    }
    l->poller = CreateIoCompletionPort(INVALID_HANDLE_VALUE, NULL, 0, 1);
    if (l->poller == NULL) {
        faro_trap("io", "cannot wait for events", __FILE__, (uint32_t)__LINE__);
    }
}
#else
static void faro_loop_open_poller(FaroLoop *l) {
    if (l->poller >= 0) {
        return;
    }
#if defined(FARO_REACTOR_KQUEUE)
    l->poller = kqueue();
#else
    l->poller = epoll_create1(EPOLL_CLOEXEC);
#endif
    if (l->poller < 0) {
        faro_trap("io", "cannot wait for events", __FILE__, (uint32_t)__LINE__);
    }
#if defined(FARO_REACTOR_KQUEUE)
    (void)fcntl(l->poller, F_SETFD, FD_CLOEXEC);
#endif
}
#endif

/* From here on other threads can end the waiting of this one. */
static void faro_loop_open_pipe(FaroLoop *l) {
    if (l->has_bell) {
        return;
    }
    faro_loop_open_poller(l);
#if defined(_WIN32)
    pthread_mutex_lock(&faro_bells_mu);
    l->next_bell = faro_bells;
    faro_bells = l;
    pthread_mutex_unlock(&faro_bells_mu);
#else
    int fds[2] = { -1, -1 };
    bool is_ok = pipe(fds) == 0;
    for (int i = 0; is_ok && i < 2; i += 1) {
        is_ok = fcntl(fds[i], F_SETFD, FD_CLOEXEC) == 0 && fcntl(fds[i], F_SETFL, O_NONBLOCK) == 0;
    }
#if defined(FARO_REACTOR_KQUEUE)
    struct kevent ev;
    EV_SET(&ev, (uintptr_t)fds[0], EVFILT_READ, EV_ADD, 0, 0, NULL);
    is_ok = is_ok && kevent(l->poller, &ev, 1, NULL, 0, NULL) == 0;
#else
    struct epoll_event ev;
    memset(&ev, 0, sizeof(ev));
    ev.events = EPOLLIN;
    ev.data.fd = fds[0];
    is_ok = is_ok && epoll_ctl(l->poller, EPOLL_CTL_ADD, fds[0], &ev) == 0;
#endif
    if (!is_ok) {
        faro_trap("io", "cannot wait for other threads", __FILE__, (uint32_t)__LINE__);
    }
    l->wake_in = fds[0];
    l->wake_out = fds[1];
#endif
    l->has_bell = true;
}

static void faro_loop_take_inbox(FaroLoop *l) {
    if (!l->has_bell) {
        return;
    }
    pthread_mutex_lock(&l->mu);
    FaroFiber *f = l->inbox;
    l->inbox = NULL;
    pthread_mutex_unlock(&l->mu);
    FaroFiber *in_order = NULL;
    while (f != NULL) {
        FaroFiber *next = f->next;
        f->next = in_order;
        in_order = f;
        f = next;
    }
    while (in_order != NULL) {
        f = in_order;
        in_order = f->next;
        faro_loop_ready(l, f);
    }
}

#if defined(_WIN32)
/* Ends the waiting of the loop of another thread. With `fd`, it looks at this socket too. */
static void faro_loop_ring_about(FaroLoop *l, int fd) {
    if (!PostQueuedCompletionStatus(l->poller, 0, (ULONG_PTR)(fd + 1), NULL)) {
        faro_trap("io", "cannot wake another thread", __FILE__, (uint32_t)__LINE__);
    }
    if (l->window != NULL) {
        (void)PostMessageW(l->window, l->message, 0, 0);
    }
}

static void faro_loop_ring(FaroLoop *l) {
    faro_loop_ring_about(l, -1);
}

/* The threads that wait for `fd` look at it again, except this one. */
static void faro_loop_tell(const FaroLoop *self, int fd) {
    pthread_mutex_lock(&faro_bells_mu);
    for (FaroLoop *l = faro_bells; l != NULL; l = l->next_bell) {
        if (l != self) {
            faro_loop_ring_about(l, fd);
        }
    }
    pthread_mutex_unlock(&faro_bells_mu);
}

/* `f` waits for its socket no more. */
static void faro_loop_disarm(FaroLoop *l, FaroFiber *f) {
    if (!f->is_known) {
        return;
    }
    f->is_known = false;
    pthread_mutex_lock(&faro_socks_mu);
    FaroSock *s = faro_sock(f->fd);
    s->len -= 1u;
    if (s->len == 0u) {
        s->want = 0u;
        if (l->asks[f->fd] != NULL) {
            faro_afd_cancel(l->asks[f->fd]);
            l->asks[f->fd] = NULL;
        }
    }
    pthread_mutex_unlock(&faro_socks_mu);
}

/* Asks the driver for all that somebody waits for at `fd`, in the place of whoever asked before.
 * shortcut: the others hear of it only when this thread looks; ask with a socket from WSADuplicateSocket if that is too slow. */
static bool faro_loop_arm(FaroLoop *l, int fd) {
    faro_loop_open_pipe(l);
    HANDLE *device = &l->devices[(unsigned)fd / 4u % FARO_AFD_DEVICES];
    if (*device == NULL) {
        *device = faro_afd_open(l->poller);
        if (*device == NULL) {
            faro_trap("io", "cannot wait for the network", __FILE__, (uint32_t)__LINE__);
        }
    }
    FaroAfdWait *w = l->afd_free;
    if (w != NULL) {
        l->afd_free = w->next;
    } else {
        w = (FaroAfdWait *)faro_rt_malloc(sizeof(FaroAfdWait));
    }
    memset(w, 0, sizeof(*w));
    w->device = *device;
    w->fd = fd;
    pthread_mutex_lock(&faro_socks_mu);
    FaroSock *s = faro_sock(fd);
    for (FaroFiber *f = l->waits[fd]; f != NULL; f = f->next) {
        s->want |= f->is_write ? 2u : 1u;
        s->len += f->is_known ? 0u : 1u;
        f->is_known = true;
    }
    bool is_ok = faro_afd_wait(w, fd, ((s->want & 1u) != 0u ? FARO_AFD_READ : 0u) | ((s->want & 2u) != 0u ? FARO_AFD_WRITE : 0u));
    if (is_ok) {
        if (l->asks[fd] != NULL) {
            l->asks[fd]->fd = -1;
        }
        l->asks[fd] = w;
        l->afd_out += 1u;
    }
    pthread_mutex_unlock(&faro_socks_mu);
    if (!is_ok) {
        w->next = l->afd_free;
        l->afd_free = w;
        for (FaroFiber *f = l->waits[fd]; f != NULL; f = f->next) {
            faro_loop_disarm(l, f);
        }
    }
    return is_ok;
}
#else
static void faro_loop_empty_pipe(FaroLoop *l) {
    char buf[64];
    while (read(l->wake_in, buf, sizeof(buf)) > 0) {
    }
}

/* Ends the waiting of the loop of another thread. A full pipe does so too. */
static void faro_loop_ring(FaroLoop *l) {
    if (write(l->wake_out, "", 1u) < 0 && errno != EAGAIN) {
        faro_trap("io", "cannot wake another thread", __FILE__, (uint32_t)__LINE__);
    }
}

static void faro_loop_disarm(FaroLoop *l, FaroFiber *f) {
    (void)l;
    (void)f;
}

/* Lets the kernel tell once when a task can go on. False if it cannot watch this descriptor. */
static bool faro_loop_arm(FaroLoop *l, int fd) {
    faro_loop_open_poller(l);
    bool is_read = false;
    bool is_write = false;
    for (const FaroFiber *f = l->waits[fd]; f != NULL; f = f->next) {
        is_read = is_read || !f->is_write;
        is_write = is_write || f->is_write;
    }
#if defined(FARO_REACTOR_KQUEUE)
    struct kevent evs[2];
    int n = 0;
    if (is_read) {
        EV_SET(&evs[n], (uintptr_t)fd, EVFILT_READ, EV_ADD | EV_ONESHOT, 0, 0, NULL);
        n += 1;
    }
    if (is_write) {
        EV_SET(&evs[n], (uintptr_t)fd, EVFILT_WRITE, EV_ADD | EV_ONESHOT, 0, 0, NULL);
        n += 1;
    }
    return kevent(l->poller, evs, n, NULL, 0, NULL) == 0;
#else
    struct epoll_event ev;
    memset(&ev, 0, sizeof(ev));
    ev.events = EPOLLONESHOT | (is_read ? (uint32_t)EPOLLIN : 0u) | (is_write ? (uint32_t)EPOLLOUT : 0u);
    ev.data.fd = fd;
    return epoll_ctl(l->poller, EPOLL_CTL_MOD, fd, &ev) == 0 ||
        (errno == ENOENT && epoll_ctl(l->poller, EPOLL_CTL_ADD, fd, &ev) == 0);
#endif
}
#endif

/* Takes the tasks that wait for `fd` to read, to write or both, and makes them ready. */
static void faro_loop_wake(FaroLoop *l, int fd, bool is_read, bool is_write, FaroWake why) {
    if (fd < 0 || (size_t)fd >= l->waits_len) {
        return;
    }
    FaroFiber **at = &l->waits[fd];
    while (*at != NULL) {
        FaroFiber *f = *at;
        if (f->is_write ? is_write : is_read) {
            *at = f->next;
            f->wake = why;
            faro_loop_disarm(l, f);
            faro_timer_drop(l, f);
            faro_loop_ready(l, f);
        } else {
            at = &f->next;
        }
    }
}

#if defined(_WIN32)
/* Wakes those who can go on; for the others it asks again. */
static void faro_loop_serve(FaroLoop *l, int fd, bool is_read, bool is_write) {
    faro_loop_wake(l, fd, is_read, is_write, FARO_WAKE_READY);
    if (l->waits[fd] != NULL && !faro_loop_arm(l, fd)) {
        faro_loop_wake(l, fd, true, true, FARO_WAKE_READY);
    }
}

/* Goes on with those whose socket is ready, without the driver. */
static void faro_loop_look(FaroLoop *l, int fd) {
    WSAPOLLFD p = { (SOCKET)fd, POLLRDNORM | POLLWRNORM, 0 };
    (void)WSAPoll(&p, 1u, 0);
    bool is_over = (p.revents & (POLLERR | POLLHUP | POLLNVAL)) != 0;
    /* Nobody tells of a socket that another thread shut down. */
    faro_loop_serve(l, fd, is_over || (p.revents & POLLRDNORM) != 0 || faro_win_is_deaf(fd), is_over || (p.revents & POLLWRNORM) != 0);
}

/* An answer of the driver, or a message of another thread. */
static void faro_loop_answer(FaroLoop *l, const OVERLAPPED_ENTRY *e) {
    FaroAfdWait *w = (FaroAfdWait *)(void *)e->lpOverlapped;
    if (w == NULL) {
        int fd = (int)e->lpCompletionKey - 1;
        if (fd >= 0 && (size_t)fd < l->waits_len && l->waits[fd] != NULL) {
            faro_loop_look(l, fd);
        }
        return;
    }
    int fd = w->fd;
    ULONG events = w->io.u.status != 0 ? FARO_AFD_READ | FARO_AFD_WRITE : w->info.count > 0u ? w->info.events : 0u;
    l->afd_out -= 1u;
    w->next = l->afd_free;
    l->afd_free = w;
    if (fd < 0) {
        return;
    }
    l->asks[fd] = NULL;
    if (events == 0u) {
        /* Another thread asks now, for this one too. */
        return;
    }
    bool is_read = (events & FARO_AFD_READ) != 0u;
    bool is_write = (events & FARO_AFD_WRITE) != 0u;
    uint32_t here = 0u;
    for (const FaroFiber *f = l->waits[fd]; f != NULL; f = f->next) {
        here += 1u;
    }
    pthread_mutex_lock(&faro_socks_mu);
    FaroSock *s = faro_sock(fd);
    s->want &= ~((is_read ? 1u : 0u) | (is_write ? 2u : 0u));
    bool has_others = s->len > here;
    pthread_mutex_unlock(&faro_socks_mu);
    faro_loop_serve(l, fd, is_read, is_write);
    if (has_others) {
        faro_loop_tell(l, fd);
    }
}

/* The kernel writes into every wait until the port has given it back. */
static void faro_loop_close_port(FaroLoop *l) {
    if (l->poller == NULL) {
        return;
    }
    /* What is left was asked for tasks of other threads. */
    for (size_t i = 0u; l->afd_out > 0u && i < l->waits_len; i += 1u) {
        if (l->asks[i] != NULL) {
            faro_afd_cancel(l->asks[i]);
            faro_loop_tell(l, (int)i);
        }
    }
    while (l->afd_out > 0u) {
        OVERLAPPED_ENTRY e;
        ULONG n = 0;
        if (GetQueuedCompletionStatusEx(l->poller, &e, 1, &n, INFINITE, FALSE) && n == 1) {
            faro_loop_answer(l, &e);
        }
    }
    for (size_t i = 0u; i < FARO_AFD_DEVICES; i += 1u) {
        if (l->devices[i] != NULL) {
            (void)CloseHandle(l->devices[i]);
        }
    }
    (void)CloseHandle(l->poller);
    while (l->afd_free != NULL) {
        FaroAfdWait *w = l->afd_free;
        l->afd_free = w->next;
        faro_rt_free(w);
    }
}
#endif

static void faro_loop_poll(FaroLoop *l, int64_t max_ns) {
    int64_t wait = -1;
    faro_loop_take_inbox(l);
#if defined(_WIN32)
    /* WSAAsyncSelect of faro_loop_watch asks the driver too, which ended what this thread asked. */
    for (size_t i = 0u; l->window != NULL && i < l->waits_len; i += 1u) {
        if (l->waits[i] != NULL) {
            faro_loop_look(l, (int)i);
        }
    }
#endif
    if (l->ready != NULL) {
        wait = 0;
    } else if (l->timer_len > 0u) {
        wait = l->timers[0]->until - faro_now_ns();
        wait = wait < 0 ? 0 : wait;
    }
    if (max_ns >= 0 && (wait < 0 || wait > max_ns)) {
        wait = max_ns;
    }
#if defined(FARO_REACTOR_KQUEUE)
    struct kevent evs[64];
    struct timespec ts;
    ts.tv_sec = (time_t)(wait / 1000000000LL);
    ts.tv_nsec = (long)(wait % 1000000000LL);
    if (l->poller < 0) {
        if (wait > 0) {
            (void)nanosleep(&ts, NULL);
        }
    } else {
        int n = kevent(l->poller, NULL, 0, evs, 64, wait < 0 ? NULL : &ts);
        for (int i = 0; i < n; i += 1) {
            if ((int)evs[i].ident == l->wake_in) {
                faro_loop_empty_pipe(l);
                continue;
            }
            faro_loop_wake(l, (int)evs[i].ident, evs[i].filter == EVFILT_READ, evs[i].filter == EVFILT_WRITE, FARO_WAKE_READY);
        }
    }
#elif defined(_WIN32)
    int64_t ms = wait <= 0 ? wait : (wait + 999999) / 1000000;
    DWORD most = ms < 0 ? INFINITE : ms > INT_MAX ? (DWORD)INT_MAX : (DWORD)ms;
    if (l->poller == NULL) {
        if (ms > 0) {
            Sleep(most);
        }
    } else {
        OVERLAPPED_ENTRY es[64];
        ULONG n = 0;
        if (GetQueuedCompletionStatusEx(l->poller, es, 64, &n, most, FALSE)) {
            for (ULONG i = 0; i < n; i += 1) {
                faro_loop_answer(l, &es[i]);
            }
        }
    }
#else
    if (l->poller < 0) {
        if (wait > 0) {
            struct timespec ts;
            ts.tv_sec = (time_t)(wait / 1000000000LL);
            ts.tv_nsec = (long)(wait % 1000000000LL);
            (void)nanosleep(&ts, NULL);
        }
    } else {
        struct epoll_event evs[64];
        int64_t ms = wait <= 0 ? wait : (wait + 999999) / 1000000;
        int n = epoll_wait(l->poller, evs, 64, ms > INT_MAX ? INT_MAX : (int)ms);
        for (int i = 0; i < n; i += 1) {
            int fd = evs[i].data.fd;
            if (fd == l->wake_in) {
                faro_loop_empty_pipe(l);
                continue;
            }
            bool is_bad = (evs[i].events & (uint32_t)(EPOLLERR | EPOLLHUP)) != 0u;
            faro_loop_wake(l, fd, is_bad || (evs[i].events & (uint32_t)EPOLLIN) != 0u, is_bad || (evs[i].events & (uint32_t)EPOLLOUT) != 0u, FARO_WAKE_READY);
            /* One registration serves readers and writers, and it is used up now. */
            if (l->waits[fd] != NULL && !faro_loop_arm(l, fd)) {
                faro_loop_wake(l, fd, true, true, FARO_WAKE_READY);
            }
        }
    }
#endif
    faro_loop_take_inbox(l);
    while (l->timer_len > 0u && l->timers[0]->until <= faro_now_ns()) {
        FaroFiber *f = l->timers[0];
        faro_timer_drop(l, f);
        if (f->fd >= 0) {
            FaroFiber **at = &l->waits[f->fd];
            while (*at != f) {
                at = &(*at)->next;
            }
            *at = f->next;
            faro_loop_disarm(l, f);
        }
        f->wake = FARO_WAKE_LATE;
        faro_loop_ready(l, f);
    }
}

static void faro_fiber_free(FaroFiber *f) {
#if defined(_WIN32)
    DeleteFiber(f->sp);
#else
    (void)munmap(f->map, FARO_FIBER_STACK);
#endif
    faro_rt_free(f);
}

/* Runs on the stack that goes on after a switch. */
static void faro_loop_arrive(FaroLoop *l, FaroFiber *self) {
#if defined(FARO_ASAN)
    __sanitizer_finish_switch_fiber(self->fake, NULL, NULL);
#endif
    faro_prof_top = self->prof;
    FaroFiber *f = l->dead;
    if (f == NULL) {
        return;
    }
    l->dead = NULL;
#if defined(FARO_TSAN)
    __tsan_destroy_fiber(f->tsan);
#endif
    if (l->spare_len < FARO_FIBER_SPARE) {
        f->next = l->spare;
        l->spare = f;
        l->spare_len += 1u;
    } else {
        faro_fiber_free(f);
    }
}

static void faro_loop_go(FaroLoop *l, FaroFiber *to) {
    FaroFiber *from = l->cur;
    if (to == from) {
        return;
    }
    from->prof = faro_prof_top;
    l->cur = to;
#if FARO_FIBERS
#if defined(FARO_ASAN)
    __sanitizer_start_switch_fiber(l->dead == from ? NULL : &from->fake, to->bottom, to->size);
#endif
#if defined(FARO_TSAN)
    __tsan_switch_to_fiber(to->tsan, 0u);
#endif
    faro_ctx_swap(&from->sp, to->sp);
#endif
    faro_loop_arrive(l, from);
}

/* Something else runs until somebody makes this task ready. */
static void faro_loop_park(FaroLoop *l) {
    l->busy = 0u;
    for (;;) {
        l->turns += 1u;
        /* Tasks that are always ready must not keep the others from their events. */
        if (l->ready == NULL || l->turns % 64u == 0u) {
            faro_loop_poll(l, -1);
        }
        if (l->ready != NULL) {
            FaroFiber *to = l->ready;
            l->ready = to->next;
            faro_loop_go(l, to);
            return;
        }
    }
}

struct FaroTaskScope {
    pthread_mutex_t mu;
    pthread_t owner;
    /* The scope of the task that made this one. */
    struct FaroTaskScope *outer;
    /* Whether its tasks may not wait any more. */
    bool is_over;
    /* Tasks on the thread that made the scope, and who waits for them. */
    size_t live;
    FaroFiber *waiter;
    struct FaroParallelArg **threads;
    size_t thread_head;
    size_t thread_len;
    size_t thread_cap;
    _Atomic bool cancelled;
};

static bool faro_fiber_is_over(const FaroFiber *f) {
    const FaroTaskScope *s = f->scope;
    while (s != NULL && !s->is_over) {
        s = s->outer;
    }
    return s != NULL;
}

static void faro_loop_sleep(FaroLoop *l, int64_t ns) {
    l->cur->fd = -1;
    /* A loop that does not know that it is over must not keep the processor busy. */
    faro_timer_add(l, l->cur, faro_fiber_is_over(l->cur) && ns > 1000000 ? 1000000 : ns);
    faro_loop_park(l);
}

/* Waits until `fd` can be used, at most `ms` milliseconds if that is not negative. */
static FaroWake faro_loop_wait(FaroLoop *l, int fd, bool is_write, int64_t ms) {
    FaroFiber *f = l->cur;
    l->steps += 1u;
    if (faro_fiber_is_over(f)) {
        faro_loop_sleep(l, 1000000);
        return FARO_WAKE_CLOSED;
    }
    if ((size_t)fd >= l->waits_len) {
        size_t len = l->waits_len == 0u ? 64u : l->waits_len;
        while (len <= (size_t)fd) {
            len *= 2u;
        }
        l->waits = (FaroFiber **)faro_rt_realloc(l->waits, faro_rt_mul_size(len, sizeof(FaroFiber *)));
        memset(l->waits + l->waits_len, 0, (len - l->waits_len) * sizeof(FaroFiber *));
#if defined(_WIN32)
        l->asks = (FaroAfdWait **)faro_rt_realloc(l->asks, faro_rt_mul_size(len, sizeof(FaroAfdWait *)));
        memset(l->asks + l->waits_len, 0, (len - l->waits_len) * sizeof(FaroAfdWait *));
#endif
        l->waits_len = len;
    }
    f->fd = fd;
    f->is_write = is_write;
    f->wake = FARO_WAKE_READY;
    f->next = l->waits[fd];
    l->waits[fd] = f;
    if (!faro_loop_arm(l, fd)) {
        l->waits[fd] = f->next;
        return FARO_WAKE_READY;
    }
    if (ms >= 0) {
        faro_timer_add(l, f, ms > INT64_MAX / 1000000 ? INT64_MAX : ms * 1000000);
    }
    faro_loop_park(l);
    return f->wake;
}

/* For waiting on what another thread or task does, such as leaving a lock. */
void faro_rt_yield(void) {
    FaroLoop *l = faro_loop;
    if (l == NULL) {
        (void)sched_yield();
        return;
    }
    l->cur->yields += 1u;
    /* shortcut: looks again every millisecond; a wake-up from the other side when that is too slow. */
    if (l->cur->yields % 8u == 0u) {
        faro_loop_sleep(l, 1000000);
    } else if (l->ready != NULL) {
        faro_loop_ready(l, l->cur);
        faro_loop_park(l);
    } else {
        (void)sched_yield();
    }
}

#if FARO_FIBERS
static void faro_fiber_run(void) {
    FaroLoop *l = faro_loop;
    FaroFiber *f = l->cur;
#if defined(FARO_ASAN)
    {
        const void *bottom = NULL;
        size_t size = 0u;
        __sanitizer_finish_switch_fiber(NULL, &bottom, &size);
        if (l->main.bottom == NULL) {
            l->main.bottom = bottom;
            l->main.size = size;
        }
    }
#endif
    faro_prof_top = NULL;
    f->fn(f->env);
    if (f->env != NULL) {
        faro_rc_dec(f->env);
    }
    l->live -= 1u;
    l->steps += 1u;
    *f->live_at = f->live_next;
    if (f->live_next != NULL) {
        f->live_next->live_at = f->live_at;
    }
    if (f->scope != NULL) {
        f->scope->live -= 1u;
        if (f->scope->live == 0u && f->scope->waiter != NULL) {
            faro_loop_ready(l, f->scope->waiter);
            f->scope->waiter = NULL;
        }
    }
    l->dead = f;
    faro_loop_park(l);
}

#if defined(_WIN32)
/* A fiber goes on where it stopped, so one that is used again comes back from the last task. */
static void CALLBACK faro_fiber_main(void *unused) {
    (void)unused;
    faro_win_keep_stack();
    for (;;) {
        faro_fiber_run();
    }
}
#else
static void faro_fiber_main(void) {
    faro_fiber_run();
    abort();
}
#endif

#if defined(_WIN32)
static FaroFiber *faro_fiber_new(FaroLoop *l) {
    FaroFiber *f = l->spare;
    void *sp = NULL;
    if (f != NULL) {
        l->spare = f->next;
        l->spare_len -= 1u;
        sp = f->sp;
    } else {
        f = (FaroFiber *)faro_rt_malloc(sizeof(FaroFiber));
        sp = CreateFiberEx(0u, FARO_FIBER_STACK, FIBER_FLAG_FLOAT_SWITCH, faro_fiber_main, NULL);
        if (sp == NULL) {
            faro_trap("oom", "no memory for the stack of a task", __FILE__, (uint32_t)__LINE__);
        }
    }
    memset(f, 0, sizeof(*f));
    f->sp = sp;
    f->timer = FARO_NO_TIMER;
    f->fd = -1;
    return f;
}
#else
static FaroFiber *faro_fiber_new(FaroLoop *l) {
    FaroFiber *f = l->spare;
    char *map = NULL;
    if (f != NULL) {
        l->spare = f->next;
        l->spare_len -= 1u;
        map = f->map;
    } else {
        f = (FaroFiber *)faro_rt_malloc(sizeof(FaroFiber));
        void *got = mmap(NULL, FARO_FIBER_STACK, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANON, -1, 0);
        if (got == MAP_FAILED || mprotect(got, (size_t)sysconf(_SC_PAGESIZE), PROT_NONE) != 0) {
            faro_trap("oom", "no memory for the stack of a task", __FILE__, (uint32_t)__LINE__);
        }
        map = (char *)got;
    }
    memset(f, 0, sizeof(*f));
    f->map = map;
    f->timer = FARO_NO_TIMER;
    f->fd = -1;
#if defined(FARO_ASAN)
    /* The last task on this stack never returned from its first function. */
    __asan_unpoison_memory_region(map, FARO_FIBER_STACK);
#endif
    void **sp = (void **)(void *)(map + FARO_FIBER_STACK) - FARO_CTX_WORDS;
    memset(sp, 0, FARO_CTX_WORDS * sizeof(void *));
    void (*entry)(void) = faro_fiber_main;
    memcpy(&sp[FARO_CTX_ENTRY], &entry, sizeof(entry));
    f->sp = sp;
#if defined(FARO_ASAN)
    f->bottom = map;
    f->size = FARO_FIBER_STACK;
#endif
#if defined(FARO_TSAN)
    f->tsan = __tsan_create_fiber(0u);
#endif
    return f;
}
#endif

static FaroLoop *faro_loop_open(void) {
    if (faro_loop == NULL) {
        FaroLoop *l = (FaroLoop *)faro_rt_malloc(sizeof(FaroLoop));
        memset(l, 0, sizeof(*l));
        l->main.timer = FARO_NO_TIMER;
        l->main.fd = -1;
#if defined(FARO_TSAN)
        l->main.tsan = __tsan_get_current_fiber();
#endif
#if defined(_WIN32)
        l->is_fiber = !IsThreadAFiber();
        l->main.sp = l->is_fiber ? ConvertThreadToFiberEx(NULL, FIBER_FLAG_FLOAT_SWITCH) : GetCurrentFiber();
        if (l->main.sp == NULL) {
            faro_trap("thread", "cannot run tasks on this thread", __FILE__, (uint32_t)__LINE__);
        }
#endif
        l->cur = &l->main;
#if !defined(_WIN32)
        l->poller = -1;
        l->wake_in = -1;
        l->wake_out = -1;
#endif
        if (pthread_mutex_init(&l->mu, NULL) != 0) {
            faro_trap("thread", "pthread_mutex_init failed", __FILE__, (uint32_t)__LINE__);
        }
        faro_loop = l;
    }
    return faro_loop;
}
#endif

/* At the end of a scope or a thread: without tasks the thread needs no loop. */
static void faro_loop_close(void) {
    FaroLoop *l = faro_loop;
    if (l == NULL || l->live > 0u || l->cur != &l->main) {
        return;
    }
    faro_loop = NULL;
    while (l->spare != NULL) {
        FaroFiber *f = l->spare;
        l->spare = f->next;
        faro_fiber_free(f);
    }
#if defined(_WIN32)
    if (l->is_fiber) {
        (void)ConvertFiberToThread();
    }
    faro_rt_free(l->polls);
    pthread_mutex_lock(&faro_bells_mu);
    for (FaroLoop **at = &faro_bells; *at != NULL; at = &(*at)->next_bell) {
        if (*at == l) {
            *at = l->next_bell;
            break;
        }
    }
    pthread_mutex_unlock(&faro_bells_mu);
#else
    if (l->poller >= 0) {
        (void)close(l->poller);
    }
#endif
    /* Whoever put the last task into the inbox has left the pipe when the lock is free. */
    pthread_mutex_lock(&l->mu);
    pthread_mutex_unlock(&l->mu);
    pthread_mutex_destroy(&l->mu);
#if defined(_WIN32)
    faro_loop_close_port(l);
    faro_rt_free(l->asks);
#else
    if (l->wake_in >= 0) {
        (void)close(l->wake_in);
        (void)close(l->wake_out);
    }
#endif
    faro_rt_free(l->timers);
    faro_rt_free(l->waits);
    faro_rt_free(l);
}

typedef struct FaroParallelArg {
    pthread_t tid;
    FaroTaskFn fn;
    void *env;
    _Atomic bool is_done;
} FaroParallelArg;

/* New threads take the signal mask of the thread that makes them. */
static void faro_prof_allow(bool is_on) {
#if defined(_WIN32)
    (void)is_on;
#else
    sigset_t set;
    (void)sigemptyset(&set);
    (void)sigaddset(&set, SIGPROF);
    (void)pthread_sigmask(is_on ? SIG_UNBLOCK : SIG_BLOCK, &set, NULL);
#endif
}

#if defined(__linux__)
#ifndef sigev_notify_thread_id
#define sigev_notify_thread_id _sigev_un._tid
#endif
static bool faro_prof_is_on;
/* A timer of the whole process looks at whichever thread the kernel picks, so each thread has its
 * own. By system call, because older C libraries keep timer_create in a library of its own. */
static FARO_THREAD_LOCAL int faro_prof_timer = -1;

static void faro_prof_watch(bool is_on) {
    if (!is_on && faro_prof_timer >= 0) {
        (void)syscall(SYS_timer_delete, faro_prof_timer);
        faro_prof_timer = -1;
    }
    if (!is_on || !faro_prof_is_on) {
        return;
    }
    struct sigevent ev;
    memset(&ev, 0, sizeof(ev));
    ev.sigev_notify = SIGEV_THREAD_ID;
    ev.sigev_signo = SIGPROF;
    ev.sigev_notify_thread_id = (pid_t)syscall(SYS_gettid);
    struct itimerspec every;
    every.it_interval.tv_sec = 0;
    every.it_interval.tv_nsec = 1000000;
    every.it_value = every.it_interval;
    if (syscall(SYS_timer_create, CLOCK_THREAD_CPUTIME_ID, &ev, &faro_prof_timer) != 0 || syscall(SYS_timer_settime, faro_prof_timer, 0, &every, NULL) != 0) {
        fprintf(stderr, "faro: no profile of a thread: %s\n", strerror(errno));
    }
}
#elif defined(_WIN32)
/* Windows has no signals; a thread of its own stops each of these for a moment and looks at its frames. */
typedef struct FaroProfThread {
    HANDLE handle;
    FaroProfFrame *volatile *top;
    /* The work up to the last look, and what is not in a sample yet. */
    ULONG64 seen;
    ULONG64 rest;
    struct FaroProfThread *next;
} FaroProfThread;

static atomic_bool faro_prof_is_on;
static pthread_mutex_t faro_prof_mu = PTHREAD_MUTEX_INITIALIZER;
static FaroProfThread *faro_prof_threads;

static void faro_prof_watch(bool is_on) {
    if (!atomic_load(&faro_prof_is_on)) {
        return;
    }
    pthread_mutex_lock(&faro_prof_mu);
    if (is_on) {
        FaroProfThread *t = (FaroProfThread *)calloc(1u, sizeof(FaroProfThread));
        if (t != NULL && DuplicateHandle(GetCurrentProcess(), GetCurrentThread(), GetCurrentProcess(), &t->handle, 0, FALSE, DUPLICATE_SAME_ACCESS)) {
            t->top = &faro_prof_top;
            (void)QueryThreadCycleTime(t->handle, &t->seen);
            t->next = faro_prof_threads;
            faro_prof_threads = t;
        } else {
            fprintf(stderr, "faro: no profile of a thread\n");
            free(t);
        }
    } else {
        for (FaroProfThread **at = &faro_prof_threads; *at != NULL; at = &(*at)->next) {
            FaroProfThread *t = *at;
            if (t->top == &faro_prof_top) {
                *at = t->next;
                (void)CloseHandle(t->handle);
                free(t);
                break;
            }
        }
    }
    pthread_mutex_unlock(&faro_prof_mu);
}
#else
static void faro_prof_watch(bool is_on) {
    (void)is_on;
}
#endif

#define FARO_ALT_STACK ((size_t)64u * 1024u)
#define FARO_THREAD_STACK ((size_t)8u * 1024u * 1024u)

#if !defined(_WIN32)
/* The stack of this thread: where it began, and how far it may go. */
static FARO_THREAD_LOCAL uintptr_t faro_stack_top;
static FARO_THREAD_LOCAL size_t faro_stack_size;

#if !defined(FARO_ASAN) && !defined(FARO_TSAN)
static void faro_on_bad_memory(int sig, siginfo_t *info, void *context) {
    (void)context;
    const uintptr_t at = (uintptr_t)info->si_addr;
    bool is_stack = at < faro_stack_top && faro_stack_top - at <= faro_stack_size + FARO_ALT_STACK;
#if FARO_FIBERS
    if (faro_loop != NULL && faro_loop->cur != NULL && faro_loop->cur->map != NULL) {
        const uintptr_t guard = (uintptr_t)faro_loop->cur->map;
        is_stack = at >= guard && at - guard < (uintptr_t)sysconf(_SC_PAGESIZE);
    }
#endif
    if (is_stack) {
        static const char text[] = "faro trap [stack]: the stack is full; calls go too deep\n";
        ssize_t wrote = write(2, text, sizeof(text) - 1u);
        (void)wrote;
        _exit(101);
    }
    /* Something else, from `unsafe` or from C: it happens again, now without this handler. */
    (void)signal(sig, SIG_DFL);
}
#endif

/* A full stack leaves no room for a handler, which therefore gets `alt`. NULL ends its use. */
static void faro_watch_stack(void *alt, const void *top, size_t size) {
    faro_stack_top = (uintptr_t)top;
    faro_stack_size = size;
#if !defined(FARO_ASAN) && !defined(FARO_TSAN)
    stack_t st;
    memset(&st, 0, sizeof(st));
    st.ss_sp = alt;
    st.ss_size = FARO_ALT_STACK;
    st.ss_flags = alt == NULL ? SS_DISABLE : 0;
    (void)sigaltstack(&st, NULL);
#else
    (void)alt;
#endif
}

static void faro_watch_main_stack(const void *top, size_t size) {
    static char alt[FARO_ALT_STACK];
    faro_watch_stack(alt, top, size);
#if !defined(FARO_ASAN) && !defined(FARO_TSAN)
    struct sigaction act;
    memset(&act, 0, sizeof(act));
    act.sa_sigaction = faro_on_bad_memory;
    act.sa_flags = SA_SIGINFO | SA_ONSTACK;
    (void)sigemptyset(&act.sa_mask);
    (void)sigaction(SIGSEGV, &act, NULL);
    (void)sigaction(SIGBUS, &act, NULL);
#endif
}
#endif

static void *faro_parallel_worker(void *raw) {
    FaroParallelArg *arg = (FaroParallelArg *)raw;
#if defined(_WIN32)
    faro_win_keep_stack();
#else
    char alt[FARO_ALT_STACK];
    faro_watch_stack(alt, alt + sizeof(alt), FARO_THREAD_STACK);
#endif
    /* The first use of thread-local memory may allocate, and the profile timer must not do that. */
    faro_prof_top = NULL;
    faro_prof_allow(true);
    faro_prof_watch(true);
    arg->fn(arg->env);
    if (arg->env != NULL) {
        faro_rc_dec(arg->env);
    }
    /* Tasks that it started in the scope of another thread. */
    while (faro_loop != NULL && faro_loop->live > 0u) {
        faro_rt_yield();
    }
    faro_loop_close();
    faro_prof_watch(false);
#if !defined(_WIN32)
    faro_watch_stack(NULL, NULL, 0u);
#endif
    atomic_store_explicit(&arg->is_done, true, memory_order_release);
    return NULL;
}

FaroTaskScope *faro_task_scope_begin(void) {
    FaroTaskScope *scope = (FaroTaskScope *)faro_rt_malloc(sizeof(FaroTaskScope));
    if (pthread_mutex_init(&scope->mu, NULL) != 0) {
        faro_rt_free(scope);
        faro_trap("thread", "pthread_mutex_init failed", __FILE__, (uint32_t)__LINE__);
    }
    scope->owner = pthread_self();
    scope->outer = faro_loop == NULL ? NULL : faro_loop->cur->scope;
    scope->is_over = false;
    scope->live = 0u;
    scope->waiter = NULL;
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
    if (faro_task_scope_is_cancelled(scope)) {
        if (env != NULL) {
            faro_rc_dec(env);
        }
        return;
    }
#if FARO_FIBERS
    FaroLoop *l = faro_loop_open();
    FaroFiber *f = faro_fiber_new(l);
    f->fn = fn;
    f->env = env;
    if (pthread_equal(scope->owner, pthread_self())) {
        f->scope = scope;
        scope->live += 1u;
    }
    l->live += 1u;
    f->live_next = l->live_first;
    f->live_at = &l->live_first;
    if (f->live_next != NULL) {
        f->live_next->live_at = &f->live_next;
    }
    l->live_first = f;
    /* The task runs until it waits, and then this one goes on. */
    l->cur->next = l->ready;
    if (l->ready == NULL) {
        l->ready_last = l->cur;
    }
    l->ready = l->cur;
    faro_loop_go(l, f);
#else
    /* shortcut: on other processors a task runs to its end at once; faro_ctx_swap for them lifts that. */
    fn(env);
    if (env != NULL) {
        faro_rc_dec(env);
    }
#endif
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
    atomic_init(&arg->is_done, false);

    /* macOS gives a thread 512 KiB if nobody asks for more. */
    pthread_attr_t attr;
    const bool has_attr = pthread_attr_init(&attr) == 0;
    if (has_attr) {
        (void)pthread_attr_setstacksize(&attr, FARO_THREAD_STACK);
    }
    faro_prof_allow(false);
    int made = pthread_create(&arg->tid, has_attr ? &attr : NULL, faro_parallel_worker, arg);
    if (has_attr) {
        (void)pthread_attr_destroy(&attr);
    }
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
        scope->thread_cap = scope->thread_cap == 0u ? 8u : faro_rt_mul_size(scope->thread_cap, 2u);
        scope->threads = (FaroParallelArg **)faro_rt_realloc(
            scope->threads, faro_rt_mul_size(scope->thread_cap, sizeof(FaroParallelArg *)));
    }
    scope->threads[scope->thread_len] = arg;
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
    if (scope->live > 0u) {
        scope->waiter = faro_loop->cur;
        faro_loop_park(faro_loop);
    }
    for (;;) {
        FaroParallelArg *arg = NULL;
        pthread_mutex_lock(&scope->mu);
        if (scope->thread_head < scope->thread_len) {
            arg = scope->threads[scope->thread_head];
            scope->thread_head += 1u;
        }
        pthread_mutex_unlock(&scope->mu);
        if (arg == NULL) {
            break;
        }
        /* Other tasks of this thread go on meanwhile. */
        while (faro_loop != NULL && !atomic_load_explicit(&arg->is_done, memory_order_acquire)) {
            faro_rt_yield();
        }
        (void)pthread_join(arg->tid, NULL);
        faro_rt_free(arg);
    }
    pthread_mutex_destroy(&scope->mu);
    faro_rt_free(scope->threads);
    faro_rt_free(scope);
    faro_loop_close();
}

/* Ends the waiting of a task, if it waits. */
static void faro_fiber_rouse(FaroLoop *l, FaroFiber *f) {
    bool is_waiting = f->timer != FARO_NO_TIMER;
    faro_timer_drop(l, f);
    if (f->fd >= 0 && (size_t)f->fd < l->waits_len) {
        FaroFiber **at = &l->waits[f->fd];
        while (*at != NULL && *at != f) {
            at = &(*at)->next;
        }
        if (*at != NULL) {
            *at = f->next;
            faro_loop_disarm(l, f);
            is_waiting = true;
        }
    }
    if (f->queue != NULL) {
        pthread_mutex_lock(f->queue_mu);
        FaroWaiter **at = f->queue;
        while (*at != NULL && (*at)->fiber != f) {
            at = &(*at)->next;
        }
        if (*at != NULL) {
            *at = (*at)->next;
            is_waiting = true;
        }
        pthread_mutex_unlock(f->queue_mu);
    }
    if (is_waiting) {
        f->wake = FARO_WAKE_CLOSED;
        faro_loop_ready(l, f);
    }
}

void faro_task_scope_finish(FaroTaskScope *scope) {
    faro_task_scope_cancel(scope);
    scope->is_over = true;
    if (faro_loop != NULL) {
        for (FaroFiber *f = faro_loop->live_first; f != NULL; f = f->live_next) {
            if (faro_fiber_is_over(f)) {
                faro_fiber_rouse(faro_loop, f);
            }
        }
    }
    faro_task_scope_end(scope);
}

int faro_loop_hold(void) {
#if FARO_FIBERS
    FaroLoop *l = faro_loop_open();
    faro_loop_open_pipe(l);
    l->live += 1u;
#if defined(_WIN32)
    return -1; /* see faro_loop_watch */
#else
    return l->poller;
#endif
#else
    return -1;
#endif
}

void faro_loop_release(void) {
    if (faro_loop != NULL) {
        faro_loop->live -= 1u;
        faro_loop_close();
    }
}

bool faro_loop_turn(int64_t max_ns) {
    FaroLoop *l = faro_loop;
    if (l == NULL) {
        return false;
    }
    uint64_t before = l->steps;
    faro_loop_poll(l, max_ns);
    if (l->ready != NULL) {
        faro_loop_ready(l, l->cur);
        faro_loop_park(l);
    }
    return l->steps != before;
}

#if defined(_WIN32)
/* shortcut: goes through all sockets; a thread that waits at the port when a window has thousands of them. */
static size_t faro_loop_list_sockets(FaroLoop *l) {
    size_t n = 0u;
    for (size_t i = 0u; i < l->waits_len; i += 1u) {
        short what = 0;
        for (const FaroFiber *f = l->waits[i]; f != NULL; f = f->next) {
            what = (short)(what | (f->is_write ? POLLOUT : POLLIN));
        }
        if (what == 0) {
            continue;
        }
        if (n == l->polls_cap) {
            l->polls_cap = l->polls_cap == 0u ? 16u : l->polls_cap * 2u;
            l->polls = (struct pollfd *)faro_rt_realloc(l->polls, faro_rt_mul_size(l->polls_cap, sizeof(struct pollfd)));
        }
        l->polls[n].fd = (SOCKET)i;
        l->polls[n].events = what;
        l->polls[n].revents = 0;
        n += 1u;
    }
    return n;
}

void faro_loop_watch(void *window, uint32_t message) {
    FaroLoop *l = faro_loop;
    if (l == NULL) {
        return;
    }
    pthread_mutex_lock(&l->mu);
    l->window = (HWND)window;
    l->message = message;
    bool has_mail = l->inbox != NULL;
    pthread_mutex_unlock(&l->mu);
    size_t n = faro_loop_list_sockets(l);
    for (size_t i = 0u; i < n; i += 1u) {
        long what = FD_CLOSE | ((l->polls[i].events & POLLIN) != 0 ? FD_READ | FD_ACCEPT : 0) |
            ((l->polls[i].events & POLLOUT) != 0 ? FD_WRITE | FD_CONNECT : 0);
        (void)WSAAsyncSelect(l->polls[i].fd, (HWND)window, message, what);
    }
    /* Windows does not tell again what it told before. */
    if (has_mail || (n > 0u && poll(l->polls, (ULONG)n, 0) > 0)) {
        (void)PostMessageW((HWND)window, message, 0, 0);
    }
}
#endif

int64_t faro_loop_next(void) {
    FaroLoop *l = faro_loop;
    if (l == NULL || (l->ready == NULL && l->timer_len == 0u)) {
        return -1;
    }
    int64_t ns = l->ready != NULL ? 0 : l->timers[0]->until - faro_now_ns();
    return ns < 0 ? 0 : ns;
}

#else /* !FARO_HOST_POSIX (e.g. wasm32 -nostdlib) */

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

/* Waits for a message; other tasks of the thread go on meanwhile. The caller holds `mu`. False if the
 * task may not wait any more. */
static bool faro_chan_wait(pthread_cond_t *cond, pthread_mutex_t *mu, FaroWaiter **queue) {
    FaroLoop *l = faro_loop;
    if (l == NULL) {
        pthread_cond_wait(cond, mu);
        return true;
    }
    l->steps += 1u;
    if (faro_fiber_is_over(l->cur)) {
        return false;
    }
    faro_loop_open_pipe(l);
    l->cur->queue = queue;
    l->cur->queue_mu = mu;
    FaroWaiter self = { l, l->cur, NULL };
    while (*queue != NULL) {
        queue = &(*queue)->next;
    }
    *queue = &self;
    l->cur->fd = -1;
    pthread_mutex_unlock(mu);
    faro_loop_park(l);
    l->cur->queue = NULL;
    pthread_mutex_lock(mu);
    return true;
}

/* Wakes the first waiting task, or all. The caller holds the lock of the channel. */
static void faro_chan_wake(FaroWaiter **queue, bool is_all) {
    while (*queue != NULL) {
        FaroLoop *l = (*queue)->loop;
        FaroFiber *f = (*queue)->fiber;
        *queue = (*queue)->next;
        if (l == faro_loop) {
            faro_loop_ready(l, f);
        } else {
            pthread_mutex_lock(&l->mu);
            bool is_first = l->inbox == NULL;
            f->next = l->inbox;
            l->inbox = f;
            if (is_first) {
                faro_loop_ring(l);
            }
            pthread_mutex_unlock(&l->mu);
        }
        if (!is_all) {
            return;
        }
    }
}

struct FaroChanI64Inner {
    pthread_mutex_t mu;
    pthread_cond_t not_empty;
    FaroWaiter *waiting;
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
    inner->waiting = NULL;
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
    faro_chan_wake(&c.inner->waiting, false);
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
        if (!faro_chan_wait(&c.inner->not_empty, &c.inner->mu, &c.inner->waiting)) {
            break;
        }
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
    faro_chan_wake(&c.inner->waiting, true);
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
    FaroWaiter *waiting;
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
    inner->waiting = NULL;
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
    faro_chan_wake(&c.inner->waiting, false);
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
        if (!faro_chan_wait(&c.inner->not_empty, &c.inner->mu, &c.inner->waiting)) {
            break;
        }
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
    faro_chan_wake(&c.inner->waiting, true);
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

void faro_sb_push_bytes(FaroStringBuilder *sb, FaroSlice b) {
    FaroStr s = { (const char *)b.ptr, b.len, false };
    faro_sb_push_str(sb, s);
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
#if defined(_WIN32)
    faro_win_start(&argc, &argv);
#endif
    faro_g_argc = (argc > 0 && argv != NULL) ? argc : 0;
    faro_g_argv = argv;
#if FARO_HOST_POSIX && !defined(_WIN32)
    /* Deep recursion needs more than the usual 8 MiB. Memory is only used as far as the stack goes. */
    struct rlimit lim;
    const rlim_t want = (rlim_t)64u * 1024u * 1024u;
    if (getrlimit(RLIMIT_STACK, &lim) == 0 && lim.rlim_cur < want) {
        lim.rlim_cur = lim.rlim_max < want ? lim.rlim_max : want;
        (void)setrlimit(RLIMIT_STACK, &lim);
    }
    /* It can be far more, as on FreeBSD, or have no end. */
    const rlim_t most = (rlim_t)1024u * 1024u * 1024u;
    faro_watch_main_stack(&lim, (size_t)(lim.rlim_cur < most ? lim.rlim_cur : most));
#endif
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
    if (s.len > 0u) {
        memcpy(buf, s.data, s.len);
    }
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
#if defined(_WIN32)
    char *val = faro_win_getenv(ckey);
#else
    const char *val = getenv(ckey);
#endif
    if (is_heap) {
        faro_rt_free(ckey);
    }
    if (val == NULL) {
        return false;
    }
    if (out != NULL) {
        *out = faro_str_from_bytes(val, strlen(val));
    }
#if defined(_WIN32)
    free(val);
#endif
    return true;
}

FaroStr faro_env_temp_dir(void) {
#if defined(_WIN32)
    char *dir = faro_win_temp_dir();
    FaroStr out = dir == NULL ? faro_str_static(".", 1u) : faro_str_from_bytes(dir, strlen(dir));
    free(dir);
    return out;
#else
    const char *td = getenv("TMPDIR");
    if (td != NULL && td[0] != '\0') {
        return faro_str_from_bytes(td, strlen(td));
    }
#if defined(__ANDROID__)
    /* For programs of adb; an app has its own place and sets TMPDIR. */
    return faro_str_static("/data/local/tmp", 15u);
#else
    return faro_str_static("/tmp", 4u);
#endif
#endif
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

#if FARO_HOST_POSIX
static bool faro_fs_fail(int err, int32_t *err_code) {
    if (err_code != NULL) {
        *err_code = err == 0 ? 3 /* InvalidInput */ : faro_errno_to_io_err(err);
    }
    return false;
}

/* False if the path cannot be one. */
static bool faro_fs_path(FaroStr path, char **out, int32_t *err_code) {
    bool is_heap = true;
    *out = faro_str_to_cstr(path, NULL, 0u, &is_heap);
    return *out != NULL || faro_fs_fail(0, err_code);
}

static bool faro_fs_stat(FaroStr path, struct stat *st, int32_t *err_code) {
    char *cpath = NULL;
    if (!faro_fs_path(path, &cpath, err_code)) {
        return false;
    }
    int err = stat(cpath, st) == 0 ? 0 : errno;
    faro_rt_free(cpath);
    return err == 0 || faro_fs_fail(err, err_code);
}

bool faro_fs_file_size(FaroStr path, int64_t *out_size, int32_t *err_code) {
    struct stat st;
    if (!faro_fs_stat(path, &st, err_code)) {
        return false;
    }
    *out_size = (int64_t)st.st_size;
    return true;
}

bool faro_fs_modified_ms(FaroStr path, int64_t *out_ms, int32_t *err_code) {
    struct stat st;
    if (!faro_fs_stat(path, &st, err_code)) {
        return false;
    }
#if defined(__APPLE__)
    struct timespec at = st.st_mtimespec;
#else
    struct timespec at = st.st_mtim;
#endif
    *out_ms = (int64_t)at.tv_sec * 1000 + (int64_t)(at.tv_nsec / 1000000L);
    return true;
}

bool faro_fs_mode(FaroStr path, int64_t *out_mode, int32_t *err_code) {
    struct stat st;
    if (!faro_fs_stat(path, &st, err_code)) {
        return false;
    }
    *out_mode = (int64_t)(st.st_mode & 07777);
    return true;
}

bool faro_fs_set_mode(FaroStr path, int64_t mode, int32_t *err_code) {
    char *cpath = NULL;
    if (mode < 0 || mode > 07777) {
        return faro_fs_fail(0, err_code);
    }
    if (!faro_fs_path(path, &cpath, err_code)) {
        return false;
    }
    int err = chmod(cpath, (mode_t)mode) == 0 ? 0 : errno;
    faro_rt_free(cpath);
    return err == 0 || faro_fs_fail(err, err_code);
}

bool faro_fs_create_new(FaroStr path, FaroStr content, int32_t *err_code) {
    char *cpath = NULL;
    if (!faro_fs_path(path, &cpath, err_code)) {
        return false;
    }
    int fd = open(cpath, O_WRONLY | O_CREAT | O_EXCL, 0600);
    int err = fd < 0 ? errno : 0;
    size_t done = 0u;
    while (err == 0 && done < content.len) {
        ssize_t n = write(fd, content.data + done, content.len - done);
        if (n > 0) {
            done += (size_t)n;
        } else if (n == 0 || errno != EINTR) {
            err = n == 0 ? EIO : errno;
        }
    }
    if (fd >= 0) {
        int closed = close(fd);
        err = err == 0 && closed != 0 ? errno : err;
        if (err != 0) {
            /* A half of it would look like the whole. */
            (void)unlink(cpath);
        }
    }
    faro_rt_free(cpath);
    return err == 0 || faro_fs_fail(err, err_code);
}

bool faro_fs_read_at(FaroStr path, int64_t from, size_t most, FaroStr *out, int32_t *err_code) {
    char *cpath = NULL;
    if (from < 0) {
        return faro_fs_fail(0, err_code);
    }
    if (!faro_fs_path(path, &cpath, err_code)) {
        return false;
    }
    int fd = open(cpath, O_RDONLY, 0);
    int err = fd < 0 ? errno : 0;
    faro_rt_free(cpath);
    size_t cap = 0u;
    size_t len = 0u;
    char *buf = NULL;
    bool is_end = false;
    while (err == 0 && !is_end && len < most) {
        if (len == cap) {
            /* `most` can be far more than there is. */
            size_t more = cap == 0u ? 65536u : cap;
            cap = more < most - cap ? cap + more : most;
            buf = (char *)faro_rt_realloc(buf, cap);
        }
        ssize_t n = pread(fd, buf + len, cap - len, (off_t)(from + (int64_t)len));
        if (n > 0) {
            len += (size_t)n;
        } else if (n == 0) {
            is_end = true;
        } else if (errno != EINTR) {
            err = errno;
        }
    }
    if (fd >= 0) {
        (void)close(fd);
    }
    if (err == 0) {
        *out = faro_str_from_bytes(buf, len);
    }
    faro_rt_free(buf);
    return err == 0 || faro_fs_fail(err, err_code);
}
#else
static bool faro_fs_none(int32_t *err_code) {
    if (err_code != NULL) {
        *err_code = 4; /* Other */
    }
    return false;
}

bool faro_fs_file_size(FaroStr path, int64_t *out_size, int32_t *err_code) {
    (void)path;
    (void)out_size;
    return faro_fs_none(err_code);
}

bool faro_fs_modified_ms(FaroStr path, int64_t *out_ms, int32_t *err_code) {
    (void)path;
    (void)out_ms;
    return faro_fs_none(err_code);
}

bool faro_fs_mode(FaroStr path, int64_t *out_mode, int32_t *err_code) {
    (void)path;
    (void)out_mode;
    return faro_fs_none(err_code);
}

bool faro_fs_set_mode(FaroStr path, int64_t mode, int32_t *err_code) {
    (void)path;
    (void)mode;
    return faro_fs_none(err_code);
}

bool faro_fs_create_new(FaroStr path, FaroStr content, int32_t *err_code) {
    (void)path;
    (void)content;
    return faro_fs_none(err_code);
}

bool faro_fs_read_at(FaroStr path, int64_t from, size_t most, FaroStr *out, int32_t *err_code) {
    (void)path;
    (void)from;
    (void)most;
    (void)out;
    return faro_fs_none(err_code);
}
#endif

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
#if defined(_WIN32)
    for (size_t i = 0u; i < len; i += 1u) {
        cpath[i] = cpath[i] == '\\' ? '/' : cpath[i];
    }
#endif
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

/* The standard input has a buffer of its own: that of `stdin` does not tell whether it is empty. */
static unsigned char faro_in_buf[65536];
static size_t faro_in_at;
static size_t faro_in_len;
#if FARO_HOST_POSIX
static pthread_mutex_t faro_in_mu = PTHREAD_MUTEX_INITIALIZER;
#define FARO_IN_LOCK() (void)pthread_mutex_lock(&faro_in_mu)
#define FARO_IN_UNLOCK() (void)pthread_mutex_unlock(&faro_in_mu)
#else
#define FARO_IN_LOCK() (void)0
#define FARO_IN_UNLOCK() (void)0
#endif

static bool faro_in_fill(void) {
    if (faro_in_at < faro_in_len) {
        return true;
    }
    faro_in_at = 0u;
    faro_in_len = 0u;
#if defined(_WIN32)
    int n = _read(0, faro_in_buf, (unsigned int)sizeof(faro_in_buf));
#elif FARO_HOST_POSIX
    ssize_t n;
    do {
        n = read(0, faro_in_buf, sizeof(faro_in_buf));
    } while (n < 0 && errno == EINTR);
#else
    size_t n = fread(faro_in_buf, 1u, 1u, stdin);
#endif
    if (n <= 0) {
        return false;
    }
    faro_in_len = (size_t)n;
    return true;
}

bool faro_io_has_input(void) {
    FARO_IN_LOCK();
    bool has_rest = faro_in_at < faro_in_len;
    FARO_IN_UNLOCK();
    if (has_rest) {
        return true;
    }
#if defined(_WIN32)
    HANDLE in = GetStdHandle(STD_INPUT_HANDLE);
    DWORD ready = 0;
    if (GetFileType(in) == FILE_TYPE_PIPE) {
        return !PeekNamedPipe(in, NULL, 0, NULL, &ready, NULL) || ready > 0;
    }
    return GetFileType(in) != FILE_TYPE_CHAR || WaitForSingleObject(in, 0) == WAIT_OBJECT_0;
#elif FARO_HOST_POSIX
    struct pollfd p = { 0, POLLIN, 0 };
    return poll(&p, 1, 0) > 0;
#else
    return true;
#endif
}

bool faro_io_read_line(FaroStr *out) {
    size_t cap = 256u;
    size_t len = 0u;
    FARO_IN_LOCK();
    if (!faro_in_fill()) {
        FARO_IN_UNLOCK();
        if (out != NULL) {
            *out = faro_str_static("", 0u);
        }
        return false;
    }
    char *buf = (char *)faro_rt_malloc(cap);
    bool is_done = false;
    while (!is_done && faro_in_fill()) {
        const unsigned char *from = faro_in_buf + faro_in_at;
        size_t some = faro_in_len - faro_in_at;
        const unsigned char *end = (const unsigned char *)memchr(from, '\n', some);
        if (end != NULL) {
            some = (size_t)(end - from);
            is_done = true;
        }
        while (cap - len < some) {
            if (cap > SIZE_MAX / 2u) {
                faro_rt_free(buf);
                faro_trap("overflow", "stdin line length overflow", __FILE__, (uint32_t)__LINE__);
            }
            cap *= 2u;
            buf = (char *)faro_rt_realloc(buf, cap);
        }
        memcpy(buf + len, from, some);
        len += some;
        faro_in_at += some + (is_done ? 1u : 0u);
    }
    FARO_IN_UNLOCK();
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
    char *buf = n > 0u ? (char *)faro_rt_malloc(n) : NULL;
    size_t total = 0u;
    FARO_IN_LOCK();
    while (total < n && faro_in_fill()) {
        size_t some = faro_in_len - faro_in_at < n - total ? faro_in_len - faro_in_at : n - total;
        memcpy(buf + total, faro_in_buf + faro_in_at, some);
        faro_in_at += some;
        total += some;
    }
    FARO_IN_UNLOCK();
    if (out != NULL) {
        *out = total < n ? faro_str_static("", 0u) : faro_str_from_bytes(n > 0u ? buf : "", n);
    }
    faro_rt_free(buf);
    return total == n;
}

_Noreturn void faro_io_exit(int32_t code) {
    exit((int)code);
}

#if FARO_HOST_POSIX && !defined(_WIN32)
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
#if !defined(_WIN32)
extern char **environ;
#endif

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
#if defined(_WIN32)
    const HANDLE io[3] = { NULL, NULL, NULL };
    (void)SetConsoleCtrlHandler(faro_win_ignore, TRUE);
    HANDLE process = faro_win_spawn(argv, io);
    int err = errno;
    if (process != NULL) {
        *out_code = faro_win_wait(process);
    } else {
        *err_code = faro_errno_to_io_err(err);
    }
    (void)SetConsoleCtrlHandler(faro_win_ignore, FALSE);
    faro_argv_free(argv);
    return process != NULL;
#else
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
#endif
#else
    (void)prog;
    (void)args;
    (void)out_code;
    *err_code = 4; /* Other */
    return false;
#endif
}

#if FARO_HOST_POSIX && !defined(_WIN32)
/* Writes to a pipe. A program that no longer reads gives EPIPE, not a signal that ends this one. */
static ssize_t faro_pipe_write(int fd, const char *data, size_t len) {
#if defined(F_SETNOSIGPIPE)
    (void)fcntl(fd, F_SETNOSIGPIPE, 1);
    return write(fd, data, len);
#else
    sigset_t pipe_set, before, pending;
    (void)sigemptyset(&pipe_set);
    (void)sigaddset(&pipe_set, SIGPIPE);
    (void)sigemptyset(&pending);
    (void)sigpending(&pending);
    bool was_pending = sigismember(&pending, SIGPIPE) == 1;
    (void)pthread_sigmask(SIG_BLOCK, &pipe_set, &before);
    ssize_t n = write(fd, data, len);
    int e = errno;
    if (n < 0 && e == EPIPE && !was_pending) {
        int sig = 0;
        (void)sigwait(&pipe_set, &sig);
    }
    (void)pthread_sigmask(SIG_SETMASK, &before, NULL);
    errno = e;
    return n;
#endif
}
#endif

bool faro_process_exec_input(
    FaroStr prog,
    FaroSlice args,
    const FaroStr *input,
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

#if defined(_WIN32)
    /* For its input, its output and its errors: the end of the program, and the one of this side. */
    HANDLE theirs[3] = { NULL, NULL, NULL };
    FaroWinPipe pipes[3];
    memset(pipes, 0, sizeof(pipes));
    bool is_made = true;
    for (int i = input != NULL ? 0 : 1; i < 3; i += 1) {
        is_made = is_made && CreatePipe(i == 0 ? &theirs[i] : &pipes[i].end, i == 0 ? &pipes[i].end : &theirs[i], NULL, 0u) != 0;
    }
    fflush(stdout);
    HANDLE process = is_made ? faro_win_spawn(argv, theirs) : NULL;
    int err = is_made ? errno : EMFILE;
    faro_argv_free(argv);
    for (int i = 0; i < 3; i += 1) {
        if (theirs[i] != NULL) {
            (void)CloseHandle(theirs[i]);
        }
    }
    if (process == NULL) {
        for (int i = 0; i < 3; i += 1) {
            if (pipes[i].end != NULL) {
                (void)CloseHandle(pipes[i].end);
            }
        }
        if (err_code != NULL) {
            *err_code = faro_errno_to_io_err(err);
        }
        return false;
    }
    pthread_t threads[2];
    if (pthread_create(&threads[1], NULL, faro_win_read_all, &pipes[2]) != 0) {
        faro_trap("thread", "pthread_create failed for a process", __FILE__, (uint32_t)__LINE__);
    }
    if (input != NULL) {
        FaroStr text = *input;
        pipes[0].data = (char *)(uintptr_t)text.data;
        pipes[0].len = text.len;
        if (pthread_create(&threads[0], NULL, faro_win_write_all, &pipes[0]) != 0) {
            faro_trap("thread", "pthread_create failed for a process", __FILE__, (uint32_t)__LINE__);
        }
    }
    (void)faro_win_read_all(&pipes[1]);
    (void)pthread_join(threads[1], NULL);
    if (input != NULL) {
        (void)pthread_join(threads[0], NULL);
    }
    if (!pipes[1].has_room || !pipes[2].has_room) {
        faro_trap("alloc", "out of memory", __FILE__, (uint32_t)__LINE__);
    }
    int32_t code = faro_win_wait(process);
    if (out_code != NULL) {
        *out_code = code;
    }
    if (out_stdout != NULL) {
        *out_stdout = faro_str_from_bytes(pipes[1].data, pipes[1].len);
    }
    if (out_stderr != NULL) {
        *out_stderr = faro_str_from_bytes(pipes[2].data, pipes[2].len);
    }
    free(pipes[1].data);
    free(pipes[2].data);
    return true;
#else
    int in_pipe[2] = { -1, -1 };
    int out_pipe[2] = { -1, -1 };
    int err_pipe[2] = { -1, -1 };
    int exec_pipe[2] = { -1, -1 };
    if ((input != NULL && pipe(in_pipe) != 0) || pipe(out_pipe) != 0 || pipe(err_pipe) != 0 || pipe(exec_pipe) != 0) {
        int p_errno = errno;
        for (size_t j = 0u; j < 2u; j += 1u) {
            if (in_pipe[j] >= 0) { close(in_pipe[j]); }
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
        if (input != NULL) {
            (void)fcntl(in_pipe[j], F_SETFD, FD_CLOEXEC);
        }
        (void)fcntl(out_pipe[j], F_SETFD, FD_CLOEXEC);
        (void)fcntl(err_pipe[j], F_SETFD, FD_CLOEXEC);
        (void)fcntl(exec_pipe[j], F_SETFD, FD_CLOEXEC);
    }

    pid_t pid = fork();
    if (pid < 0) {
        int f_errno = errno;
        if (input != NULL) { close(in_pipe[0]); close(in_pipe[1]); }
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
        if (input != NULL) {
            (void)dup2(in_pipe[0], STDIN_FILENO);
            close(in_pipe[0]);
            close(in_pipe[1]);
        }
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

    if (input != NULL) { close(in_pipe[0]); }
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
    size_t in_at = 0u;
    size_t in_len = input != NULL ? faro_str_len(*input) : 0u;
    if (input != NULL) {
        (void)fcntl(in_pipe[1], F_SETFL, O_NONBLOCK);
    }

    while (!out_eof || !err_eof) {
        struct pollfd fds[3];
        nfds_t nfds = 0u;
        int in_idx = -1;
        int out_idx = -1;
        int err_idx = -1;
        if (in_pipe[1] >= 0 && in_at == in_len) {
            close(in_pipe[1]);
            in_pipe[1] = -1;
        }
        if (in_pipe[1] >= 0) {
            in_idx = (int)nfds;
            fds[nfds].fd = in_pipe[1];
            fds[nfds].events = POLLOUT;
            fds[nfds].revents = 0;
            nfds += 1u;
        }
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
        if (in_idx >= 0 && fds[in_idx].revents != 0) {
            ssize_t n = faro_pipe_write(in_pipe[1], input->data + in_at, in_len - in_at);
            if (n >= 0) {
                in_at += (size_t)n;
            } else if (errno != EINTR && errno != EAGAIN && errno != EWOULDBLOCK) {
                in_at = in_len; /* It does not read any more. */
            }
        }
        if (out_idx >= 0 && (fds[out_idx].revents & (POLLIN | POLLHUP | POLLERR)) != 0) {
            faro_append_pipe_bytes(out_pipe[0], &out_buf, &out_len, &out_cap, &out_eof);
        }
        if (err_idx >= 0 && (fds[err_idx].revents & (POLLIN | POLLHUP | POLLERR)) != 0) {
            faro_append_pipe_bytes(err_pipe[0], &err_buf, &err_len, &err_cap, &err_eof);
        }
    }
    if (in_pipe[1] >= 0) {
        close(in_pipe[1]);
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
#endif
#else
    (void)prog;
    (void)args;
    (void)input;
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
    FILE *f = fopen(faro_cov_out, "wb");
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
FARO_THREAD_LOCAL FaroProfFrame *volatile faro_prof_top = NULL;

#if FARO_HOST_POSIX
#define FARO_PROF_CAP ((size_t)1u << 24)
#define FARO_PROF_DEPTH 256u
static const char *faro_prof_out;
static const char *const *faro_prof_names;
static uint32_t *faro_prof_buf;
static atomic_size_t faro_prof_used;
static atomic_size_t faro_prof_lost;

static uint32_t faro_prof_read(const FaroProfFrame *top, uint32_t *ids) {
    uint32_t n = 0u;
    for (const FaroProfFrame *f = top; f != NULL && n < FARO_PROF_DEPTH; f = f->prev) {
        ids[n] = f->id;
        n += 1u;
    }
    return n;
}

static void faro_prof_note(const uint32_t *ids, uint32_t n) {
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

#if defined(_WIN32)
static pthread_t faro_prof_sampler;

/* What a processor counts in a millisecond. */
static ULONG64 faro_prof_cycles(void) {
    DWORD mhz = 0;
    DWORD len = (DWORD)sizeof(mhz);
    if (RegGetValueA(HKEY_LOCAL_MACHINE, "HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0", "~MHz", RRF_RT_REG_DWORD, NULL, &mhz, &len) != ERROR_SUCCESS || mhz == 0) {
        mhz = 2000;
    }
    return (ULONG64)mhz * 1000u;
}

static void *faro_prof_sample(void *unused) {
    (void)unused;
    const ULONG64 every = faro_prof_cycles();
    uint32_t ids[FARO_PROF_DEPTH];
    HANDLE timer = CreateWaitableTimerExW(NULL, NULL, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS);
    while (atomic_load(&faro_prof_is_on)) {
        LARGE_INTEGER due;
        due.QuadPart = -10000;
        if (timer == NULL || !SetWaitableTimer(timer, &due, 0, NULL, NULL, FALSE) || WaitForSingleObject(timer, INFINITE) != WAIT_OBJECT_0) {
            Sleep(1);
        }
        pthread_mutex_lock(&faro_prof_mu);
        for (FaroProfThread *t = faro_prof_threads; t != NULL; t = t->next) {
            ULONG64 now = t->seen;
            (void)QueryThreadCycleTime(t->handle, &now);
            t->rest += now - t->seen;
            t->seen = now;
            if (t->rest < every || SuspendThread(t->handle) == (DWORD)-1) {
                continue;
            }
            /* It has stopped only when its registers can be read. Nothing here may ask for a lock now:
             * the thread could have it. */
            CONTEXT regs;
            regs.ContextFlags = CONTEXT_CONTROL;
            uint32_t n = 0u;
            bool is_ok = GetThreadContext(t->handle, &regs) != 0;
            if (is_ok) {
                n = faro_prof_read(*t->top, ids);
            }
            (void)ResumeThread(t->handle);
            while (t->rest >= every) {
                t->rest -= every;
                if (is_ok) {
                    faro_prof_note(ids, n);
                }
            }
        }
        pthread_mutex_unlock(&faro_prof_mu);
    }
    if (timer != NULL) {
        (void)CloseHandle(timer);
    }
    return NULL;
}
#else
static void faro_prof_tick(int sig) {
    (void)sig;
    uint32_t ids[FARO_PROF_DEPTH];
    uint32_t n = faro_prof_read(faro_prof_top, ids);
    faro_prof_note(ids, n);
}
#endif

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
#if defined(_WIN32)
    atomic_store(&faro_prof_is_on, false);
    (void)pthread_join(faro_prof_sampler, NULL);
#else
#if !defined(__linux__)
    struct itimerval off;
    memset(&off, 0, sizeof(off));
    (void)setitimer(ITIMER_PROF, &off, NULL);
#endif
    (void)signal(SIGPROF, SIG_IGN);
#endif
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
#if defined(_WIN32)
    atomic_store(&faro_prof_is_on, true);
    if (pthread_create(&faro_prof_sampler, NULL, faro_prof_sample, NULL) != 0) {
        faro_trap("thread", "no thread for the profile", __FILE__, (uint32_t)__LINE__);
    }
    (void)atexit(faro_prof_write);
    faro_prof_watch(true);
#else
    struct sigaction act;
    memset(&act, 0, sizeof(act));
    act.sa_handler = faro_prof_tick;
    act.sa_flags = SA_RESTART;
    (void)sigemptyset(&act.sa_mask);
    (void)sigaction(SIGPROF, &act, NULL);
    (void)atexit(faro_prof_write);
#if defined(__linux__)
    faro_prof_is_on = true;
    faro_prof_watch(true);
#else
    struct itimerval every;
    every.it_interval.tv_sec = 0;
    every.it_interval.tv_usec = 1000;
    every.it_value = every.it_interval;
    (void)setitimer(ITIMER_PROF, &every, NULL);
#endif
#endif
}
#else
void faro_prof_start(const char *out, const char *const *names) {
    (void)out;
    (void)names;
}
#endif

static volatile sig_atomic_t g_faro_should_exit = 0;

#if FARO_HOST_POSIX
static void faro_sig_handler(int sig) {
#if defined(_WIN32)
    /* There a handler works once. */
    (void)signal(sig, faro_sig_handler);
#else
    (void)sig;
#endif
    g_faro_should_exit = 1;
}
#endif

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

int64_t faro_clock_utc_offset_s(int64_t unix_ms) {
#if defined(_WIN32)
    return faro_win_utc_offset_s(unix_ms);
#elif FARO_HOST_POSIX
    struct tm here;
    time_t at = (time_t)(unix_ms / 1000 - (unix_ms % 1000 < 0 ? 1 : 0));
    tzset();
    return localtime_r(&at, &here) == NULL ? 0 : (int64_t)here.tm_gmtoff;
#else
    (void)unix_ms;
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
    if (faro_loop != NULL) {
        faro_loop->steps += 1u;
        faro_loop_sleep(faro_loop, ms > INT64_MAX / 1000000 ? INT64_MAX : ms * 1000000);
        return;
    }
    /* A signal ends nanosleep, and on Windows it may end a little too early by itself. */
    int64_t end = faro_clock_monotonic_ns();
    end = ms > (INT64_MAX - end) / 1000000 ? INT64_MAX : end + ms * 1000000;
    for (int64_t left = end - faro_clock_monotonic_ns(); left > 0; left = end - faro_clock_monotonic_ns()) {
        struct timespec req;
        req.tv_sec = (time_t)(left / 1000000000);
        req.tv_nsec = (long)(left % 1000000000);
        (void)nanosleep(&req, NULL);
    }
#else
    (void)ms;
#endif
}

#if FARO_HOST_POSIX
static bool faro_read_urandom(uint8_t *dst, size_t len) {
#if defined(_WIN32)
    return faro_win_random(dst, len);
#else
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
#endif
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

#if FARO_HOST_POSIX
void faro_net_no_block(int fd) {
#if defined(_WIN32)
    (void)fd; /* no socket blocks there */
#else
    int flags = fcntl(fd, F_GETFL);
    if (flags >= 0 && (flags & O_NONBLOCK) == 0) {
        (void)fcntl(fd, F_SETFL, flags | O_NONBLOCK);
    }
#endif
}

static void faro_net_close(int fd) {
#if defined(_WIN32)
    (void)closesocket((SOCKET)fd);
#else
    (void)close(fd);
#endif
}

/* How long a socket may take, in milliseconds; negative without a limit. */
static int64_t faro_net_timeout(int fd, bool is_write) {
    int name = is_write ? SO_SNDTIMEO : SO_RCVTIMEO;
#if defined(_WIN32)
    int ms = 0;
    socklen_t len = (socklen_t)sizeof(ms);
    return getsockopt(fd, SOL_SOCKET, name, &ms, &len) == 0 && ms > 0 ? ms : -1;
#else
    struct timeval tv;
    memset(&tv, 0, sizeof(tv));
    socklen_t len = (socklen_t)sizeof(tv);
    if (getsockopt(fd, SOL_SOCKET, name, &tv, &len) != 0 || (tv.tv_sec == 0 && tv.tv_usec == 0)) {
        return -1;
    }
    return (int64_t)tv.tv_sec * 1000 + ((int64_t)tv.tv_usec + 999) / 1000;
#endif
}

/* A peer that has gone away is an error of the call, not a signal that ends the program. */
#if defined(MSG_NOSIGNAL)
#define FARO_NO_SIGNAL MSG_NOSIGNAL
#else
#define FARO_NO_SIGNAL 0
#endif

static void faro_net_set_up(int fd) {
    int yes = 1;
#if defined(SO_NOSIGPIPE)
    (void)setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &yes, (socklen_t)sizeof(yes));
#endif
    /* Without this a second small write waits for the peer, often 40 ms. */
    (void)setsockopt(fd, IPPROTO_TCP, TCP_NODELAY, &yes, (socklen_t)sizeof(yes));
}

/* With tasks on this thread, a socket must not stop all of them, and neither must one that always has data. */
static void faro_net_share(int fd) {
    FaroLoop *l = faro_loop;
    if (l == NULL) {
        return;
    }
    faro_net_no_block(fd);
    l->busy += 1u;
    if (l->busy >= 8u) {
        faro_loop_ready(l, l->cur);
        faro_loop_poll(l, 0);
        faro_loop_park(l);
    }
}

/* After EAGAIN: waits as long as the timeout of the socket allows. True to try again; else errno says why. */
bool faro_net_wait(int fd, bool is_write) {
#if !defined(_WIN32)
    int flags = fcntl(fd, F_GETFL);
    if (flags < 0 || (flags & O_NONBLOCK) == 0) {
        errno = flags < 0 ? errno : EAGAIN;
        return false;
    }
#endif
    int64_t ms = faro_net_timeout(fd, is_write);
    FaroWake wake = FARO_WAKE_READY;
    if (faro_loop != NULL) {
        wake = faro_loop_wait(faro_loop, fd, is_write, ms);
    } else {
        struct pollfd p = { fd, is_write ? POLLOUT : POLLIN, 0 };
        int n = poll(&p, 1u, ms < 0 ? -1 : ms > INT_MAX ? INT_MAX : (int)ms);
        wake = n == 0 ? FARO_WAKE_LATE : FARO_WAKE_READY;
    }
    if (wake != FARO_WAKE_READY) {
        errno = wake == FARO_WAKE_LATE ? EAGAIN : EBADF;
    }
    return wake == FARO_WAKE_READY;
}

/* The layers by descriptor. */
static pthread_mutex_t faro_layers_mu = PTHREAD_MUTEX_INITIALIZER;
static FaroNetLayer **faro_layers;
static size_t faro_layers_cap;
static _Atomic size_t faro_layers_len;

void faro_net_put_layer(int fd, FaroNetLayer *l) {
    pthread_mutex_lock(&faro_layers_mu);
    if ((size_t)fd >= faro_layers_cap) {
        size_t cap = ((size_t)fd + 1u) * 2u;
        faro_layers = (FaroNetLayer **)faro_rt_realloc(faro_layers, faro_rt_mul_size(cap, sizeof(FaroNetLayer *)));
        memset(faro_layers + faro_layers_cap, 0, (cap - faro_layers_cap) * sizeof(FaroNetLayer *));
        faro_layers_cap = cap;
    }
    faro_layers[fd] = l;
    (void)atomic_fetch_add(&faro_layers_len, 1u);
    pthread_mutex_unlock(&faro_layers_mu);
}

static void faro_net_drop_layer(FaroNetLayer *l) {
    if (l != NULL && atomic_fetch_sub(&l->refs, 1) == 1) {
        l->on_free(l);
    }
}

/* The layer of a descriptor, or NULL. The caller drops it; another thread can close the descriptor meanwhile. */
static FaroNetLayer *faro_net_layer(int fd, bool is_last) {
    if (atomic_load(&faro_layers_len) == 0u) {
        return NULL;
    }
    FaroNetLayer *l = NULL;
    pthread_mutex_lock(&faro_layers_mu);
    if ((size_t)fd < faro_layers_cap) {
        l = faro_layers[fd];
    }
    if (l != NULL && !is_last) {
        (void)atomic_fetch_add(&l->refs, 1);
    } else if (l != NULL) {
        faro_layers[fd] = NULL;
        if (atomic_fetch_sub(&faro_layers_len, 1u) == 1u) {
            faro_rt_free(faro_layers);
            faro_layers = NULL;
            faro_layers_cap = 0u;
        }
    }
    pthread_mutex_unlock(&faro_layers_mu);
    return l;
}

int64_t faro_net_send_some(int fd, const char *buf, size_t len) {
    ssize_t n = 0;
    do {
        n = send(fd, buf, len, FARO_NO_SIGNAL);
    } while (n < 0 && errno == EINTR);
    return (int64_t)n;
}

int64_t faro_net_recv_some(int fd, char *buf, size_t len) {
    ssize_t n = 0;
    do {
        n = recv(fd, buf, len, 0);
    } while (n < 0 && errno == EINTR);
    return (int64_t)n;
}

int faro_net_accept_one(int fd) {
    int got = -1;
    do {
        got = accept(fd, NULL, NULL);
    } while (got < 0 && (errno == EINTR || errno == ECONNABORTED ||
        ((errno == EAGAIN || errno == EWOULDBLOCK) && faro_net_wait(fd, false))));
    if (got >= 0) {
        faro_net_set_up(got);
    }
    return got;
}
#endif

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
#if defined(_WIN32)
    /* There SO_REUSEADDR would let another program take the port as well. */
    (void)setsockopt(fd, SOL_SOCKET, SO_EXCLUSIVEADDRUSE, &yes, (socklen_t)sizeof(yes));
#else
    (void)setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &yes, (socklen_t)sizeof(yes));
#endif

    if (bind(fd, (const struct sockaddr *)&addr, (socklen_t)sizeof(addr)) != 0) {
        int saved_errno = errno;
        faro_net_close(fd);
        if (err_code != NULL) {
            *err_code = faro_errno_to_io_err(saved_errno);
        }
        return false;
    }
    if (listen(fd, SOMAXCONN) != 0) {
        int saved_errno = errno;
        faro_net_close(fd);
        if (err_code != NULL) {
            *err_code = faro_errno_to_io_err(saved_errno);
        }
        return false;
    }
    if (out_fd != NULL) {
        *out_fd = (int32_t)fd;
    } else {
        faro_net_close(fd);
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
    FaroNetLayer *l = faro_net_layer((int)fd, false);
    if (l != NULL && l->on_port != NULL) {
        int32_t port = l->on_port(l);
        faro_net_drop_layer(l);
        return port;
    }
    faro_net_drop_layer(l);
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
    faro_net_share((int)listener_fd);
    FaroNetLayer *l = faro_net_layer((int)listener_fd, false);
    int cfd = l != NULL && l->on_accept != NULL ? l->on_accept(l, (int)listener_fd) : faro_net_accept_one((int)listener_fd);
    int why = errno;
    faro_net_drop_layer(l);
    if (cfd < 0) {
        if (err_code != NULL) {
            *err_code = faro_errno_to_io_err(why);
        }
        return false;
    }
    if (out_fd != NULL) {
        *out_fd = (int32_t)cfd;
    } else {
        faro_net_tcp_close(cfd);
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

#if FARO_HOST_POSIX
typedef struct {
    const char *host;
    const char *port;
    struct addrinfo *res;
    int rc;
    _Atomic bool is_done;
} FaroLookup;

static void *faro_lookup_worker(void *raw) {
    FaroLookup *q = (FaroLookup *)raw;
    struct addrinfo hints;
    memset(&hints, 0, sizeof(hints));
    hints.ai_family = AF_INET;
    hints.ai_socktype = SOCK_STREAM;
    q->rc = getaddrinfo(q->host, q->port, &hints, &q->res);
    atomic_store_explicit(&q->is_done, true, memory_order_release);
    return NULL;
}

/* The addresses of a host. The system can take seconds for a name, so other tasks go on meanwhile. */
static int faro_net_lookup(const char *host, const char *port, struct addrinfo **res) {
    struct addrinfo hints;
    memset(&hints, 0, sizeof(hints));
    hints.ai_family = AF_INET;
    hints.ai_socktype = SOCK_STREAM;
    hints.ai_flags = AI_NUMERICHOST;
    if (getaddrinfo(host, port, &hints, res) == 0) {
        return 0;
    }
    FaroLookup q = { host, port, NULL, 0, false };
    pthread_t tid;
    bool has_thread = false;
    if (faro_loop != NULL && faro_loop->live > 0u) {
        faro_prof_allow(false);
        has_thread = pthread_create(&tid, NULL, faro_lookup_worker, &q) == 0;
        faro_prof_allow(true);
    }
    if (has_thread) {
        while (!atomic_load_explicit(&q.is_done, memory_order_acquire)) {
            faro_rt_yield();
        }
        (void)pthread_join(tid, NULL);
    } else {
        (void)faro_lookup_worker(&q);
    }
    *res = q.res;
    return q.rc;
}
#endif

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

    struct addrinfo *res = NULL;
    int gai_rc = faro_net_lookup(chost, port_str, &res);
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
        faro_net_set_up(cand);
        faro_net_share(cand);
        do {
            rc = connect(cand, rp->ai_addr, rp->ai_addrlen);
        } while (rc < 0 && errno == EINTR);
        if (rc < 0 && errno == EINPROGRESS && faro_net_wait(cand, true)) {
            int failed = 0;
            socklen_t len = (socklen_t)sizeof(failed);
            rc = getsockopt(cand, SOL_SOCKET, SO_ERROR, &failed, &len);
            if (rc == 0 && failed != 0) {
                errno = failed;
                rc = -1;
            }
        }
        if (rc == 0) {
            fd = cand;
            break;
        }
        last_errno = errno;
        faro_net_close(cand);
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
        faro_net_close(fd);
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
#if defined(_WIN32)
    int tv = timeout_ms > INT_MAX ? INT_MAX : (int)timeout_ms;
#else
    struct timeval tv;
    tv.tv_sec = (time_t)(timeout_ms / 1000LL);
    tv.tv_usec = (suseconds_t)((timeout_ms % 1000LL) * 1000LL);
#endif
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
    int64_t n = 0;
    faro_net_share((int)fd);
    FaroNetLayer *l = faro_net_layer((int)fd, false);
    if (l != NULL && l->on_read != NULL) {
        n = l->on_read(l, (int)fd, buf, max_bytes);
    } else {
        do {
            n = faro_net_recv_some((int)fd, buf, max_bytes);
        } while (n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK) && faro_net_wait((int)fd, false));
    }
    int saved_errno = errno;
    faro_net_drop_layer(l);
    if (n < 0) {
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
    faro_net_share((int)fd);
    FaroNetLayer *l = faro_net_layer((int)fd, false);
    if (l != NULL && l->on_write != NULL) {
        int64_t n = l->on_write(l, (int)fd, data.data, data.len);
        int why = errno;
        faro_net_drop_layer(l);
        if (n >= 0 && out_written != NULL) {
            *out_written = n;
        } else if (n < 0 && err_code != NULL) {
            *err_code = faro_errno_to_io_err(why);
        }
        return n >= 0;
    }
    faro_net_drop_layer(l);
    while (written < data.len) {
        int64_t n = faro_net_send_some((int)fd, data.data + written, data.len - written);
        if (n > 0) {
            written += (size_t)n;
        } else if (n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK) && faro_net_wait((int)fd, true)) {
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

void faro_net_tcp_shutdown(int32_t fd, bool is_write) {
#if FARO_HOST_POSIX
    if (fd >= 0) {
        FaroNetLayer *l = faro_net_layer((int)fd, false);
        if (l != NULL && l->on_shutdown != NULL) {
            l->on_shutdown(l, (int)fd, is_write);
        }
        faro_net_drop_layer(l);
        (void)shutdown((int)fd, is_write ? SHUT_WR : SHUT_RD);
#if defined(_WIN32)
        if (!is_write) {
            faro_loop_tell(NULL, (int)fd);
        }
#endif
    }
#else
    (void)fd;
    (void)is_write;
#endif
}

void faro_net_tcp_close(int32_t fd) {
#if FARO_HOST_POSIX
    if (fd >= 0) {
        if (faro_loop != NULL) {
            faro_loop_wake(faro_loop, (int)fd, true, true, FARO_WAKE_CLOSED);
        }
        FaroNetLayer *l = faro_net_layer((int)fd, true);
        if (l != NULL) {
            l->on_close(l, (int)fd);
            faro_net_drop_layer(l);
        }
        faro_net_close((int)fd);
    }
#else
    (void)fd;
#endif
}
