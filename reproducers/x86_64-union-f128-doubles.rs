// x86-64: both eightbytes of `U` have the class SSE, so it is passed in `xmm0` and `xmm1`. GCC and rustc do
// that, but clang passes the first half in `rdi`.
// target: x86_64-linux
// rustc: --target=x86_64-unknown-linux-gnu
// clang: --target=x86_64-linux-gnu
// result: wrong code
#![no_std]
#![feature(f128)]
#[repr(C)]
pub union U {
    q: f128,
    d: [f64; 2],
}
unsafe extern "C" {
    fn first(u: U) -> i32;
}
#[unsafe(no_mangle)]
pub extern "C" fn test() -> i32 {
    unsafe { first(U { d: [1.0, 2.0] }) }
}
