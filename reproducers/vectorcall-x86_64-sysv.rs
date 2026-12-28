// "vectorcall" on x86-64 systems other than Windows: clang passes a struct of 16 bytes in two registers, as in
// the System V ABI. rustc passes it by pointer, as on Windows.
// target: x86_64-linux
// rustc: --target=x86_64-unknown-linux-gnu
// clang: --target=x86_64-linux-gnu
// result: wrong code
#![no_std]
#![feature(abi_vectorcall)]
#[repr(C)]
pub struct S(i64, i64);
unsafe extern "vectorcall" {
    #[link_name = "\x01second"]
    fn second(s: S) -> i32;
}
#[unsafe(no_mangle)]
pub extern "C" fn test() -> i32 {
    unsafe { second(S(1, 2)) }
}
