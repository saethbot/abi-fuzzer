// Variadic calls on AArch64 Windows: a short vector is passed in general-purpose registers, which is
// where `va_arg` looks for it. rustc passes it in `v0`.
// target: aarch64-windows
// rustc: --target=aarch64-pc-windows-msvc
// clang: --target=aarch64-pc-windows-msvc
// result: wrong code
#![no_std]
use core::arch::aarch64::int32x4_t;
unsafe extern "C" {
    fn first_lane(n: i32, ...) -> i32;
}
#[unsafe(no_mangle)]
pub extern "C" fn test(v: &int32x4_t) -> i32 {
    unsafe { first_lane(1, *v) }
}
