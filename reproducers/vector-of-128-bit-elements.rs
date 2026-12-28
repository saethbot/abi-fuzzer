// A vector of one 128-bit integer: rustc passes `<1 x i128>` to LLVM, which uses two integer registers. Clang
// passes `<2 x i64>`, which goes in `xmm0`, like GCC.
// target: x86_64-linux
// rustc: --target=x86_64-unknown-linux-gnu
// clang: --target=x86_64-linux-gnu
// result: wrong code
#![no_std]
#![feature(repr_simd, simd_ffi)]
#![allow(internal_features)]
#[repr(simd)]
#[derive(Clone, Copy)]
pub struct V([i128; 1]);
unsafe extern "C" {
    fn low(v: V) -> i32;
}
#[unsafe(no_mangle)]
pub extern "C" fn test(v: &V) -> i32 {
    unsafe { low(*v) }
}
