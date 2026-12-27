//! Rust-only constructs, for the parts of the ABI code that have no C counterpart: the unstable
//! Rust calling conventions, closures, coroutines, trait objects, interrupt handlers, and so on.
//!
//! Clang cannot act as the oracle here, so rustc has to agree with itself: values are passed from
//! one Rust function to another and compared on arrival, just like across the language boundary.
//!
//! A few constructs cannot be called at all, or exist to be rejected. Those are *solo*: they are the
//! only thing in their program, and the oracle is merely that rustc accepts or rejects it cleanly.

use std::fmt::Write;

use serde::{Deserialize, Serialize};

use crate::emit::{Dir, Emitter};
use crate::prepare::Info;
use crate::rng::Rng;
use crate::target::Target;
use crate::ty::{Palette, Sc, Ty, Val, gen_ty};

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Extra {
    pub kind: X,
    pub tys: Vec<Ty>,
    pub seed: u64,
}

/// What kind of code to generate around the types.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub enum X {
    /// Plain functions using one of the Rust ABIs.
    Rust,
    Cold,
    PreserveNone,
    Tail,
    /// Closures called directly, as function pointers and as trait objects.
    Closure,
    FnPtr,
    DynFn,
    DynFnMut,
    BoxFnOnce,
    /// Trait object methods with each kind of receiver.
    Method,
    BoxSelf,
    /// Unsized arguments passed by value.
    Unsized,
    Coroutine,
    Async,
    Gen,
    AsyncGen,
    AsyncClosure,
    TrackCaller,
    /// References and other pointers, which get attributes.
    Refs,
    /// Tuples, options, results: scalar pairs and niches.
    Tuples,
    Never,
    DropGlue,
    // ---- solo ----
    /// The compile-time interpreter compares the ABIs of caller and callee.
    ConstEval,
    Interrupt,
    Kernel,
    Cmse,
    /// `extern "custom"`.
    Custom,
    /// Every ABI string there is. Most are invalid on any given target.
    AbiStrings,
    /// `#[rustc_abi(debug)]` and `#[rustc_abi(assert_eq)]`.
    AbiDebug,
    AbiEq,
    /// Unsized arguments of `extern "C"` functions. These can be declared but not used.
    ForeignUnsized,
    /// Types without a counterpart in C, in the signatures of `extern "C"` functions. As above, they
    /// are only declared: no backend supports all of them everywhere.
    ForeignOdd,
    /// Function pointer types that are rejected wherever they are used. Asking for their ABI anyway
    /// is the only way to reach the checks for them, and then runs into an assertion.
    UnsizedReturn,
    KernelReturn,
    /// `x86-interrupt` with too few arguments.
    NoArguments,
    /// `va_arg` on a target that does not implement it.
    NoVaArg,
    /// A type that is too large to exist.
    TooBig,
    /// An LLVM intrinsic that needs an `elementtype` attribute.
    Intrinsic,
    /// Vectors of unknown length.
    Scalable,
    ThreadLocal,
    /// MemorySanitizer changes which attributes are emitted.
    Msan,
    /// Functions that can unwind, and other ways to declare one.
    Unwind,
    /// Attributes that are deduced from what a function does with an argument.
    Deduce,
}

pub const ALL: &[X] = &[
    X::Rust,
    X::Cold,
    X::PreserveNone,
    X::Tail,
    X::Closure,
    X::FnPtr,
    X::DynFn,
    X::DynFnMut,
    X::BoxFnOnce,
    X::Method,
    X::BoxSelf,
    X::Unsized,
    X::Coroutine,
    X::Async,
    X::Gen,
    X::AsyncGen,
    X::AsyncClosure,
    X::TrackCaller,
    X::Refs,
    X::Tuples,
    X::Never,
    X::DropGlue,
    X::ConstEval,
    X::Interrupt,
    X::Kernel,
    X::Cmse,
    X::Custom,
    X::AbiStrings,
    X::AbiDebug,
    X::AbiEq,
    X::ForeignUnsized,
    X::ForeignOdd,
    X::TooBig,
    X::UnsizedReturn,
    X::KernelReturn,
    X::NoArguments,
    X::NoVaArg,
    X::Intrinsic,
    X::Scalable,
    X::ThreadLocal,
    X::Msan,
    X::Unwind,
    X::Deduce,
];

/// What a solo program is supposed to do.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Expect {
    Compiles,
    /// Fails with an error that contains this text.
    Rejected(&'static str),
    /// Either of the above.
    MayReject(&'static str),
    /// Panics with this message or at this place.
    Panics(&'static str),
}

/// Every ABI string that rustc knows.
const ABIS: &[&str] = &[
    "C",
    "C-unwind",
    "Rust",
    "Swift",
    "aapcs",
    "aapcs-unwind",
    "avr-interrupt",
    "avr-non-blocking-interrupt",
    "cdecl",
    "cdecl-unwind",
    "cmse-nonsecure-call",
    "cmse-nonsecure-entry",
    "custom",
    "efiapi",
    "fastcall",
    "fastcall-unwind",
    "gpu-kernel",
    "llvm-intrinsic",
    "msp430-interrupt",
    "ptx-kernel",
    "riscv-interrupt-m",
    "riscv-interrupt-s",
    "rust-call",
    "rust-cold",
    "rust-invalid",
    "rust-preserve-none",
    "stdcall",
    "stdcall-unwind",
    "system",
    "system-unwind",
    "sysv64",
    "sysv64-unwind",
    "tail",
    "thiscall",
    "thiscall-unwind",
    "vectorcall",
    "vectorcall-unwind",
    "win64",
    "win64-unwind",
    "x86-interrupt",
];

impl X {
    pub fn supported(self, t: &Target) -> bool {
        let arch = |a: &[&str]| a.iter().any(|a| t.rust.starts_with(a));
        match self {
            X::Tail => arch(&["x86_64", "i686", "i586", "aarch64"]),
            X::Interrupt => t.is_x86() || t.rust.starts_with("riscv") || arch(&["avr", "msp430"]),
            X::Kernel => arch(&["amdgcn", "nvptx64"]),
            X::Cmse => arch(&["thumbv8m"]),
            X::Custom => !arch(&["wasm"]),
            X::Intrinsic => arch(&["armv7", "thumbv8m"]) && !t.rust.contains("watchos"),
            X::Scalable => arch(&["aarch64-unknown-linux"]),
            X::ThreadLocal => t.rust.contains("windows"),
            X::Msan => t.name == "x86_64-linux",
            X::KernelReturn => arch(&["nvptx64"]),
            X::NoArguments => t.is_x86(),
            X::NoVaArg => t.name == "riscv32e-none",
            // LLVM runs out of registers.
            X::Deduce => !arch(&["avr"]),
            _ => true,
        }
    }

    /// The program contains nothing else and is not run.
    pub fn solo(self) -> Option<Expect> {
        Some(match self {
            X::ConstEval | X::Interrupt | X::Kernel | X::Cmse | X::Custom => Expect::Compiles,
            X::Intrinsic | X::Scalable | X::ThreadLocal | X::Msan => Expect::Compiles,
            X::ForeignUnsized | X::ForeignOdd | X::Unwind | X::Deduce => Expect::Compiles,
            X::TooBig => Expect::Rejected("too big for the target architecture"),
            X::UnsizedReturn => Expect::Panics("rustc_ty_utils/src/abi.rs"),
            X::KernelReturn => Expect::Panics("Kernels should not return anything"),
            X::NoArguments => Expect::MayReject(""),
            X::NoVaArg => Expect::Panics("ilp32e use a custom ABI"),
            X::AbiStrings => Expect::Rejected("is not a supported ABI for the current target"),
            X::AbiDebug => Expect::Rejected("fn_abi_of("),
            X::AbiEq => Expect::MayReject("ABIs are not compatible"),
            _ => return None,
        })
    }

    pub fn rflags(self) -> &'static [&'static str] {
        match self {
            X::Msan => &["-Zsanitizer=memory", "-Cunsafe-allow-abi-mismatch=sanitizer"],
            X::Unwind => &["-Cpanic=unwind"],
            X::Deduce => &["-Zllvm-writable"],
            _ => &[],
        }
    }
}

/// The pieces that most templates are made of.
struct Parts {
    tys: Vec<Ty>,
    vals: Vec<Val>,
    ret_ty: Ty,
    ret_val: Val,
    /// `a0: T, a1: U`, `T, U` and `v0, v1`.
    params: String,
    plain: String,
    args: String,
    lets: String,
    ret: String,
    ret_expr: String,
}

impl Parts {
    /// Code that checks the arguments. Every call counts as further checks, so this must be emitted
    /// exactly once per time it is executed.
    fn check(&self, e: &mut Emitter<'_>) -> String {
        let mut s = String::new();
        for (i, (t, v)) in self.tys.iter().zip(&self.vals).enumerate() {
            e.rust_check(&mut s, &format!("a{i}"), &format!("a{i}"), t, v);
        }
        s
    }

    /// A function body: check the arguments, produce the return value.
    fn body(&self, e: &mut Emitter<'_>) -> String {
        format!("{}    {}\n", self.check(e), self.ret_expr)
    }

    fn check_ret(&self, e: &mut Emitter<'_>, expr: &str) -> String {
        let mut s = String::new();
        e.rust_check(&mut s, expr, "ret", &self.ret_ty, &self.ret_val);
        s
    }

    /// Check a place holding the first type.
    fn check_first(&self, e: &mut Emitter<'_>, expr: &str) -> String {
        let mut s = String::new();
        e.rust_check(&mut s, expr, expr, &self.tys[0], &self.vals[0]);
        s
    }
}

const SELF: &str = "0x1122_3344_5566_7788";

fn check_self(e: &mut Emitter<'_>, expr: &str) -> String {
    let id = e.check_id("self");
    format!("    check_wide({expr}, {SELF}, {id});\n")
}

impl Extra {
    pub fn random(t: &Target, info: &Info, r: &mut Rng) -> Option<Extra> {
        let kinds: Vec<X> = ALL.iter().copied().filter(|k| k.supported(t)).collect();
        Some(Self::of(*r.pick(&kinds), info, r))
    }

    pub fn of(kind: X, info: &Info, r: &mut Rng) -> Extra {
        let tys = (0..r.range(1, 5)).map(|_| gen_ty(&info.palette, r, 0)).collect();
        Extra { kind, tys, seed: r.next() }
    }

    pub fn supported(&self, t: &Target, _info: &Info) -> bool {
        self.kind.supported(t)
    }

    pub fn mutate(&mut self, p: &Palette, r: &mut Rng) {
        match r.below(4) {
            0 => self.tys.push(gen_ty(p, r, 0)),
            1 if self.tys.len() > 1 => {
                let i = r.below(self.tys.len());
                self.tys.remove(i);
            }
            _ if !self.tys.is_empty() => {
                let i = r.below(self.tys.len());
                self.tys[i].mutate(p, r);
            }
            _ => self.tys.push(gen_ty(p, r, 0)),
        }
        self.tys.truncate(8);
    }

    fn parts(&self, e: &mut Emitter<'_>) -> Parts {
        let mut r = Rng::new(self.seed);
        let mut tys = self.tys.clone();
        if tys.is_empty() {
            tys.push(Ty::S(Sc::I32));
        }
        let vals: Vec<_> = tys.iter().map(|t| t.gen_val(&mut r)).collect();
        let names: Vec<String> = tys.iter().map(|t| e.rust_ty(t)).collect();
        // The last type doubles as the return type.
        let (ret_ty, ret_val) = (tys[tys.len() - 1].clone(), vals[vals.len() - 1].clone());
        let mut lets = String::new();
        for (i, (t, v)) in tys.iter().zip(&vals).enumerate() {
            let x = e.rust_expr(t, v);
            writeln!(lets, "    let v{i}: {} = {x};", names[i]).unwrap();
        }
        let n = names.iter().enumerate();
        Parts {
            params: n.map(|(i, t)| format!("a{i}: {t}")).collect::<Vec<_>>().join(", "),
            plain: names.join(", "),
            args: (0..tys.len()).map(|i| format!("v{i}")).collect::<Vec<_>>().join(", "),
            lets,
            ret: e.rust_ty(&ret_ty),
            ret_expr: e.rust_expr(&ret_ty, &ret_val),
            tys,
            vals,
            ret_ty,
            ret_val,
        }
    }

    pub fn emit(&self, e: &mut Emitter<'_>, k: usize) {
        let p = self.parts(e);
        let shapes: Vec<String> = p.tys.iter().map(Ty::shape).collect();
        e.at(1000 + k, Dir::RustToRust, format!("{:?}({})", self.kind, shapes.join("; ")));
        if self.kind.solo().is_some() {
            let s = self.solo(e, &p);
            e.rs_items += &s;
            return;
        }
        let Parts { params, plain, args, lets, ret, .. } = &p;
        // Items, and the part of `x_main` that follows the definitions of `v0`, `v1`, ...
        let (mut items, mut main) = (String::new(), String::new());
        // These macros keep the templates readable: `format!` with everything in scope.
        macro_rules! items { ($($t:tt)*) => { writeln!(items, $($t)*).unwrap() } }
        macro_rules! main { ($($t:tt)*) => { writeln!(main, $($t)*).unwrap() } }
        match self.kind {
            X::Rust | X::Cold | X::PreserveNone | X::Tail => {
                let abi = match self.kind {
                    X::Rust => "Rust",
                    X::Cold => "rust-cold",
                    X::PreserveNone => "rust-preserve-none",
                    _ => "tail",
                };
                let (body, cr) = (p.body(e), p.check_ret(e, "r"));
                items!(
                    "#[inline(never)]\nunsafe extern \"{abi}\" fn x_callee_{k}({params}) -> {ret} {{\n{body}}}"
                );
                main!("    let r = x_callee_{k}({args});\n{cr}");
            }
            X::Closure | X::DynFn | X::DynFnMut | X::BoxFnOnce => {
                let (cap, body, cr) = (check_self(e, "cap"), p.body(e), p.check_ret(e, "r"));
                main!("    let mut cap = dirty({SELF});");
                main!(
                    "    let mut f = #[inline(never)] move |{params}| -> {ret} {{ unsafe {{\n{cap}    cap = 0;\n{body}    }} }};"
                );
                match self.kind {
                    X::Closure => main!("    let r = f({args});"),
                    X::DynFn => {
                        // `Fn` cannot modify its captures.
                        main = main.replace("    cap = 0;\n", "").replace("let mut f", "let f");
                        main!(
                            "    let f: &dyn Fn({plain}) -> {ret} = core::hint::black_box(&f);\n    let r = f({args});"
                        );
                    }
                    X::DynFnMut => main!(
                        "    let f: &mut dyn FnMut({plain}) -> {ret} = core::hint::black_box(&mut f);\n    let r = f({args});"
                    ),
                    _ => {
                        e.needs_alloc = true;
                        main!("    let mut f = core::mem::ManuallyDrop::new(f);");
                        main!(
                            "    let f: Box<dyn FnOnce({plain}) -> {ret}> = Box::from_raw(&raw mut *f);\n    let r = f({args});"
                        );
                    }
                }
                main!("{cr}");
            }
            X::FnPtr => {
                let (body, cr) = (p.body(e), p.check_ret(e, "r"));
                main!(
                    "    let f: fn({plain}) -> {ret} = core::hint::black_box(|{params}| unsafe {{\n{body}    }});"
                );
                main!("    let r = f({args});\n{cr}");
            }
            X::Method => {
                items!(
                    "struct Ptr_{k}<T: ?Sized>(core::ptr::NonNull<T>, core::marker::PhantomData<T>);\n\
                     impl<T: ?Sized> core::ops::Deref for Ptr_{k}<T> {{ type Target = T; fn deref(&self) -> &T {{ unsafe {{ self.0.as_ref() }} }} }}\n\
                     impl<T: ?Sized + core::marker::Unsize<U>, U: ?Sized> core::ops::CoerceUnsized<Ptr_{k}<U>> for Ptr_{k}<T> {{}}\n\
                     impl<T: ?Sized + core::marker::Unsize<U>, U: ?Sized> core::ops::DispatchFromDyn<Ptr_{k}<U>> for Ptr_{k}<T> {{}}\n\
                     struct S_{k}(u64);"
                );
                let recv = [
                    ("by_ref", "&self".to_string(), "o"),
                    ("by_mut", "&mut self".into(), "o"),
                    (
                        "by_pin",
                        "self: core::pin::Pin<&mut Self>".into(),
                        "core::pin::Pin::new_unchecked(&mut *o)",
                    ),
                    ("by_own", format!("self: Ptr_{k}<Self>"), "own"),
                    ("by_raw", "self: *const Self".into(), "(&raw const *o)"),
                ];
                let (mut decls, mut impls) = (String::new(), String::new());
                main!("    let mut s = S_{k}(dirty({SELF}));");
                main!(
                    "    let own: Ptr_{k}<dyn Tr_{k}> = Ptr_{k}(core::ptr::NonNull::from(&mut s), core::marker::PhantomData);"
                );
                main!("    let o: &mut dyn Tr_{k} = core::hint::black_box(&mut *own.0.as_ptr());");
                for (name, r, call) in &recv {
                    // Not `self.0`, which is the first field of the pointer if that has one.
                    let (cs, body, cr) =
                        (check_self(e, "(*self).0"), p.body(e), p.check_ret(e, "r"));
                    writeln!(decls, "    unsafe fn {name}({r}, {params}) -> {ret};").unwrap();
                    writeln!(impls, "    #[inline(never)]\n    unsafe fn {name}({r}, {params}) -> {ret} {{\n{cs}{body}}}").unwrap();
                    main!("    let r = {call}.{name}({args});\n{cr}");
                }
                items!("trait Tr_{k} {{\n{decls}}}\nimpl Tr_{k} for S_{k} {{\n{impls}}}");
            }
            X::BoxSelf => {
                e.needs_alloc = true;
                let (c1, b1, r1) = (check_self(e, "self.0"), p.body(e), p.check_ret(e, "r"));
                let (c2, b2, r2) = (check_self(e, "self.0"), p.body(e), p.check_ret(e, "r"));
                items!("struct B_{k}(u64, [u64; 3]);");
                items!(
                    "trait Tb_{k} {{\n    unsafe fn by_box(self: Box<Self>, {params}) -> {ret};\n    unsafe fn by_val(self, {params}) -> {ret};\n}}"
                );
                items!(
                    "impl Tb_{k} for B_{k} {{\n    unsafe fn by_box(self: Box<Self>, {params}) -> {ret} {{\n{c1}{b1}}}\n    unsafe fn by_val(self, {params}) -> {ret} {{\n{c2}{b2}}}\n}}"
                );
                main!(
                    "    let mut s = core::mem::ManuallyDrop::new(B_{k}(dirty({SELF}), [0; 3]));"
                );
                main!(
                    "    let b: Box<dyn Tb_{k}> = Box::from_raw(core::hint::black_box(&raw mut *s));\n    let r = b.by_box({args});\n{r1}"
                );
                main!(
                    "    let b: Box<dyn Tb_{k}> = Box::from_raw(core::hint::black_box(&raw mut *s));\n    let r = (*b).by_val({args});\n{r2}"
                );
            }
            X::Unsized => {
                e.needs_alloc = true;
                let (c1, c2) =
                    (check_self(e, "x.as_ptr().add(1).read()"), check_self(e, "x.get()"));
                let id = e.check_id("len");
                let (b1, r1) = (p.body(e), p.check_ret(e, "r"));
                let (b2, r2) = (p.body(e), p.check_ret(e, "r"));
                items!(
                    "trait Get_{k} {{ fn get(&self) -> u64; }}\nimpl Get_{k} for [u64; 2] {{ #[inline(never)] fn get(&self) -> u64 {{ let [_, x] = *self; x }} }}"
                );
                items!(
                    "#[inline(never)]\nunsafe fn us_{k}(x: [u64], {params}) -> {ret} {{\n    abi_check((x.len() == 2) as u32, {id});\n{c1}{b1}}}"
                );
                items!(
                    "#[inline(never)]\nunsafe fn ud_{k}(x: dyn Get_{k}, {params}) -> {ret} {{\n{c2}{b2}}}"
                );
                main!("    let mut s: [u64; 2] = [1, dirty({SELF})];");
                main!(
                    "    let b: Box<[u64]> = Box::from_raw(core::hint::black_box(&raw mut s));\n    let r = us_{k}(*b, {args});\n{r1}"
                );
                main!(
                    "    let b: Box<dyn Get_{k}> = Box::from_raw(core::hint::black_box(&raw mut s));\n    let r = ud_{k}(*b, {args});\n{r2}"
                );
            }
            X::Coroutine => {
                let t0 = e.rust_ty(&p.tys[0]);
                for kind in ["static ", ""] {
                    let (ca, cb) = (p.check_first(e, "a0"), p.check_first(e, "a0"));
                    let (cy, cr) = (p.check_ret(e, "y"), p.check_ret(e, "r"));
                    let y = &p.ret_expr;
                    main!(
                        "    let c = #[coroutine] {kind}|mut a0: {t0}| -> {ret} {{ unsafe {{\n{ca}    let y: {ret} = {y};\n    a0 = yield y;\n{cb}    y\n    }} }};"
                    );
                    main!("    let mut c = core::pin::pin!(c);");
                    main!(
                        "    if let core::ops::CoroutineState::Yielded(y) = core::ops::Coroutine::resume(c.as_mut(), v0) {{\n{cy}    }}"
                    );
                    main!(
                        "    if let core::ops::CoroutineState::Complete(r) = core::ops::Coroutine::resume(c.as_mut(), v0) {{\n{cr}    }}"
                    );
                }
            }
            X::Async => {
                let (b1, b2, cr) = (p.check(e), p.body(e), p.check_ret(e, "r"));
                let pass: Vec<String> = (0..p.tys.len()).map(|i| format!("a{i}")).collect();
                let pass = pass.join(", ");
                items!("async unsafe fn inner_{k}({params}) -> {ret} {{\n{b2}}}");
                items!(
                    "async unsafe fn outer_{k}({params}) -> {ret} {{\n{b1}    inner_{k}({pass}).await\n}}"
                );
                main!("    let f = core::pin::pin!(outer_{k}({args}));");
                main!(
                    "    let mut cx = core::task::Context::from_waker(core::task::Waker::noop());"
                );
                main!(
                    "    if let core::task::Poll::Ready(r) = core::future::Future::poll(f, &mut cx) {{\n{cr}    }}"
                );
            }
            X::Gen => {
                let (y, cr) = (&p.ret_expr, p.check_ret(e, "r"));
                let id = e.check_id("end");
                main!("    let mut g = gen move {{ unsafe {{ let y: {ret} = {y}; yield y; }} }};");
                main!(
                    "    if let Some(r) = g.next() {{\n{cr}    }}\n    abi_check(g.next().is_none() as u32, {id});"
                );
            }
            X::AsyncGen => {
                let (y, cr) = (&p.ret_expr, p.check_ret(e, "r"));
                let id = e.check_id("end");
                main!(
                    "    let g = async gen move {{ unsafe {{ let y: {ret} = {y}; yield y; }} }};\n    let mut g = core::pin::pin!(g);"
                );
                main!(
                    "    let mut cx = core::task::Context::from_waker(core::task::Waker::noop());"
                );
                main!("    use core::async_iter::AsyncIterator;");
                main!(
                    "    if let core::task::Poll::Ready(Some(r)) = g.as_mut().poll_next(&mut cx) {{\n{cr}    }}"
                );
                main!(
                    "    abi_check(matches!(g.as_mut().poll_next(&mut cx), core::task::Poll::Ready(None)) as u32, {id});"
                );
            }
            X::AsyncClosure => {
                // Each of the three traits, on closures that borrow or own what they capture.
                main!(
                    "    let mut cx = core::task::Context::from_waker(core::task::Waker::noop());"
                );
                main!("    let cap = dirty({SELF});\n    let mut count = 0u64;");
                for (n, (tr, bind, mv)) in [
                    ("AsyncFn", "&f", ""),
                    ("AsyncFnMut", "&mut f", ""),
                    ("AsyncFnOnce", "f", "move "),
                    ("AsyncFnOnce", "f", ""),
                ]
                .into_iter()
                .enumerate()
                {
                    let (cs, body, cr) = (check_self(e, "cap"), p.body(e), p.check_ret(e, "r"));
                    let touch = if tr == "AsyncFn" { "" } else { "count += 1; " };
                    items!(
                        "#[inline(never)]\nasync unsafe fn ac_{k}_{n}(mut f: impl {tr}({plain}) -> {ret}, {params}) -> {ret} {{ f({}).await }}",
                        (0..p.tys.len()).map(|i| format!("a{i}")).collect::<Vec<_>>().join(", ")
                    );
                    main!(
                        "    let mut f = async {mv}|{params}| -> {ret} {{ unsafe {{\n{cs}    {touch}\n{body}    }} }};"
                    );
                    main!("    {{ let fut = core::pin::pin!(ac_{k}_{n}({bind}, {args}));");
                    main!(
                        "    if let core::task::Poll::Ready(r) = core::future::Future::poll(fut, &mut cx) {{\n{cr}    }} }}"
                    );
                }
                // An async closure is also an ordinary closure that returns a future.
                let (cs, body, cr) = (check_self(e, "cap"), p.body(e), p.check_ret(e, "r"));
                items!(
                    "#[inline(never)]\nunsafe fn ao_{k}<F: core::future::Future<Output = {ret}>>(f: impl FnOnce({plain}) -> F, {params}) -> F {{ f({}) }}",
                    (0..p.tys.len()).map(|i| format!("a{i}")).collect::<Vec<_>>().join(", ")
                );
                main!(
                    "    let f = async move |{params}| -> {ret} {{ unsafe {{\n{cs}{body}    }} }};"
                );
                main!("    let fut = core::pin::pin!(ao_{k}(f, {args}));");
                main!(
                    "    if let core::task::Poll::Ready(r) = core::future::Future::poll(fut, &mut cx) {{\n{cr}    }}"
                );
                // Called through the ordinary traits, which takes a shim.
                let id = e.check_id("by_fn");
                items!(
                    "#[inline(never)]\nfn by_fn_{k}<F: Fn(u64) -> T, T: core::future::Future<Output = u64>>(f: F) -> T {{ f(5) }}\n#[inline(never)]\nfn by_once_{k}<F: FnOnce(u64) -> T, T: core::future::Future<Output = u64>>(f: F) -> T {{ f(6) }}"
                );
                main!(
                    "    let (f, g) = (core::pin::pin!(by_fn_{k}(async |x: u64| x + 1)), core::pin::pin!(by_once_{k}(async |x: u64| x + 1)));"
                );
                main!(
                    "    abi_check((core::future::Future::poll(f, &mut cx) == core::task::Poll::Ready(6) && core::future::Future::poll(g, &mut cx) == core::task::Poll::Ready(7)) as u32, {id});"
                );
            }
            X::TrackCaller => {
                // Called directly it gets a location, through a pointer it does not.
                let id = e.check_id("line");
                let (b1, cr) = (p.check(e), p.check_ret(e, "r"));
                let y = &p.ret_expr;
                items!(
                    "#[inline(never)]\n#[track_caller]\nunsafe fn tc_{k}({params}, line: u32) -> {ret} {{\n    let l = core::panic::Location::caller().line();\n    abi_check((l == line) as u32, {id});\n{b1}    {y}\n}}"
                );
                main!("    let r = tc_{k}({args}, line!());\n{cr}");
                let (b2, cr) = (p.body(e), p.check_ret(e, "r"));
                items!(
                    "#[inline(never)]\n#[track_caller]\nunsafe fn tp_{k}({params}) -> {ret} {{\n    core::hint::black_box(core::panic::Location::caller());\n{b2}}}"
                );
                main!(
                    "    let f: unsafe fn({plain}) -> {ret} = core::hint::black_box(tp_{k});\n    let r = f({args});\n{cr}"
                );
            }
            X::Refs => {
                let t0 = e.rust_ty(&p.tys[0]);
                for abi in ["Rust", "C"] {
                    let n = &abi[..1];
                    let places = [
                        "(*a)",
                        "(*b)",
                        "(*c.as_ptr())",
                        "(*c.as_ptr().add(1))",
                        "(*d.unwrap_unchecked())",
                        "f.get()",
                        "(*g)",
                        "(*h.as_ptr())",
                        "i.0",
                    ];
                    let checks: String = places.iter().map(|x| p.check_first(e, x)).collect();
                    let (len, cs, cr) =
                        (e.check_id("len"), check_self(e, "j.read()"), p.check_first(e, "(*r)"));
                    items!(
                        "#[inline(never)]\nunsafe extern \"{abi}\" fn rf{n}_{k}<'a>(a: &'a {t0}, b: &mut {t0}, c: &[{t0}], d: Option<&{t0}>, f: &core::cell::Cell<{t0}>,\n    g: *const {t0}, h: core::ptr::NonNull<{t0}>, i: &mut ({t0}, core::marker::PhantomPinned), j: &mut core::mem::MaybeUninit<u64>, s: &str) -> &'a {t0} {{"
                    );
                    items!(
                        "    abi_check((c.len() == 2 && s.len() == 3) as u32, {len});\n{}{checks}    a\n}}",
                        cs.replace("j.read()", "j.assume_init_read()")
                    );
                    main!(
                        "    let (mut b, mut m) = (v0, core::mem::MaybeUninit::new(dirty({SELF})));"
                    );
                    main!(
                        "    let r = rf{n}_{k}(&v0, &mut b, &[v0, v0], Some(&v0), &core::cell::Cell::new(v0), &v0, core::ptr::NonNull::from(&v0), &mut (v0, core::marker::PhantomPinned), &mut m, \"abc\");\n{cr}"
                    );
                }
            }
            X::Tuples => {
                let t0 = e.rust_ty(&p.tys[0]);
                let places = [
                    "a.0",
                    "(*b.as_ref().unwrap_unchecked())",
                    "(*c.as_ref().unwrap_unchecked())",
                    "(*d.as_ptr())",
                    "e.1",
                ];
                let checks: String = places.iter().map(|x| p.check_first(e, x)).collect();
                let (id, c1, c2) = (
                    e.check_id("small"),
                    p.check_first(e, "r.0"),
                    p.check_first(e, "(*r.1.as_ref().unwrap_unchecked())"),
                );
                items!(
                    "#[inline(never)]\nunsafe fn tu_{k}(a: ({t0}, u8), b: Option<{t0}>, c: Result<{t0}, (u16, bool)>, d: core::mem::MaybeUninit<{t0}>, e: (char, {t0}),\n    f: (core::num::NonZero<u8>, bool), g: Option<(u32, f32)>, h: core::ops::Range<usize>, i: core::cmp::Ordering, j: (), z: [u8; 3]) -> ({t0}, Option<{t0}>) {{"
                );
                items!(
                    "    let [_, _, z] = z;\n    let ok = a.1 == 9 && e.0 == '\\u{{1f980}}' && f.0.get() == 7 && f.1 && matches!(g, Some((5, x)) if x.to_bits() == 1.5f32.to_bits()) && h.start == 3 && h.end == 4 && i.is_lt() && z == 8;\n    abi_check(ok as u32, {id});\n{checks}    (a.0, b)\n}}"
                );
                main!(
                    "    let r = tu_{k}((v0, 9), Some(v0), Ok(v0), core::mem::MaybeUninit::new(v0), ('\\u{{1f980}}', v0), (core::num::NonZero::<u8>::new_unchecked(7), true), Some((5, 1.5)), 3..4, core::cmp::Ordering::Less, (), [6, 7, 8]);\n{c1}{c2}"
                );
            }
            X::Never => {
                // Not actually called: there would be no way back.
                let cr = p.check_ret(e, "v");
                items!(
                    "#[inline(never)]\nunsafe fn nr_{k}({params}) -> ! {{ loop {{ core::ptr::read_volatile(&0u8); }} }}"
                );
                items!(
                    "#[inline(never)]\nunsafe extern \"C\" fn nc_{k}({params}) -> ! {{ loop {{ core::ptr::read_volatile(&0u8); }} }}"
                );
                let last = p.tys.len() - 1;
                main!(
                    "    if dirty(0) == 1 {{ nr_{k}({args}); }}\n    if dirty(0) == 1 {{ nc_{k}({args}); }}\n    let v = v{last};\n{cr}"
                );
            }
            X::DropGlue => {
                let t0 = e.rust_ty(&p.tys[0]);
                let id = e.check_id("drops");
                let first = p.check_first(e, "self.0");
                items!(
                    "static DROPS_{k}: core::cell::SyncUnsafeCell<u32> = core::cell::SyncUnsafeCell::new(0);"
                );
                items!(
                    "struct D_{k}({t0}, u32);\nimpl Drop for D_{k} {{ fn drop(&mut self) {{ unsafe {{ *DROPS_{k}.get() += 1; if self.1 == 1 {{\n{first}    }} }} }} }}"
                );
                items!("trait Any_{k} {{}}\nimpl<T> Any_{k} for T {{}}");
                items!(
                    "#[inline(never)]\nunsafe fn eat_{k}<T>(x: T) {{ core::hint::black_box(&x); }}"
                );
                main!(
                    "    eat_{k}(D_{k}(v0, 1));\n    eat_{k}([D_{k}(v0, 2), D_{k}(v0, 2)]);\n    eat_{k}((D_{k}(v0, 2), 3u8, Some(D_{k}(v0, 2))));"
                );
                main!(
                    "    let mut d = core::mem::ManuallyDrop::new((D_{k}(v0, 2), 1u8));\n    core::ptr::drop_in_place(core::hint::black_box(&mut *d as &mut dyn Any_{k} as *mut dyn Any_{k}));"
                );
                main!(
                    "    let mut d = core::mem::ManuallyDrop::new([D_{k}(v0, 2)]);\n    core::ptr::drop_in_place(core::hint::black_box(&mut *d as &mut [D_{k}] as *mut [D_{k}]));"
                );
                main!("    abi_check((*DROPS_{k}.get() == 7) as u32, {id});");
            }
            _ => unreachable!("solo"),
        }
        e.rs_items += &items;
        writeln!(e.rs_items, "#[inline(never)]\nunsafe fn x_main_{k}() {{\n{lets}\n{main}}}")
            .unwrap();
        writeln!(e.rs_main, "    x_main_{k}();").unwrap();
    }

    fn solo(&self, e: &mut Emitter<'_>, p: &Parts) -> String {
        let Parts { params, plain, .. } = p;
        let t = e.t;
        let mut s = String::new();
        macro_rules! s { ($($t:tt)*) => { writeln!(s, $($t)*).unwrap() } }
        match self.kind {
            X::ConstEval => {
                s!(
                    "#[repr(C)] #[derive(Clone, Copy)] struct Ce(u8, f32, [u16; 5]);\n#[repr(C)] #[derive(Clone, Copy)] struct Big([u64; 9]);\n#[repr(C)] #[derive(Clone, Copy)] struct Pair(u64, f64);"
                );
                for abi in ["Rust", "C"] {
                    let n = &abi[..1];
                    s!(
                        "const extern \"{abi}\" fn ce{n}(a: u8, b: (u8, u16), c: &[u8], d: [u64; 4], e: (), f: f32, g: Option<&u8>, h: Ce, i: bool, j: Big, k: Pair, l: i16) -> (u8, u64) {{ (a + b.0 + c[0], d[3]) }}"
                    );
                    s!(
                        "const extern \"{abi}\" fn cr{n}(h: Ce) -> Ce {{ h }}\nconst extern \"{abi}\" fn cp{n}(h: Pair) -> Pair {{ h }}\nconst extern \"{abi}\" fn cu{n}() {{}}"
                    );
                    s!(
                        "const _: () = {{\n    let r = ce{n}(1, (2, 3), &[4], [5, 6, 7, 8], (), 1.0, None, Ce(1, 2.0, [3; 5]), true, Big([1; 9]), Pair(1, 2.0), -1);\n    assert!(r.0 == 7 && r.1 == 8);\n    assert!(cr{n}(Ce(1, 2.0, [3; 5])).2[4] == 3);\n    assert!(cp{n}(Pair(1, 2.0)).0 == 1);\n    cu{n}();\n}};"
                    );
                }
            }
            X::Interrupt => {
                if t.is_x86() {
                    s!("#[repr(C)] pub struct Frame([usize; 5]);");
                    s!(
                        "#[unsafe(no_mangle)]\npub extern \"x86-interrupt\" fn irq(f: Frame) {{ core::hint::black_box(&f); }}"
                    );
                    s!(
                        "#[unsafe(no_mangle)]\npub extern \"x86-interrupt\" fn irq_code(f: Frame, code: usize) {{ core::hint::black_box((&f, code)); }}"
                    );
                } else {
                    let abis: &[&str] = match t.rust {
                        r if r.starts_with("riscv") => &["riscv-interrupt-m", "riscv-interrupt-s"],
                        r if r.starts_with("avr") => {
                            &["avr-interrupt", "avr-non-blocking-interrupt"]
                        }
                        _ => &["msp430-interrupt"],
                    };
                    for (i, abi) in abis.iter().enumerate() {
                        s!(
                            "#[unsafe(no_mangle)]\npub extern \"{abi}\" fn irq{i}() {{ core::hint::black_box(1u8); }}"
                        );
                    }
                }
            }
            X::Kernel => {
                let ptx = if t.rust.starts_with("nvptx") {
                    &["gpu-kernel", "ptx-kernel"][..]
                } else {
                    &["gpu-kernel"]
                };
                for (i, abi) in ptx.iter().enumerate() {
                    s!(
                        "#[unsafe(no_mangle)]\npub unsafe extern \"{abi}\" fn kernel{i}({params}) {{}}"
                    );
                }
                // An aggregate around each argument, since looking through those is most of the work.
                let inner = plain.split(", ").next().unwrap();
                s!(
                    "#[repr(C)] #[derive(Clone, Copy)] pub struct One<T>(T);\n#[repr(C)] #[derive(Clone, Copy)] pub struct Padded<T>(T, [u64; 0]);\n#[repr(C, align(64))] #[derive(Clone, Copy)] pub struct Aligned<T>(T);\n#[repr(C)] #[derive(Clone, Copy)] pub struct Unit;\n#[repr(simd)] #[derive(Clone, Copy)] pub struct V4([f32; 4]);"
                );
                // See `nvptx-overaligned` in `known.rs`.
                let ptx64 = t.rust.starts_with("nvptx");
                let aligned = if ptx64 { "" } else { ", r: One<Aligned<u8>>, s: One<Aligned<V4>>" };
                for (i, abi) in ptx.iter().enumerate() {
                    s!(
                        "#[unsafe(no_mangle)]\npub unsafe extern \"{abi}\" fn wrapped{i}(a: One<{inner}>, b: One<One<{inner}>>, c: Padded<u8>, d: (), e: &u8, f: One<u8>, g: One<u16>, h: One<u32>, i: One<u64>, j: One<u128>, k: One<[u8; 3]>, l: One<f32>, m: Padded<Padded<u8>>, n: One<(u8, u32)>, o: One<&u8>, p: One<V4>, q: Padded<One<V4>> {aligned}) {{}}"
                    );
                }
            }
            X::Cmse => {
                s!(
                    "#[unsafe(no_mangle)]\npub extern \"cmse-nonsecure-entry\" fn entry(a: u32, b: u64) -> u64 {{ b + a as u64 }}"
                );
                s!(
                    "#[unsafe(no_mangle)]\npub unsafe fn call(f: unsafe extern \"cmse-nonsecure-call\" fn(u32, u8, u64) -> u64) -> u64 {{ f(1, 2, 3) }}"
                );
            }
            X::Custom => {
                s!(
                    "unsafe extern \"custom\" {{ fn elsewhere(); }}\n#[unsafe(no_mangle)]\npub static F: unsafe extern \"custom\" fn() = elsewhere;"
                );
            }
            X::AbiStrings => {
                for (i, abi) in ABIS.iter().enumerate() {
                    let args = match *abi {
                        "x86-interrupt" => "_: &u8",
                        "rust-call" => "_: ()",
                        _ => "",
                    };
                    s!("pub type Abi{i} = unsafe extern \"{abi}\" fn({args});");
                    // The only one that is just for function pointers.
                    if *abi != "cmse-nonsecure-call" {
                        s!("unsafe extern \"{abi}\" {{ fn abi_{i}({args}); }}");
                    }
                }
            }
            X::AbiDebug => {
                s!(
                    "#[rustc_abi(debug)]\npub extern \"C\" fn one({params}) {{}}\n#[rustc_abi(debug)]\npub fn two({params}) {{}}\n#[rustc_abi(debug)]\npub type Three = extern \"C\" fn({plain});"
                );
            }
            X::AbiEq => {
                // The first type against itself, against a wrapper, and against all of the others.
                let names: Vec<&str> = plain.split(", ").collect();
                let first = names[0];
                s!(
                    "#[repr(transparent)] pub struct Wrap<T>(T);\npub struct Two(u8, u32);\npub struct Two2(u8, i32);\n#[repr(C)] pub struct Cc(u8, u64);\n#[repr(C)] pub struct Cc2(f32, f32);\n#[repr(C)] pub struct H4([f64; 4]);\n#[repr(C)] pub struct U4([u64; 4]);\npub trait Obj {{}}"
                );
                let mut n = 0;
                let mut eq = |a: &str, b: &str| {
                    s!(
                        "#[rustc_abi(assert_eq)]\npub type Eq{n}C = (extern \"C\" fn({a}) -> {a}, extern \"C\" fn({b}) -> {b});"
                    );
                    s!("#[rustc_abi(assert_eq)]\npub type Eq{n}R = (fn({a}), fn({b}));");
                    n += 1;
                };
                eq(first, &format!("Wrap<{first}>"));
                for b in &names[1..] {
                    eq(first, b);
                }
                let fixed = [
                    "u8",
                    "&'static u8",
                    "&'static [u8]",
                    "Two",
                    "Two2",
                    "Cc",
                    "Cc2",
                    "[u8; 40]",
                    "[u8; 41]",
                    "()",
                    "f32",
                    "[f32; 0]",
                    "i8",
                    "H4",
                    "U4",
                    "bool",
                    "core::mem::MaybeUninit<bool>",
                ];
                for a in fixed {
                    for b in fixed {
                        eq(a, b);
                    }
                }
                s!(
                    "#[rustc_abi(assert_eq)]\npub type EqU1 = (fn([u8]), fn([u8]));\n#[rustc_abi(assert_eq)]\npub type EqU2 = (fn([u8]), fn([u16]));\n#[rustc_abi(assert_eq)]\npub type EqU3 = (fn([u8]), fn(dyn Obj));\n#[rustc_abi(assert_eq)]\npub type EqU4 = (fn(u8), extern \"C\" fn(u8));\n#[rustc_abi(assert_eq)]\npub type EqU5 = (fn([u8]), fn([u8; 40]));"
                );
            }
            X::ForeignUnsized => {
                s!(
                    "pub trait Obj {{}}\n#[rustc_abi(assert_eq)]\npub type A = (extern \"C\" fn([u8], dyn Obj, u8), extern \"C\" fn([u8], dyn Obj, u8));"
                );
            }
            X::Intrinsic => {
                s!(
                    "unsafe extern \"llvm-intrinsic\" {{\n    #[link_name = \"llvm.arm.ldrex.p0\"] fn ldrex(p: *const u32) -> u32;\n    #[link_name = \"llvm.arm.strex.p0\"] fn strex(v: u32, p: *mut u32) -> u32;\n}}"
                );
                s!(
                    "#[unsafe(no_mangle)]\npub unsafe fn exclusive(p: *mut u32) -> u32 {{ let v = ldrex(p); strex(v + 1, p) }}"
                );
            }
            X::Scalable => {
                s!("#[derive(Copy, Clone)]\n#[rustc_scalable_vector(4)]\npub struct Sv(i32);");
                for abi in ["Rust", "C"] {
                    let n = &abi[..1];
                    s!(
                        "#[unsafe(no_mangle)]\n#[inline(never)]\n#[target_feature(enable = \"sve\")]\npub unsafe extern \"{abi}\" fn sv{n}(a: Sv, p: &Sv, b: u32) -> Sv {{ a }}"
                    );
                    s!(
                        "#[unsafe(no_mangle)]\n#[target_feature(enable = \"sve\")]\npub unsafe fn call_sv{n}(p: &Sv) -> Sv {{ sv{n}(*p, p, 1) }}"
                    );
                }
            }
            X::ThreadLocal => {
                s!(
                    "#[thread_local]\nstatic TL: core::cell::Cell<u32> = core::cell::Cell::new(3);\n#[thread_local]\nstatic mut TM: u64 = 5;"
                );
                s!(
                    "#[unsafe(no_mangle)]\npub unsafe fn tls() -> u64 {{ TL.set(4); TM += 1; TL.get() as u64 + TM }}"
                );
            }
            X::Msan => {
                let body = p.body(e);
                let (ret, args, lets) = (&p.ret, &p.args, &p.lets);
                s!(
                    "#[inline(never)]\n#[unsafe(no_mangle)]\npub extern \"C\" fn mu(a: core::mem::MaybeUninit<u64>, b: u64) -> core::mem::MaybeUninit<u64> {{ a }}"
                );
                s!(
                    "#[inline(never)]\nunsafe fn ms({params}) -> {ret} {{\n{body}}}\n#[unsafe(no_mangle)]\npub unsafe fn ms_main() -> {ret} {{\n{lets}    ms({args})\n}}"
                );
            }
            X::Unwind => {
                s!(
                    "#[inline(never)]\n#[unsafe(no_mangle)]\npub unsafe extern \"C-unwind\" fn uw(a: u32) -> u32 {{ a }}\nunsafe extern \"C-unwind\" {{ fn elsewhere(a: u32) -> u32; }}"
                );
                s!(
                    "#[inline(never)]\n#[unsafe(no_mangle)]\npub unsafe fn call_uw() -> u32 {{ elsewhere(1) + uw(2) }}"
                );
                if !t.rust.contains("windows") && !t.rust.contains("apple") {
                    s!(
                        "unsafe extern \"C\" {{ #[linkage = \"extern_weak\"] static weak: Option<unsafe extern \"C\" fn(u32)>; }}"
                    );
                    s!(
                        "#[unsafe(no_mangle)]\npub unsafe fn call_weak() {{ if let Some(f) = weak {{ f(1) }} }}"
                    );
                }
            }
            X::Deduce => {
                // `a` is only read. `b` is written and its address escapes, so there is nothing to say.
                s!("unsafe extern \"C\" {{ fn sink(p: *mut u64); }}");
                s!(
                    "#[inline(never)]\n#[unsafe(no_mangle)]\npub unsafe fn deduce(a: [u64; 8], mut b: [u64; 8]) -> u64 {{ sink(&raw mut b as *mut u64); b[0] ^ a[0] }}"
                );
                s!(
                    "#[unsafe(no_mangle)]\npub unsafe fn deduce_call(p: &[u64; 8]) -> u64 {{ deduce(*p, *p) }}"
                );
                s!(
                    "#[unsafe(no_mangle)]\npub fn writable(p: &mut u64) {{ *p = 1; }}\n#[rustc_no_writable]\n#[unsafe(no_mangle)]\npub fn not_writable(p: &mut u64) {{ *p = 1; }}"
                );
                // The interpreter calls intrinsics by their ABI, too.
                s!("pub const ONES: u32 = 5u32.count_ones() + core::hint::black_box(1);");
            }
            X::TooBig => {
                // The first error is fatal.
                let sig = if self.seed % 2 == 0 {
                    "([u32; usize::MAX])"
                } else {
                    "() -> [u32; usize::MAX]"
                };
                s!("#[rustc_abi(debug)]\npub type Big = extern \"C\" fn{sig};");
            }
            X::UnsizedReturn => {
                s!("#[rustc_abi(debug)]\npub type Ret = extern \"C\" fn() -> [u32];")
            }
            X::KernelReturn => {
                s!("#[rustc_abi(debug)]\npub type Ret = extern \"gpu-kernel\" fn() -> u32;");
            }
            X::NoArguments => {
                s!("#[rustc_abi(debug)]\npub type None = extern \"x86-interrupt\" fn();");
            }
            X::NoVaArg => {
                s!(
                    "#[unsafe(no_mangle)]\npub unsafe extern \"C\" fn va(mut ap: ...) -> i32 {{ ap.next_arg::<i32>() }}"
                );
            }
            X::ForeignOdd => {
                s!(
                    "#[repr(C)] pub struct Marked<T>(core::marker::PhantomData<u8>, T, ());\n#[repr(C)] pub struct With<T>(u64, T);"
                );
                for (i, (lane, n)) in
                    [("f32", 2), ("f32", 4), ("u64", 4), ("f64", 8)].iter().enumerate()
                {
                    s!("#[repr(simd)] #[derive(Clone, Copy)] pub struct V{i}([{lane}; {n}]);");
                }
                let mut tys: Vec<String> = [
                    "()",
                    "char",
                    "[u64; 2]",
                    "[u8; 3]",
                    "&'static u8",
                    "&'static [u8]",
                    "V0",
                    "V1",
                    "V2",
                    "V3",
                    "!",
                ]
                .map(String::from)
                .to_vec();
                for s in ["i8", "u32", "i128", "f16", "f32", "f64", "f128"] {
                    let c = format!("Complex<{s}>");
                    tys.extend([
                        format!("Marked<{s}>"),
                        format!("With<{s}>"),
                        format!("Marked<{c}>"),
                        s.into(),
                        c,
                    ]);
                }
                for (i, a) in tys.iter().enumerate() {
                    s!(
                        "#[rustc_abi(assert_eq)]\npub type Odd{i} = (extern \"C\" fn({a}, u32, {a}) -> {a}, extern \"C\" fn({a}, u32, {a}) -> {a});"
                    );
                }
            }
            _ => unreachable!("not solo"),
        }
        s
    }
}
