// "vectorcall": a struct of up to four floats, doubles or vectors is passed in one SSE register per
// member. rustc treats it like any other struct: here, `p` is passed in `rcx`.
// target: x86_64-windows-msvc
// rustc: --target=x86_64-pc-windows-msvc
// clang: --target=x86_64-pc-windows-msvc
// result: wrong code
#![no_std]
#![feature(abi_vectorcall)]
#[repr(C)]
pub struct P {
    x: f32,
    y: f32,
}
unsafe extern "vectorcall" {
    fn y(p: P) -> i32;
}
#[unsafe(no_mangle)]
pub extern "C" fn test() -> i32 {
    unsafe { y(P { x: 1.0, y: 2.0 }) }
}
