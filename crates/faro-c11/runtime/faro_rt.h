#ifndef FARO_RT_H
#define FARO_RT_H

#include <stdatomic.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

/* Unit representation (ISO C11 forbids zero-sized structs). */
typedef struct FaroUnit {
    uint8_t _unused;
} FaroUnit;

/* Perceus reference counting */
typedef void (*FaroDropFn)(void *payload);

#define FARO_RC_MT ((uint32_t)1u)

#define FARO_TAG_RAW 0u
#define FARO_TAG_STR 1u

typedef struct FaroRcHeader {
    _Alignas(16) _Alignas(max_align_t) union {
        int64_t rc;
        _Atomic int64_t atomic_rc;
    };
    uint32_t flags;
    uint32_t tag;
    size_t alloc_size;
    FaroDropFn drop_fn;
} FaroRcHeader;

void *faro_rc_alloc(size_t payload_size, uint32_t tag, FaroDropFn drop_fn);
void faro_rc_inc(void *payload);
void faro_rc_dec(void *payload);
bool faro_rc_is_unique(const void *payload);
void *faro_rc_reset_reuse(void *payload, size_t new_size, uint32_t tag, FaroDropFn drop_fn);
/* Must be called while payload is still thread-confined before cross-thread handoff. */
void faro_rc_mark_mt(void *payload);

int64_t faro_rt_live_allocs(void);
void faro_rt_reset_stats(void);

/* Deterministic runtime trap */
_Noreturn void faro_trap(const char *kind, const char *msg, const char *file, uint32_t offset);

/* Checked integer arithmetic */
#define FARO_DECL_SIGNED_ARITH(SUFFIX, T)                                           \
    T faro_add_##SUFFIX(T a, T b, const char *file, uint32_t offset);               \
    T faro_sub_##SUFFIX(T a, T b, const char *file, uint32_t offset);               \
    T faro_mul_##SUFFIX(T a, T b, const char *file, uint32_t offset);               \
    T faro_div_##SUFFIX(T a, T b, const char *file, uint32_t offset);               \
    T faro_rem_##SUFFIX(T a, T b, const char *file, uint32_t offset);               \
    T faro_neg_##SUFFIX(T a, const char *file, uint32_t offset);

#define FARO_DECL_UNSIGNED_ARITH(SUFFIX, T)                                         \
    T faro_add_##SUFFIX(T a, T b, const char *file, uint32_t offset);               \
    T faro_sub_##SUFFIX(T a, T b, const char *file, uint32_t offset);               \
    T faro_mul_##SUFFIX(T a, T b, const char *file, uint32_t offset);               \
    T faro_div_##SUFFIX(T a, T b, const char *file, uint32_t offset);               \
    T faro_rem_##SUFFIX(T a, T b, const char *file, uint32_t offset);

FARO_DECL_SIGNED_ARITH(i8, int8_t)
FARO_DECL_SIGNED_ARITH(i16, int16_t)
FARO_DECL_SIGNED_ARITH(i32, int32_t)
FARO_DECL_SIGNED_ARITH(i64, int64_t)
FARO_DECL_SIGNED_ARITH(isize, intptr_t)

FARO_DECL_UNSIGNED_ARITH(u8, uint8_t)
FARO_DECL_UNSIGNED_ARITH(u16, uint16_t)
FARO_DECL_UNSIGNED_ARITH(u32, uint32_t)
FARO_DECL_UNSIGNED_ARITH(u64, uint64_t)
FARO_DECL_UNSIGNED_ARITH(usize, size_t)

#undef FARO_DECL_SIGNED_ARITH
#undef FARO_DECL_UNSIGNED_ARITH

/* Strings */
typedef struct FaroStr {
    const char *data;
    size_t len;
    bool is_heap;
} FaroStr;

FaroStr faro_str_static(const char *lit, size_t len);
FaroStr faro_str_from_bytes(const char *bytes, size_t len);
FaroStr faro_str_dup(FaroStr s);
void faro_str_drop(FaroStr s);
bool faro_str_eq(FaroStr a, FaroStr b);
FaroStr faro_str_concat(FaroStr a, FaroStr b);
FaroStr faro_str_slice(FaroStr s, size_t start, size_t end, const char *file, uint32_t offset);
size_t faro_str_len(FaroStr s);
bool faro_str_is_empty(FaroStr s);
FaroStr faro_str_from_i64(int64_t val);

/* Slices */
typedef struct FaroSlice {
    const void *ptr;
    size_t len;
} FaroSlice;

void faro_slice_bounds_check(size_t idx, size_t len, const char *file, uint32_t offset);

#endif /* FARO_RT_H */
