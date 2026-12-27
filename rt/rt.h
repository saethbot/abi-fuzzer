// Shared by the runtime and every generated C file. Freestanding: no libc headers.
#ifndef ABI_RT_H
#define ABI_RT_H

typedef signed char i8;
typedef unsigned char u8;
typedef short i16;
typedef unsigned short u16;
#if __SIZEOF_INT__ == 2
typedef long i32;
typedef unsigned long u32;
#else
typedef int i32;
typedef unsigned int u32;
#endif
typedef long long i64;
typedef unsigned long long u64;
#ifdef __SIZEOF_INT128__
typedef __int128 i128;
typedef unsigned __int128 u128;
#endif

// Record the outcome of check `id`. Implemented in rt.c; called from both languages. It only takes
// `u32`s so that it does not itself depend on anything the fuzzer is testing.
// The runtime's own functions take whole registers. With narrower parameters, they would depend on the
// very rules about extending arguments that are being tested.
typedef __UINTPTR_TYPE__ word;
extern void abi_check(word ok, word id);
// Compare a 64-bit value given in halves. Integers are widened to 64 bits before being passed here.
// The compiler has to actually do that, and it skips the instruction if it believes that the ABI
// already guarantees extension. A plain `x == 5` would be narrowed to the bits that matter, and so
// would not notice garbage in the upper bits of the register.
extern void abi_eq(word hi, word lo, word want_hi, word want_lo, word id);
#define check_wide(v, hi, lo, id) abi_eq((u32)((u64)(i64)(v) >> 32), (u32)(u64)(i64)(v), hi, lo, id)
extern const u8 ABI_ANCHOR;
extern void abi_anchor_fn(void);

// Reads its argument back through a volatile, so the compiler has to materialise the full 64-bit
// pattern. Truncating the result leaves garbage in the upper register bits, which is what exposes a
// missing sign- or zero-extension.
static inline __attribute__((always_inline)) u64 dirty(u64 x) {
  volatile u64 v = x;
  return v;
}

#define DEF_BITS(NAME, TY, BITS)                                                                   \
  static inline __attribute__((always_inline)) TY mk_##NAME(BITS b) {                              \
    TY r;                                                                                          \
    __builtin_memcpy(&r, &b, sizeof(r));                                                           \
    return r;                                                                                      \
  }                                                                                                \
  static inline __attribute__((always_inline)) u32 is_##NAME(TY v, BITS b) {                       \
    BITS r;                                                                                        \
    __builtin_memcpy(&r, &v, sizeof(r));                                                           \
    return r == b;                                                                                 \
  }

DEF_BITS(f32, float, u32)
#if __SIZEOF_DOUBLE__ == 8
DEF_BITS(f64, double, u64)
#endif
#ifdef HAVE_F16
DEF_BITS(f16, _Float16, u16)
#endif
#ifdef HAVE_BF16
DEF_BITS(bf16, __bf16, u16)
#endif

#if __BYTE_ORDER__ == __ORDER_BIG_ENDIAN__
#define HILO(hi, lo) {hi, lo}
#else
#define HILO(hi, lo) {lo, hi}
#endif

#ifdef F128_TY
typedef F128_TY f128_t;
#define mk_f128(hi, lo)                                                                            \
  ({                                                                                               \
    u64 w[2] = HILO(hi, lo);                                                                       \
    f128_t r;                                                                                      \
    __builtin_memcpy(&r, w, 16);                                                                   \
    r;                                                                                             \
  })
#define is_f128(v, hi, lo)                                                                         \
  ({                                                                                               \
    f128_t t = (v);                                                                                \
    u64 e[2] = HILO(hi, lo), g[2];                                                                 \
    __builtin_memcpy(g, &t, 16);                                                                   \
    (u32)(e[0] == g[0] && e[1] == g[1]);                                                           \
  })
#endif

#ifdef HAVE_PPCF128
typedef __ibm128 ppcf128_t;
#define mk_ppcf128(hi, lo)                                                                         \
  ({                                                                                               \
    u64 w[2] = {hi, lo};                                                                           \
    ppcf128_t r;                                                                                   \
    __builtin_memcpy(&r, w, 16);                                                                   \
    r;                                                                                             \
  })
#define is_ppcf128(v, hi, lo)                                                                      \
  ({                                                                                               \
    ppcf128_t t = (v);                                                                             \
    u64 e[2] = {hi, lo}, g[2];                                                                     \
    __builtin_memcpy(g, &t, 16);                                                                   \
    (u32)(e[0] == g[0] && e[1] == g[1]);                                                           \
  })
#endif

#ifdef HAVE_F80
_Static_assert(__LDBL_MANT_DIG__ == 64, "long double is not the x87 type");
typedef long double f80_t;
#define mk_f80(hi, lo)                                                                             \
  ({                                                                                               \
    union {                                                                                        \
      struct {                                                                                     \
        u64 l;                                                                                     \
        u16 h;                                                                                     \
      } s;                                                                                         \
      f80_t f;                                                                                     \
    } u;                                                                                           \
    u.s.l = lo;                                                                                    \
    u.s.h = hi;                                                                                    \
    u.f;                                                                                           \
  })
#define is_f80(v, hi, lo)                                                                          \
  ({                                                                                               \
    union {                                                                                        \
      struct {                                                                                     \
        u64 l;                                                                                     \
        u16 h;                                                                                     \
      } s;                                                                                         \
      f80_t f;                                                                                     \
    } u;                                                                                           \
    u.f = (v);                                                                                     \
    (u32)(u.s.l == lo && u.s.h == hi);                                                             \
  })
#endif

#endif
