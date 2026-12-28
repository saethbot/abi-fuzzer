// The Swift calling convention passes the members of a small struct separately, here in `w0` and `s0`.
// rustc uses the rules of C, and passes both in `x0`.
// target: aarch64-darwin
// rustc: --target=aarch64-apple-darwin
// clang: --target=arm64-apple-macosx11.0
// result: wrong code
#![no_std]
#![feature(abi_swift)]
#[repr(C)]
pub struct S(i32, f32);
unsafe extern "Swift" {
    fn second(s: S) -> i32;
}
#[unsafe(no_mangle)]
pub extern "C" fn test() -> i32 {
    unsafe { second(S(1, 2.0)) }
}
