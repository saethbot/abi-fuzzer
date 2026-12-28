// "fastcall" on 32-bit MSVC targets: a 64-bit integer uses up `ecx` and `edx`, although it is passed on
// the stack. `b` belongs in `ecx`, but rustc passes it on the stack.
// target: i686-windows-msvc
// rustc: --target=i686-pc-windows-msvc
// clang: --target=i686-pc-windows-msvc
// result: wrong code
#![no_std]
unsafe extern "fastcall" {
    fn second(a: i64, b: i32) -> i32;
}
#[unsafe(no_mangle)]
pub extern "C" fn test() -> i32 {
    unsafe { second(1, 2) }
}
