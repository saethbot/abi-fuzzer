// x86-64: a vector of one `double` has the class SSE according to the psABI, so rustc passes it in `xmm0`. GCC
// passes it in memory, and clang does so to be compatible with GCC.
// target: x86_64-linux
// rustc: --target=x86_64-unknown-linux-gnu
// clang: --target=x86_64-linux-gnu
// result: wrong code
#![no_std]
#![feature(repr_simd)]
#![allow(internal_features)]
#[repr(simd)]
#[derive(Clone, Copy)]
pub struct V([f64; 1]);
#[repr(C)]
#[derive(Clone, Copy)]
pub struct S(V);
unsafe extern "C" {
    fn get(s: S) -> i32;
}
#[unsafe(no_mangle)]
pub extern "C" fn test(s: &S) -> i32 {
    unsafe { get(*s) }
}
