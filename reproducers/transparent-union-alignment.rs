// AAPCS64 only looks at the alignment of the members of a struct to assign registers, not at `aligned`
// attributes, so `u` belongs in `x1`. rustc passes it in `x2`, but it does pass `S` itself in `x1`.
// target: aarch64-linux
// rustc: --target=aarch64-unknown-linux-gnu
// clang: --target=aarch64-linux-gnu
// result: wrong code
#![no_std]
#![feature(transparent_unions)]
#[repr(C, align(16))]
#[derive(Clone, Copy)]
pub struct S(i32);
#[repr(transparent)]
pub union U {
    s: S,
}
unsafe extern "C" {
    fn second(a: i32, u: U) -> i32;
}
#[unsafe(no_mangle)]
pub extern "C" fn test() -> i32 {
    unsafe { second(1, U { s: S(2) }) }
}
