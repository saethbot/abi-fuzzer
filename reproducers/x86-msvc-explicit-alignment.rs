// 32-bit MSVC targets: clang passes a struct by pointer if a member has an explicit alignment and the struct is
// aligned to more than 4 bytes, even if the explicit alignment is lower. rustc passes `s` on the stack.
// target: i686-windows-msvc
// rustc: --target=i686-pc-windows-msvc
// clang: --target=i686-pc-windows-msvc
// result: wrong code
#![no_std]
#[repr(C, align(4))]
pub struct A(f64);
#[repr(C)]
pub struct S(A);
unsafe extern "C" {
    fn get(s: S) -> i32;
}
#[unsafe(no_mangle)]
pub extern "C" fn test() -> i32 {
    unsafe { get(S(A(1.0))) }
}
