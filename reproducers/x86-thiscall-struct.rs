// "thiscall": clang passes a small struct in `ecx` if it is the first argument, rustc on the stack.
// On Linux, where the compilers behave the same, GCC agrees with rustc.
// target: i686-windows-msvc
// rustc: --target=i686-pc-windows-msvc
// clang: --target=i686-pc-windows-msvc
// result: wrong code
#![no_std]
#[repr(C)]
pub struct S(i32);
unsafe extern "thiscall" {
    fn get(s: S) -> i32;
}
#[unsafe(no_mangle)]
pub extern "C" fn test() -> i32 {
    unsafe { get(S(1)) }
}
