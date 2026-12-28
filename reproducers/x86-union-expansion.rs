// 32-bit x86: `u` takes up 8 bytes on the stack, but clang only passes one of its members, which has
// 4, so `b` is in a different place. GCC and rustc pass all of `u`.
// target: i686-linux
// rustc: --target=i686-unknown-linux-gnu
// clang: --target=i686-linux-gnu
// result: wrong code
#![no_std]
#[repr(C, align(8))]
pub union U {
    a: i32,
    b: i32,
}
unsafe extern "C" {
    fn second(u: U, b: i32) -> i32;
}
#[unsafe(no_mangle)]
pub extern "C" fn test() -> i32 {
    unsafe { second(U { a: 1 }, 2) }
}
