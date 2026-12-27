// Appended when a test uses `Box`. Nothing is ever allocated: boxes are made from pointers to locals,
// so all that is needed is for freeing them to do nothing.
extern crate alloc;
use alloc::boxed::Box;

#[rustc_std_internal_symbol]
unsafe fn __rust_dealloc(_: *mut u8, _: usize, _: usize) {}
