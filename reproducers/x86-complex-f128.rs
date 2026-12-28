// 32-bit x86 Linux: rustc aligns `_Complex __float128` to 16 bytes on the stack, like GCC. Clang aligns it to
// 4, although it does align `__float128` to 16.
// target: i686-linux
// rustc: --target=i686-unknown-linux-gnu
// clang: --target=i686-linux-gnu -msse2
// result: wrong code
#![no_std]
#![feature(complex_numbers, f128)]
#![allow(improper_ctypes)]
use core::num::Complex;
unsafe extern "C" {
    fn is_two(a: i32, b: Complex<f128>) -> i32;
}
#[unsafe(no_mangle)]
pub extern "C" fn test() -> i32 {
    unsafe { is_two(1, Complex::new(2.0, 2.0)) }
}
