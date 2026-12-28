// "vectorcall" on 32-bit x86: the seventh vector is passed by pointer. On Windows, rustc does so since
// rust-lang/rust#166363, but on other systems it still passes the vector itself on the stack.
// target: i686-linux
// rustc: --target=i686-unknown-linux-gnu
// clang: --target=i686-linux-gnu -msse2
// result: wrong code
#![no_std]
#![feature(abi_vectorcall, simd_ffi)]
#![allow(improper_ctypes)]
use core::arch::x86::__m128 as V;
unsafe extern "vectorcall" {
    fn last(a: V, b: V, c: V, d: V, e: V, f: V, g: V) -> i32;
}
#[unsafe(no_mangle)]
pub extern "C" fn test(v: &V) -> i32 {
    unsafe { last(*v, *v, *v, *v, *v, *v, *v) }
}
