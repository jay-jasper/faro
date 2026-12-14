#include "faro_rt.h"

#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

_Static_assert(sizeof(_Atomic int64_t) == sizeof(int64_t), "atomic int64_t size mismatch");
_Static_assert((sizeof(FaroRcHeader) % 16u) == 0u, "FaroRcHeader must preserve 16-byte payload alignment");

static _Atomic int64_t faro_g_live_allocs = 0;

static inline FaroRcHeader *faro_rc_hdr_mut(void *payload) {
    return (FaroRcHeader *)((char *)payload - sizeof(FaroRcHeader));
}

static inline const FaroRcHeader *faro_rc_hdr_const(const void *payload) {
    return (const FaroRcHeader *)((const char *)payload - sizeof(FaroRcHeader));
}

_Noreturn void faro_trap(const char *kind, const char *msg, const char *file, uint32_t offset) {
    fprintf(stderr, "faro trap [%s]: %s at %s:%u\n",
            kind ? kind : "unknown",
            msg ? msg : "",
            file ? file : "<unknown>",
            offset);
    fflush(stderr);
    exit(101);
}

void *faro_rc_alloc(size_t payload_size, uint32_t tag, FaroDropFn drop_fn) {
    if (payload_size > SIZE_MAX - sizeof(FaroRcHeader)) {
        faro_trap("overflow", "allocation size overflow", __FILE__, (uint32_t)__LINE__);
    }
    size_t total = sizeof(FaroRcHeader) + payload_size;
    FaroRcHeader *hdr = (FaroRcHeader *)malloc(total);
    if (hdr == NULL) {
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

void faro_rc_inc(void *payload) {
    if (payload == NULL) {
        return;
    }
    FaroRcHeader *hdr = faro_rc_hdr_mut(payload);
    if ((hdr->flags & FARO_RC_MT) == 0u) {
        hdr->rc += 1;
    } else {
        atomic_fetch_add_explicit(&hdr->atomic_rc, 1, memory_order_relaxed);
    }
}

void faro_rc_dec(void *payload) {
    if (payload == NULL) {
        return;
    }
    FaroRcHeader *hdr = faro_rc_hdr_mut(payload);
    bool should_free = false;
    if ((hdr->flags & FARO_RC_MT) == 0u) {
        int64_t next = hdr->rc - 1;
        hdr->rc = next;
        should_free = (next == 0);
    } else {
        int64_t prev = atomic_fetch_sub_explicit(&hdr->atomic_rc, 1, memory_order_acq_rel);
        should_free = (prev == 1);
    }
    if (should_free) {
        FaroDropFn drop_fn = hdr->drop_fn;
        if (drop_fn != NULL) {
            drop_fn(payload);
        }
        atomic_fetch_sub_explicit(&faro_g_live_allocs, 1, memory_order_relaxed);
        free(hdr);
    }
}

bool faro_rc_is_unique(const void *payload) {
    if (payload == NULL) {
        return false;
    }
    const FaroRcHeader *hdr = faro_rc_hdr_const(payload);
    if ((hdr->flags & FARO_RC_MT) == 0u) {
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
            /* Object is uniquely owned; reset to non-MT single-owner RC=1 in-place. */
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

void faro_rt_reset_stats(void) {
    atomic_store_explicit(&faro_g_live_allocs, 0, memory_order_seq_cst);
}

/* Checked signed arithmetic (no C signed-overflow UB) */
#define FARO_IMPL_SIGNED_ARITH(SUFFIX, T, T_MIN, T_MAX)                                      \
    T faro_add_##SUFFIX(T a, T b, const char *file, uint32_t offset) {                       \
        if ((b > 0 && a > (T_MAX) - b) || (b < 0 && a < (T_MIN) - b)) {                      \
            faro_trap("overflow", "integer addition overflow", file, offset);                \
        }                                                                                    \
        return (T)(a + b);                                                                   \
    }                                                                                        \
    T faro_sub_##SUFFIX(T a, T b, const char *file, uint32_t offset) {                       \
        if ((b < 0 && a > (T_MAX) + b) || (b > 0 && a < (T_MIN) + b)) {                      \
            faro_trap("overflow", "integer subtraction overflow", file, offset);             \
        }                                                                                    \
        return (T)(a - b);                                                                   \
    }                                                                                        \
    T faro_mul_##SUFFIX(T a, T b, const char *file, uint32_t offset) {                       \
        if (a == 0 || b == 0) {                                                              \
            return (T)0;                                                                     \
        }                                                                                    \
        if (a > 0) {                                                                         \
            if (b > 0) {                                                                     \
                if (a > (T_MAX) / b) {                                                       \
                    faro_trap("overflow", "integer multiplication overflow", file, offset);  \
                }                                                                            \
            } else {                                                                         \
                if (b < (T_MIN) / a) {                                                       \
                    faro_trap("overflow", "integer multiplication overflow", file, offset);  \
                }                                                                            \
            }                                                                                \
        } else {                                                                             \
            if (b > 0) {                                                                     \
                if (a < (T_MIN) / b) {                                                       \
                    faro_trap("overflow", "integer multiplication overflow", file, offset);  \
                }                                                                            \
            } else {                                                                         \
                if (b < (T_MAX) / a) {                                                       \
                    faro_trap("overflow", "integer multiplication overflow", file, offset);  \
                }                                                                            \
            }                                                                                \
        }                                                                                    \
        return (T)(a * b);                                                                   \
    }                                                                                        \
    T faro_div_##SUFFIX(T a, T b, const char *file, uint32_t offset) {                       \
        if (b == 0) {                                                                        \
            faro_trap("div_by_zero", "division by zero", file, offset);                      \
        }                                                                                    \
        if (a == (T_MIN) && b == (T)-1) {                                                    \
            faro_trap("overflow", "integer division overflow", file, offset);                \
        }                                                                                    \
        return (T)(a / b);                                                                   \
    }                                                                                        \
    T faro_rem_##SUFFIX(T a, T b, const char *file, uint32_t offset) {                       \
        if (b == 0) {                                                                        \
            faro_trap("div_by_zero", "remainder by zero", file, offset);                     \
        }                                                                                    \
        if (a == (T_MIN) && b == (T)-1) {                                                    \
            faro_trap("overflow", "integer remainder overflow", file, offset);               \
        }                                                                                    \
        return (T)(a % b);                                                                   \
    }                                                                                        \
    T faro_neg_##SUFFIX(T a, const char *file, uint32_t offset) {                            \
        if (a == (T_MIN)) {                                                                  \
            faro_trap("overflow", "integer negation overflow", file, offset);                \
        }                                                                                    \
        return (T)(-a);                                                                      \
    }

/* Checked unsigned arithmetic (promote multiplication to uint64_t when narrower than int) */
#define FARO_IMPL_UNSIGNED_ARITH(SUFFIX, T, U_MAX, MUL_T)                                    \
    T faro_add_##SUFFIX(T a, T b, const char *file, uint32_t offset) {                       \
        if (a > (U_MAX) - b) {                                                               \
            faro_trap("overflow", "unsigned addition overflow", file, offset);               \
        }                                                                                    \
        return (T)(a + b);                                                                   \
    }                                                                                        \
    T faro_sub_##SUFFIX(T a, T b, const char *file, uint32_t offset) {                       \
        if (a < b) {                                                                         \
            faro_trap("overflow", "unsigned subtraction underflow", file, offset);           \
        }                                                                                    \
        return (T)(a - b);                                                                   \
    }                                                                                        \
    T faro_mul_##SUFFIX(T a, T b, const char *file, uint32_t offset) {                       \
        if (b != 0 && a > (U_MAX) / b) {                                                     \
            faro_trap("overflow", "unsigned multiplication overflow", file, offset);         \
        }                                                                                    \
        return (T)((MUL_T)a * (MUL_T)b);                                                     \
    }                                                                                        \
    T faro_div_##SUFFIX(T a, T b, const char *file, uint32_t offset) {                       \
        if (b == 0) {                                                                        \
            faro_trap("div_by_zero", "division by zero", file, offset);                      \
        }                                                                                    \
        return (T)(a / b);                                                                   \
    }                                                                                        \
    T faro_rem_##SUFFIX(T a, T b, const char *file, uint32_t offset) {                       \
        if (b == 0) {                                                                        \
            faro_trap("div_by_zero", "remainder by zero", file, offset);                     \
        }                                                                                    \
        return (T)(a % b);                                                                   \
    }

FARO_IMPL_SIGNED_ARITH(i8, int8_t, INT8_MIN, INT8_MAX)
FARO_IMPL_SIGNED_ARITH(i16, int16_t, INT16_MIN, INT16_MAX)
FARO_IMPL_SIGNED_ARITH(i32, int32_t, INT32_MIN, INT32_MAX)
FARO_IMPL_SIGNED_ARITH(i64, int64_t, INT64_MIN, INT64_MAX)
FARO_IMPL_SIGNED_ARITH(isize, intptr_t, INTPTR_MIN, INTPTR_MAX)

FARO_IMPL_UNSIGNED_ARITH(u8, uint8_t, UINT8_MAX, uint64_t)
FARO_IMPL_UNSIGNED_ARITH(u16, uint16_t, UINT16_MAX, uint64_t)
FARO_IMPL_UNSIGNED_ARITH(u32, uint32_t, UINT32_MAX, uint64_t)
FARO_IMPL_UNSIGNED_ARITH(u64, uint64_t, UINT64_MAX, uint64_t)
FARO_IMPL_UNSIGNED_ARITH(usize, size_t, SIZE_MAX, size_t)

#undef FARO_IMPL_SIGNED_ARITH
#undef FARO_IMPL_UNSIGNED_ARITH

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
    if (len == SIZE_MAX) {
        faro_trap("overflow", "string length overflow", __FILE__, (uint32_t)__LINE__);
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

FaroStr faro_str_dup(FaroStr s) {
    if (s.is_heap && s.data != NULL) {
        faro_rc_inc((void *)s.data);
    }
    return s;
}

void faro_str_drop(FaroStr s) {
    if (s.is_heap && s.data != NULL) {
        faro_rc_dec((void *)s.data);
    }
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
    if (start > end || end > s.len) {
        faro_trap("bounds", "string slice out of bounds", file, offset);
    }
    size_t slice_len = end - start;
    const char *src = slice_len == 0u ? "" : (s.data + start);
    return faro_str_from_bytes(src, slice_len);
}

size_t faro_str_len(FaroStr s) {
    return s.len;
}

bool faro_str_is_empty(FaroStr s) {
    return s.len == 0u;
}

FaroStr faro_str_from_i64(int64_t val) {
    char buf[32];
    int n = snprintf(buf, sizeof(buf), "%" PRId64, val);
    if (n < 0) {
        faro_trap("format", "failed to format i64", __FILE__, (uint32_t)__LINE__);
    }
    return faro_str_from_bytes(buf, (size_t)n);
}

/* Slices */
void faro_slice_bounds_check(size_t idx, size_t len, const char *file, uint32_t offset) {
    if (idx >= len) {
        faro_trap("bounds", "slice index out of bounds", file, offset);
    }
}
