#[cfg(target_arch = "x86")]
use core::arch::x86::x87_f80;
#[cfg(target_arch = "x86_64")]
use core::arch::x86_64::x87_f80;

#[repr(C)]
#[derive(Clone, Copy)]
struct F80Bits {
    lo: u64,
    hi: u16,
}
union F80Union {
    f: x87_f80,
    b: F80Bits,
}
#[inline(always)]
unsafe fn mk_f80(hi: u16, lo: u64) -> x87_f80 {
    F80Union { b: F80Bits { lo, hi } }.f
}
#[inline(always)]
unsafe fn is_f80(v: x87_f80, hi: u16, lo: u64) -> bool {
    let b = F80Union { f: v }.b;
    b.lo == lo && b.hi == hi
}
