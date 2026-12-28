// `E` is aligned to 8 bytes, but gets the `BackendRepr` of an `i64`, which is aligned to 4 bytes on
// 32-bit x86. The check of layouts fails, which is only enabled in a rustc with debug assertions:
// "assertion `left == right` failed: alignment mismatch between ABI and layout".
// target: i686-linux
// rustc: --target=i686-unknown-linux-gnu
// result: rustc crashes
#![no_std]
#[repr(align(8))]
pub struct Zst;
#[repr(i64)]
pub enum E {
    A(Zst),
}
pub fn f(_: E) {}
