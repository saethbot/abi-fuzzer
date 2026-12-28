// "vectorcall" on x86-64 Windows: clang passes `a` in `xmm0`, rustc by pointer, as in other conventions of
// Windows.
// target: x86_64-windows-gnu
// rustc: --target=x86_64-pc-windows-gnu
// clang: --target=x86_64-pc-windows-gnu
// result: wrong code
#![no_std]
#![feature(abi_vectorcall, f128)]
#![allow(improper_ctypes)]
unsafe extern "vectorcall" {
    fn is_two(a: f128, b: f128) -> i32;
}
#[unsafe(no_mangle)]
pub extern "C" fn test() -> i32 {
    unsafe { is_two(2.0, 3.0) }
}
