#ifndef FARO_ARITH_H
#define FARO_ARITH_H

/* Checked integer arithmetic, shared by the hosted and the freestanding runtime. The including
 * header declares faro_trap first. Needs the GCC/Clang overflow builtins. */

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

#endif
