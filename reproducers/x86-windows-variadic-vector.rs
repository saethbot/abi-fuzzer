// A vector as a named argument of a variadic function on 32-bit Windows: clang marks it as `inreg` and rustc
// does not, and LLVM only passes it in `xmm0` with that.
// target: i686-windows-msvc
// rustc: --target=i686-pc-windows-msvc
// clang: --target=i686-pc-windows-msvc
// result: wrong code
#![no_std]
#![feature(simd_ffi)]
use core::arch::x86::__m128i;
unsafe extern "C" {
    fn first_lane(v: __m128i, ...) -> i32;
}
#[unsafe(no_mangle)]
pub extern "C" fn test(v: &__m128i) -> i32 {
    unsafe { first_lane(*v) }
}
