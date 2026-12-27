//! Turns a [`Case`] into a Rust file and a C file that call each other.
//!
//! For every signature this emits a callee and a caller in each language:
//!
//! ```text
//!   rs_caller_N --args--> c_callee_N    C checks the arguments
//!   rs_caller_N <--ret--- c_callee_N    Rust checks the return value
//!   c_caller_N  --args--> rs_callee_N   Rust checks the arguments
//!   c_caller_N  <--ret--- rs_callee_N   C checks the return value
//! ```
//!
//! Values are compared leaf by leaf against constants, never against memory, so padding is ignored
//! but everything the languages define is covered. Each comparison gets an id; the harness knows how
//! many comparisons to expect, so a program that silently skips some does not count as passing.

use std::collections::HashMap;
use std::fmt::Write;

use crate::case::{Case, Func};
use crate::prepare::Info;
use crate::rng::Rng;
use crate::target::{Conv, Target};
use crate::ty::{Agg, ERepr, Sc, Ty, Val};

/// Where a value was when it was checked.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub enum Dir {
    /// Argument passed from Rust, checked by C.
    RustToCArg,
    /// Return value from C, checked by Rust.
    CToRustRet,
    /// Argument passed from C, checked by Rust.
    CToRustArg,
    /// Return value from Rust, checked by C.
    RustToCRet,
    /// Size or alignment of a type, compared between the languages.
    Layout,
    /// Rust calling Rust (the unstable Rust ABIs and other Rust-only constructs).
    RustToRust,
}

#[derive(Clone, Debug)]
pub struct Check {
    pub func: usize,
    pub dir: Dir,
    /// E.g. `a2.f0.f1`, or a type name for layout checks.
    pub path: String,
    /// Shape of the whole argument the leaf belongs to.
    pub shape: String,
}

/// Who calls whom.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    /// Each language calls the other. This is the actual test.
    Cross,
    /// C calls C. If this fails as well, clang (or LLVM) disagrees with itself, and no choice that
    /// rustc makes could be right.
    COnly,
    /// Rust calls Rust, using the same ABI string.
    RustOnly,
}

pub struct Program {
    pub rust: String,
    pub c: String,
    pub checks: Vec<Check>,
    /// How many of the checks compare sizes and alignments.
    pub layout_checks: usize,
}

#[derive(Clone)]
struct Names {
    rust: String,
    c: String,
}

pub struct Emitter<'a> {
    pub t: &'a Target,
    pub info: &'a Info,
    mode: Mode,
    names: HashMap<Ty, Names>,
    /// Types in definition order, for the layout checks.
    order: Vec<Ty>,
    pub rs_items: String,
    pub c_items: String,
    /// Bodies of `rs_main` and `abi_main`.
    pub rs_main: String,
    c_main: String,
    pub checks: Vec<Check>,
    /// Whether anything uses `Box`.
    pub needs_alloc: bool,
    tmp: usize,
    cur: (usize, Dir, String),
}

fn hex(bits: u128) -> String {
    format!("{bits:#x}")
}

/// For an integer of up to 32 bits: its value extended to 64 bits according to its type.
fn widened(s: Sc, bits: u128) -> Option<u64> {
    Some(match s {
        Sc::Bool | Sc::U8 | Sc::U16 | Sc::U32 => bits as u64,
        Sc::I8 => bits as i8 as i64 as u64,
        Sc::I16 => bits as i16 as i64 as u64,
        Sc::I32 => bits as i32 as i64 as u64,
        _ => return None,
    })
}

fn hilo(bits: u128) -> (u64, u64) {
    ((bits >> 64) as u64, bits as u64)
}

impl<'a> Emitter<'a> {
    pub fn new(t: &'a Target, info: &'a Info, mode: Mode) -> Self {
        Emitter {
            t,
            info,
            mode,
            names: HashMap::new(),
            order: vec![],
            rs_items: String::new(),
            c_items: String::new(),
            rs_main: String::new(),
            c_main: String::new(),
            checks: vec![],
            needs_alloc: false,
            tmp: 0,
            cur: (0, Dir::Layout, String::new()),
        }
    }

    pub fn at(&mut self, func: usize, dir: Dir, shape: String) {
        self.cur = (func, dir, shape);
    }

    pub fn check_id(&mut self, path: &str) -> usize {
        let (func, dir, shape) = self.cur.clone();
        self.checks.push(Check { func, dir, path: path.to_string(), shape });
        self.checks.len() - 1
    }

    fn fresh(&mut self) -> usize {
        self.tmp += 1;
        self.tmp
    }

    // ---- types -----------------------------------------------------------------------------

    pub fn rust_ty(&mut self, ty: &Ty) -> String {
        if let Ty::Array(e, n) = ty {
            return format!("[{}; {n}]", self.rust_ty(e));
        }
        self.name(ty).rust
    }

    fn c_ty(&mut self, ty: &Ty) -> String {
        self.name(ty).c
    }

    /// A C declaration of `name` with type `ty`. C puts array lengths after the name.
    fn c_decl(&mut self, ty: &Ty, name: &str) -> String {
        match ty {
            Ty::Array(e, n) => self.c_decl(e, &format!("{name}[{n}]")),
            Ty::Transparent { inner, .. } => self.c_decl(inner, name),
            _ => format!("{} {name}", self.c_ty(ty)),
        }
    }

    fn scalar_names(s: Sc) -> (&'static str, &'static str) {
        match s {
            Sc::I8 => ("i8", "i8"),
            Sc::U8 => ("u8", "u8"),
            Sc::I16 => ("i16", "i16"),
            Sc::U16 => ("u16", "u16"),
            Sc::I32 => ("i32", "i32"),
            Sc::U32 => ("u32", "u32"),
            Sc::I64 => ("i64", "i64"),
            Sc::U64 => ("u64", "u64"),
            Sc::I128 => ("i128", "i128"),
            Sc::U128 => ("u128", "u128"),
            Sc::Bool => ("bool", "_Bool"),
            Sc::F16 => ("f16", "_Float16"),
            Sc::Bf16 => ("f16b", "__bf16"),
            Sc::F32 => ("f32", "float"),
            Sc::F64 => ("f64", "double"),
            Sc::F128 => ("f128", "f128_t"),
            Sc::F80 => ("x87_f80", "f80_t"),
            Sc::PpcF128 => ("ppcf128", "ppcf128_t"),
            Sc::Ptr => ("*const u8", "const u8 *"),
            Sc::OptRef => ("Option<&'static u8>", "const u8 *"),
            Sc::OptFn => ("Option<unsafe extern \"C\" fn()>", "fnptr_t"),
            Sc::NonZero => ("core::num::NonZero<u32>", "u32"),
        }
    }

    fn erepr_names(e: ERepr) -> (&'static str, &'static str) {
        match e {
            ERepr::C => ("C", ""),
            ERepr::U8 => ("u8", "u8"),
            ERepr::I16 => ("i16", "i16"),
            ERepr::U32 => ("u32", "u32"),
            ERepr::I64 => ("i64", "i64"),
        }
    }

    fn name(&mut self, ty: &Ty) -> Names {
        if let Ty::S(s) = ty {
            let (r, c) = Self::scalar_names(*s);
            return Names { rust: r.into(), c: c.into() };
        }
        if let Some(n) = self.names.get(ty) {
            return n.clone();
        }
        // Define dependencies first; both languages then see definitions in the same order.
        let (rs, c, names) = self.define(ty);
        self.rs_items += &rs;
        self.c_items += &c;
        self.names.insert(ty.clone(), names.clone());
        self.order.push(ty.clone());
        names
    }

    fn define(&mut self, ty: &Ty) -> (String, String, Names) {
        const DERIVE: &str = "#[derive(Clone, Copy)]\n";
        let mut rs = String::new();
        let mut c = String::new();
        // Reserve the name only after the fields are defined, so numbering follows C's order.
        match ty {
            Ty::S(_) | Ty::Array(..) => unreachable!("not a named type"),
            Ty::Vector(s, n) => {
                let (r, cs) = Self::scalar_names(*s);
                let id = format!("T{}", self.fresh());
                let lanes = *n as u32 / s.size(self.t.ptr);
                writeln!(rs, "#[repr(simd)]\n{DERIVE}pub struct {id}([{r}; {lanes}]);").unwrap();
                writeln!(c, "typedef {cs} {id} __attribute__((vector_size({n})));").unwrap();
                (rs, c, Names { rust: id.clone(), c: id })
            }
            Ty::Complex(s) => {
                let (r, cs) = Self::scalar_names(*s);
                let id = format!("T{}", self.fresh());
                // Clang only parses `_Complex` in front of a keyword, not a typedef name.
                let cs = match s {
                    Sc::I8 => "signed char",
                    Sc::U8 => "unsigned char",
                    Sc::I16 => "short",
                    Sc::U16 => "unsigned short",
                    Sc::I32 if self.t.ptr == 2 => "long",
                    Sc::U32 if self.t.ptr == 2 => "unsigned long",
                    Sc::I32 => "int",
                    Sc::U32 => "unsigned int",
                    Sc::I64 => "long long",
                    Sc::U64 => "unsigned long long",
                    Sc::I128 => "__int128",
                    Sc::U128 => "unsigned __int128",
                    Sc::F80 => "long double",
                    Sc::F128 => "F128_TY",
                    Sc::PpcF128 => "__ibm128",
                    _ => cs,
                };
                writeln!(c, "typedef _Complex {cs} {id};").unwrap();
                (rs, c, Names { rust: format!("Complex<{r}>"), c: id })
            }
            Ty::CEnum(e, n) => {
                let id = format!("T{}", self.fresh());
                self.def_cenum(&mut rs, &mut c, &id, *e, *n as usize);
                (rs, c, Names { rust: id.clone(), c: id })
            }
            Ty::Struct(g) | Ty::Union(g) => {
                let kw = if matches!(ty, Ty::Struct(_)) { "struct" } else { "union" };
                let mut rf = String::new();
                let mut cf = String::new();
                for (i, f) in g.f.iter().enumerate() {
                    writeln!(rf, "    f{i}: {},", self.rust_ty(f)).unwrap();
                    writeln!(cf, "  {};", self.c_decl(f, &format!("f{i}"))).unwrap();
                }
                let id = format!("T{}", self.fresh());
                self.def_agg(&mut rs, &mut c, g, kw, &id, &rf, &cf);
                (rs, c, Names { rust: id.clone(), c: id })
            }
            Ty::Transparent { inner, zsts, union } => {
                let r = self.rust_ty(inner);
                let cn = self.c_ty(inner);
                let id = format!("T{}", self.fresh());
                if *union {
                    let z = if *zsts > 0 { ", b: ()" } else { "" };
                    writeln!(rs, "#[repr(transparent)]\n{DERIVE}pub union {id} {{ a: {r}{z} }}")
                } else {
                    let (pre, post) = Self::zst_fields(*zsts);
                    writeln!(rs, "#[repr(transparent)]\n{DERIVE}pub struct {id}({pre}{r}{post});")
                }
                .unwrap();
                (rs, c, Names { rust: id, c: cn })
            }
            Ty::Data(e, vs) => {
                let fields: Vec<Vec<(String, String)>> = vs
                    .iter()
                    .map(|v| {
                        v.iter()
                            .enumerate()
                            .map(|(i, f)| (self.rust_ty(f), self.c_decl(f, &format!("f{i}"))))
                            .collect()
                    })
                    .collect();
                let id = format!("T{}", self.fresh());
                if fields.iter().all(|v| v.is_empty()) {
                    self.def_cenum(&mut rs, &mut c, &id, *e, vs.len());
                    return (rs, c, Names { rust: id.clone(), c: id });
                }
                let (re, ce) = Self::erepr_names(*e);
                writeln!(rs, "#[repr({re})]\n{DERIVE}pub enum {id} {{").unwrap();
                for (i, v) in fields.iter().enumerate() {
                    let tys = v.iter().map(|f| f.0.clone()).collect::<Vec<_>>().join(", ");
                    let tys = if v.is_empty() { String::new() } else { format!("({tys})") };
                    writeln!(rs, "    V{i}{tys},").unwrap();
                }
                writeln!(rs, "}}").unwrap();
                let body = |v: &[(String, String)]| {
                    v.iter().map(|f| format!(" {};", f.1)).collect::<String>()
                };
                if *e == ERepr::C {
                    let tags: Vec<_> = (0..vs.len()).map(|i| format!("{id}_V{i}")).collect();
                    writeln!(c, "typedef struct {{ enum {{ {} }} tag; union {{", tags.join(", "))
                        .unwrap();
                    for (i, v) in fields.iter().enumerate().filter(|(_, v)| !v.is_empty()) {
                        writeln!(c, "  struct {{{} }} v{i};", body(v)).unwrap();
                    }
                    writeln!(c, "}} u; }} {id};").unwrap();
                } else {
                    writeln!(c, "typedef union {{").unwrap();
                    for (i, v) in fields.iter().enumerate() {
                        writeln!(c, "  struct {{ {ce} tag;{} }} v{i};", body(v)).unwrap();
                    }
                    writeln!(c, "}} {id};").unwrap();
                }
                (rs, c, Names { rust: id.clone(), c: id })
            }
        }
    }

    fn def_cenum(&self, rs: &mut String, c: &mut String, id: &str, e: ERepr, n: usize) {
        let (re, ce) = Self::erepr_names(e);
        let vs = (0..n).map(|i| format!("V{i}")).collect::<Vec<_>>().join(", ");
        writeln!(rs, "#[repr({re})]\n#[derive(Clone, Copy)]\npub enum {id} {{ {vs} }}").unwrap();
        if e == ERepr::C {
            let vs = (0..n).map(|i| format!("{id}_V{i}")).collect::<Vec<_>>().join(", ");
            writeln!(c, "typedef enum {{ {vs} }} {id};").unwrap();
        } else {
            writeln!(c, "typedef {ce} {id};").unwrap();
        }
    }

    fn def_agg(
        &self,
        rs: &mut String,
        c: &mut String,
        g: &Agg,
        kw: &str,
        id: &str,
        rf: &str,
        cf: &str,
    ) {
        let mut repr = "C".to_string();
        let mut attr = String::new();
        if let Some(p) = g.packed {
            write!(repr, ", packed({p})").unwrap();
            writeln!(c, "#pragma pack(push, {p})").unwrap();
        }
        if let Some(a) = g.align {
            write!(repr, ", align({a})").unwrap();
            attr = format!("__attribute__((aligned({a}))) ");
        }
        if g.decay {
            writeln!(rs, "#[rustc_pass_indirectly_in_non_rustic_abis]").unwrap();
        }
        writeln!(rs, "#[repr({repr})]\n#[derive(Clone, Copy)]\npub {kw} {id} {{\n{rf}}}").unwrap();
        writeln!(c, "typedef {kw} {attr}{id} {{\n{cf}}} {id};").unwrap();
        if g.packed.is_some() {
            writeln!(c, "#pragma pack(pop)").unwrap();
        }
    }

    /// Zero-sized fields around the payload of a transparent struct.
    fn zst_fields(n: u8) -> (&'static str, &'static str) {
        match n {
            0 => ("", ""),
            1 => ("", ", ()"),
            // Unlike the others, this one does not have a "trivial ABI" according to rustc, and since
            // it comes first, the payload is not the first field.
            3 => ("[u8; 0], ", ""),
            _ => ("(), ", ", core::marker::PhantomData<u64>"),
        }
    }

    // ---- values ----------------------------------------------------------------------------

    fn rust_scalar(&self, s: Sc, b: u128) -> String {
        let (r, _) = Self::scalar_names(s);
        let (hi, lo) = hilo(b);
        match s {
            // Narrow integers are truncated from a 64-bit value with garbage above them.
            Sc::I8 | Sc::U8 | Sc::I16 | Sc::U16 | Sc::I32 | Sc::U32 => {
                let w = s.size(8) * 8;
                let garbage = 0x5bad_c0de_1357_9bdf_u64 << w;
                format!("(dirty({:#x}) as {r})", garbage | b as u64)
            }
            Sc::I64 | Sc::U64 | Sc::I128 | Sc::U128 => {
                format!("({}u{} as {r})", hex(b), s.size(8) * 8)
            }
            // Not `dirty(b) != 0`, which LLVM miscompiles on m68k, see NOTES.md.
            Sc::Bool => {
                let byte = 0x5bad_c0de_1357_9b00 | b as u64;
                format!("core::mem::transmute::<u8, bool>(dirty({byte:#x}) as u8)")
            }
            Sc::F16 | Sc::F32 | Sc::F64 | Sc::F128 | Sc::Bf16 => {
                format!("{r}::from_bits({})", hex(b))
            }
            Sc::F80 => format!("mk_f80({hi:#x}, {lo:#x})"),
            Sc::PpcF128 => format!("mk_ppcf128({hi:#x}, {lo:#x})"),
            Sc::Ptr => format!("core::ptr::without_provenance::<u8>({})", hex(b)),
            Sc::OptRef => if b == 0 { "None" } else { "Some(&ABI_ANCHOR)" }.into(),
            Sc::OptFn => if b == 0 { "None" } else { "Some(abi_anchor_fn)" }.into(),
            Sc::NonZero => {
                format!("core::mem::transmute::<u32, core::num::NonZero<u32>>({})", hex(b))
            }
        }
    }

    pub fn rust_expr(&mut self, ty: &Ty, v: &Val) -> String {
        let list = |me: &mut Self, ts: &[Ty], vs: &[Val]| {
            ts.iter().zip(vs).map(|(t, v)| me.rust_expr(t, v)).collect::<Vec<_>>()
        };
        match (ty, v) {
            (Ty::S(s), Val::Bits(b)) => self.rust_scalar(*s, *b),
            (Ty::Vector(s, _), Val::Fields(vs)) => {
                let es = self.lanes(*s, vs).join(", ");
                let n = vs.len();
                let (r, id) = (Self::scalar_names(*s).0, self.rust_ty(ty));
                format!("core::mem::transmute::<[{r}; {n}], {id}>([{es}])")
            }
            (Ty::Complex(s), Val::Fields(vs)) => {
                format!("Complex::new({})", self.lanes(*s, vs).join(", "))
            }
            (Ty::CEnum(..), Val::Variant(i, _)) => format!("{}::V{i}", self.rust_ty(ty)),
            (Ty::Struct(g), Val::Fields(vs)) => {
                let es = list(self, &g.f, vs);
                let fs: String =
                    es.iter().enumerate().map(|(i, e)| format!("f{i}: {e}, ")).collect();
                format!("{} {{ {fs}}}", self.rust_ty(ty))
            }
            (Ty::Union(g), Val::Variant(i, vs)) => {
                let e = self.rust_expr(&g.f[*i], &vs[0]);
                format!("{} {{ f{i}: {e} }}", self.rust_ty(ty))
            }
            (Ty::Transparent { inner, zsts, union }, v) => {
                let e = self.rust_expr(inner, v);
                let id = self.rust_ty(ty);
                if *union {
                    format!("{id} {{ a: {e} }}")
                } else {
                    let (pre, post) = Self::zst_fields(*zsts);
                    let pre = pre.replace("[u8; 0]", "[]");
                    format!("{id}({pre}{e}{})", post.replace("<u64>", ""))
                }
            }
            (Ty::Array(t, _), Val::Fields(vs)) => {
                let es: Vec<_> = vs.iter().map(|v| self.rust_expr(t, v)).collect();
                format!("[{}]", es.join(", "))
            }
            (Ty::Data(_, tys), Val::Variant(i, vs)) => {
                let es = list(self, &tys[*i], vs).join(", ");
                let args = if vs.is_empty() { String::new() } else { format!("({es})") };
                format!("{}::V{i}{args}", self.rust_ty(ty))
            }
            _ => unreachable!("value does not match type"),
        }
    }

    fn lanes(&self, s: Sc, vs: &[Val]) -> Vec<String> {
        vs.iter()
            .map(|v| match v {
                Val::Bits(b) => self.rust_scalar(s, *b),
                _ => unreachable!(),
            })
            .collect()
    }

    fn rust_scalar_eq(&self, s: Sc, e: &str, b: u128) -> String {
        let (r, _) = Self::scalar_names(s);
        let (hi, lo) = hilo(b);
        // `{ e }` copies the value out, which is required for fields of packed structs.
        match s {
            Sc::Bool => format!("{{ {e} }} == {}", b != 0),
            s if s.is_int() => format!("{{ {e} }} == {}u{} as {r}", hex(b), s.size(8) * 8),
            Sc::F80 => format!("is_f80({{ {e} }}, {hi:#x}, {lo:#x})"),
            Sc::PpcF128 => format!("is_ppcf128({{ {e} }}, {hi:#x}, {lo:#x})"),
            Sc::Ptr => format!("{{ {e} }}.addr() == {}", hex(b)),
            Sc::OptRef if b == 0 => format!("{{ {e} }}.is_none()"),
            Sc::OptRef => {
                format!("matches!({{ {e} }}, Some(p) if core::ptr::eq(p, &raw const ABI_ANCHOR))")
            }
            Sc::OptFn if b == 0 => format!("{{ {e} }}.is_none()"),
            Sc::OptFn => format!(
                "matches!({{ {e} }}, Some(p) if p as usize == \
                 abi_anchor_fn as unsafe extern \"C\" fn() as usize)"
            ),
            Sc::NonZero => format!("{{ {e} }}.get() == {}", hex(b)),
            _ => format!("{{ {e} }}.to_bits() == {}", hex(b)),
        }
    }

    /// Emit statements that check `e` (a place expression) against `v`.
    pub fn rust_check(&mut self, out: &mut String, e: &str, path: &str, ty: &Ty, v: &Val) {
        match (ty, v) {
            (Ty::S(s), Val::Bits(b)) => {
                let id = self.check_id(path);
                if let Some(want) = widened(*s, *b) {
                    writeln!(out, "    check_wide({{ {e} }} as i64 as u64, {want:#x}, {id});")
                        .unwrap();
                    return;
                }
                let cond = self.rust_scalar_eq(*s, e, *b);
                writeln!(out, "    abi_check(({cond}) as u32, {id});").unwrap();
            }
            (Ty::Vector(s, _), Val::Fields(vs)) => {
                let t = self.fresh();
                let (r, id) = (Self::scalar_names(*s).0, self.rust_ty(ty));
                let n = vs.len();
                // Destructure instead of indexing: bounds checks would drag in panic machinery.
                let pat: Vec<_> = (0..n).map(|i| format!("t{t}_{i}")).collect();
                writeln!(
                    out,
                    "    let [{}] = core::mem::transmute::<{id}, [{r}; {n}]>({{ {e} }});",
                    pat.join(", ")
                )
                .unwrap();
                for (i, v) in vs.iter().enumerate() {
                    self.rust_check(out, &pat[i], &format!("{path}<{i}>"), &Ty::S(*s), v);
                }
            }
            (Ty::Complex(s), Val::Fields(vs)) => {
                let t = self.fresh();
                writeln!(out, "    let t{t} = {{ {e} }};").unwrap();
                for (f, v) in ["re", "im"].iter().zip(vs) {
                    self.rust_check(
                        out,
                        &format!("t{t}.{f}"),
                        &format!("{path}.{f}"),
                        &Ty::S(*s),
                        v,
                    );
                }
            }
            (Ty::CEnum(..), Val::Variant(i, _)) => {
                let id = self.check_id(path);
                let n = self.rust_ty(ty);
                writeln!(
                    out,
                    "    abi_check(({{ {e} }} as i64 == {n}::V{i} as i64) as u32, {id});"
                )
                .unwrap();
            }
            (Ty::Struct(g), Val::Fields(vs)) => {
                for (i, (t, v)) in g.f.iter().zip(vs).enumerate() {
                    self.rust_check(out, &format!("{e}.f{i}"), &format!("{path}.f{i}"), t, v);
                }
            }
            (Ty::Union(g), Val::Variant(i, vs)) => {
                self.rust_check(
                    out,
                    &format!("{e}.f{i}"),
                    &format!("{path}.f{i}"),
                    &g.f[*i],
                    &vs[0],
                );
            }
            (Ty::Transparent { inner, zsts, union }, v) => {
                let f = if *union {
                    "a"
                } else if *zsts > 1 {
                    "1"
                } else {
                    "0"
                };
                self.rust_check(out, &format!("{e}.{f}"), path, inner, v);
            }
            (Ty::Array(t, _), Val::Fields(vs)) => {
                let k = self.fresh();
                let pat: Vec<_> = (0..vs.len()).map(|i| format!("t{k}_{i}")).collect();
                writeln!(out, "    let [{}] = {{ {e} }};", pat.join(", ")).unwrap();
                for (i, v) in vs.iter().enumerate() {
                    self.rust_check(out, &pat[i], &format!("{path}[{i}]"), t, v);
                }
            }
            (Ty::Data(_, tys), Val::Variant(i, vs)) => {
                let first = self.check_id(&format!("{path}.tag"));
                let n = self.rust_ty(ty);
                let k = self.fresh();
                let binds: Vec<_> = (0..vs.len()).map(|j| format!("m{k}_{j}")).collect();
                let pat =
                    if vs.is_empty() { String::new() } else { format!("({})", binds.join(", ")) };
                let mut body = String::new();
                for (j, (t, v)) in tys[*i].iter().zip(vs).enumerate() {
                    let p = format!("{path}.V{i}.{j}");
                    self.rust_check(&mut body, &binds[j], &p, t, v);
                }
                writeln!(out, "    match {{ {e} }} {{\n    {n}::V{i}{pat} => {{").unwrap();
                writeln!(out, "    abi_check(1, {first});\n{body}    }}").unwrap();
                // On a wrong tag, still account for every check so that the total adds up.
                let last = self.checks.len();
                writeln!(out, "    _ => {{ let mut i = {first}; while i < {last} {{").unwrap();
                writeln!(out, "        abi_check(0, i); i += 1; }} }}\n    }}").unwrap();
            }
            _ => unreachable!("value does not match type"),
        }
    }

    fn c_scalar(&self, s: Sc, b: u128) -> String {
        let (_, c) = Self::scalar_names(s);
        let (hi, lo) = hilo(b);
        match s {
            Sc::I8 | Sc::U8 | Sc::I16 | Sc::U16 | Sc::I32 | Sc::U32 => {
                let garbage = 0x5bad_c0de_1357_9bdf_u64 << (s.size(8) * 8);
                format!("({c})dirty({:#x}ULL)", garbage | b as u64)
            }
            Sc::Bool => {
                let byte = 0x5bad_c0de_1357_9b00 | b as u64;
                format!("((union {{ u8 i; _Bool b; }}){{ (u8)dirty({byte:#x}ULL) }}).b")
            }
            _ => self.c_scalar_const(s, hi, lo, b),
        }
    }

    fn c_scalar_const(&self, s: Sc, hi: u64, lo: u64, b: u128) -> String {
        let (_, c) = Self::scalar_names(s);
        match s {
            Sc::I128 | Sc::U128 => format!("({c})((u128){hi:#x}ULL << 64 | {lo:#x}ULL)"),
            Sc::F16 => format!("mk_f16({lo:#x})"),
            Sc::Bf16 => format!("mk_bf16({lo:#x})"),
            Sc::F32 => format!("mk_f32({lo:#x})"),
            Sc::F64 => format!("mk_f64({lo:#x}ULL)"),
            Sc::F128 => format!("mk_f128({hi:#x}ULL, {lo:#x}ULL)"),
            Sc::F80 => format!("mk_f80({hi:#x}, {lo:#x}ULL)"),
            Sc::PpcF128 => format!("mk_ppcf128({hi:#x}ULL, {lo:#x}ULL)"),
            Sc::Ptr => format!("({c})(__UINTPTR_TYPE__){lo:#x}"),
            Sc::OptRef => if b == 0 { "0" } else { "&ABI_ANCHOR" }.into(),
            Sc::OptFn => if b == 0 { "0" } else { "abi_anchor_fn" }.into(),
            Sc::Bool => format!("{b}"),
            _ => format!("({c}){lo:#x}ULL"),
        }
    }

    fn c_scalar_eq(&self, s: Sc, e: &str, b: u128) -> String {
        let (hi, lo) = hilo(b);
        match s {
            Sc::F16 => format!("is_f16({e}, {lo:#x})"),
            Sc::Bf16 => format!("is_bf16({e}, {lo:#x})"),
            Sc::F32 => format!("is_f32({e}, {lo:#x})"),
            Sc::F64 => format!("is_f64({e}, {lo:#x}ULL)"),
            Sc::F128 => format!("is_f128({e}, {hi:#x}ULL, {lo:#x}ULL)"),
            Sc::F80 => format!("is_f80({e}, {hi:#x}, {lo:#x}ULL)"),
            Sc::PpcF128 => format!("is_ppcf128({e}, {hi:#x}ULL, {lo:#x}ULL)"),
            _ => format!("{e} == {}", self.c_scalar_const(s, hi, lo, b)),
        }
    }

    /// Emit statements that store `v` into the C lvalue `e`.
    fn c_init(&mut self, out: &mut String, e: &str, ty: &Ty, v: &Val) {
        match (ty, v) {
            (Ty::S(s), Val::Bits(b)) => {
                writeln!(out, "  {e} = {};", self.c_scalar(*s, *b)).unwrap()
            }
            (Ty::Vector(s, _), Val::Fields(vs)) => {
                let es: Vec<_> = vs
                    .iter()
                    .map(|v| match v {
                        Val::Bits(b) => self.c_scalar(*s, *b),
                        _ => unreachable!(),
                    })
                    .collect();
                writeln!(out, "  {e} = ({}){{{}}};", self.c_ty(ty), es.join(", ")).unwrap();
            }
            (Ty::Complex(s), Val::Fields(vs)) => {
                for (f, v) in ["__real__", "__imag__"].iter().zip(vs) {
                    self.c_init(out, &format!("{f} {e}"), &Ty::S(*s), v);
                }
            }
            (Ty::CEnum(..), Val::Variant(i, _)) => {
                writeln!(out, "  {e} = ({}){i};", self.c_ty(ty)).unwrap()
            }
            (Ty::Struct(g), Val::Fields(vs)) => {
                for (i, (t, v)) in g.f.iter().zip(vs).enumerate() {
                    self.c_init(out, &format!("{e}.f{i}"), t, v);
                }
            }
            (Ty::Union(g), Val::Variant(i, vs)) => {
                self.c_init(out, &format!("{e}.f{i}"), &g.f[*i], &vs[0])
            }
            (Ty::Transparent { inner, .. }, v) => self.c_init(out, e, inner, v),
            (Ty::Array(t, _), Val::Fields(vs)) => {
                for (i, v) in vs.iter().enumerate() {
                    self.c_init(out, &format!("{e}[{i}]"), t, v);
                }
            }
            (Ty::Data(r, tys), Val::Variant(i, vs)) => {
                let (tag, body) = self.data_paths(e, *r, tys, *i);
                writeln!(out, "  {tag} = {i};").unwrap();
                for (j, (t, v)) in tys[*i].iter().zip(vs).enumerate() {
                    self.c_init(out, &format!("{body}.f{j}"), t, v);
                }
            }
            _ => unreachable!("value does not match type"),
        }
    }

    /// C lvalues for the tag and the variant struct of an enum with fields.
    fn data_paths(&self, e: &str, r: ERepr, tys: &[Vec<Ty>], i: usize) -> (String, String) {
        if tys.iter().all(|v| v.is_empty()) {
            (e.to_string(), String::new())
        } else if r == ERepr::C {
            (format!("{e}.tag"), format!("{e}.u.v{i}"))
        } else {
            (format!("{e}.v{i}.tag"), format!("{e}.v{i}"))
        }
    }

    fn c_check(&mut self, out: &mut String, e: &str, path: &str, ty: &Ty, v: &Val) {
        match (ty, v) {
            (Ty::S(s), Val::Bits(b)) => {
                let id = self.check_id(path);
                if let Some(want) = widened(*s, *b) {
                    let (hi, lo) = (want >> 32, want as u32);
                    writeln!(out, "  check_wide({e}, {hi:#x}, {lo:#x}, {id});").unwrap();
                    return;
                }
                writeln!(out, "  abi_check({}, {id});", self.c_scalar_eq(*s, e, *b)).unwrap();
            }
            (Ty::Vector(s, _), Val::Fields(vs)) => {
                for (i, v) in vs.iter().enumerate() {
                    self.c_check(out, &format!("{e}[{i}]"), &format!("{path}<{i}>"), &Ty::S(*s), v);
                }
            }
            (Ty::Complex(s), Val::Fields(vs)) => {
                for ((f, n), v) in [("__real__", "re"), ("__imag__", "im")].iter().zip(vs) {
                    self.c_check(out, &format!("({f} {e})"), &format!("{path}.{n}"), &Ty::S(*s), v);
                }
            }
            (Ty::CEnum(..), Val::Variant(i, _)) => {
                let id = self.check_id(path);
                writeln!(out, "  abi_check({e} == {i}, {id});").unwrap();
            }
            (Ty::Struct(g), Val::Fields(vs)) => {
                for (i, (t, v)) in g.f.iter().zip(vs).enumerate() {
                    self.c_check(out, &format!("{e}.f{i}"), &format!("{path}.f{i}"), t, v);
                }
            }
            (Ty::Union(g), Val::Variant(i, vs)) => {
                self.c_check(out, &format!("{e}.f{i}"), &format!("{path}.f{i}"), &g.f[*i], &vs[0])
            }
            (Ty::Transparent { inner, .. }, v) => self.c_check(out, e, path, inner, v),
            (Ty::Array(t, _), Val::Fields(vs)) => {
                for (i, v) in vs.iter().enumerate() {
                    self.c_check(out, &format!("{e}[{i}]"), &format!("{path}[{i}]"), t, v);
                }
            }
            (Ty::Data(r, tys), Val::Variant(i, vs)) => {
                let id = self.check_id(&format!("{path}.tag"));
                let (tag, body) = self.data_paths(e, *r, tys, *i);
                writeln!(out, "  abi_check({tag} == {i}, {id});").unwrap();
                for (j, (t, v)) in tys[*i].iter().zip(vs).enumerate() {
                    self.c_check(out, &format!("{body}.f{j}"), &format!("{path}.V{i}.{j}"), t, v);
                }
            }
            _ => unreachable!("value does not match type"),
        }
    }

    /// Declare and initialise a C local. Padding is filled with garbage: nothing may depend on it.
    fn c_local(&mut self, out: &mut String, name: &str, ty: &Ty, v: &Val) {
        let (decl, lv) = if ty.decays() {
            (self.c_decl(ty, &format!("{name}[1]")), format!("{name}[0]"))
        } else {
            (self.c_decl(ty, name), name.to_string())
        };
        writeln!(out, "  {decl};\n  __builtin_memset(&{lv}, 0xaa, sizeof({lv}));").unwrap();
        self.c_init(out, &lv, ty, v);
    }

    // ---- functions -------------------------------------------------------------------------

    pub fn func(&mut self, k: usize, f: &Func) {
        let mut r = Rng::new(f.seed);
        let args: Vec<Val> = f.params.iter().map(|t| t.gen_val(&mut r)).collect();
        let va = f.va.as_deref().unwrap_or(&[]);
        let va_vals: Vec<Val> = va.iter().map(|t| t.gen_val(&mut r)).collect();
        let ret_val = f.ret.as_ref().map(|t| t.gen_val(&mut r));
        let variadic = f.va.is_some();
        let abi = f.conv.rust();
        let attr = f.conv.c(self.t);
        let define = f.rust_can_define(&self.info.palette);
        let fwd = f.va_fwd && variadic && define;

        // Signatures.
        let rs_tys: Vec<String> = f.params.iter().map(|t| self.rust_ty(t)).collect();
        let rs_ret = f.ret.as_ref().map(|t| format!(" -> {}", self.rust_ty(t))).unwrap_or_default();
        let c_ret = f.ret.as_ref().map_or("void".into(), |t| self.c_ty(t));
        let mut c_params: Vec<String> = vec![];
        for (i, t) in f.params.iter().enumerate() {
            let n = if t.decays() { format!("a{i}[1]") } else { format!("a{i}") };
            c_params.push(self.c_decl(t, &n));
        }
        if variadic {
            c_params.push("...".into());
        }
        let c_params = if c_params.is_empty() { "void".into() } else { c_params.join(", ") };
        let mut rs_params: Vec<String> =
            rs_tys.iter().enumerate().map(|(i, t)| format!("a{i}: {t}")).collect();
        let rs_ptr_params = {
            let mut v = rs_tys.clone();
            if variadic {
                v.push("...".into());
            }
            v.join(", ")
        };

        // ---- Rust calls C ----
        let mut c = String::new();
        self.at(k, Dir::RustToCArg, String::new());
        let mut body = String::new();
        for (i, (t, v)) in f.params.iter().zip(&args).enumerate() {
            self.cur.2 = t.shape();
            let e = if t.decays() { format!("a{i}[0]") } else { format!("a{i}") };
            self.c_check(&mut body, &e, &format!("a{i}"), t, v);
        }
        let mut va_reader = String::new();
        if variadic {
            let (list, start, end) = match f.conv {
                Conv::Win64 if !self.t.name.contains("windows") => {
                    ("__builtin_ms_va_list", "__builtin_ms_va_start", "__builtin_ms_va_end")
                }
                _ => ("__builtin_va_list", "__builtin_va_start", "__builtin_va_end"),
            };
            writeln!(body, "  {list} ap;\n  {start}(ap, 0);").unwrap();
            if fwd {
                // C hands its va_list to Rust.
                writeln!(body, "  rs_va_{k}(ap);").unwrap();
                writeln!(c, "extern void rs_va_{k}(__builtin_va_list ap);").unwrap();
                write!(va_reader, "#[unsafe(no_mangle)]\npub unsafe extern \"C\" fn rs_va_{k}(mut ap: VaList<'_>) {{\n").unwrap();
                self.rust_va_read(&mut va_reader, va, &va_vals);
                writeln!(va_reader, "}}").unwrap();
            } else {
                self.c_va_read(&mut body, va, &va_vals);
            }
            writeln!(body, "  {end}(ap);").unwrap();
        }
        if let (Some(t), Some(v)) = (&f.ret, &ret_val) {
            self.c_local(&mut body, "r", t, v);
            writeln!(body, "  return r;").unwrap();
        }
        writeln!(c, "{attr} {c_ret} c_callee_{k}({c_params}) {{\n{body}}}").unwrap();

        let mut rs = String::new();
        let mut rs_extern: Vec<String> = rs_params.clone();
        if variadic {
            rs_extern.push("...".into());
        }
        writeln!(
            rs,
            "unsafe extern \"{abi}\" {{ fn c_callee_{k}({}){rs_ret}; }}",
            rs_extern.join(", ")
        )
        .unwrap();
        rs += &va_reader;
        writeln!(
            rs,
            "#[unsafe(no_mangle)]\n#[inline(never)]\npub unsafe extern \"C\" fn rs_caller_{k}() {{"
        )
        .unwrap();
        let mut names = vec![];
        for (i, (t, v)) in f.params.iter().zip(&args).enumerate() {
            let e = self.rust_expr(t, v);
            writeln!(rs, "    let a{i}: {} = {e};", rs_tys[i]).unwrap();
            names.push(format!("a{i}"));
        }
        for (i, (t, v)) in va.iter().zip(&va_vals).enumerate() {
            let e = self.rust_expr(t, v);
            writeln!(rs, "    let v{i}: {} = {e};", self.rust_ty(t)).unwrap();
            names.push(format!("v{i}"));
        }
        let mut callee = format!("c_callee_{k}");
        if self.mode == Mode::RustOnly && define {
            callee = format!("rs_callee_{k}");
        }
        if f.via_ptr {
            writeln!(
                rs,
                "    let fp: unsafe extern \"{abi}\" fn({rs_ptr_params}){rs_ret} = {callee};\n    \
                 let fp = core::ptr::read_volatile(&fp);"
            )
            .unwrap();
            callee = "fp".into();
        }
        let call = format!("{callee}({})", names.join(", "));
        self.at(k, Dir::CToRustRet, f.ret.as_ref().map(Ty::shape).unwrap_or_default());
        if let (Some(t), Some(v)) = (&f.ret, &ret_val) {
            writeln!(rs, "    let r = {call};").unwrap();
            self.rust_check(&mut rs, "r", "ret", t, v);
        } else {
            writeln!(rs, "    {call};").unwrap();
        }
        writeln!(rs, "}}").unwrap();
        writeln!(c, "extern void rs_caller_{k}(void);").unwrap();
        if self.mode != Mode::COnly {
            writeln!(self.c_main, "  rs_caller_{k}();").unwrap();
        }

        // ---- C calls Rust ----
        if define {
            self.at(k, Dir::CToRustArg, String::new());
            if variadic {
                rs_params.push("mut ap: ...".into());
            }
            writeln!(
                rs,
                "#[unsafe(no_mangle)]\npub unsafe extern \"{abi}\" fn rs_callee_{k}({}){rs_ret} {{",
                rs_params.join(", ")
            )
            .unwrap();
            for (i, (t, v)) in f.params.iter().zip(&args).enumerate() {
                self.cur.2 = t.shape();
                self.rust_check(&mut rs, &format!("a{i}"), &format!("a{i}"), t, v);
            }
            if fwd {
                // Rust hands its va_list to C.
                writeln!(
                    rs,
                    "    unsafe extern \"C\" {{ fn c_va_{k}(ap: VaList<'_>); }}\n    c_va_{k}(ap);"
                )
                .unwrap();
                writeln!(c, "void c_va_{k}(__builtin_va_list ap) {{").unwrap();
                self.c_va_read(&mut c, va, &va_vals);
                writeln!(c, "}}").unwrap();
            } else {
                self.rust_va_read(&mut rs, va, &va_vals);
            }
            if let (Some(t), Some(v)) = (&f.ret, &ret_val) {
                let e = self.rust_expr(t, v);
                writeln!(rs, "    {e}").unwrap();
            }
            writeln!(rs, "}}").unwrap();
            writeln!(c, "extern {attr} {c_ret} rs_callee_{k}({c_params});").unwrap();
        }
        // The control needs a C caller even if there is no Rust function to call.
        if define || self.mode == Mode::COnly {
            writeln!(c, "void c_caller_{k}(void) {{").unwrap();
            let mut names = vec![];
            for (i, (t, v)) in f.params.iter().zip(&args).enumerate() {
                self.c_local(&mut c, &format!("a{i}"), t, v);
                names.push(format!("a{i}"));
            }
            for (i, (t, v)) in va.iter().zip(&va_vals).enumerate() {
                self.c_local(&mut c, &format!("v{i}"), t, v);
                names.push(format!("v{i}"));
            }
            let mut callee = format!("rs_callee_{k}");
            if self.mode == Mode::COnly {
                callee = format!("c_callee_{k}");
            }
            if f.via_ptr {
                writeln!(c, "  {attr} {c_ret} (*volatile fp)({c_params}) = {callee};").unwrap();
                callee = "fp".into();
            }
            let call = format!("{callee}({})", names.join(", "));
            self.at(k, Dir::RustToCRet, f.ret.as_ref().map(Ty::shape).unwrap_or_default());
            if let (Some(t), Some(v)) = (&f.ret, &ret_val) {
                writeln!(c, "  {} = {call};", self.c_decl(t, "r")).unwrap();
                self.c_check(&mut c, "r", "ret", t, v);
            } else {
                writeln!(c, "  {call};").unwrap();
            }
            writeln!(c, "}}").unwrap();
            if self.mode != Mode::RustOnly {
                writeln!(self.c_main, "  c_caller_{k}();").unwrap();
            }
        }
        self.rs_items += &rs;
        self.c_items += &c;
    }

    fn rust_va_read(&mut self, out: &mut String, tys: &[Ty], vals: &[Val]) {
        for (i, (t, v)) in tys.iter().zip(vals).enumerate() {
            self.cur.2 = format!("...{}", t.shape());
            writeln!(out, "    let v{i} = ap.next_arg::<{}>();", self.rust_ty(t)).unwrap();
            self.rust_check(out, &format!("v{i}"), &format!("va{i}"), t, v);
        }
    }

    fn c_va_read(&mut self, out: &mut String, tys: &[Ty], vals: &[Val]) {
        for (i, (t, v)) in tys.iter().zip(vals).enumerate() {
            self.cur.2 = format!("...{}", t.shape());
            let ty = self.c_ty(t);
            writeln!(out, "  {ty} v{i} = __builtin_va_arg(ap, {ty});").unwrap();
            self.c_check(out, &format!("v{i}"), &format!("va{i}"), t, v);
        }
    }

    /// Compare size and alignment of every type that was used.
    fn layout_checks(&mut self) {
        let order = std::mem::take(&mut self.order);
        let mut table = String::new();
        let mut body = String::new();
        for (i, ty) in order.iter().enumerate() {
            let n = self.names[ty].clone();
            self.at(usize::MAX, Dir::Layout, ty.shape());
            writeln!(table, "  sizeof({0}), _Alignof({0}),", n.c).unwrap();
            for (j, f) in ["size_of", "align_of"].iter().enumerate() {
                let id = self.check_id(&format!("{f}({})", n.rust));
                writeln!(
                    body,
                    "    abi_check((core::mem::{f}::<{}>() as u32 == *(&raw const C_LAYOUT as *const u32).add({})) as u32, {id});",
                    n.rust,
                    2 * i + j
                )
                .unwrap();
            }
        }
        // The same table from Rust's point of view, for targets where nothing can be executed and
        // the two are compared as constants.
        let rows: String = order
            .iter()
            .map(|t| {
                let n = &self.names[t].rust;
                format!(
                    "    core::mem::size_of::<{n}>() as u32, core::mem::align_of::<{n}>() as u32,\n"
                )
            })
            .collect();
        let len = 2 * order.len() + 1;
        writeln!(
            self.rs_items,
            "#[unsafe(no_mangle)]\npub static RS_LAYOUT: [u32; {len}] = [\n{rows}    0];"
        )
        .unwrap();
        writeln!(self.c_items, "const u32 C_LAYOUT[] = {{\n{table}  0 }};").unwrap();
        writeln!(
            self.rs_items,
            "unsafe extern \"C\" {{ static C_LAYOUT: [u32; {}]; }}",
            2 * order.len() + 1
        )
        .unwrap();
        self.rs_main.insert_str(0, &body);
    }

    pub fn finish(mut self) -> Program {
        self.layout_checks();
        let has = |s: Sc| self.info.palette.scalars.contains(&s);
        let mut rust = String::from(include_str!("../rt/prelude.rs"));
        if has(Sc::F80) {
            rust += include_str!("../rt/prelude_f80.rs");
        }
        if has(Sc::PpcF128) {
            rust += include_str!("../rt/prelude_ppcf128.rs");
        }
        if self.needs_alloc {
            rust += include_str!("../rt/prelude_alloc.rs");
        }
        rust += &self.rs_items;
        write!(
            rust,
            "#[unsafe(no_mangle)]\npub unsafe extern \"C\" fn rs_main() {{\n{}}}\n",
            self.rs_main
        )
        .unwrap();
        let mut c = self.info.c_defines();
        c += "#include \"rt.h\"\ntypedef void (*fnptr_t)(void);\n";
        c += &self.c_items;
        write!(
            c,
            "extern void rs_main(void);\nvoid abi_main(void) {{\n  rs_main();\n{}}}\n",
            self.c_main
        )
        .unwrap();
        let layout_checks = self.checks.iter().filter(|c| c.dir == Dir::Layout).count();
        Program { rust, c, checks: self.checks, layout_checks }
    }
}

pub fn emit(case: &Case, t: &Target, info: &Info, mode: Mode) -> Program {
    let mut e = Emitter::new(t, info, mode);
    for (k, f) in case.funcs.iter().enumerate() {
        e.func(k, f);
    }
    for (k, x) in case.extras.iter().enumerate() {
        x.emit(&mut e, k);
    }
    e.finish()
}
