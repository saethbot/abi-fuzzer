// 32-bit Windows returns structs of 1, 2, 4 or 8 bytes in registers. Clang only does so if all members have
// one of these sizes as well, unlike `a` here. rustc only looks at the size of the whole.
// target: i686-windows-msvc
// rustc: --target=i686-pc-windows-msvc
// clang: --target=i686-pc-windows-msvc
// result: wrong code
#![no_std]
#[repr(C)]
pub struct S {
    a: [u8; 3],
    b: u8,
}
unsafe extern "C" {
    fn get() -> S;
}
#[unsafe(no_mangle)]
pub extern "C" fn test() -> i32 {
    unsafe { get().b as i32 }
}
