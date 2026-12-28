// 32-bit Windows returns structs of 8 bytes in `eax` and `edx`, but not if they contain a vector of 8 bytes,
// according to clang. rustc returns `S` in these registers.
// target: i686-windows-msvc
// rustc: --target=i686-pc-windows-msvc
// clang: --target=i686-pc-windows-msvc
// result: wrong code
#![no_std]
#![feature(repr_simd)]
#![allow(internal_features)]
#[repr(simd)]
pub struct V([i32; 2]);
#[repr(C)]
pub struct S(V);
unsafe extern "C" {
    fn get() -> S;
}
#[unsafe(no_mangle)]
pub extern "C" fn test(out: &mut S) {
    *out = unsafe { get() };
}
