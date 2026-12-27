//! The basics, systematically: every type a target supports, in every simple shape and with every
//! calling convention.
//!
//! Random generation is good at finding combinations, but with this many targets it takes a long
//! time to happen upon, say, a struct with a `long double` in it on x86-64. So every campaign starts
//! with this. It also means that basic coverage does not depend on luck or on a saved corpus.

use crate::case::{Case, FLAGS, Func};
use crate::known;
use crate::prepare::Info;
use crate::target::{Conv, Target};
use crate::ty::{Agg, ERepr, MAX_SIZE, Palette, Sc, Ty};

/// Functions per program. They are split up again if the program fails.
const PACK: usize = 24;

fn agg(f: Vec<Ty>) -> Agg {
    Agg { f, ..Agg::default() }
}

fn st(f: &[&Ty]) -> Ty {
    Ty::Struct(agg(f.iter().map(|t| (*t).clone()).collect()))
}

fn un(f: &[&Ty]) -> Ty {
    Ty::Union(agg(f.iter().map(|t| (*t).clone()).collect()))
}

fn transparent(t: &Ty, union: bool) -> Ty {
    Ty::Transparent { inner: Box::new(t.clone()), zsts: 1, union }
}

/// Scalars that could be treated differently. (Signedness matters, but not inside aggregates.)
fn leaves(p: &Palette) -> Vec<Ty> {
    let mut v: Vec<Ty> = p.scalars.iter().map(|s| Ty::S(*s)).collect();
    v.extend(p.complex.iter().map(|s| Ty::Complex(*s)));
    v.extend(p.vectors.iter().chain(&p.nested_vectors).map(|(s, n)| Ty::Vector(*s, *n)));
    v.push(Ty::CEnum(ERepr::C, 2));
    v.push(Ty::CEnum(ERepr::U8, 2));
    v
}

/// Whether `leaf` says something that a signed integer or a plain pointer does not.
fn distinct(leaf: &Ty) -> bool {
    use Sc::*;
    match leaf {
        Ty::S(s) => !matches!(s, U8 | U16 | U32 | U64 | U128 | OptRef | OptFn | NonZero),
        Ty::Complex(s) => !matches!(s, U8 | U16 | U32 | U64 | U128),
        Ty::Vector(s, _) => matches!(s, I32 | F32 | F64 | F16 | F128),
        _ => false,
    }
}

fn shapes(l: &Ty) -> Vec<Ty> {
    let (i8, i32, f32) = (&Ty::S(Sc::I8), &Ty::S(Sc::I32), &Ty::S(Sc::F32));
    let (i64, f64) = (&Ty::S(Sc::I64), &Ty::S(Sc::F64));
    let none = &Ty::Array(Box::new(l.clone()), 0);
    vec![
        st(&[l]),
        st(&[l, l]),
        st(&[l, l, l]),
        st(&[&Ty::Array(Box::new(l.clone()), 4)]),
        st(&[l, l, l, l, l]),
        st(&[i32, l]),
        st(&[l, i8]),
        st(&[l, f32]),
        st(&[f32, l]),
        Ty::Struct(Agg { packed: Some(1), ..agg(vec![i8.clone(), l.clone()]) }),
        Ty::Struct(Agg { align: Some(16), ..agg(vec![l.clone()]) }),
        un(&[l]),
        un(&[l, i32]),
        un(&[l, f32]),
        un(&[f32, l]),
        un(&[l, i64]),
        // The same registers, or not, depending on which field one looks at.
        un(&[l, &st(&[f64, f64])]),
        un(&[l, &st(&[l, l])]),
        st(&[&Ty::Array(Box::new(l.clone()), 1)]),
        // More fields than any target has registers for.
        st(&[l; 9]),
        st(&[i64, i64, i64, i64, i64, i64, i64, i64, l]),
        st(&[i64, i64, i64, i64, i64, i64, i64, i64, i64, l]),
        // Misaligned, including things that have no size.
        Ty::Struct(Agg { packed: Some(8), ..agg(vec![i64.clone(), l.clone()]) }),
        Ty::Struct(Agg { packed: Some(1), ..agg(vec![i8.clone(), none.clone(), l.clone()]) }),
        st(&[&un(&[&st(&[])]), l]),
        st(&[&un(&[l]), l]),
        st(&[&un(&[l, i8]), i8]),
        transparent(l, false),
        transparent(l, true),
        transparent(&st(&[l]), true),
        Ty::Transparent { inner: Box::new(l.clone()), zsts: 3, union: false },
        Ty::Transparent { inner: Box::new(st(&[l, l])), zsts: 3, union: false },
        transparent(&Ty::Struct(Agg { align: Some(16), ..agg(vec![l.clone()]) }), true),
        Ty::Union(Agg { align: Some(32), ..agg(vec![l.clone()]) }),
        st(&[&transparent(l, true), l]),
        st(&[&st(&[]), l]),
        Ty::Data(ERepr::C, vec![vec![l.clone()], vec![i8.clone()]]),
        Ty::Data(ERepr::U8, vec![vec![l.clone(), l.clone()]]),
        Ty::Data(ERepr::I16, vec![vec![i32.clone()], vec![l.clone()]]),
    ]
}

fn func(conv: Conv, params: Vec<Ty>, ret: Option<Ty>) -> Func {
    Func { conv, params, ret, va: None, va_fwd: false, via_ptr: false, seed: 5 }
}

fn funcs(t: &Target, p: &Palette) -> Vec<Func> {
    let i32 = Ty::S(Sc::I32);
    let ok = |t: &Ty| t.allowed(p) && t.layout(8).0 <= MAX_SIZE && t.leaves() <= 40;
    let plain = |conv, t: &Ty| func(conv, vec![t.clone(), i32.clone(), t.clone()], Some(t.clone()));
    let mut out = vec![];
    // Alignments that are not the natural one, with an odd number of registers in use.
    for a in [8, 16] {
        let s = Ty::Struct(Agg { align: Some(a), ..agg(vec![i32.clone()]) });
        for s in [transparent(&s, false), transparent(&s, true), st(&[&s]), s] {
            out.push(func(Conv::C, vec![i32.clone(), s.clone(), i32.clone(), s], None));
        }
    }
    for align in [None, Some(16)] {
        let e = Ty::Struct(Agg { align, ..Agg::default() });
        out.push(plain(Conv::C, &e));
        out.push(func(Conv::C, vec![i32.clone(), e.clone(), i32.clone(), e], None));
    }
    for l in leaves(p) {
        out.push(plain(Conv::C, &l));
        // The pointer to a large return value takes up a register, too.
        let big = st(&[&Ty::S(Sc::I64); 6]);
        for a in [l.clone(), st(&[&l])] {
            out.push(func(Conv::C, vec![a.clone(), i32.clone(), a], Some(big.clone())));
        }
        // Run out of registers, with and without a misaligned start.
        out.push(func(Conv::C, vec![l.clone(); 12], None));
        out.push(func(Conv::C, [vec![i32.clone()], vec![l.clone(); 9]].concat(), None));
        let mut va = func(Conv::C, vec![i32.clone()], None);
        va.va = Some(vec![l.clone(), i32.clone(), l.clone(), st(&[&l])]);
        out.push(va.clone());
        va.va = Some(vec![l.clone(); 8]);
        out.push(va.clone());
        va.va_fwd = true;
        out.push(va);
        if !distinct(&l) {
            continue;
        }
        // Misaligned structs among the variadic arguments.
        let mut va = func(Conv::C, vec![i32.clone()], None);
        va.va = Some(vec![i32.clone(), st(&[&l]), i32.clone(), st(&[&l, &l])]);
        out.push(va);
        for s in shapes(&l) {
            out.push(plain(Conv::C, &s));
        }
        for s in [st(&[&l]), st(&[&i32, &l]), st(&[&l, &l])] {
            out.push(func(Conv::C, vec![s; 8], None));
        }
        let decay = Ty::Struct(Agg { decay: true, ..agg(vec![l.clone()]) });
        out.push(func(Conv::C, vec![decay.clone(), i32.clone(), decay], None));
    }
    for conv in t.convs.iter().copied().filter(|c| *c != Conv::C) {
        for l in leaves(p) {
            out.push(plain(conv, &l));
            if distinct(&l) {
                let s = [st(&[&l]), st(&[&l, &l]), st(&[&i32, &l]), un(&[&l, &i32])];
                out.extend(s.iter().map(|s| plain(conv, s)));
                out.push(func(conv, vec![l.clone(); 8], None));
            }
        }
    }
    // Drop what the target cannot express, rather than testing something else instead.
    out.retain(|f| {
        f.params.iter().chain(&f.ret).all(|t| ok(t))
            && f.va.iter().flatten().all(|t| ok(t) && t.va_ok())
            && f.clone().is_legal(t, p)
    });
    out
}

/// An integer and a second argument, which is therefore not in the first register.
pub fn second_argument() -> Vec<Vec<Ty>> {
    let i = Ty::S(Sc::I64);
    [Ty::S(Sc::I32), Ty::S(Sc::F64), st(&[&i, &i])].map(|t| vec![i.clone(), t]).to_vec()
}

/// Types that the Rust ABI treats specially, for those of the Rust-only constructs that just pass
/// their types along.
pub fn rust_abi_types(p: &Palette) -> Vec<Vec<Ty>> {
    let s = |s| Ty::S(s);
    let v = [
        // As large as a pointer or less, which means: passed as an integer. With and without padding.
        st(&[&s(Sc::I8), &s(Sc::I16)]),
        st(&[&s(Sc::I16), &s(Sc::I16)]),
        // More than two fields, with padding between them.
        st(&[&s(Sc::I8), &s(Sc::I16), &s(Sc::I8)]),
        // A field that need not be initialised.
        st(&[&s(Sc::I8), &s(Sc::I8), &un(&[&s(Sc::I8)])]),
        st(&[&s(Sc::F32)]),
        st(&[&Ty::Vector(Sc::F32, 8)]),
        transparent(&s(Sc::F64), true),
        // Two registers, or not.
        st(&[&s(Sc::I64), &s(Sc::F64)]),
        s(Sc::I128),
        Ty::Complex(Sc::F32),
        // Always, sometimes, and never available.
        Ty::Vector(Sc::F32, 16),
        Ty::Vector(Sc::F32, 32),
        Ty::Vector(Sc::F32, 64),
        s(Sc::F16),
        s(Sc::F128),
        s(Sc::F80),
    ];
    let v: Vec<Ty> = v.into_iter().filter(|t| t.allowed(p)).collect();
    v.chunks(3).map(|c| c.to_vec()).collect()
}

/// Programs for `t`. Signatures that are known to fail are kept apart from the others, because they
/// would hide new problems. Those that crash a compiler are left out: they need a program each.
pub fn programs(t: &Target, info: &Info) -> Vec<Case> {
    let all = funcs(t, &info.palette);
    let all = all.into_iter().filter(|f| !known::crashes(t, f));
    let (known, new): (Vec<_>, Vec<_>) = all.partition(|f| known::func(t, f));
    let mut out = vec![];
    for (i, fs) in new.chunks(PACK).chain(known.chunks(PACK)).enumerate() {
        out.push(Case {
            target: t.name.to_string(),
            rust_opt: [0, 2][i % 2],
            c_opt: [0, 2, 2, 0][i % 4],
            funcs: fs.to_vec(),
            extras: vec![],
            // Mostly without any, since they are not supposed to make a difference.
            flag: (i % 4 == 3).then(|| FLAGS[i / 4 % FLAGS.len()].to_string()),
        });
    }
    out
}
