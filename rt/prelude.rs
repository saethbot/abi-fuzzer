#![no_std]
#![feature(
    abi_avr_interrupt,
    abi_cmse_nonsecure_call,
    abi_custom,
    abi_gpu_kernel,
    abi_msp430_interrupt,
    abi_ptx,
    abi_riscv_interrupt,
    abi_swift,
    abi_vectorcall,
    abi_x86_interrupt,
    arbitrary_self_types,
    arbitrary_self_types_pointers,
    async_closure,
    async_fn_traits,
    async_iterator,
    c_variadic_experimental_arch,
    c_variadic_int128,
    c_variadic_va_arg_safe,
    cmse_nonsecure_entry,
    coerce_unsized,
    complex_numbers,
    core_intrinsics,
    coroutine_trait,
    coroutines,
    dispatch_from_dyn,
    f128,
    f16,
    f16b,
    fn_traits,
    gen_blocks,
    intrinsics,
    link_llvm_intrinsics,
    linkage,
    never_type,
    repr_simd,
    rust_cold_cc,
    rust_preserve_none_cc,
    rust_tail_cc,
    rustc_attrs,
    simd_ffi,
    stmt_expr_attributes,
    sync_unsafe_cell,
    thread_local,
    transparent_unions,
    unboxed_closures,
    unsize,
    unsized_fn_params
)]
// These library features only exist on the architectures that have the type.
#![cfg_attr(any(target_arch = "x86", target_arch = "x86_64"), feature(x87_f80))]
#![cfg_attr(
    any(target_arch = "powerpc", target_arch = "powerpc64"),
    feature(powerpc_ppcf128, stdarch_powerpc)
)]
use core::ffi::VaList;
use core::num::{Complex, f16b};

unsafe extern "C" {
    #[link_name = "abi_check"]
    fn abi_check_word(ok: usize, id: usize);
    fn abi_eq(hi: usize, lo: usize, want_hi: usize, want_lo: usize, id: usize);
    static ABI_ANCHOR: u8;
    fn abi_anchor_fn();
}

#[inline(always)]
unsafe fn abi_check(ok: u32, id: u32) {
    abi_check_word(ok as usize, id as usize)
}

/// Launder a value so that it reaches a register with its upper bits intact; see `rt.h`.
#[inline(always)]
unsafe fn dirty(x: u64) -> u64 {
    core::ptr::read_volatile(&x)
}

/// Compare a widened integer; see `rt.h`.
#[inline(always)]
unsafe fn check_wide(v: u64, want: u64, id: u32) {
    let half = |x: u64| (x & 0xffff_ffff) as usize;
    abi_eq(half(v >> 32), half(v), half(want >> 32), half(want), id as usize)
}

/// Nothing in a test program should panic. If something does, die loudly.
#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop {
        unsafe { core::ptr::write_volatile(core::ptr::without_provenance_mut::<u8>(1), 0) };
    }
}
