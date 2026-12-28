//! Disagreements that have been looked at, and why they happen.
//!
//! Without this table the same few bugs would be rediscovered for ever, and would hide others: a
//! program that crashes because of one argument says nothing about the next one. Each entry has a
//! predicate for the signatures it affects. It is used to
//!
//! * attribute failures, so that only unexplained ones are reported as new,
//! * steer generation away from known-bad signatures most of the time (not always: they still have
//!   to be generated to notice when they stop failing),
//! * notice when an entry no longer reproduces and should be removed.
//!
//! Predicates should be as narrow as is practical. Anything they cover is effectively untested.

use crate::case::{Case, Func};
use crate::extra::X;
use crate::run::Kind;
use crate::target::{Conv, Target};
use crate::ty::{Agg, ERepr, Sc, Ty};

#[derive(Clone, Copy, PartialEq, Eq, Debug, PartialOrd, Ord)]
pub enum Side {
    /// rustc does not implement the ABI that the platform (and clang) uses.
    Rustc,
    /// rustc deviates from this version of clang on purpose, according to a comment in its source.
    Deliberate,
    /// Clang or LLVM is at fault.
    Llvm,
    /// No specification says who is right, or the feature is not meant for this.
    Unspecified,
}

pub struct Known {
    pub id: &'static str,
    pub side: Side,
    pub why: &'static str,
    pub func: fn(&Target, &Func) -> bool,
    pub extra: fn(&Target, X) -> bool,
    pub symptom: Symptom,
    /// If set, only arguments of these types arrive wrong. Entries that match common types need this,
    /// or they would hide problems with other arguments of the same function.
    pub culprit: Option<fn(&Target, &Ty) -> bool>,
}

/// How the problem shows. Without this, a new compiler crash could be blamed on an argument that is
/// known to be passed wrongly, just because one happens to be in the same program.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Symptom {
    /// Values arrive wrong, or the program goes off the rails because of it.
    Values,
    /// Size or alignment differ.
    Layout,
    /// Both of the above.
    LayoutOrValues,
    /// Either compiler crashes with a message that contains this.
    Ice(&'static str),
    /// Either compiler is killed by a signal.
    Crash,
    /// Values arrive wrong although both sides have the same LLVM signature.
    Miscompiled,
    /// The linker cannot find a symbol, because the two sides decorate its name differently.
    Symbol,
}

impl Symptom {
    fn matches(self, k: &Kind) -> bool {
        match (self, k) {
            (Symptom::Ice(m), Kind::RustIce(e) | Kind::ClangCrash(e)) => e.contains(m),
            (Symptom::Crash, Kind::RustIce(e)) => {
                e.contains("killed by signal") || e.contains("LLVM ERROR")
            }
            (Symptom::Crash, Kind::ClangCrash(_)) => true,
            (Symptom::Symbol, Kind::LinkError(e)) => e.contains("undefined symbol"),
            (_, Kind::RustIce(_) | Kind::LinkError(_) | Kind::Unexpected(_)) => false,
            (_, Kind::ClangCrash(_)) => false,
            (s, Kind::Miscompiled(_)) => s == Symptom::Miscompiled,
            (Symptom::Miscompiled, _) => false,
            (Symptom::Ice(_) | Symptom::Crash | Symptom::Symbol, _) => false,
            (Symptom::Layout, k) => k.class() == "layout",
            (Symptom::LayoutOrValues, _) => true,
            (_, k) => k.class() != "layout",
        }
    }
}

const fn known(
    id: &'static str,
    side: Side,
    why: &'static str,
    func: fn(&Target, &Func) -> bool,
) -> Known {
    Known { id, side, why, func, extra: |_, _| false, symptom: Symptom::Values, culprit: None }
}

const fn symptom(symptom: Symptom, k: Known) -> Known {
    Known { symptom, ..k }
}

/// For problems that affect only the arguments of certain types, and not the ones after them.
const fn only(culprit: fn(&Target, &Ty) -> bool, k: Known) -> Known {
    Known { culprit: Some(culprit), ..k }
}

const fn known_extra(
    id: &'static str,
    side: Side,
    why: &'static str,
    symptom: Symptom,
    extra: fn(&Target, X) -> bool,
) -> Known {
    Known { id, side, why, func: |_, _| false, extra, symptom, culprit: None }
}

/// Might be a "homogeneous vector aggregate", which includes floats.
fn vector_like(t: &Ty) -> bool {
    let float = |t: &Ty| matches!(t, Ty::S(s) | Ty::Complex(s) if s.is_float());
    aggregate_like(t) && (has_vector(t) || t.any(&float))
}

fn fastcall(f: &Func) -> bool {
    matches!(f.conv, Conv::Fastcall | Conv::Vectorcall)
}

fn wide_int(t: &Ty) -> bool {
    matches!(scalar(t), Some(Sc::I64 | Sc::U64 | Sc::I128 | Sc::U128))
}

/// Passed as an aggregate, or as if it were one.
fn aggregate_like(t: &Ty) -> bool {
    t.is_agg() || matches!(t.peel(), Ty::Complex(_))
}

// ---- helpers ------------------------------------------------------------------------------------

fn x86_32(t: &Target) -> bool {
    t.is_x86() && t.ptr == 4
}

fn regparm(t: &Target) -> bool {
    t.rflags.iter().any(|f| f.starts_with("-Zregparm"))
}

fn is_ptr(s: Sc) -> bool {
    matches!(s, Sc::Ptr | Sc::OptRef | Sc::OptFn)
}

/// The scalars that a struct consists of, or `None` if it is not just nested structs and arrays.
fn scalars(t: &Ty) -> Option<Vec<Sc>> {
    match t.peel() {
        Ty::S(s) => Some(vec![*s]),
        Ty::Complex(s) => Some(vec![*s, *s]),
        Ty::CEnum(r, _) => Some(vec![erepr(*r)]),
        Ty::Struct(g) => g.f.iter().map(scalars).collect::<Option<Vec<_>>>().map(|v| v.concat()),
        Ty::Array(t, n) => scalars(t).map(|v| v.repeat(*n as usize)),
        _ => None,
    }
}

fn erepr(r: ERepr) -> Sc {
    match r {
        ERepr::U8 => Sc::U8,
        ERepr::I16 => Sc::I16,
        ERepr::C | ERepr::U32 => Sc::U32,
        ERepr::I64 => Sc::I64,
    }
}

/// The scalar type of an argument that is not an aggregate.
fn scalar(t: &Ty) -> Option<Sc> {
    // An enum without any fields is just its tag.
    if let Ty::Data(r, vs) = t.peel()
        && vs.iter().all(|v| v.is_empty())
    {
        return Some(erepr(*r));
    }
    if t.is_agg() || matches!(t.peel(), Ty::Complex(_) | Ty::Array(..)) {
        return None;
    }
    scalars(t).and_then(|v| v.first().copied())
}

fn narrow(t: &Ty, below: u32) -> bool {
    scalar(t)
        .is_some_and(|s| (s.is_int() || matches!(s, Sc::Bool | Sc::NonZero)) && s.size(8) < below)
}

fn all(f: &Func) -> impl Iterator<Item = &Ty> {
    f.params.iter().chain(&f.ret).chain(f.va.iter().flatten())
}

fn args(f: &Func) -> impl Iterator<Item = &Ty> {
    f.params.iter().chain(f.va.iter().flatten())
}

/// Whether a struct is only aligned to `align` or more because it says so, and not due to its fields.
fn over_aligned(t: &Ty, align: u32) -> bool {
    let (Ty::Struct(g) | Ty::Union(g)) = t.peel() else { return false };
    let own = |g: &Agg| Ty::Struct(Agg { align: None, ..g.clone() }).layout(4).1;
    g.align.is_some_and(|a| a as u32 >= align) && own(g) < align
}

fn empty(t: &Ty) -> bool {
    t.is_agg() && t.layout(8).0 == 0
        || matches!(t.peel(), Ty::Struct(g) | Ty::Union(g) if g.f.iter().all(|f| f.layout(8).0 == 0))
}

/// What a type directly consists of.
fn fields(t: &Ty) -> Box<dyn Iterator<Item = &Ty> + '_> {
    match t.peel() {
        Ty::Struct(g) | Ty::Union(g) => Box::new(g.f.iter()),
        Ty::Array(t, _) => Box::new(std::iter::once(&**t)),
        Ty::Data(_, vs) => Box::new(vs.iter().flatten()),
        _ => Box::new(std::iter::empty()),
    }
}

fn odd_size(t: &Ty) -> bool {
    let odd = |t: &Ty| !matches!(t.layout(4).0, 0 | 1 | 2 | 4 | 8);
    // In C, every variant of an enum is a struct that starts with the tag.
    let variant = |r, v: &Vec<Ty>| {
        let f = std::iter::once(Ty::CEnum(r, 1)).chain(v.iter().cloned()).collect();
        Ty::Struct(Agg { f, ..Agg::default() })
    };
    let odd_variant = match t.peel() {
        Ty::Data(r, vs) => vs.iter().any(|v| odd(&variant(*r, v))),
        _ => false,
    };
    odd(t) || odd_variant || fields(t).any(odd_size)
}

fn complex(t: &Ty, pred: fn(Sc) -> bool) -> bool {
    matches!(t.peel(), Ty::Complex(s) if pred(*s))
}

fn has(t: &Ty, s: &[Sc]) -> bool {
    t.any(&|t| matches!(t, Ty::S(x) | Ty::Complex(x) | Ty::Vector(x, _) if s.contains(x)))
}

fn has_vector(t: &Ty) -> bool {
    t.any(&|t| matches!(t, Ty::Vector(..)))
}

fn collect_vectors(t: &Ty, out: &mut Vec<Sc>) {
    match t.peel() {
        Ty::Vector(s, _) => out.push(*s),
        Ty::Struct(g) | Ty::Union(g) => g.f.iter().for_each(|t| collect_vectors(t, out)),
        Ty::Array(t, _) => collect_vectors(t, out),
        Ty::Data(_, vs) => vs.iter().flatten().for_each(|t| collect_vectors(t, out)),
        _ => {}
    }
}

/// Do the arguments use more than `n` pointer-sized registers?
fn spills(t: &Target, f: &Func, n: u32) -> bool {
    let used: u32 = f
        .params
        .iter()
        .chain(f.va.iter().flatten())
        .chain(f.ret.iter().filter(|r| r.layout(t.ptr).0 > 2 * t.ptr))
        .map(|p| {
            let words = p.layout(t.ptr).0.div_ceil(t.ptr);
            // Doubleword-aligned values may skip a register. Large ones are passed by reference,
            // except on mips64.
            match words {
                2 => 3,
                3.. if t.file == "mips64" => words + 1,
                _ => 1,
            }
        })
        .sum();
    used > n
}

// ---- the table ----------------------------------------------------------------------------------

use Side::*;

pub const KNOWN: &[Known] = &[
    // ---- rustc: affects stable `extern "C"` (or another stable ABI string) ----
    known(
        "mixed-vector-aggregate",
        Rustc,
        "a struct of same-sized vectors with different element types, such as `float32x4_t` and \
         `uint32x4_t`, is a homogeneous vector aggregate and passed in vector registers. rustc does \
         not recognise it, because `HomogeneousAggregate::merge` compares whole `Reg`s, including \
         `hint_vector_elem`, which is documented to be an optimisation hint",
        |t, f| {
            matches!(t.file, "aarch64" | "arm" | "powerpc64" | "s390x")
                && all(f).any(|t| {
                    let mut elems = vec![];
                    collect_vectors(t, &mut elems);
                    elems.sort();
                    elems.dedup();
                    elems.len() > 1
                })
        },
    ),
    known(
        "aarch64_be-vector-return",
        Rustc,
        "short vectors are returned as if by `LDR`, i.e. with their lanes reversed, but LLVM does not \
         do that for arrays of vectors, which is how rustc returns structs that contain them",
        |t, f| {
            t.name == "aarch64_be-linux"
                && f.ret.as_ref().is_some_and(|t| t.is_agg() && has_vector(t))
        },
    ),
    known(
        "s390x-transparent-vector",
        Rustc,
        "a `repr(transparent)` wrapper with a marker field around a struct with a vector is not passed \
         like the struct, because `is_single_vector_element` insists on there being only one field",
        |t, f| {
            let hit =
                |t: &Ty| matches!(t, Ty::Transparent { inner, zsts: 1.., .. } if has_vector(inner));
            t.file == "s390x" && f.params.iter().any(|t| t.any(&hit))
        },
    ),
    known(
        "wasm-vector-struct",
        Rustc,
        "a struct that only contains a `v128` is passed and returned like the `v128` itself, but \
         `singleton_scalar` only looks for scalars, so rustc passes it in memory",
        |t, f| t.file == "wasm" && all(f).any(|t| t.is_agg() && has_vector(t)),
    ),
    known(
        "riscv-loongarch-float-pointer-pair",
        Rustc,
        "`struct { float; void *; }` is passed in one FP and one integer register by rustc, but \
         the hardware floating-point ABI only does that for integers: clang (and the psABI text, \
         which says \"integer\") passes structs that contain pointers in integer registers. See \
         `should_use_fp_conv_helper`, which treats `Primitive::Pointer` like `Primitive::Int`",
        |t, f| {
            matches!(t.file, "riscv" | "loongarch")
                && all(f).any(|t| {
                    scalars(t).is_some_and(|v| {
                        v.len() == 2
                            && v.iter().any(|s| is_ptr(*s))
                            && v.iter().any(|s| s.is_float())
                    })
                })
        },
    ),
    only(
        |t, a| narrow(a, t.ptr),
        known(
            "riscv-loongarch-stack-extension",
            Rustc,
            "integers narrower than XLEN must be sign- or zero-extended when passed on the stack too, \
             but `classify_arg` only extends while argument registers are left",
            |t, f| {
                let regs = if t.rust.starts_with("riscv32e") { 6 } else { 8 };
                matches!(t.file, "riscv" | "loongarch")
                    && f.params.iter().any(|p| narrow(p, t.ptr))
                    && spills(t, f, regs)
            },
        ),
    ),
    only(
        |_, a| narrow(a, 8),
        known(
            "mips64-missing-extension",
            Rustc,
            "`classify_arg` marks narrow integer arguments for extension and then replaces the whole \
             `PassMode` through `cast_to_and_pad_i32`, which loses the mark. N64 requires them to be \
             extended to 64 bits",
            |t, f| t.file == "mips64" && f.params.iter().any(|p| narrow(p, 8)),
        ),
    ),
    known(
        "x86-fastcall-i64",
        Unspecified,
        "GCC (16.2.1 on Linux) lets a 64-bit integer use up `ecx` and `edx` in fastcall functions, even \
         though it is passed on the stack, and so does rustc. Clang does not, like MSVC, and LLVM's \
         developers consider it a bug in GCC (llvm/llvm-project#109987, closed as not planned). \
         Vectorcall, which GCC does not have, works the same way in both",
        |t, f| {
            x86_32(t) && !t.rust.contains("msvc") && fastcall(f) && f.params.iter().any(wide_int)
        },
    ),
    known(
        "x86-fastcall-i64-msvc",
        Rustc,
        "on MSVC targets, only arguments of at most 32 bits use up `ecx` and `edx` in fastcall and \
         vectorcall functions according to clang, but `fill_inregs` deducts two registers for a \
         64-bit integer, like GCC does",
        |t, f| x86_32(t) && t.rust.contains("msvc") && fastcall(f) && f.params.iter().any(wide_int),
    ),
    known(
        "x86-fastcall-small-struct",
        Rustc,
        "on targets other than MSVC, a struct uses up `ecx` and `edx` in fastcall and vectorcall \
         functions even though it is passed on the stack, so later integers land elsewhere. GCC \
         (16.2.1 on Linux) and clang agree about that, but rustc does it like MSVC everywhere",
        |t, f| {
            x86_32(t)
                && !t.rust.contains("msvc")
                && fastcall(f)
                && f.params
                    .iter()
                    .any(|p| aggregate_like(p) && !(f.conv == Conv::Vectorcall && vector_like(p)))
        },
    ),
    known(
        "softfloat-varargs",
        Rustc,
        "`va_arg` for floats reads from the floating-point save area, which does not exist on \
         soft-float targets: the values are in the integer save area",
        |t, f| {
            matches!(t.name, "aarch64-softfloat" | "s390x-softfloat")
                && f.va.iter().flatten().any(|t| has(t, &[Sc::F32, Sc::F64, Sc::F128]))
        },
    ),
    known(
        "x86_64-softfloat-float-pair",
        Rustc,
        "two `f32`s that share an eightbyte are cast to one `double`, while clang uses \
         `<2 x float>`. Both end up in one SSE register normally, but without SSE the first takes \
         one integer register and the second takes two",
        |t, f| {
            t.name == "x86_64-softfloat"
                && all(f).any(|t| {
                    (t.is_agg() || matches!(t.peel(), Ty::Complex(_)))
                        && has(t, &[Sc::F32, Sc::F16, Sc::Bf16])
                })
        },
    ),
    known(
        "empty-struct",
        Rustc,
        "GNU C allows empty structs. As return values, most C ABIs return them like any other \
         struct, through a hidden pointer, but rustc ignores them. (On 32-bit SPARC, the callee then \
         skips an instruction in the caller.) As arguments, rustc handles them on most targets that \
         need it, but not on m68k, bare-metal s390x, 32-bit PowerPC other than Linux, NVPTX \
         (where clang declares a parameter of size 0), or (if over-aligned) sparc64",
        |t, f| {
            f.ret.as_ref().is_some_and(empty)
                || matches!(
                    t.name,
                    "m68k-linux"
                        | "s390x-softfloat"
                        | "sparc64-linux"
                        | "powerpc-netbsd"
                        | "nvptx64"
                ) && args(f).any(empty)
        },
    ),
    known(
        "sparc64-hidden-pointer",
        Rustc,
        "arguments that are aligned to 16 bytes start in an even-numbered register, but rustc does \
         not count the register for the hidden return pointer: `compute_ret_abi` passes `&mut 0` \
         instead of `double_word_count`",
        |t, f| {
            t.name == "sparc64-linux"
                && f.ret.as_ref().is_some_and(|r| r.layout(8).0 > 32)
                && f.params.iter().chain(f.va.iter().flatten()).any(|p| p.layout(8).1 >= 16)
        },
    ),
    known(
        "mips64-i128-alignment",
        Llvm,
        "128-bit integers start in an even-numbered register on N64. clang counts the padding for \
         that (see `classifyArgumentType`), but only emits it for structs and floats. rustc emits it",
        |t, f| {
            let mut args = f.params.iter().chain(f.va.iter().flatten());
            t.file == "mips64" && args.any(|p| matches!(scalar(p), Some(Sc::I128 | Sc::U128)))
        },
    ),
    known(
        "mips-empty-struct-alignment",
        Llvm,
        "an over-aligned empty struct: clang counts the padding for its alignment, but does not emit \
         it, so on O32, what follows is not aligned as it should be. On N64, rustc emits it",
        |t, f| {
            let align = if t.file == "mips" { 8 } else { 16 };
            t.file.starts_with("mips") && args(f).any(|p| empty(p) && p.layout(t.ptr).1 >= align)
        },
    ),
    known(
        "x86-32-return-odd-fields",
        Unspecified,
        "where 32-bit x86 returns small structs in registers, clang requires the size of every field \
         to be 1, 2, 4 or 8 as well, so `struct { struct { char a[3]; } a; char b; }` is returned in \
         memory. rustc only looks at the size of the whole",
        |t, f| x86_32(t) && f.ret.as_ref().is_some_and(|r| r.layout(4).0 <= 8 && odd_size(r)),
    ),
    known(
        "powerpc64-union-double-vector",
        Unspecified,
        "a union of several vectors of 64-bit elements without VSX, where LLVM splits these up: rustc \
         passes it as one vector, clang as an array of one vector. Rust only has such vectors with \
         `repr(simd)`, which is unstable",
        |t, f| {
            t.file == "powerpc64"
                && f.params.iter().any(|p| {
                    let mut v = vec![];
                    collect_vectors(p, &mut v);
                    p.is_agg() && v.iter().any(|s| s.size(8) == 8)
                })
        },
    ),
    known(
        "hexagon-variadic-empty",
        Llvm,
        "clang does not pass empty structs, but its `va_arg` moves on to the next word or multiple of \
         the alignment for them. C to C only works if the stack happens to be aligned",
        |t, f| t.file == "hexagon" && f.va.iter().flatten().any(empty),
    ),
    known(
        "avr-dropped-varargs",
        Rustc,
        "if a fixed argument does not have the expected LLVM type, `check_call` in \
         rustc_codegen_llvm/src/builder.rs replaces the arguments by as many as there are fixed \
         parameters, and the variadic ones are lost. This happens to `None` on AVR, where functions \
         have their own address space: the tag of `Option<&T>` and `Option<fn()>` has the type \
         `*mut ()` in both cases (`Primitive::to_ty`), and `scalar_lltypes` caches the LLVM type of \
         whichever comes first",
        |t, f| {
            let nullable = |p: &Ty| has(p, &[Sc::OptRef, Sc::OptFn]);
            t.file == "avr" && f.va.is_some() && f.params.iter().any(nullable)
        },
    ),
    symptom(
        Symptom::Ice("alignment mismatch between ABI and layout"),
        known(
            "enum-scalar-alignment",
            Rustc,
            "an enum that is as large as its tag is treated as an integer, even if a variant contains \
             an empty struct with a larger alignment than integers of this size have. An example for \
             32-bit x86 is `#[repr(i64)] enum E { A(Z) }` with `#[repr(align(8))] struct Z;`. Only \
             compilers with debug assertions check this",
            |_, f| all(f).any(|t| t.any(&|t| matches!(t, Ty::Data(..)))),
        ),
    ),
    known(
        "hexagon-variadic-split",
        Llvm,
        "a 64-bit named argument that does not fit into the last register goes on the stack. LLVM's \
         `va_start` does not account for that, and variadic arguments are read from the wrong place",
        |t, f| {
            t.file == "hexagon"
                && f.va.is_some()
                && f.params.iter().any(|p| p.layout(4).1 >= 8)
                && f.params.iter().map(|p| p.layout(4).0.div_ceil(4)).sum::<u32>() + 1 > 6
        },
    ),
    symptom(
        Symptom::Ice("Cannot select"),
        known(
            "aarch64-windows-variadic-half",
            Llvm,
            "LLVM cannot select code for constant half-precision arguments of optimised calls to \
             variadic functions on Windows, where these go in integer registers",
            |t, f| {
                t.file == "aarch64"
                    && t.rust.contains("windows")
                    && f.va.is_some()
                    && all(f).any(|p| has(p, &[Sc::F16, Sc::Bf16]))
            },
        ),
    ),
    known(
        "empty-struct-over-aligned",
        Rustc,
        "an over-aligned empty struct occupies no space on 64-bit PowerPC, but whatever comes after \
         it is aligned like it, which can skip a register. rustc ignores it. (It does take care of \
         this on mips64.)",
        |t, f| {
            t.file == "powerpc64"
                && f.params
                    .iter()
                    .chain(f.va.iter().flatten())
                    .any(|t| empty(t) && t.layout(8).1 > 8)
        },
    ),
    known(
        "powerpc-small-struct-return",
        Rustc,
        "structs of up to 8 bytes are returned in registers on all 32-bit PowerPC ELF targets other \
         than Linux, such as the BSDs. rustc always returns them through a pointer",
        |t, f| t.name == "powerpc-netbsd" && f.ret.as_ref().is_some_and(|t| t.is_agg()),
    ),
    known(
        "x86-darwin-vector-alignment",
        Rustc,
        "the stack alignment of aggregates that contain vectors: rustc does not look for vectors \
         inside enums and compares the alignment with `< 4` where clang has `<= 4`",
        |t, f| t.name == "i686-darwin" && f.params.iter().any(|t| t.is_agg() && has_vector(t)),
    ),
    known(
        "powerpc64-elfv1-union",
        Rustc,
        "a union with a single float or vector field: clang (and GCC, which goes by the machine \
         mode) passes it like the field, rustc in integer registers",
        |t, f| {
            t.name == "powerpc64-linux-v1"
                && all(f).any(|t| {
                    t.any(&|t| matches!(t, Ty::Union(g) if g.f.iter().any(|f| {
                    has_vector(f) || has(f, &[Sc::F16, Sc::F32, Sc::F64, Sc::F128, Sc::PpcF128])
                })))
                })
        },
    ),
    known(
        "arm64_32-stack-slots",
        Rustc,
        "pointers are 32 bits wide on arm64_32, and so are stack slots for small structs, complex \
         numbers and variadic arguments. rustc uses 64 bits for all of them",
        |t, f| {
            let slots: u32 = f.params.iter().map(|p| p.layout(4).0.div_ceil(8)).sum();
            t.name == "arm64_32-watchos"
                && (f.va.is_some() || f.params.iter().any(aggregate_like) && slots > 8)
        },
    ),
    known(
        "arm64ec-variadic",
        Rustc,
        "variadic functions use the x64 rules on arm64ec (aggregates that are not 1, 2, 4 or 8 \
         bytes large by reference, `bool` extended), but rustc applies the arm64 ones",
        |t, f| t.name == "arm64ec-windows" && f.va.is_some(),
    ),
    known(
        "s390x-vector-in-union-or-array",
        Rustc,
        "a union with a single vector field, or an array of one vector, in a struct: rustc passes it in \
         a vector register, but the rule about looking through single-element aggregates is for \
         structs only. `is_single_vector_element` accepts anything with one field, whereas \
         `is_single_fp_element` gets it right",
        |t, f| {
            let hit = |t: &Ty| matches!(t, Ty::Union(_) | Ty::Array(_, 1)) && has_vector(t);
            t.file == "s390x" && all(f).any(|t| t.any(&hit))
        },
    ),
    known(
        "xtensa-stack-extension",
        Rustc,
        "arguments of less than 4 bytes that do not fit in registers are passed as `byval` of their \
         own size, so nothing extends them to fill the stack slot",
        |t, f| t.file == "xtensa" && f.params.iter().any(|p| narrow(p, 4)) && spills(t, f, 5),
    ),
    known(
        "zero-size-member",
        Unspecified,
        "a struct with a member of type `[T; 0]` or `struct {}`, which are GNU extensions in C: clang \
         does not treat it as a homogeneous aggregate, or as a wrapper around a vector. rustc ignores \
         such members, see rust-lang/rust#58487",
        |t, f| {
            let zero = |t: &Ty| matches!(t, Ty::Array(_, 0));
            let wide = |t: &Ty| matches!(t, Ty::Vector(_, 32..));
            (matches!(t.file, "arm" | "aarch64" | "x86_64" | "powerpc64")
                && all(f).any(|t| t.is_agg() && t.any(&zero)))
                || (t.file == "x86_64" && all(f).any(|t| t.any(&empty) && t.any(&wide)))
        },
    ),
    known(
        "aarch64-windows-variadic-vector",
        Rustc,
        "short vectors go in integer registers in variadic calls on Windows. Clang converts them, \
         rustc leaves it to LLVM, which does not",
        |t, f| t.name == "aarch64-windows" && f.va.iter().flatten().any(has_vector),
    ),
    // ---- rustc: affects unstable features ----
    known(
        "vectorcall-hva",
        Rustc,
        "homogeneous vector aggregates are not implemented for vectorcall",
        |t, f| {
            f.conv == Conv::Vectorcall
                && (t.rust.contains("windows") || x86_32(t))
                && all(f).any(vector_like)
        },
    ),
    known(
        "x86-regparm",
        Rustc,
        "`-Zregparm` only handles integers of up to 32 bits. GCC (16.2.1) and clang use registers for small \
         structs, 64-bit integers and the hidden return pointer as well, and give up on registers \
         after an argument that does not fit. Clang also does so for half-precision floats",
        |t, f| {
            regparm(t)
                && all(f).any(|p| {
                    p.is_agg()
                        || !matches!(p.peel(), Ty::S(_) | Ty::CEnum(..))
                        || scalar(p).is_none_or(|s| {
                            s.size(4) > 4 && !matches!(s, Sc::F64)
                                || matches!(s, Sc::F16 | Sc::Bf16)
                        })
                })
        },
    ),
    known(
        "x86-inreg-f128",
        Rustc,
        "clang marks `f128` arguments of vectorcall functions `inreg`, rustc does not, and LLVM \
         puts them in different places depending on that",
        |t, f| {
            x86_32(t) && f.conv == Conv::Vectorcall && f.params.iter().any(|p| has(p, &[Sc::F128]))
        },
    ),
    known(
        "swift-lowering",
        Rustc,
        "`extern \"Swift\"` uses the C rules for aggregates and for extending small integers, \
         but swiftcc has its own",
        |_, f| {
            f.conv == Conv::Swift
                && all(f).any(|p| p.is_agg() || matches!(p.peel(), Ty::Complex(_)) || narrow(p, 4))
        },
    ),
    known(
        "vectorcall-vector-overflow",
        Rustc,
        "32-bit vectorcall passes vectors by pointer once `xmm0` to `xmm5` are used up, but rustc \
         leaves them to LLVM, which puts them on the stack",
        |t, f| {
            let sse = |t: &Ty| !matches!(scalar(t), Some(s) if !s.is_float());
            x86_32(t)
                && f.conv == Conv::Vectorcall
                && f.params.iter().filter(|p| sse(p)).count() > 6
                && f.params.iter().any(has_vector)
        },
    ),
    known(
        "vectorcall-x86_64-sysv",
        Unspecified,
        "vectorcall is a Windows convention. On other systems clang combines its registers with \
         the System V classification, whereas rustc uses the Windows rules",
        |t, f| {
            f.conv == Conv::Vectorcall
                && t.rust.starts_with("x86_64")
                && !t.rust.contains("windows")
                && all(f).any(|p| p.layout(8).0 > 8 || p.is_agg() || scalar(p).is_none())
        },
    ),
    known(
        "transparent-union-alignment",
        Rustc,
        "the AAPCS ignores the explicit alignment of a struct when it assigns registers, but for a \
         `repr(transparent)` union around such a struct rustc does not. `layout_of_union` sets \
         `unadjusted_abi_align` to the alignment of the field, whereas `univariant` looks through \
         transparent wrappers",
        |t, f| {
            let (aapcs, reg) = match t.file {
                "aarch64" => (matches!(t.name, "aarch64-linux" | "aarch64_be-linux"), 16),
                "arm" => (t.name != "armv7k-watchos", 8),
                _ => (false, 0),
            };
            let union = |mut t: &Ty| {
                while let Ty::Transparent { inner, union: false, .. } = t {
                    t = inner;
                }
                matches!(t, Ty::Transparent { .. })
            };
            aapcs && args(f).any(|p| union(p) && over_aligned(p, reg))
        },
    ),
    // ---- on purpose ----
    known(
        "sparc64-complex-small-int",
        Deliberate,
        "`Complex<i8>` and `Complex<i16>`: rustc follows GCC and clang 24, see `classify_arg`",
        |t, f| t.file == "sparc64" && all(f).any(|t| complex(t, |s| s.size(8) <= 2)),
    ),
    known(
        "powerpc-sparc-complex",
        Deliberate,
        "32-bit PowerPC and SPARC: rustc follows GCC for complex numbers, see \
         `complex_cast_target`; clang treats them as structs",
        |t, f| matches!(t.file, "powerpc" | "sparc") && all(f).any(|t| complex(t, |_| true)),
    ),
    known(
        "x86-complex-f128",
        Deliberate,
        "`Complex<f128>` is aligned to 16 bytes on the stack like in GCC, see `classify_arg`",
        |t, f| {
            let va = f.va.iter().flatten();
            x86_32(t) && f.params.iter().chain(va).any(|p| complex(p, |s| s == Sc::F128))
        },
    ),
    known(
        "mips64-complex-float-slots",
        Deliberate,
        "both halves of a `Complex<f32>` claim an argument slot, see `classify_arg`; clang counts \
         only one for the arguments that follow. And if only one slot is left, rustc passes all of a \
         complex number in integer registers and on the stack, whereas clang uses an FP register",
        |t, f| {
            t.file == "mips64"
                && (f.params.iter().any(|p| complex(p, |s| s == Sc::F32))
                    || f.params.iter().any(|p| complex(p, |s| s == Sc::F64)) && spills(t, f, 8))
        },
    ),
    known(
        "sparc64-slot-count",
        Llvm,
        "structs that are aligned to 16 bytes go in an even-numbered slot. To know how many slots are in \
         use, `SparcV9ABIInfo::classifyType` in clang adds up `Size / 64` for scalars. That is 0 for a \
         `float`, and does not include the slot that LLVM skips before an `i128` or `f128`. rustc takes \
         care of both. (GCC was not available for sparc64)",
        |t, f| {
            let odd = [Sc::F32, Sc::I128, Sc::U128, Sc::F128];
            let mut rest =
                f.params.iter().skip_while(|p| scalar(p).is_none_or(|s| !odd.contains(&s)));
            t.file == "sparc64" && rest.any(|p| p.is_agg() && !empty(p) && p.layout(8).1 >= 16)
        },
    ),
    known(
        "x86_64-softfloat-register-count",
        Llvm,
        "without SSE, LLVM passes floats in integer registers. (GCC 16.2.1 passes them on the stack.) \
         Neither clang nor rustc takes that into account when they count how many of those are left. If \
         there is only one, LLVM does not split the `i128` that clang uses for a struct, but it does \
         split rustc's `{ i64, i64 }`. And aligned structs in the variable part are not aligned if they \
         have to go on the stack, but `va_arg` expects them to be. C to C only works for these if \
         there happens to be a copy at that address",
        |t, f| {
            t.name == "x86_64-softfloat"
                && f.params.iter().any(|p| has(p, &[Sc::F32, Sc::F64]))
                && (f.va.iter().flatten().any(|p| p.is_agg() && p.layout(8).1 >= 16)
                    || f.params.iter().any(|p| p.is_agg() && has(p, &[Sc::I128, Sc::U128])))
        },
    ),
    known(
        "mips-complex-int-return",
        Unspecified,
        "complex integers are returned in one register by rustc and in two by clang",
        |t, f| {
            matches!(t.file, "mips" | "mips64")
                && f.ret.as_ref().is_some_and(|t| complex(t, |s| s.size(8) <= 4))
        },
    ),
    // ---- unclear ----
    known(
        "sparc64-float-union",
        Unspecified,
        "a union with a single float field, or an enum, which is a union in C: clang looks through \
         it and uses an FP register, rustc passes all unions in integer registers",
        |t, f| {
            let float = |t: &Ty| has(t, &[Sc::F16, Sc::F32, Sc::F64, Sc::F128]);
            let hit = |t: &Ty| match t {
                Ty::Union(g) => g.f.iter().any(float),
                Ty::Data(_, vs) => vs.iter().flatten().any(float),
                _ => false,
            };
            t.file == "sparc64" && all(f).any(|t| t.any(&hit))
        },
    ),
    known(
        "x86_64-darwin-x87-union",
        Unspecified,
        "a union of `long double` and something else: Apple's ABI predates a psABI clarification \
         and does not move it to memory",
        |t, f| t.name == "x86_64-darwin" && all(f).any(|t| t.is_agg() && has(t, &[Sc::F80])),
    ),
    known(
        "vector-of-128-bit-elements",
        Unspecified,
        "vectors whose elements are 128 bits wide: LLVM splits these into scalars. rustc and clang \
         avoid that by passing a different vector type in different situations. No vendor-defined \
         vector type looks like this",
        |_, f| all(f).any(|t| t.any(&|t| matches!(t, Ty::Vector(Sc::I128 | Sc::F128, _)))),
    ),
    known(
        "enum-with-empty-payload",
        Unspecified,
        "an enum with an explicit representation whose variants only contain empty structs: rustc \
         treats it as the bare tag, C sees a union of structs",
        |_, f| {
            all(f).any(|t| {
                t.any(&|t| {
                    matches!(t, Ty::Data(_, vs) if vs.iter().any(|v| !v.is_empty())
                        && vs.iter().flatten().all(|t| t.layout(8).0 == 0))
                })
            })
        },
    ),
    known(
        "x86-union-expansion",
        Llvm,
        "a union with an explicit alignment that makes it larger than its fields: clang passes \
         only the largest field, so the next argument is in a different place than `sizeof` says",
        |t, f| {
            x86_32(t)
                && f.params.iter().any(|t| matches!(t.peel(), Ty::Union(g) if g.align.is_some()))
        },
    ),
    known(
        "x86-thiscall-struct",
        Unspecified,
        "a small struct as the first argument of a thiscall function: clang passes its contents in \
         `ecx`, rustc and GCC pass it on the stack. The convention is meant for a `this` pointer",
        |t, f| {
            x86_32(t)
                && f.conv == Conv::Thiscall
                && f.params.iter().any(|p| p.is_agg() || matches!(p.peel(), Ty::Complex(_)))
        },
    ),
    known(
        "x86-msvc-explicit-alignment",
        Unspecified,
        "structs with an explicit alignment that is lower than the natural one count as \"required \
         alignment\" in clang and are passed by pointer, but not in rustc",
        |t, f| {
            x86_32(t)
                && t.rust.contains("windows")
                && all(f).any(|p| {
                    p.any(&|t| matches!(t, Ty::Struct(g) | Ty::Union(g) if g.align.is_some()))
                })
        },
    ),
    known(
        "x86-windows-variadic-vector",
        Unspecified,
        "a vector as a named argument of a variadic function on 32-bit Windows",
        |t, f| {
            x86_32(t)
                && t.rust.contains("windows")
                && f.va.is_some()
                && f.params.iter().any(|p| matches!(p.peel(), Ty::Vector(..)))
        },
    ),
    known(
        "riscv-loongarch-complex-int-struct",
        Llvm,
        "a struct that contains only a complex integer: `detectFPCCEligibleStructHelper` in clang \
         does not check that the element type is a float and expands it into two registers",
        |t, f| {
            matches!(t.file, "riscv" | "loongarch")
                && all(f)
                    .any(|t| t.is_agg() && t.any(&|t| matches!(t, Ty::Complex(s) if s.is_int())))
        },
    ),
    known(
        "arm-half-vectors",
        Unspecified,
        "vectors of half-precision floats without `fullfp16`: clang passes them as integer \
         vectors, rustc as `<4 x half>`, which LLVM splits up",
        |t, f| {
            t.file == "arm"
                && all(f).any(|t| t.any(&|t| matches!(t, Ty::Vector(Sc::F16 | Sc::Bf16, _))))
        },
    ),
    known(
        "mips-decay-padding",
        Unspecified,
        "`rustc_pass_indirectly_in_non_rustic_abis` does not advance the argument offset on MIPS. \
         It is only used for `va_list`, which is a plain pointer there",
        |t, f| matches!(t.file, "mips" | "mips64") && f.params.iter().any(Ty::decays),
    ),
    // ---- targets whose C ABI rustc does not claim to implement in full ----
    known(
        "avr-aggregates",
        Rustc,
        "rustc passes all aggregates by pointer, which it copied from clang (see the comment in \
         `callconv/avr.rs`). Clang has since got an implementation of the rules of avr-gcc, which \
         uses registers",
        |t, f| t.file == "avr" && all(f).any(aggregate_like),
    ),
    known(
        "amdgcn-aggregates",
        Rustc,
        "`extern \"C\"` is not implemented for AMDGPU (see the FIXME in `callconv/amdgpu.rs`), so most \
         aggregates are passed by pointer, whereas clang uses registers",
        |t, f| t.file == "amdgpu" && all(f).any(aggregate_like),
    ),
    known(
        "msp430-aggregates",
        Unspecified,
        "clang does not implement the EABI for MSP430, but passes structs on the stack. rustc \
         implements the part about structs of more than 4 bytes, which are passed by pointer. It \
         does the same with most smaller ones, which the EABI passes by value",
        |t, f| t.file == "msp430" && all(f).any(aggregate_like),
    ),
    known(
        "xtensa-aggregates",
        Llvm,
        "clang has no rules for Xtensa and uses its defaults: structs are passed on the stack, and \
         returned through a pointer. rustc follows the manual, which uses registers",
        |t, f| t.file == "xtensa" && all(f).any(aggregate_like),
    ),
    known(
        "bpf-large-struct",
        Llvm,
        "clang marks structs of more than 16 bytes as `byval`, which LLVM rejects for BPF (\"pass by \
         value not supported\"), so they cannot be passed in C. rustc passes them by pointer",
        |t, f| t.file == "bpf" && args(f).any(|p| aggregate_like(p) && p.layout(8).0 > 16),
    ),
    known(
        "bpf-return-extension",
        Rustc,
        "rustc assumes that small integers are returned extended, clang does not do that",
        |t, f| t.file == "bpf" && f.ret.as_ref().is_some_and(|t| narrow(t, 8)),
    ),
    known(
        "avr-bool-extension",
        Rustc,
        "clang extends `bool` arguments to 8 bits and relies on it, rustc does not",
        |t, f| t.file == "avr" && all(f).any(|t| scalar(t) == Some(Sc::Bool)),
    ),
    known(
        "amdgcn-extension",
        Rustc,
        "AMDGCN: clang extends small integers to 32 bits and relies on it, rustc does not",
        |t, f| t.file == "amdgpu" && all(f).any(|p| narrow(p, 4)),
    ),
    // ---- LLVM ----
    known(
        "aarch64-softfloat-explicit-alignment",
        Llvm,
        "the AAPCS ignores the explicit alignment of a struct when it assigns registers, but clang \
         only does so for the hard-float ABI: `classifyArgumentType` compares with \
         `AArch64ABIKind::AAPCS`, and not with `AAPCSSoft`",
        |t, f| t.name == "aarch64-softfloat" && args(f).any(|p| over_aligned(p, 16)),
    ),
    known(
        "x86_64-union-f128-doubles",
        Llvm,
        "a union of an `f128` and two doubles belongs in two SSE registers, which is where rustc and \
         GCC pass it. For the first half, clang's `GetSSETypeAtOffset` returns all of the `fp128`, \
         which `GetX86_64ByValArgumentPair` then replaces with an `i64`, so it ends up in an integer \
         register",
        |t, f| {
            let hit = |t: &Ty| {
                matches!(t, Ty::Union(_) | Ty::Data(..))
                    && has(t, &[Sc::F128])
                    && t.layout(8).0 == 16
                    && fields(t).any(|f| !has(f, &[Sc::F128]) && f.layout(8).0 > 8)
            };
            t.file.starts_with("x86") && t.ptr == 8 && all(f).any(|t| t.any(&hit))
        },
    ),
    known(
        "aarch64-darwin-variadic-vector-struct",
        Llvm,
        "a struct of vectors as a variadic argument on Darwin: `va_arg` in clang expects it to be \
         aligned to 16 bytes, but LLVM only aligns such a block to 8 (`CC_AArch64_Custom_Stack_Block`). \
         C to C is broken, too",
        |t, f| {
            t.name == "aarch64-darwin" && f.va.iter().flatten().any(|t| t.is_agg() && has_vector(t))
        },
    ),
    known(
        "x86_64-avx-union",
        Llvm,
        "a union with more than 16 bytes, of which not all are part of a vector of that size: the psABI \
         (3.2.3, 5c) puts it in memory, and so do rustc and GCC. Clang only keeps track of 16 bytes. If \
         a member is a vector (or an `f128`), it uses a YMM or ZMM register for all of the union. For \
         structs it checks for this, but not for unions, see `X86_64ABIInfo::classify`",
        |t, f| {
            let max = if t.name == "x86_64-linux-avx512" { 64 } else { 32 };
            let sse = |t: &Ty| has_vector(t) || has(t, &[Sc::F128]);
            let hit = |t: &Ty| match t {
                Ty::Union(g) => {
                    let size = t.layout(8).0;
                    let full = |f: &Ty| matches!(f.peel(), Ty::Vector(..)) && f.layout(8).0 == size;
                    // Clang gets it right if all members are larger than 16 bytes, but no vectors.
                    let vector = |f: &Ty| sse(f) && (f.layout(8).0 == 16 || full(f));
                    let agree = g.f.iter().any(full) && g.f.iter().all(vector);
                    size > 16 && size <= max && g.f.iter().any(vector) && !agree
                }
                _ => false,
            };
            matches!(t.name, "x86_64-linux-avx2" | "x86_64-linux-avx512")
                && all(f).any(|t| t.any(&hit))
        },
    ),
    known_extra(
        "preserve-most-return",
        Llvm,
        "`extern \"rust-cold\"` uses LLVM's `preserve_most`. The RISC-V and LoongArch backends save \
         and restore the return value register along with the others, so the caller sees its old \
         contents",
        Symptom::Values,
        |t, x| x == X::Cold && matches!(t.file, "riscv" | "loongarch"),
    ),
    known_extra(
        "x86-32-preserve-most-return",
        Llvm,
        "for `preserve_most` (`extern \"rust-cold\"`), `X86RegisterInfo::getCalleeSavedRegs` returns \
         the list for 64-bit mode in 32-bit mode as well. `popl %r8` is then encoded as `popl %eax`, \
         which overwrites the return value",
        Symptom::Values,
        |t, x| x == X::Cold && x86_32(t),
    ),
    known_extra(
        "x86-32-preserve-most-unwind",
        Llvm,
        "the same wrong list as in `x86-32-preserve-most-return`: `r8` and others have no DWARF \
         numbers in 32-bit mode, so LLVM crashes in `CFIInstrInserter` if there is unwind or debug \
         information. `-g1` and a `preserve_most` function that calls another one crash clang, too",
        Symptom::Ice("killed by signal"),
        |t, x| x == X::Cold && x86_32(t),
    ),
    known_extra(
        "preserve-most-unsupported",
        Rustc,
        "`extern \"rust-cold\"` is accepted everywhere except on Windows, but not every LLVM \
         backend implements `preserve_most`",
        Symptom::Ice("Unsupported calling convention"),
        |_, x| x == X::Cold,
    ),
    known_extra(
        "x86-interrupt-fpo",
        Llvm,
        "interrupt handlers save the XMM registers, but on 32-bit Windows with CodeView debug \
         information, `X86AsmPrinter::EmitSEHInstruction` considers `SEH_SaveXMM` unreachable. In a \
         regular build of clang, this goes unnoticed, since `llvm_unreachable` does not trap there",
        Symptom::Ice("killed by signal"),
        |t, x| x == X::Interrupt && t.name == "i686-windows-msvc",
    ),
    known_extra(
        "llvm-intrinsic-elementtype",
        Rustc,
        "calls to `extern \"llvm-intrinsic\"` functions do not go through `FnAbi`, so the \
         `elementtype` attribute that `ldrex` and `strex` need is never added, and LLVM crashes",
        Symptom::Ice("killed by signal"),
        |_, x| x == X::Intrinsic,
    ),
    // ---- different sizes or alignments ----
    symptom(
        Symptom::Layout,
        known(
            "aix-power-alignment",
            Rustc,
            "AIX aligns `double` to 8 bytes only as the first member of a struct, which `repr(C)` \
             does not implement (there is a lint, `uses_power_alignment`)",
            |t, f| t.name == "powerpc64-aix" && all(f).any(|t| t.is_agg() && has(t, &[Sc::F64])),
        ),
    ),
    known(
        "x86-64-bit-vector-return",
        Rustc,
        "clang returns structs containing 64-bit vectors in memory, even where other small structs are \
         returned in registers, but rustc returns them like the others. Rust only has such vectors \
         with `repr(simd)`, which is unstable",
        |t, f| {
            x86_32(t)
                && f.ret
                    .as_ref()
                    .is_some_and(|t| t.is_agg() && t.any(&|t| matches!(t, Ty::Vector(_, 8))))
        },
    ),
    known(
        "x86_64-one-double-vector",
        Unspecified,
        "clang passes a struct containing a vector of one `double` in memory, because GCC does so. \
         Rust has no such vector type outside of `repr(simd)`, which is unstable",
        |t, f| {
            t.rust.starts_with("x86_64")
                && all(f).any(|t| t.any(&|t| matches!(t, Ty::Vector(Sc::F64, 8))))
        },
    ),
    known(
        "x86_64-win64-long-double",
        Unspecified,
        "Windows conventions do not know `f80` or `f128`. rustc passes both by pointer, like MinGW \
         does. Clang only does so for `f80` on Windows itself, and not for `f128` in vectorcall",
        |t, f| {
            t.rust.starts_with("x86_64")
                && (matches!(f.conv, Conv::Win64 | Conv::Efiapi)
                    && all(f).any(|t| has(t, &[Sc::F80]))
                    || f.conv == Conv::Vectorcall && all(f).any(|t| has(t, &[Sc::F80, Sc::F128])))
        },
    ),
    known(
        "i686-windows-bf16",
        Unspecified,
        "clang returns a struct containing a `__bf16` in an SSE register, but structs with any other \
         floating-point type in an integer register",
        |t, f| {
            x86_32(t)
                && t.rust.contains("windows")
                && f.ret.as_ref().is_some_and(|t| t.is_agg() && has(t, &[Sc::Bf16]))
        },
    ),
    known(
        "aix-vector-struct-alignment",
        Rustc,
        "structs containing vectors are aligned to 16 bytes on the stack, not to 8. (There is a \
         FIXME about this at the top of `powerpc64.rs`.)",
        |t, f| t.name == "powerpc64-aix" && f.params.iter().any(|t| t.is_agg() && has_vector(t)),
    ),
    symptom(
        Symptom::LayoutOrValues,
        known(
            "csky-vector-alignment",
            Unspecified,
            "vectors are aligned to 4 bytes by rustc, which goes by LLVM's data layout, and to their \
             size by clang. Rust only has them with `repr(simd)`, which is unstable",
            |t, f| t.file == "csky" && all(f).any(has_vector),
        ),
    ),
    symptom(
        Symptom::LayoutOrValues,
        known(
            "m68k-i64-alignment",
            Unspecified,
            "`int64_t` and types containing it are aligned to 8 bytes by clang and to 4 by rustc",
            |t, f| {
                t.file == "m68k"
                    && all(f).any(|t| {
                        has(t, &[Sc::I64, Sc::U64])
                            || t.any(&|t| {
                                matches!(t, Ty::CEnum(ERepr::I64, _) | Ty::Data(ERepr::I64, _))
                            })
                    })
            },
        ),
    ),
    symptom(
        Symptom::Layout,
        known(
            "amdgcn-i128-alignment",
            Rustc,
            "clang aligns `__int128` to 16 bytes on AMDGCN, rustc to 8",
            |t, f| t.file == "amdgpu" && all(f).any(|t| has(t, &[Sc::I128, Sc::U128])),
        ),
    ),
    symptom(
        Symptom::Ice("rustc_pass_indirectly_in_non_rustic_abis"),
        known(
            "amdgcn-decay",
            Rustc,
            "`rustc_pass_indirectly_in_non_rustic_abis` is not implemented for AMDGCN. An assertion \
             catches it, and nothing needs it there: `va_list` does not exist",
            |t, f| t.file == "amdgpu" && f.params.iter().any(Ty::decays),
        ),
    ),
    only(
        |_, a| matches!(scalar(a), Some(Sc::I8 | Sc::I16)),
        known(
            "arm64_32-sign-extension",
            Llvm,
            "without optimisation, LLVM turns sign extension of an argument from 8 or 16 to 64 bits into \
             nothing, although the caller only extends it to 32 bits",
            |t, f| {
                t.name == "arm64_32-watchos"
                    && f.params.iter().any(|t| matches!(scalar(t), Some(Sc::I8 | Sc::I16)))
            },
        ),
    ),
    Known {
        extra: |t, _| t.file == "m68k",
        ..symptom(
            Symptom::Miscompiled,
            known(
                "m68k-miscompilation",
                Llvm,
                "LLVM's M68k backend extends the wrong register if a 16-bit integer is in an address \
                 register, and puts copies, which set the flags, between a comparison and the branch \
                 that depends on it. See NOTES.md",
                |t, _| t.file == "m68k",
            ),
        )
    },
    symptom(
        Symptom::Crash,
        known(
            "powerpc-variadic-complex",
            Llvm,
            "clang crashes when reading complex numbers from a `va_list` on 32-bit PowerPC",
            |t, f| t.file == "powerpc" && f.va.iter().flatten().any(|t| complex(t, |_| true)),
        ),
    ),
    symptom(
        Symptom::Crash,
        known(
            "vectorcall-long-double",
            Llvm,
            "LLVM crashes on `f80` arguments of vectorcall functions, and on the way in which clang \
             passes structs and complex numbers made of `f128`",
            |t, f| {
                t.is_x86()
                    && f.conv == Conv::Vectorcall
                    && all(f).any(|t| has(t, &[Sc::F80, Sc::F128]))
            },
        ),
    ),
    symptom(
        Symptom::Crash,
        known(
            "vectorcall-i128-vector",
            Llvm,
            "on x86-64 Windows, LLVM crashes on calls of vectorcall functions with a struct that \
             contains a vector of one `i128`",
            |t, f| {
                t.rust.starts_with("x86_64")
                    && t.rust.contains("windows")
                    && f.conv == Conv::Vectorcall
                    && all(f).any(|t| {
                        t.is_agg() && t.any(&|t| matches!(t, Ty::Vector(Sc::I128 | Sc::U128, _)))
                    })
            },
        ),
    ),
    symptom(
        Symptom::Crash,
        known(
            "vectorcall-tail-call",
            Llvm,
            "on x86-64 other than Windows, LLVM crashes on tail calls of vectorcall functions if a \
             struct is passed in memory, because of its size, its alignment or for lack of registers",
            |t, f| {
                t.rust.starts_with("x86_64")
                    && !t.rust.contains("windows")
                    && f.conv == Conv::Vectorcall
                    && f.params.iter().any(aggregate_like)
            },
        ),
    ),
    symptom(
        Symptom::Crash,
        known(
            "x86-thiscall-struct-crash",
            Llvm,
            "LLVM crashes on thiscall tail calls that pass a struct on the stack, no matter which \
             compiler they come from. This is the same crash as in `vectorcall-tail-call`",
            |t, f| x86_32(t) && f.conv == Conv::Thiscall && f.params.iter().any(aggregate_like),
        ),
    ),
    symptom(
        Symptom::Crash,
        known(
            "avr-empty-struct",
            Llvm,
            "clang crashes on empty struct arguments on AVR",
            |t, f| t.file == "avr" && f.params.iter().any(empty),
        ),
    ),
    symptom(
        Symptom::Ice("nvptx64.rs"),
        known(
            "nvptx-overaligned",
            Rustc,
            "a type with an alignment of more than 16 runs into an `unreachable!`, both in \
             `classify_aggregate` and in `classify_arg_kernel`",
            |t, f| t.file == "nvptx64" && all(f).any(|t| t.is_agg() && t.layout(8).1 > 16),
        ),
    ),
    known_extra(
        "xtensa-unsized",
        Rustc,
        "unsized arguments of `extern \"C\"` functions fail an assertion, because `classify_arg_ty` \
         does not leave them alone like all others do",
        Symptom::Ice("arg.layout.is_sized()"),
        |t, x| x == X::ForeignUnsized && t.file == "xtensa",
    ),
    known_extra(
        "aarch64-tailcc-reload",
        Llvm,
        "`extern \"tail\"` on AArch64: the callee pops its arguments, and the caller undoes that right \
         after the call. A reload from the stack can end up before that instruction, and then reads \
         from the wrong address",
        Symptom::Values,
        |t, x| x == X::Tail && t.file == "aarch64",
    ),
    known_extra(
        "x86-tailcc-aligned-stack",
        Llvm,
        "`extern \"tail\"` on x86: the callee pops its arguments, and LLVM gets the amount wrong if \
         one of them is aligned to more than the stack (32 bits), or more than 16 bytes (64 bits). \
         Fixed in LLVM on 2026-10-27, but not in the version used here",
        Symptom::Values,
        |t, x| x == X::Tail && t.is_x86(),
    ),
    symptom(
        Symptom::Ice("mir/block.rs"),
        known(
            "x86_64-windows-empty-return",
            Rustc,
            "calling a function that returns an empty struct crashes rustc, because the return \
             value is indirect but the place it goes to has already been treated as a ZST. This \
             happens with MSVC targets, too, but there C has no empty structs of size 0, so they \
             are not generated",
            |t, f| {
                let win = matches!(f.conv, Conv::Win64 | Conv::Efiapi | Conv::Vectorcall);
                t.rust.starts_with("x86_64")
                    && (win || t.rust.contains("windows") && f.conv == Conv::C)
                    && f.ret.as_ref().is_some_and(empty)
            },
        ),
    ),
    symptom(
        Symptom::Symbol,
        known(
            "win32-decoration-decay",
            Rustc,
            "the `@n` suffix of stdcall, fastcall and vectorcall symbols counts the full size of \
             types with `rustc_pass_indirectly_in_non_rustic_abis` instead of that of a pointer",
            |t, f| {
                t.rust.contains("windows") && f.conv != Conv::C && f.params.iter().any(Ty::decays)
            },
        ),
    ),
];

/// Is `f` known to fail in some way?
pub fn func(t: &Target, f: &Func) -> bool {
    KNOWN.iter().any(|k| k.symptom != Symptom::Miscompiled && (k.func)(t, f))
}

pub fn extra(t: &Target, x: X) -> bool {
    KNOWN.iter().any(|k| k.symptom != Symptom::Miscompiled && (k.extra)(t, x))
}

/// The type of the argument that a failed check is about: `a1.f0` is in the second one.
fn argument<'a>(f: &'a Func, path: &str) -> Option<&'a Ty> {
    let (list, n) = match path.strip_prefix("va") {
        Some(n) => (f.va.as_ref()?, n),
        None => (&f.params, path.strip_prefix('a')?),
    };
    let end = n.find(|c: char| !c.is_ascii_digit()).unwrap_or(n.len());
    list.get(n[..end].parse::<usize>().ok()?)
}

/// The entry that explains why `case` failed, if there is one.
pub fn explain(t: &Target, case: &Case, kind: &Kind) -> Option<&'static Known> {
    // If the program died without a trace, any function may be at fault. (Layout checks belong to no
    // function either.)
    let failed: Vec<usize> = kind.fails().iter().map(|f| f.func).filter(|i| *i < 2000).collect();
    let blame = |i: usize| failed.is_empty() || kind.class() == "layout" || failed.contains(&i);
    let guilty = |k: &Known| {
        k.culprit.is_none_or(|c| {
            kind.fails().iter().all(|f| {
                let arg = case.funcs.get(f.func).and_then(|x| argument(x, &f.path));
                arg.is_none_or(|a| c(t, a))
            })
        })
    };
    // A wrong return value cannot be due to the arguments. Without this, an entry about arguments
    // would hide any problem with return values that occurs together with them.
    let mut case = case.clone();
    for f in kind.fails().iter().filter(|f| f.path == "ret" || f.path.starts_with("ret.")) {
        if let Some(func) = case.funcs.get_mut(f.func) {
            func.params.clear();
            func.va = None;
        }
    }
    KNOWN
        .iter()
        .filter(|k| k.symptom.matches(kind) && guilty(k))
        .find(|k| affects(k, t, &case, &blame))
}

/// Would this function keep the program from being built?
pub fn crashes(t: &Target, f: &Func) -> bool {
    let stops = |s| matches!(s, Symptom::Ice(_) | Symptom::Crash | Symptom::Symbol);
    KNOWN.iter().any(|k| stops(k.symptom) && (k.func)(t, f))
}

/// Entries that say that this case should have failed.
pub fn predicted<'a>(t: &'a Target, case: &'a Case) -> impl Iterator<Item = &'static Known> + 'a {
    KNOWN.iter().filter(|k| affects(k, t, case, &|_| true))
}

fn affects(k: &Known, t: &Target, case: &Case, blame: &dyn Fn(usize) -> bool) -> bool {
    case.funcs.iter().enumerate().any(|(i, f)| blame(i) && (k.func)(t, f))
        || case.extras.iter().enumerate().any(|(i, x)| blame(1000 + i) && (k.extra)(t, x.kind))
        // The layout of a type does not depend on what is done with it, and rustc's panics say where
        // they come from, so it does not matter either which construct leads there.
        || matches!(k.symptom, Symptom::Layout | Symptom::LayoutOrValues | Symptom::Ice(_))
            && case.extras.iter().any(|x| {
                let params = x.tys.clone();
                let (va, va_fwd, via_ptr) = (None, false, false);
                (k.func)(t, &Func { conv: Conv::C, params, ret: None, va, va_fwd, via_ptr, seed: 0 })
            })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ty::Agg;

    #[test]
    fn scalars_of_nested_structs() {
        let inner = Ty::Struct(Agg { f: vec![Ty::S(Sc::Ptr)], ..Agg::default() });
        let t = Ty::Struct(Agg { f: vec![Ty::S(Sc::F32), inner], ..Agg::default() });
        assert_eq!(scalars(&t), Some(vec![Sc::F32, Sc::Ptr]));
        assert_eq!(scalars(&Ty::Union(Agg { f: vec![t], ..Agg::default() })), None);
    }

    #[test]
    fn ids_are_unique() {
        let mut ids: Vec<_> = KNOWN.iter().map(|k| k.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), KNOWN.len());
    }
}
