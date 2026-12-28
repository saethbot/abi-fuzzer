// "vectorcall" on 32-bit x86: clang marks an `f128` as `inreg`, rustc does not. LLVM passes it on the
// stack without that, and otherwise in integer registers and on the stack.
// target: i686-linux
// rustc: --target=i686-unknown-linux-gnu
// clang: --target=i686-linux-gnu -msse2
// result: wrong code
#![no_std]
#![feature(abi_vectorcall, f128)]
#![allow(improper_ctypes)]
unsafe extern "vectorcall" {
    fn is_two(a: f128) -> i32;
}
#[unsafe(no_mangle)]
pub extern "C" fn test() -> i32 {
    unsafe { is_two(2.0) }
}
