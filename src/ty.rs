//! The type model: FFI-safe types that can be spelled in both Rust and C, plus values of them.
//!
//! Everything the fuzzer passes across the language boundary is a [`Ty`]. The model is deliberately
//! syntactic rather than layout-based: ABI code looks at how a type is *written* (is it a union, is
//! it transparent, was the alignment requested explicitly, ...), so that is what gets mutated.

use serde::{Deserialize, Serialize};

use crate::rng::Rng;

/// Scalars. Which ones exist on a given target is probed by `prepare`, not assumed.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug, Serialize, Deserialize)]
pub enum Sc {
    I8,
    U8,
    I16,
    U16,
    I32,
    U32,
    I64,
    U64,
    I128,
    U128,
    Bool,
    F16,
    Bf16,
    F32,
    F64,
    F128,
    F80,
    PpcF128,
    Ptr,
    /// `Option<&u8>`: a niche-encoded nullable pointer.
    OptRef,
    /// `Option<extern "C" fn()>`.
    OptFn,
    /// `NonZero<u32>`: transparent, with a restricted validity range.
    NonZero,
}

pub const ALL_SCALARS: &[Sc] = {
    use Sc::*;
    &[
        I8, U8, I16, U16, I32, U32, I64, U64, I128, U128, Bool, F16, Bf16, F32, F64, F128, F80,
        PpcF128, Ptr, OptRef, OptFn, NonZero,
    ]
};

impl Sc {
    /// Storage size in bytes, given the target's pointer width. For `F80` this is the padded size
    /// on x86_64; it is only used to keep generated types reasonably small.
    pub fn size(self, ptr: u32) -> u32 {
        use Sc::*;
        match self {
            I8 | U8 | Bool => 1,
            I16 | U16 | F16 | Bf16 => 2,
            I32 | U32 | F32 | NonZero => 4,
            I64 | U64 | F64 => 8,
            I128 | U128 | F128 | F80 | PpcF128 => 16,
            Ptr | OptRef | OptFn => ptr,
        }
    }

    pub fn is_int(self) -> bool {
        use Sc::*;
        matches!(self, I8 | U8 | I16 | U16 | I32 | U32 | I64 | U64 | I128 | U128)
    }

    pub fn is_float(self) -> bool {
        use Sc::*;
        matches!(self, F16 | Bf16 | F32 | F64 | F128 | F80 | PpcF128)
    }
}

/// The representation of an `enum`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub enum ERepr {
    C,
    U8,
    I16,
    U32,
    I64,
}

#[derive(Clone, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub enum Ty {
    S(Sc),
    /// `#[repr(simd)]` / `__attribute__((vector_size))`.
    Vector(Sc, u16),
    /// `core::num::Complex<T>` / `_Complex T`.
    Complex(Sc),
    /// A fieldless enum with `n` variants.
    CEnum(ERepr, u8),
    Struct(Agg),
    Union(Agg),
    /// `#[repr(transparent)]`. C has no equivalent, so there it is spelled as the inner type. `zsts`
    /// selects one of several combinations of fields without a size.
    Transparent { inner: Box<Ty>, zsts: u8, union: bool },
    /// Only ever appears inside an aggregate, as in C.
    Array(Box<Ty>, u16),
    /// An enum with fields. C uses the equivalent tagged union from the Rust reference.
    Data(ERepr, Vec<Vec<Ty>>),
}

#[derive(Clone, PartialEq, Eq, Hash, Debug, Default, Serialize, Deserialize)]
pub struct Agg {
    pub f: Vec<Ty>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub packed: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub align: Option<u16>,
    /// `#[rustc_pass_indirectly_in_non_rustic_abis]`, which mimics C's array-to-pointer decay. The C
    /// side declares the parameter as `T x[1]`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub decay: bool,
}

/// A value of some [`Ty`]. The structure mirrors the type; scalars are stored as raw bits.
#[derive(Clone, Debug)]
pub enum Val {
    Bits(u128),
    Fields(Vec<Val>),
    /// Active union field or enum variant, and its contents.
    Variant(usize, Vec<Val>),
}

/// What the generator may use on a particular target.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Palette {
    pub scalars: Vec<Sc>,
    pub complex: Vec<Sc>,
    /// Vector element types and total sizes in bytes.
    pub vectors: Vec<(Sc, u16)>,
    /// Vectors that can only be passed as part of a struct, because the target has no registers for
    /// them. The ABI code still has to decide what to do with such structs.
    #[serde(default)]
    pub nested_vectors: Vec<(Sc, u16)>,
    /// Types for which Rust implements `VaArgSafe`.
    pub va_scalars: Vec<Sc>,
    pub va_complex: Vec<Sc>,
    /// Whether this is an MSVC target, where a few types have a different layout in C and Rust, so
    /// that they cannot be exchanged at all (<https://github.com/rust-lang/rust/issues/81996>):
    /// empty structs have a size, and packing does not reduce the alignment of vectors.
    #[serde(default)]
    pub msvc: bool,
}

/// Upper bound on the size of any one argument. Large enough to pass every "too big for registers"
/// threshold (the largest is 64 bytes, for AVX-512 and 4 x 128-bit homogeneous aggregates).
pub const MAX_SIZE: u32 = 160;

impl Ty {
    /// `(size, align)` under C layout rules. This is only an approximation used for sizing (exact
    /// layouts are compared between the compilers at run time).
    pub fn layout(&self, ptr: u32) -> (u32, u32) {
        let up = |x: u32, a: u32| x.div_ceil(a) * a;
        let finish = |mut size: u32, mut al: u32, g: &Agg| {
            if let Some(a) = g.align {
                al = al.max(a as u32);
            }
            size = up(size, al);
            (size, al)
        };
        match self {
            Ty::S(s) => (s.size(ptr), s.size(ptr)),
            Ty::Vector(_, n) => (*n as u32, *n as u32),
            Ty::Complex(s) => (2 * s.size(ptr), s.size(ptr)),
            Ty::CEnum(r, _) => (r.size(), r.size()),
            Ty::Struct(g) => {
                let (mut off, mut al) = (0, 1);
                for f in &g.f {
                    let (s, mut a) = f.layout(ptr);
                    if let Some(p) = g.packed {
                        a = a.min(p as u32);
                    }
                    off = up(off, a) + s;
                    al = al.max(a);
                }
                finish(off, al, g)
            }
            Ty::Union(g) => {
                let (mut size, mut al) = (0, 1);
                for f in &g.f {
                    let (s, mut a) = f.layout(ptr);
                    if let Some(p) = g.packed {
                        a = a.min(p as u32);
                    }
                    size = size.max(s);
                    al = al.max(a);
                }
                finish(size, al, g)
            }
            Ty::Transparent { inner, .. } => inner.layout(ptr),
            Ty::Array(t, n) => {
                let (s, a) = t.layout(ptr);
                (s * *n as u32, a)
            }
            Ty::Data(r, vs) => {
                let (mut size, mut al) = (r.size(), r.size());
                for v in vs {
                    let g = Agg { f: v.clone(), ..Agg::default() };
                    let (s, a) = Ty::Struct(g).layout(ptr);
                    size = size.max(up(r.size(), a) + s);
                    al = al.max(a);
                }
                (up(size, al), al)
            }
        }
    }

    /// Whether the type contains an explicit alignment anywhere. Rust rejects those inside packed
    /// types.
    fn has_align(&self) -> bool {
        match self {
            Ty::Struct(g) | Ty::Union(g) => g.align.is_some() || g.f.iter().any(Ty::has_align),
            Ty::Transparent { inner, .. } | Ty::Array(inner, _) => inner.has_align(),
            Ty::Data(_, vs) => vs.iter().flatten().any(Ty::has_align),
            // `x87_f80` and friends are over-aligned structs in core.
            Ty::S(Sc::F80 | Sc::PpcF128) | Ty::Complex(Sc::F80 | Sc::PpcF128) => true,
            _ => false,
        }
    }

    /// Total number of leaves, to bound program size.
    pub fn leaves(&self) -> usize {
        match self {
            Ty::S(_) | Ty::CEnum(..) => 1,
            Ty::Complex(_) => 2,
            Ty::Vector(..) => 4,
            Ty::Struct(g) | Ty::Union(g) => g.f.iter().map(Ty::leaves).sum::<usize>() + 1,
            Ty::Transparent { inner, .. } => inner.leaves(),
            Ty::Array(t, n) => t.leaves() * *n as usize,
            Ty::Data(_, vs) => vs.iter().flatten().map(Ty::leaves).sum::<usize>() + 1,
        }
    }

    /// Is every part of this type available in `p`, and is the type well-formed in both languages?
    pub fn allowed(&self, p: &Palette) -> bool {
        self.allowed_at(p, true)
    }

    fn allowed_at(&self, p: &Palette, top: bool) -> bool {
        let inside = |t: &Ty| t.allowed_at(p, false);
        match self {
            Ty::S(s) => p.scalars.contains(s),
            Ty::Vector(s, n) => {
                p.vectors.contains(&(*s, *n)) || !top && p.nested_vectors.contains(&(*s, *n))
            }
            Ty::Complex(s) => p.complex.contains(s),
            Ty::CEnum(_, n) => *n > 0,
            Ty::Struct(g) | Ty::Union(g) => {
                let is_union = matches!(self, Ty::Union(_));
                g.f.iter().all(inside)
                    // The attribute exists for `va_list`, which is never empty.
                    && !(g.decay && self.layout(8).0 == 0)
                    // Rust: no empty unions, no align + packed, no align inside packed.
                    && !(is_union && g.f.is_empty())
                    && !(g.packed.is_some() && g.align.is_some())
                    && !(g.packed.is_some() && g.f.iter().any(Ty::has_align))
                    && g.f.iter().all(|t| !t.decays())
                    && !(p.msvc && self.layout(8).0 == 0)
                    && !(p.msvc && g.packed.is_some() && self.any(&|t| matches!(t, Ty::Vector(..))))
            }
            Ty::Transparent { inner, .. } => {
                inner.allowed_at(p, top) && !matches!(**inner, Ty::Array(..)) && !inner.decays()
            }
            Ty::Array(t, n) => inside(t) && !t.decays() && !(p.msvc && *n == 0),
            Ty::Data(_, vs) => {
                !vs.is_empty()
                    && !(p.msvc && vs.iter().any(|v| v.is_empty()))
                    && vs.iter().flatten().all(|t| inside(t) && !t.decays())
            }
        }
    }

    /// Does `pred` hold for this type or anything inside it?
    pub fn any(&self, pred: &dyn Fn(&Ty) -> bool) -> bool {
        pred(self)
            || match self {
                Ty::Struct(g) | Ty::Union(g) => g.f.iter().any(|t| t.any(pred)),
                Ty::Transparent { inner, .. } | Ty::Array(inner, _) => inner.any(pred),
                Ty::Data(_, vs) => vs.iter().flatten().any(|t| t.any(pred)),
                _ => false,
            }
    }

    /// The type with transparent wrappers removed.
    pub fn peel(&self) -> &Ty {
        match self {
            Ty::Transparent { inner, .. } => inner.peel(),
            t => t,
        }
    }

    /// Passed as an aggregate in C: a struct, union, or an enum with fields.
    pub fn is_agg(&self) -> bool {
        match self.peel() {
            Ty::Struct(_) | Ty::Union(_) => true,
            Ty::Data(_, vs) => vs.iter().any(|v| !v.is_empty()),
            _ => false,
        }
    }

    pub fn decays(&self) -> bool {
        matches!(self, Ty::Struct(g) if g.decay)
    }

    /// Can this be passed through C's `...` without a default argument promotion changing its type?
    pub fn va_ok(&self) -> bool {
        use Sc::*;
        match self {
            Ty::S(s) => !matches!(s, I8 | U8 | I16 | U16 | Bool | F16 | Bf16 | F32),
            Ty::CEnum(r, _) => r.size() >= 4,
            // `va_arg` on an array parameter type is not expressible.
            Ty::Struct(g) => !g.decay,
            Ty::Transparent { inner, .. } => inner.va_ok(),
            _ => true,
        }
    }

    /// Does Rust's `VaArgSafe` cover this type, so that Rust can read it out of a `VaList`?
    pub fn va_safe(&self, p: &Palette) -> bool {
        match self {
            Ty::S(s) => p.va_scalars.contains(s),
            Ty::Complex(s) => p.va_complex.contains(s),
            _ => false,
        }
    }

    pub fn gen_val(&self, r: &mut Rng) -> Val {
        match self {
            Ty::S(s) => Val::Bits(scalar_bits(*s, r)),
            Ty::Vector(s, n) => {
                let lanes = *n as u32 / s.size(8);
                Val::Fields((0..lanes).map(|_| Val::Bits(scalar_bits(*s, r))).collect())
            }
            Ty::Complex(s) => {
                Val::Fields((0..2).map(|_| Val::Bits(scalar_bits(*s, r))).collect())
            }
            Ty::CEnum(_, n) => Val::Variant(r.below(*n as usize), vec![]),
            Ty::Struct(g) => Val::Fields(g.f.iter().map(|t| t.gen_val(r)).collect()),
            Ty::Union(g) => {
                let i = r.below(g.f.len());
                Val::Variant(i, vec![g.f[i].gen_val(r)])
            }
            Ty::Transparent { inner, .. } => inner.gen_val(r),
            Ty::Array(t, n) => Val::Fields((0..*n).map(|_| t.gen_val(r)).collect()),
            Ty::Data(_, vs) => {
                let i = r.below(vs.len());
                Val::Variant(i, vs[i].iter().map(|t| t.gen_val(r)).collect())
            }
        }
    }

    /// A short structural description with field counts and values erased, used to group findings.
    pub fn shape(&self) -> String {
        let list = |f: &[Ty]| f.iter().map(Ty::shape).collect::<Vec<_>>().join(",");
        let attrs = |g: &Agg| {
            let mut s = String::new();
            if let Some(p) = g.packed {
                s += &format!("@packed{p}");
            }
            if let Some(a) = g.align {
                s += &format!("@align{a}");
            }
            if g.decay {
                s += "@decay";
            }
            s
        };
        match self {
            Ty::S(s) => format!("{s:?}").to_lowercase(),
            Ty::Vector(s, n) => format!("vec{n}<{}>", Ty::S(*s).shape()),
            Ty::Complex(s) => format!("complex<{}>", Ty::S(*s).shape()),
            Ty::CEnum(r, n) => format!("cenum{r:?}#{n}"),
            Ty::Struct(g) => format!("struct{}{{{}}}", attrs(g), list(&g.f)),
            Ty::Union(g) => format!("union{}{{{}}}", attrs(g), list(&g.f)),
            Ty::Transparent { inner, zsts, union } => {
                format!("transparent{}{}<{}>", if *union { "U" } else { "" }, zsts, inner.shape())
            }
            Ty::Array(t, n) => format!("[{};{n}]", t.shape()),
            Ty::Data(r, vs) => format!(
                "enum{r:?}{{{}}}",
                vs.iter().map(|v| format!("({})", list(v))).collect::<Vec<_>>().join("|")
            ),
        }
    }
}

impl ERepr {
    pub fn size(self) -> u32 {
        match self {
            ERepr::U8 => 1,
            ERepr::I16 => 2,
            ERepr::C | ERepr::U32 => 4,
            ERepr::I64 => 8,
        }
    }
}

/// Bits for a scalar. Values are biased towards patterns that expose extension bugs (sign bit set,
/// upper half differing from lower half). Floats are always finite and normal: C itself does not
/// preserve signalling NaNs through the x87 stack, so those would be false positives.
fn scalar_bits(s: Sc, r: &mut Rng) -> u128 {
    let raw = (r.next() as u128) << 64 | r.next() as u128;
    let int = |bits: u32, r: &mut Rng| {
        let mask = if bits == 128 { u128::MAX } else { (1 << bits) - 1 };
        let v = raw & mask;
        // Three times out of four, force the top bit.
        if r.chance(3, 4) { v | 1 << (bits - 1) } else { v }
    };
    // Build a float with a mid-range exponent and a random mantissa.
    let float = |bits: u32, mant: u32, raw: u128| {
        let sign = (raw >> 127) & 1;
        let exp_bits = bits - 1 - mant;
        let bias = (1u128 << (exp_bits - 1)) - 1;
        let exp = bias + (raw >> 100) % (bias / 2).max(1);
        let m = raw & ((1 << mant) - 1);
        sign << (bits - 1) | exp << mant | m
    };
    match s {
        Sc::I8 | Sc::U8 => int(8, r),
        Sc::I16 | Sc::U16 => int(16, r),
        Sc::I32 | Sc::U32 => int(32, r),
        Sc::I64 | Sc::U64 => int(64, r),
        Sc::I128 | Sc::U128 => int(128, r),
        Sc::Bool => raw & 1,
        Sc::F16 => float(16, 10, raw),
        Sc::Bf16 => float(16, 7, raw),
        Sc::F32 => float(32, 23, raw),
        Sc::F64 => float(64, 52, raw),
        Sc::F128 => float(128, 112, raw),
        // sign/exponent in bits 64..80, explicit integer bit in bit 63.
        Sc::F80 => {
            let mant = raw as u64 as u128 | 1 << 63;
            let exp = 16383 + (raw >> 100) % 1000;
            ((raw >> 127) << 15 | exp) << 64 | mant
        }
        // High half is the leading double. Keep it canonical: |lo| is at most half an ulp of hi.
        Sc::PpcF128 => {
            let hi = float(64, 52, raw);
            let lo = float(64, 52, raw >> 8) & !(0x7ff << 52) | (0x3ff - 200) << 52;
            hi << 64 | lo
        }
        // Never dereferenced; 28 bits fits every target's address space, and it is never null.
        Sc::Ptr => raw & 0xfff_fff0 | 0x8000,
        Sc::OptRef | Sc::OptFn => raw & 1,
        Sc::NonZero => raw & 0xffff_ffff | 0x8000_0001,
    }
}

// ---------------------------------------------------------------------------------------------
// Generation and mutation
// ---------------------------------------------------------------------------------------------

const EREPRS: &[ERepr] = &[ERepr::C, ERepr::U8, ERepr::I16, ERepr::U32, ERepr::I64];

pub fn gen_scalar(p: &Palette, r: &mut Rng) -> Sc {
    // Half the time pick from the everyday types so that rare ones do not dominate.
    let common: Vec<Sc> = [Sc::I8, Sc::U16, Sc::I32, Sc::I64, Sc::F32, Sc::F64, Sc::Ptr]
        .into_iter()
        .filter(|s| p.scalars.contains(s))
        .collect();
    if r.chance(1, 2) && !common.is_empty() { *r.pick(&common) } else { *r.pick(&p.scalars) }
}

fn gen_leaf(p: &Palette, r: &mut Rng) -> Ty {
    let vectors = p.vectors.len() + p.nested_vectors.len();
    match r.weighted(&[16, 3 * (vectors > 0) as usize, 3 * !p.complex.is_empty() as usize, 1]) {
        0 => Ty::S(gen_scalar(p, r)),
        1 => {
            let i = r.below(vectors);
            let (s, n) = *p.vectors.iter().chain(&p.nested_vectors).nth(i).unwrap();
            Ty::Vector(s, n)
        }
        2 => Ty::Complex(*r.pick(&p.complex)),
        _ => Ty::CEnum(*r.pick(EREPRS), r.range(1, 4) as u8),
    }
}

/// Field lists follow a few patterns, because ABIs special-case them: homogeneous aggregates,
/// one float next to one integer, empty structs, and everything else.
fn gen_fields(p: &Palette, r: &mut Rng, depth: u32) -> Vec<Ty> {
    match r.weighted(&[6, 6, 4, 1]) {
        0 => {
            let t = gen_leaf(p, r);
            vec![t; r.range(1, 5)]
        }
        1 => (0..r.range(1, 4)).map(|_| gen_ty(p, r, depth + 1)).collect(),
        2 => {
            let floats: Vec<Sc> = p.scalars.iter().copied().filter(|s| s.is_float()).collect();
            if floats.is_empty() {
                return vec![gen_leaf(p, r)];
            }
            let mut v = vec![Ty::S(*r.pick(&floats)), Ty::S(gen_scalar(p, r))];
            if r.chance(1, 2) {
                v.swap(0, 1);
            }
            v
        }
        _ => vec![],
    }
}

fn gen_agg(p: &Palette, r: &mut Rng, depth: u32) -> Agg {
    let mut g = Agg { f: gen_fields(p, r, depth), ..Agg::default() };
    match r.below(12) {
        0 => g.packed = Some(*r.pick(&[1, 2, 4, 8])),
        1 | 2 => g.align = Some(*r.pick(&[1, 2, 4, 8, 16, 32])),
        3 if depth == 0 => g.decay = true,
        _ => {}
    }
    g
}

pub fn gen_ty(p: &Palette, r: &mut Rng, depth: u32) -> Ty {
    for _ in 0..20 {
        let t = gen_ty_unchecked(p, r, depth);
        if t.allowed_at(p, depth == 0) && t.layout(8).0 <= MAX_SIZE && t.leaves() <= 40 {
            return t;
        }
    }
    Ty::S(Sc::I32)
}

fn gen_ty_unchecked(p: &Palette, r: &mut Rng, depth: u32) -> Ty {
    if depth >= 3 {
        return gen_leaf(p, r);
    }
    match r.weighted(&[10, 9, 3, 3, if depth > 0 { 4 } else { 0 }, 2]) {
        0 => gen_leaf(p, r),
        1 => Ty::Struct(gen_agg(p, r, depth)),
        2 => {
            let mut g = gen_agg(p, r, depth);
            g.decay = false;
            Ty::Union(g)
        }
        3 => Ty::Transparent {
            inner: Box::new(gen_ty(p, r, depth + 1)),
            zsts: r.below(4) as u8,
            union: r.chance(1, 4),
        },
        4 => Ty::Array(Box::new(gen_ty(p, r, depth + 1)), *r.pick(&[0, 1, 1, 2, 2, 3, 4, 5])),
        _ => {
            let n = r.range(1, 3);
            Ty::Data(
                *r.pick(EREPRS),
                (0..n)
                    .map(|_| (0..r.range(0, 2)).map(|_| gen_ty(p, r, depth + 1)).collect())
                    .collect(),
            )
        }
    }
}

impl Ty {
    /// Mutate in place. Retries until the result is well-formed.
    pub fn mutate(&mut self, p: &Palette, r: &mut Rng) {
        for _ in 0..10 {
            let mut t = self.clone();
            t.mutate_once(p, r, 0);
            if t != *self && t.allowed(p) && t.layout(8).0 <= MAX_SIZE && t.leaves() <= 40 {
                *self = t;
                return;
            }
        }
        *self = gen_ty(p, r, 0);
    }

    fn mutate_once(&mut self, p: &Palette, r: &mut Rng, depth: u32) {
        // Structure-changing mutations that apply to any type.
        match r.below(12) {
            0 => {
                *self = gen_ty(p, r, depth);
                return;
            }
            1 => {
                let inner = std::mem::replace(self, Ty::S(Sc::I8));
                *self = match r.below(4) {
                    0 | 1 => Ty::Struct(Agg { f: vec![inner], ..Agg::default() }),
                    2 => Ty::Union(Agg { f: vec![inner], ..Agg::default() }),
                    _ => Ty::Transparent {
                        inner: Box::new(inner),
                        zsts: r.below(4) as u8,
                        union: r.chance(1, 3),
                    },
                };
                return;
            }
            2 => {
                // Replace an aggregate by one of its parts.
                if let Some(t) = self.children_mut().into_iter().next() {
                    let t = t.clone();
                    if depth > 0 || !matches!(t, Ty::Array(..)) {
                        *self = t;
                    }
                }
                return;
            }
            _ => {}
        }
        match self {
            Ty::S(s) => *s = gen_scalar(p, r),
            Ty::Vector(..) | Ty::Complex(_) => *self = gen_leaf(p, r),
            Ty::CEnum(e, n) => {
                if r.chance(1, 2) {
                    *e = *r.pick(EREPRS)
                } else {
                    *n = r.range(1, 4) as u8
                }
            }
            Ty::Transparent { inner, zsts, union } => match r.below(4) {
                0 => *zsts = r.below(4) as u8,
                1 => *union = !*union,
                _ => inner.mutate_once(p, r, depth + 1),
            },
            Ty::Array(t, n) => {
                if r.chance(1, 2) {
                    *n = r.below(6) as u16
                } else {
                    t.mutate_once(p, r, depth + 1)
                }
            }
            Ty::Data(e, vs) => match r.below(5) {
                0 => *e = *r.pick(EREPRS),
                1 if vs.len() > 1 => {
                    let i = r.below(vs.len());
                    vs.remove(i);
                }
                2 => vs.push(vec![]),
                _ => {
                    let i = r.below(vs.len());
                    mutate_list(&mut vs[i], p, r, depth);
                }
            },
            Ty::Struct(g) | Ty::Union(g) => match r.below(8) {
                0 => g.packed = if g.packed.is_some() { None } else { Some(*r.pick(&[1, 2, 4])) },
                1 => {
                    g.align = if g.align.is_some() && r.chance(1, 2) {
                        None
                    } else {
                        Some(*r.pick(&[1, 2, 4, 8, 16, 32, 64]))
                    }
                }
                2 if depth == 0 => {
                    let d = !g.decay;
                    if let Ty::Struct(g) = self {
                        g.decay = d;
                    }
                }
                3 => {
                    let g = std::mem::take(g);
                    *self = if matches!(self, Ty::Struct(_)) {
                        Ty::Union(Agg { decay: false, ..g })
                    } else {
                        Ty::Struct(g)
                    };
                }
                _ => mutate_list(&mut g.f, p, r, depth),
            },
        }
    }

    pub fn children_mut(&mut self) -> Vec<&mut Ty> {
        match self {
            Ty::Struct(g) | Ty::Union(g) => g.f.iter_mut().collect(),
            Ty::Transparent { inner, .. } | Ty::Array(inner, _) => vec![inner],
            Ty::Data(_, vs) => vs.iter_mut().flatten().collect(),
            _ => vec![],
        }
    }

    /// Strictly simpler variants of this type, for test-case reduction.
    pub fn simpler(&self) -> Vec<Ty> {
        let mut out = vec![];
        let mut me = self.clone();
        for c in me.children_mut() {
            if !matches!(c, Ty::Array(..)) {
                out.push(c.clone());
            }
        }
        match self {
            Ty::S(Sc::I32) => {}
            Ty::S(_) => out.push(Ty::S(Sc::I32)),
            Ty::Vector(s, n) if *n > 8 => out.push(Ty::Vector(*s, n / 2)),
            Ty::Vector(..) | Ty::Complex(_) => {}
            Ty::CEnum(e, n) if *n > 1 => out.push(Ty::CEnum(*e, n - 1)),
            Ty::CEnum(..) => out.push(Ty::S(Sc::I32)),
            Ty::Struct(g) | Ty::Union(g) => {
                let wrap = |g: Agg| {
                    if matches!(self, Ty::Struct(_)) { Ty::Struct(g) } else { Ty::Union(g) }
                };
                for i in 0..g.f.len() {
                    let mut g = g.clone();
                    g.f.remove(i);
                    out.push(wrap(g));
                }
                if g.packed.is_some() {
                    out.push(wrap(Agg { packed: None, ..g.clone() }));
                }
                if g.align.is_some() {
                    out.push(wrap(Agg { align: None, ..g.clone() }));
                }
                if g.decay {
                    out.push(wrap(Agg { decay: false, ..g.clone() }));
                }
                if matches!(self, Ty::Union(_)) {
                    out.push(Ty::Struct(g.clone()));
                }
            }
            Ty::Transparent { inner, zsts, union } => {
                if *zsts > 0 {
                    out.push(Ty::Transparent { inner: inner.clone(), zsts: 0, union: *union });
                }
                if *union {
                    out.push(Ty::Transparent { inner: inner.clone(), zsts: *zsts, union: false });
                }
            }
            Ty::Array(t, n) if *n > 1 => out.push(Ty::Array(t.clone(), n - 1)),
            Ty::Array(..) => {}
            Ty::Data(e, vs) => {
                for i in 0..vs.len() {
                    if vs.len() > 1 {
                        let mut vs = vs.clone();
                        vs.remove(i);
                        out.push(Ty::Data(*e, vs));
                    }
                    for j in 0..vs[i].len() {
                        let mut vs = vs.clone();
                        vs[i].remove(j);
                        out.push(Ty::Data(*e, vs));
                    }
                }
            }
        }
        // Simplify one child in place.
        let n = self.clone().children_mut().len();
        for i in 0..n {
            let mut probe = self.clone();
            let simpler = probe.children_mut()[i].simpler();
            for s in simpler {
                let mut t = self.clone();
                *t.children_mut()[i] = s;
                out.push(t);
            }
        }
        out
    }
}

fn mutate_list(f: &mut Vec<Ty>, p: &Palette, r: &mut Rng, depth: u32) {
    match r.below(6) {
        0 if !f.is_empty() => {
            let i = r.below(f.len());
            f.remove(i);
        }
        1 => {
            let i = r.range(0, f.len());
            f.insert(i, gen_ty(p, r, depth + 1));
        }
        2 if !f.is_empty() => {
            // Duplicating a field is how homogeneous aggregates grow.
            let i = r.below(f.len());
            let t = f[i].clone();
            f.insert(i, t);
        }
        3 if f.len() > 1 => {
            let (i, j) = (r.below(f.len()), r.below(f.len()));
            f.swap(i, j);
        }
        _ if !f.is_empty() => {
            let i = r.below(f.len());
            f[i].mutate_once(p, r, depth + 1);
        }
        _ => f.push(gen_ty(p, r, depth + 1)),
    }
}
