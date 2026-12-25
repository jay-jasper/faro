#ifndef FARO_ARITH_H
#define FARO_ARITH_H

/* Checked integer arithmetic, shared by the hosted and the freestanding runtime. The including
 * header declares faro_trap first. Needs the GCC/Clang overflow builtins. */

/* Every backend rounds after each float operation, so C may not fuse two into one. GCC does not in
 * ISO mode and does not know the pragma. */
#ifdef __clang__
#pragma STDC FP_CONTRACT OFF
#endif

#define FARO_IMPL_CHECKED_OP(NAME, BUILTIN, SUFFIX, T, MSG)                                          \
    static inline T faro_##NAME##_##SUFFIX(T a, T b, const char *file, uint32_t offset) {            \
        T r;                                                                                         \
        if (BUILTIN(a, b, &r)) {                                                                     \
            faro_trap("overflow", MSG, file, offset);                                                \
        }                                                                                            \
        return r;                                                                                    \
    }

#define FARO_IMPL_SIGNED_ARITH(SUFFIX, T, T_MIN)                                                     \
    FARO_IMPL_CHECKED_OP(add, __builtin_add_overflow, SUFFIX, T, "integer addition overflow")        \
    FARO_IMPL_CHECKED_OP(sub, __builtin_sub_overflow, SUFFIX, T, "integer subtraction overflow")     \
    FARO_IMPL_CHECKED_OP(mul, __builtin_mul_overflow, SUFFIX, T, "integer multiplication overflow")  \
    static inline T faro_div_##SUFFIX(T a, T b, const char *file, uint32_t offset) {                 \
        if (b == 0) {                                                                                \
            faro_trap("div_by_zero", "division by zero", file, offset);                              \
        }                                                                                            \
        if (a == (T_MIN) && b == (T)-1) {                                                            \
            faro_trap("overflow", "integer division overflow", file, offset);                        \
        }                                                                                            \
        return (T)(a / b);                                                                           \
    }                                                                                                \
    static inline T faro_rem_##SUFFIX(T a, T b, const char *file, uint32_t offset) {                 \
        if (b == 0) {                                                                                \
            faro_trap("div_by_zero", "remainder by zero", file, offset);                             \
        }                                                                                            \
        if (a == (T_MIN) && b == (T)-1) {                                                            \
            faro_trap("overflow", "integer remainder overflow", file, offset);                       \
        }                                                                                            \
        return (T)(a % b);                                                                           \
    }                                                                                                \
    static inline T faro_neg_##SUFFIX(T a, const char *file, uint32_t offset) {                      \
        if (a == (T_MIN)) {                                                                          \
            faro_trap("overflow", "integer negation overflow", file, offset);                        \
        }                                                                                            \
        return (T)(-a);                                                                              \
    }

#define FARO_IMPL_UNSIGNED_ARITH(SUFFIX, T)                                                          \
    FARO_IMPL_CHECKED_OP(add, __builtin_add_overflow, SUFFIX, T, "unsigned addition overflow")       \
    FARO_IMPL_CHECKED_OP(sub, __builtin_sub_overflow, SUFFIX, T, "unsigned subtraction underflow")   \
    FARO_IMPL_CHECKED_OP(mul, __builtin_mul_overflow, SUFFIX, T, "unsigned multiplication overflow") \
    static inline T faro_div_##SUFFIX(T a, T b, const char *file, uint32_t offset) {                 \
        if (b == 0) {                                                                                \
            faro_trap("div_by_zero", "division by zero", file, offset);                              \
        }                                                                                            \
        return (T)(a / b);                                                                           \
    }                                                                                                \
    static inline T faro_rem_##SUFFIX(T a, T b, const char *file, uint32_t offset) {                 \
        if (b == 0) {                                                                                \
            faro_trap("div_by_zero", "remainder by zero", file, offset);                             \
        }                                                                                            \
        return (T)(a % b);                                                                           \
    }

/* `Hardware.read_reg` and `Hardware.write_reg`. NAME is a literal. */
#if defined(__aarch64__) || defined(__riscv)
#if defined(__riscv)
#define FARO_REG_READ "csrr %0, "
#define FARO_REG_WRITE(NAME) "csrw " NAME ", %0"
#else
#define FARO_REG_READ "mrs %0, "
#define FARO_REG_WRITE(NAME) "msr " NAME ", %0\n\tisb"
#endif
#define faro_read_reg(OUT, NAME)                                                                     \
    do {                                                                                             \
        uintptr_t faro_reg;                                                                          \
        __asm__ volatile(FARO_REG_READ NAME : "=r"(faro_reg) : : "memory");                          \
        (OUT) = faro_reg;                                                                            \
    } while (0)
#define faro_write_reg(NAME, V) __asm__ volatile(FARO_REG_WRITE(NAME) : : "r"((uintptr_t)(V)) : "memory")
#else
#define faro_read_reg(OUT, NAME) faro_trap("hardware", "registers have names on ARM64 and RISC-V only: " NAME, __FILE__, (uint32_t)__LINE__)
#define faro_write_reg(NAME, V) ((void)(V), faro_trap("hardware", "registers have names on ARM64 and RISC-V only: " NAME, __FILE__, (uint32_t)__LINE__))
#endif

static inline uint64_t faro_f64_to_bits(double x) {
    union { double d; uint64_t u; } v;
    v.d = x;
    return v.u;
}
static inline double faro_f64_from_bits(uint64_t u) {
    union { double d; uint64_t u; } v;
    v.u = u;
    return v.d;
}
static inline uint32_t faro_f32_to_bits(float x) {
    union { float f; uint32_t u; } v;
    v.f = x;
    return v.u;
}
static inline float faro_f32_from_bits(uint32_t u) {
    union { float f; uint32_t u; } v;
    v.u = u;
    return v.f;
}

FARO_IMPL_SIGNED_ARITH(i8, int8_t, INT8_MIN)
FARO_IMPL_SIGNED_ARITH(i16, int16_t, INT16_MIN)
FARO_IMPL_SIGNED_ARITH(i32, int32_t, INT32_MIN)
FARO_IMPL_SIGNED_ARITH(i64, int64_t, INT64_MIN)
FARO_IMPL_SIGNED_ARITH(isize, intptr_t, INTPTR_MIN)

FARO_IMPL_UNSIGNED_ARITH(u8, uint8_t)
FARO_IMPL_UNSIGNED_ARITH(u16, uint16_t)
FARO_IMPL_UNSIGNED_ARITH(u32, uint32_t)
FARO_IMPL_UNSIGNED_ARITH(u64, uint64_t)
FARO_IMPL_UNSIGNED_ARITH(usize, size_t)

#undef FARO_IMPL_CHECKED_OP
#undef FARO_IMPL_SIGNED_ARITH
#undef FARO_IMPL_UNSIGNED_ARITH

static inline double faro_f64_from_f32(float v) {
    return (double)v;
}

/* Float to integer drops the fraction and traps when the result does not fit; NaN never fits. LO and
 * HI are the nearest doubles that are already out of range. */
#define FARO_IMPL_FROM_F64(SUFFIX, T, LO, HI)                                                        \
    static inline T faro_##SUFFIX##_from_f64(double v, const char *file, uint32_t offset) {          \
        if (!(v > (LO) && v < (HI))) {                                                               \
            faro_trap("overflow", "float does not fit the integer type", file, offset);              \
        }                                                                                            \
        return (T)v;                                                                                 \
    }

FARO_IMPL_FROM_F64(i8, int8_t, -129.0, 128.0)
FARO_IMPL_FROM_F64(i16, int16_t, -32769.0, 32768.0)
FARO_IMPL_FROM_F64(i32, int32_t, -2147483649.0, 2147483648.0)
FARO_IMPL_FROM_F64(i64, int64_t, -9223372036854777856.0, 9223372036854775808.0)
FARO_IMPL_FROM_F64(isize, intptr_t, (double)INTPTR_MIN - 1025.0, (double)INTPTR_MAX + 1.0)
FARO_IMPL_FROM_F64(u8, uint8_t, -1.0, 256.0)
FARO_IMPL_FROM_F64(u16, uint16_t, -1.0, 65536.0)
FARO_IMPL_FROM_F64(u32, uint32_t, -1.0, 4294967296.0)
FARO_IMPL_FROM_F64(u64, uint64_t, -1.0, 18446744073709551616.0)
FARO_IMPL_FROM_F64(usize, size_t, -1.0, (double)SIZE_MAX + 1.0)

#endif
