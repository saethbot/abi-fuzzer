#[cfg(target_arch = "powerpc")]
use core::arch::powerpc::ppcf128;
#[cfg(target_arch = "powerpc64")]
use core::arch::powerpc64::ppcf128;

#[inline(always)]
unsafe fn mk_ppcf128(hi: u64, lo: u64) -> ppcf128 {
    core::mem::transmute::<[u64; 2], ppcf128>([hi, lo])
}
#[inline(always)]
unsafe fn is_ppcf128(v: ppcf128, hi: u64, lo: u64) -> bool {
    let b = core::mem::transmute::<ppcf128, [u64; 2]>(v);
    let [a, c] = b;
    a == hi && c == lo
}
