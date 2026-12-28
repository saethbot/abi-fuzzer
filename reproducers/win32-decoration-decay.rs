// "stdcall" on 32-bit Windows: the `@n` suffix of a symbol counts the bytes of the arguments. A struct with
// this attribute is passed as a pointer, but rustc counts the struct: `_first@16` instead of `_first@4`.
// The attribute exists for `VaList`, which does not need it on Windows.
// target: i686-windows-msvc
// rustc: --target=i686-pc-windows-msvc
// clang: --target=i686-pc-windows-msvc
// result: undefined symbol
#![no_std]
#![feature(rustc_attrs)]
#![allow(internal_features)]
#[repr(C)]
#[rustc_pass_indirectly_in_non_rustic_abis]
pub struct S([i32; 4]);
unsafe extern "stdcall" {
    fn first(s: S) -> i32;
}
#[unsafe(no_mangle)]
pub extern "C" fn test() -> i32 {
    unsafe { first(S([1, 2, 3, 4])) }
}
