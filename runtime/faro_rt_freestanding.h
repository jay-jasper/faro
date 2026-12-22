#ifndef FARO_RT_FREESTANDING_H
#define FARO_RT_FREESTANDING_H

#include <stdatomic.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

/* Unit representation (ISO C11 forbids zero-sized structs). */
typedef struct FaroUnit {
    uint8_t _unused;
} FaroUnit;

/* Static-only strings in freestanding mode (no heap allocation). */
typedef struct FaroStr {
    const char *data;
    size_t len;
    bool is_heap;
} FaroStr;

/* Slices */
typedef struct FaroSlice {
    const void *ptr;
    size_t len;
} FaroSlice;

/* Panic metadata passed to @panic_handler */
typedef struct FaroPanicInfo {
    FaroStr message;
    FaroStr file;
    uint32_t line;
} FaroPanicInfo;

static inline size_t faro_fs_cstr_len(const char *s) {
    if (s == NULL) {
        return 0u;
    }
    size_t n = 0u;
    while (s[n] != '\0') {
        n += 1u;
    }
    return n;
}

#ifdef FARO_HAS_PANIC_HANDLER
extern _Noreturn void faro_user_panic_handler(FaroPanicInfo info);
#endif

/* Optimization hints */
#ifndef FARO_COLD_NORETURN
#if defined(__GNUC__) || defined(__clang__)
#define FARO_COLD_NORETURN _Noreturn __attribute__((cold))
#else
#define FARO_COLD_NORETURN _Noreturn
#endif
#endif

/* Deterministic runtime trap */
FARO_COLD_NORETURN static inline void faro_trap(
    const char *kind,
    const char *msg,
    const char *file,
    uint32_t offset
) {
    (void)kind;
#ifdef FARO_HAS_PANIC_HANDLER
    const char *safe_msg = (msg != NULL) ? msg : "";
    const char *safe_file = (file != NULL) ? file : "";
    FaroPanicInfo info;
    info.message.data = safe_msg;
    info.message.len = faro_fs_cstr_len(safe_msg);
    info.message.is_heap = false;
    info.file.data = safe_file;
    info.file.len = faro_fs_cstr_len(safe_file);
    info.file.is_heap = false;
    info.line = offset;
    faro_user_panic_handler(info);
#else
    (void)msg;
    (void)file;
    (void)offset;
#if defined(__GNUC__) || defined(__clang__)
    __builtin_trap();
#endif
    for (;;) {
    }
#endif
}

static inline void faro_secure_zero(void *ptr, size_t len) {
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

static inline size_t faro_usize_from_i64(int64_t val) {
    if (val < 0 || (uint64_t)val > (uint64_t)SIZE_MAX) {
        faro_trap("overflow", "i64 to usize conversion out of range", __FILE__, (uint32_t)__LINE__);
    }
    return (size_t)val;
}

static inline uint64_t faro_u64_from_i64(int64_t val) {
    if (val < 0) {
        faro_trap("overflow", "negative i64 to u64 conversion", __FILE__, (uint32_t)__LINE__);
    }
    return (uint64_t)val;
}

static inline uint32_t faro_u32_from_i64(int64_t val) {
    if (val < 0 || val > (int64_t)UINT32_MAX) {
        faro_trap("overflow", "i64 to u32 conversion out of range", __FILE__, (uint32_t)__LINE__);
    }
    return (uint32_t)val;
}

static inline uint8_t faro_u8_from_i64(int64_t val) {
    if (val < 0 || val > (int64_t)UINT8_MAX) {
        faro_trap("overflow", "i64 to u8 conversion out of range", __FILE__, (uint32_t)__LINE__);
    }
    return (uint8_t)val;
}

/* Shift amount check: C leaves shifts by at least the bit width undefined. */
static inline uint32_t faro_shift_amt(uint64_t n, uint32_t bits, const char *file, uint32_t offset) {
    if (n >= bits) {
        faro_trap("overflow", "shift amount out of range", file, offset);
    }
    return (uint32_t)n;
}

/* Checked signed arithmetic (no C signed-overflow UB) */
#define FARO_FS_IMPL_SIGNED_ARITH(SUFFIX, T, T_MIN, T_MAX)                                        \
    static inline T faro_add_##SUFFIX(T a, T b, const char *file, uint32_t offset) {              \
        if ((b > 0 && a > (T_MAX) - b) || (b < 0 && a < (T_MIN) - b)) {                           \
            faro_trap("overflow", "integer addition overflow", file, offset);                     \
        }                                                                                         \
        return (T)(a + b);                                                                        \
    }                                                                                             \
    static inline T faro_sub_##SUFFIX(T a, T b, const char *file, uint32_t offset) {              \
        if ((b < 0 && a > (T_MAX) + b) || (b > 0 && a < (T_MIN) + b)) {                           \
            faro_trap("overflow", "integer subtraction overflow", file, offset);                  \
        }                                                                                         \
        return (T)(a - b);                                                                        \
    }                                                                                             \
    static inline T faro_mul_##SUFFIX(T a, T b, const char *file, uint32_t offset) {              \
        if (a == 0 || b == 0) {                                                                   \
            return (T)0;                                                                          \
        }                                                                                         \
        if (a > 0) {                                                                              \
            if (b > 0) {                                                                          \
                if (a > (T_MAX) / b) {                                                            \
                    faro_trap("overflow", "integer multiplication overflow", file, offset);       \
                }                                                                                 \
            } else {                                                                              \
                if (b < (T_MIN) / a) {                                                            \
                    faro_trap("overflow", "integer multiplication overflow", file, offset);       \
                }                                                                                 \
            }                                                                                     \
        } else {                                                                                  \
            if (b > 0) {                                                                          \
                if (a < (T_MIN) / b) {                                                            \
                    faro_trap("overflow", "integer multiplication overflow", file, offset);       \
                }                                                                                 \
            } else {                                                                              \
                if (b < (T_MAX) / a) {                                                            \
                    faro_trap("overflow", "integer multiplication overflow", file, offset);       \
                }                                                                                 \
            }                                                                                     \
        }                                                                                         \
        return (T)(a * b);                                                                        \
    }                                                                                             \
    static inline T faro_div_##SUFFIX(T a, T b, const char *file, uint32_t offset) {              \
        if (b == 0) {                                                                             \
            faro_trap("div_by_zero", "division by zero", file, offset);                           \
        }                                                                                         \
        if (a == (T_MIN) && b == (T)-1) {                                                         \
            faro_trap("overflow", "integer division overflow", file, offset);                     \
        }                                                                                         \
        return (T)(a / b);                                                                        \
    }                                                                                             \
    static inline T faro_rem_##SUFFIX(T a, T b, const char *file, uint32_t offset) {              \
        if (b == 0) {                                                                             \
            faro_trap("div_by_zero", "remainder by zero", file, offset);                          \
        }                                                                                         \
        if (a == (T_MIN) && b == (T)-1) {                                                         \
            faro_trap("overflow", "integer remainder overflow", file, offset);                    \
        }                                                                                         \
        return (T)(a % b);                                                                        \
    }                                                                                             \
    static inline T faro_neg_##SUFFIX(T a, const char *file, uint32_t offset) {                   \
        if (a == (T_MIN)) {                                                                       \
            faro_trap("overflow", "integer negation overflow", file, offset);                     \
        }                                                                                         \
        return (T)(-a);                                                                           \
    }

/* Checked unsigned arithmetic (promote multiplication to uint64_t when narrower than int) */
#define FARO_FS_IMPL_UNSIGNED_ARITH(SUFFIX, T, U_MAX, MUL_T)                                      \
    static inline T faro_add_##SUFFIX(T a, T b, const char *file, uint32_t offset) {              \
        if (a > (U_MAX) - b) {                                                                    \
            faro_trap("overflow", "unsigned addition overflow", file, offset);                    \
        }                                                                                         \
        return (T)(a + b);                                                                        \
    }                                                                                             \
    static inline T faro_sub_##SUFFIX(T a, T b, const char *file, uint32_t offset) {              \
        if (a < b) {                                                                              \
            faro_trap("overflow", "unsigned subtraction underflow", file, offset);                \
        }                                                                                         \
        return (T)(a - b);                                                                        \
    }                                                                                             \
    static inline T faro_mul_##SUFFIX(T a, T b, const char *file, uint32_t offset) {              \
        if (b != 0 && a > (U_MAX) / b) {                                                          \
            faro_trap("overflow", "unsigned multiplication overflow", file, offset);              \
        }                                                                                         \
        return (T)((MUL_T)a * (MUL_T)b);                                                          \
    }                                                                                             \
    static inline T faro_div_##SUFFIX(T a, T b, const char *file, uint32_t offset) {              \
        if (b == 0) {                                                                             \
            faro_trap("div_by_zero", "division by zero", file, offset);                           \
        }                                                                                         \
        return (T)(a / b);                                                                        \
    }                                                                                             \
    static inline T faro_rem_##SUFFIX(T a, T b, const char *file, uint32_t offset) {              \
        if (b == 0) {                                                                             \
            faro_trap("div_by_zero", "remainder by zero", file, offset);                          \
        }                                                                                         \
        return (T)(a % b);                                                                        \
    }

FARO_FS_IMPL_SIGNED_ARITH(i8, int8_t, INT8_MIN, INT8_MAX)
FARO_FS_IMPL_SIGNED_ARITH(i16, int16_t, INT16_MIN, INT16_MAX)
FARO_FS_IMPL_SIGNED_ARITH(i32, int32_t, INT32_MIN, INT32_MAX)
FARO_FS_IMPL_SIGNED_ARITH(i64, int64_t, INT64_MIN, INT64_MAX)
FARO_FS_IMPL_SIGNED_ARITH(isize, intptr_t, INTPTR_MIN, INTPTR_MAX)

FARO_FS_IMPL_UNSIGNED_ARITH(u8, uint8_t, UINT8_MAX, uint64_t)
FARO_FS_IMPL_UNSIGNED_ARITH(u16, uint16_t, UINT16_MAX, uint64_t)
FARO_FS_IMPL_UNSIGNED_ARITH(u32, uint32_t, UINT32_MAX, uint64_t)
FARO_FS_IMPL_UNSIGNED_ARITH(u64, uint64_t, UINT64_MAX, uint64_t)
FARO_FS_IMPL_UNSIGNED_ARITH(usize, size_t, SIZE_MAX, size_t)

#undef FARO_FS_IMPL_SIGNED_ARITH
#undef FARO_FS_IMPL_UNSIGNED_ARITH

/* Static-only string helpers (zero heap allocation, zero libc) */
static inline FaroStr faro_str_static(const char *lit, size_t len) {
    if (lit == NULL && len > 0u) {
        faro_trap("null", "null pointer with non-zero string length", __FILE__, (uint32_t)__LINE__);
    }
    FaroStr s;
    s.data = lit ? lit : "";
    s.len = len;
    s.is_heap = false;
    return s;
}

static inline size_t faro_str_len(FaroStr s) {
    return s.len;
}

static inline bool faro_str_is_empty(FaroStr s) {
    return s.len == 0u;
}

static inline bool faro_str_eq(FaroStr a, FaroStr b) {
    if (a.len != b.len) {
        return false;
    }
    if (a.len == 0u || a.data == b.data) {
        return true;
    }
    for (size_t i = 0u; i < a.len; i += 1u) {
        if (a.data[i] != b.data[i]) {
            return false;
        }
    }
    return true;
}

static inline FaroSlice faro_str_as_bytes(FaroStr s) {
    FaroSlice out;
    out.ptr = (s.len == 0u) ? NULL : (const void *)s.data;
    out.len = s.len;
    return out;
}

static inline uint8_t faro_str_byte_at(FaroStr s, size_t idx, const char *file, uint32_t offset) {
    if (idx >= s.len) {
        faro_trap("bounds", "str.byte_at index out of bounds", file, offset);
    }
    return (uint8_t)s.data[idx];
}

static inline FaroStr faro_str_slice(
    FaroStr s,
    size_t start,
    size_t end,
    const char *file,
    uint32_t offset
) {
    if (start > end || end > s.len ||
        (start < s.len && (((uint8_t)s.data[start] & 0xC0u) == 0x80u)) ||
        (end < s.len && (((uint8_t)s.data[end] & 0xC0u) == 0x80u))) {
        faro_trap("bounds", "string slice out of bounds", file, offset);
    }
    size_t slice_len = end - start;
    const char *src = (slice_len == 0u) ? "" : (s.data + start);
    return faro_str_static(src, slice_len);
}

static inline void faro_slice_bounds_check(
    size_t idx,
    size_t len,
    const char *file,
    uint32_t offset
) {
    if (idx >= len) {
        faro_trap("bounds", "slice index out of bounds", file, offset);
    }
}

/* Freestanding / kernel MMIO, zero-heap raw atomics, barriers, and CPU pause */
static inline uint8_t faro_mmio_read_u8(size_t addr) {
    return *(volatile const uint8_t *)(uintptr_t)addr;
}

static inline void faro_mmio_write_u8(size_t addr, uint8_t v) {
    *(volatile uint8_t *)(uintptr_t)addr = v;
}

static inline uint32_t faro_mmio_read_u32(size_t addr) {
    return *(volatile const uint32_t *)(uintptr_t)addr;
}

static inline void faro_mmio_write_u32(size_t addr, uint32_t v) {
    *(volatile uint32_t *)(uintptr_t)addr = v;
}

static inline uint64_t faro_mmio_read_u64(size_t addr) {
    return *(volatile const uint64_t *)(uintptr_t)addr;
}

static inline void faro_mmio_write_u64(size_t addr, uint64_t v) {
    *(volatile uint64_t *)(uintptr_t)addr = v;
}

static inline uint64_t faro_atomic_raw_load_u64(size_t addr) {
    return atomic_load_explicit((_Atomic uint64_t *)(uintptr_t)addr, memory_order_seq_cst);
}

static inline void faro_atomic_raw_store_u64(size_t addr, uint64_t v) {
    atomic_store_explicit((_Atomic uint64_t *)(uintptr_t)addr, v, memory_order_seq_cst);
}

static inline bool faro_atomic_raw_cas_u64(size_t addr, uint64_t expected, uint64_t desired) {
    uint64_t exp = expected;
    return atomic_compare_exchange_strong_explicit(
        (_Atomic uint64_t *)(uintptr_t)addr,
        &exp,
        desired,
        memory_order_seq_cst,
        memory_order_seq_cst
    );
}

static inline uint64_t faro_atomic_raw_fetch_add_u64(size_t addr, uint64_t delta) {
    return atomic_fetch_add_explicit((_Atomic uint64_t *)(uintptr_t)addr, delta, memory_order_seq_cst);
}

static inline void faro_hw_fence(void) {
    atomic_thread_fence(memory_order_seq_cst);
}

static inline void faro_hw_pause(void) {
#if defined(__aarch64__)
    __asm__ volatile("yield");
#elif defined(__x86_64__)
    __asm__ volatile("pause");
#else
    atomic_signal_fence(memory_order_seq_cst);
#endif
}

#endif /* FARO_RT_FREESTANDING_H */
