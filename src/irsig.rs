//! Compares the LLVM function signatures that rustc and clang generate.
//!
//! This is the oracle for targets that cannot be executed here. LLVM's backends define the final
//! register assignment from the IR signature, so two sides with equivalent signatures agree on the
//! ABI. "Equivalent" is weaker than "equal":
//!
//! * Differences that no backend looks at are ignored: `noundef`, pointee attributes, struct
//!   wrappers, and so on.
//! * `signext`/`zeroext` is a promise by whoever produces a value and an assumption by whoever
//!   consumes it. It is fine to promise more than the other side assumes, so call sites are compared
//!   with definitions rather than declarations with definitions.
//! * A few target-specific equivalences are listed, with reasons, in `normalize`.
//!
//! It is still a weaker oracle than running the code, so `fuzz` only uses it where that is impossible.
//! `audit` uses it on all other targets, because there, a program can pass by accident.

use std::collections::HashMap;

use crate::case::Case;
use crate::run::Fail;
use crate::target::Target;

/// A parsed LLVM type.
#[derive(Clone, Debug, PartialEq)]
enum LTy {
    Void,
    Int(u32),
    Float(&'static str, u32),
    Ptr,
    Vec(u32, Box<LTy>),
    Arr(u32, Box<LTy>),
    Struct(Vec<LTy>, bool),
}

struct Module<'a> {
    types: HashMap<&'a str, &'a str>,
    funcs: HashMap<&'a str, &'a str>,
    /// Direct calls, by callee.
    calls: HashMap<&'a str, &'a str>,
    ptr: u32,
    ptr_align: u32,
    /// Alignment in bytes by `i64` / `f64` / `i128`, where the data layout overrides the default.
    aligns: HashMap<(char, u32), u32>,
}

struct Parser<'a, 'm> {
    s: &'a str,
    m: &'m Module<'a>,
}

const FLOATS: &[(&str, u32)] = &[
    ("half", 2),
    ("bfloat", 2),
    ("float", 4),
    ("double", 8),
    ("fp128", 16),
    ("x86_fp80", 10),
    ("ppc_fp128", 16),
];

impl<'a, 'm> Parser<'a, 'm> {
    fn ws(&mut self) {
        self.s = self.s.trim_start();
    }
    fn eat(&mut self, t: &str) -> bool {
        self.ws();
        if let Some(r) = self.s.strip_prefix(t) {
            self.s = r;
            true
        } else {
            false
        }
    }
    fn num(&mut self) -> u32 {
        self.ws();
        let n = self.s.find(|c: char| !c.is_ascii_digit()).unwrap_or(self.s.len());
        let v = self.s[..n].parse().unwrap_or(0);
        self.s = &self.s[n..];
        v
    }
    fn word(&mut self) -> &'a str {
        self.ws();
        let ok = |c: char| c.is_ascii_alphanumeric() || "_.-$%\"#@:".contains(c);
        let n = self.s.find(|c| !ok(c)).unwrap_or(self.s.len());
        let (w, r) = self.s.split_at(n);
        self.s = r;
        w
    }
    fn ty(&mut self) -> Option<LTy> {
        self.ws();
        if self.eat("<{") {
            let f = self.list("}>")?;
            return Some(LTy::Struct(f, true));
        }
        if self.eat("{") {
            let f = self.list("}")?;
            return Some(LTy::Struct(f, false));
        }
        for (open, close) in [("[", "]"), ("<", ">")] {
            if self.eat(open) {
                let n = self.num();
                self.eat("x");
                let e = Box::new(self.ty()?);
                self.eat(close);
                return Some(if open == "[" { LTy::Arr(n, e) } else { LTy::Vec(n, e) });
            }
        }
        let save = self.s;
        let w = self.word();
        if let Some((n, s)) = FLOATS.iter().find(|(n, _)| *n == w) {
            return Some(LTy::Float(n, *s));
        }
        match w {
            "void" => Some(LTy::Void),
            "ptr" => {
                self.eat("addrspace(");
                Some(LTy::Ptr).inspect(|_| {
                    if save.trim_start().starts_with("ptr addrspace(") {
                        self.num();
                        self.eat(")");
                    }
                })
            }
            _ if w.starts_with('%') => {
                let body = self.m.types.get(w)?;
                Parser { s: body, m: self.m }.ty()
            }
            _ => match w.strip_prefix('i').and_then(|n| n.parse().ok()) {
                Some(n) => Some(LTy::Int(n)),
                None => {
                    self.s = save;
                    None
                }
            },
        }
    }
    fn list(&mut self, close: &str) -> Option<Vec<LTy>> {
        let mut v = vec![];
        loop {
            if self.eat(close) {
                return Some(v);
            }
            v.push(self.ty()?);
            self.eat(",");
        }
    }
    /// Skip a balanced `( ... )`.
    fn parens(&mut self) -> &'a str {
        self.ws();
        let mut depth = 0;
        for (i, c) in self.s.char_indices() {
            match c {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        let r = &self.s[1..i];
                        self.s = &self.s[i + 1..];
                        return r;
                    }
                }
                _ => {}
            }
        }
        ""
    }
}

impl<'a> Module<'a> {
    fn new(ir: &'a str, ptr: u32) -> Module<'a> {
        let mut m = Module {
            types: HashMap::new(),
            funcs: HashMap::new(),
            calls: HashMap::new(),
            ptr,
            ptr_align: ptr,
            aligns: HashMap::new(),
        };
        for l in ir.lines() {
            if let Some((name, body)) = l.split_once(" = type ") {
                m.types.insert(name.trim(), body);
            } else if l.starts_with("define ") || l.starts_with("declare ") {
                if let Some(at) = l.find('@') {
                    m.funcs.insert(symbol(&l[at + 1..]), l);
                }
            } else if let Some(i) = l.find("call ").filter(|_| l.starts_with("  ")) {
                if let Some(at) = l.find('@') {
                    m.calls.insert(symbol(&l[at + 1..]), &l[i..]);
                }
            } else if let Some(dl) = l.strip_prefix("target datalayout = \"") {
                for spec in dl.trim_end_matches('"').split('-') {
                    let k = spec.chars().next().unwrap_or(' ');
                    let mut it = spec[1.min(spec.len())..].split(':');
                    if "ifv".contains(k)
                        && let (Some(Ok(bits)), Some(Ok(al))) =
                            (it.next().map(str::parse), it.next().map(str::parse::<u32>))
                    {
                        m.aligns.insert((k, bits), al / 8);
                    }
                    if let Some(Ok(al)) = spec
                        .strip_prefix("p:")
                        .and_then(|p| p.split(':').nth(1))
                        .map(str::parse::<u32>)
                    {
                        m.ptr_align = al / 8;
                    }
                }
            }
        }
        m
    }

    /// `(size, align)`.
    fn layout(&self, t: &LTy) -> (u32, u32) {
        let up = |x: u32, a: u32| x.next_multiple_of(a.max(1));
        match t {
            LTy::Void => (0, 1),
            LTy::Int(n) => {
                let s = n.div_ceil(8).next_power_of_two();
                let dflt = if *n == 64 { 4 } else { s.min(16) };
                (s, self.aligns.get(&('i', *n)).copied().unwrap_or(dflt).max(1))
            }
            LTy::Float(_, s) => {
                let a = self.aligns.get(&('f', s * 8)).copied().unwrap_or(s.next_power_of_two());
                (up(*s, a), a)
            }
            LTy::Ptr => (self.ptr, self.ptr_align),
            LTy::Vec(n, e) => {
                let s = (n * self.layout(e).0).next_power_of_two();
                // On Arm, for example, 16-byte vectors are only aligned to 8.
                (s, self.aligns.get(&('v', s * 8)).copied().unwrap_or(s).max(1))
            }
            LTy::Arr(n, e) => {
                let (s, a) = self.layout(e);
                (up(s, a) * n, a)
            }
            LTy::Struct(f, packed) => {
                let (mut off, mut al) = (0, 1);
                for t in f {
                    let (s, a) = self.layout(t);
                    let a = if *packed { 1 } else { a };
                    off = up(off, a) + s;
                    al = al.max(a);
                }
                (up(off, al), al)
            }
        }
    }

    /// Reduce a type to the sequence of values that LLVM splits it into.
    fn flatten(&self, t: &LTy, out: &mut Vec<Slot>) {
        match t {
            LTy::Void => {}
            LTy::Struct(f, _) => f.iter().for_each(|t| self.flatten(t, out)),
            LTy::Arr(n, e) => (0..*n).for_each(|_| self.flatten(e, out)),
            LTy::Vec(..) => out.push(Slot::new(format!("v{}", self.layout(t).0))),
            LTy::Int(n) => out.push(Slot::new(format!("i{n}"))),
            LTy::Float(n, _) => out.push(Slot::new(n.to_string())),
            LTy::Ptr => out.push(Slot::new("ptr".into())),
        }
    }

    /// In PTX, an aggregate is a single parameter: an array of bytes with a certain alignment. It
    /// makes no difference whether it is passed as such or with `byval`, or what is in it.
    fn ptx_aggregate(&self, ty: &LTy, t: &Target) -> bool {
        t.file == "nvptx64" && matches!(ty, LTy::Struct(..) | LTy::Arr(..))
    }

    fn ptx_slot(&self, ty: &LTy) -> Slot {
        let (size, align) = self.layout(ty);
        Slot::new(format!("byval{size}@{align}"))
    }

    /// Parse one parameter or argument, `<type> <attributes> [value]`.
    fn param(&self, text: &'a str, t: &Target) -> Option<Vec<Slot>> {
        let mut p = Parser { s: text, m: self };
        let ty = p.ty()?;
        let (mut ext, mut inreg, mut indirect, mut align) = (None, false, None, None);
        loop {
            p.ws();
            if p.s.is_empty() {
                break;
            }
            let w = p.word();
            match w {
                "byval" | "sret" => {
                    let inner = p.parens();
                    let size = Parser { s: inner, m: self }.ty().map(|t| self.layout(&t).0);
                    indirect = Some((w, size.unwrap_or(0)));
                }
                "align" => align = Some(p.num()),
                "signext" => ext = Some('s'),
                "zeroext" => ext = Some('z'),
                "inreg" => inreg = true,
                "" => {
                    // Not a word: skip whatever it is, including attribute arguments.
                    if p.s.starts_with('(') {
                        p.parens();
                    } else {
                        p.s = &p.s[p.s.chars().next().map_or(0, char::len_utf8)..];
                    }
                }
                _ if p.s.starts_with('(') => {
                    p.parens();
                }
                _ => {}
            }
        }
        let mut out = vec![];
        match indirect {
            Some(("byval", size)) => {
                out.push(Slot::new(format!("byval{size}@{}", align.unwrap_or(1))))
            }
            // The size and alignment of `sret` describe memory, not how the pointer is passed.
            Some(_) => out.push(Slot::new("sret".into())),
            None if self.ptx_aggregate(&ty, t) => out.push(self.ptx_slot(&ty)),
            None => self.flatten(&ty, &mut out),
        }
        for s in &mut out {
            widen_bool(s, ext);
            s.ext = ext;
            s.inreg = inreg;
        }
        // Darwin's ABI for arm64_32 packs an array of `i32` into 64-bit registers.
        if let (true, None, LTy::Arr(n, e)) = (t.rust.starts_with("arm64_32"), indirect, &ty)
            && **e == LTy::Int(32)
        {
            out = vec![Slot::new("i64".into()); n.div_ceil(2) as usize];
        }
        // With vectorcall, `inreg` on a struct means that its members are assigned to registers in a
        // second pass, after all other arguments.
        if t.is_x86()
            && inreg
            && matches!(ty, LTy::Struct(..))
            && out.iter().any(|s| !s.ty.starts_with('i') && s.ty != "ptr")
        {
            group(&mut out);
            out.iter_mut().for_each(|s| s.ty = format!("hva{}", s.ty));
        }
        // AAPCS allocates homogeneous and integer aggregates as a unit.
        if is_arm(t) && indirect.is_none() && matches!(ty, LTy::Struct(..) | LTy::Arr(..)) {
            group(&mut out);
        }
        Some(out)
    }

    /// Parse a `define`, `declare` or `call` up to and including its parameter list.
    fn parse(&self, line: &'a str, t: &Target) -> Option<Sig> {
        let at = line.find('@')?;
        let (head, tail) = line.split_at(at);
        // Everything before the return type is linkage, calling convention and return attributes.
        let mut cc = String::new();
        let (mut ext, mut inreg) = (None, false);
        let mut p = Parser { s: head, m: self };
        p.word(); // define / declare / call
        let ret = loop {
            if let Some(t) = p.ty() {
                break t;
            }
            let w = p.word();
            match w {
                "signext" => ext = Some('s'),
                "zeroext" => ext = Some('z'),
                "inreg" => inreg = true,
                "cc" => cc = format!("cc{}", p.num()),
                _ if w.ends_with("cc") || w.ends_with("_kernel") => cc = w.to_string(),
                "" => {
                    if p.s.starts_with('(') {
                        p.parens();
                    } else if p.s.is_empty() {
                        return None;
                    } else {
                        p.s = &p.s[1..];
                    }
                }
                _ => {}
            }
        };
        let mut rets = vec![];
        if self.ptx_aggregate(&ret, t) {
            rets.push(self.ptx_slot(&ret));
        } else {
            self.flatten(&ret, &mut rets);
        }
        for s in &mut rets {
            widen_bool(s, ext);
            s.ext = ext;
            s.inreg = inreg;
        }
        let mut p = Parser { s: &tail[tail.find('(')?..], m: self };
        let mut params = vec![];
        for a in split_top(p.parens()) {
            if !a.trim().is_empty() && a.trim() != "..." {
                params.extend(self.param(a, t)?);
            }
        }
        let mut sig = Sig { cc, ret: rets, params };
        // No x86 convention passes arguments of variadic functions in registers.
        if t.is_x86() && t.ptr == 4 && tail.contains("...") | head.contains("...") {
            sig.params.iter_mut().for_each(|s| s.inreg = false);
        }
        normalize(&mut sig, t);
        Some(sig)
    }

    fn define(&self, name: &str, t: &Target) -> Option<Sig> {
        self.funcs.get(name).filter(|l| l.starts_with("define")).and_then(|l| self.parse(l, t))
    }

    fn call(&self, name: &str, t: &Target) -> Option<Sig> {
        self.calls.get(name).and_then(|l| self.parse(l, t))
    }
}

/// One register- or stack-assigned value.
#[derive(Clone, PartialEq)]
struct Slot {
    ty: String,
    ext: Option<char>,
    inreg: bool,
}

impl Slot {
    fn new(ty: String) -> Slot {
        Slot { ty, ext: None, inreg: false }
    }
}

impl std::fmt::Display for Slot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.ty)?;
        match self.ext {
            Some('s') => f.write_str(" signext")?,
            Some(_) => f.write_str(" zeroext")?,
            None => {}
        }
        if self.inreg { f.write_str(" inreg") } else { Ok(()) }
    }
}

#[derive(Clone, PartialEq)]
struct Sig {
    cc: String,
    ret: Vec<Slot>,
    params: Vec<Slot>,
}

impl std::fmt::Display for Sig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let list = |v: &[Slot]| v.iter().map(Slot::to_string).collect::<Vec<_>>().join(", ");
        write!(f, "{} ({}) -> ({})", self.cc, list(&self.params), list(&self.ret))
    }
}

/// The plain name at the start of `s`, without what stdcall, fastcall and vectorcall add to it.
fn symbol(s: &str) -> &str {
    let s = s.split('(').next().unwrap().trim_matches('"');
    let s = s.strip_prefix("\\01").map_or(s, |s| s.trim_start_matches(['_', '@']));
    s.split('@').next().unwrap()
}

/// Zero-extending one bit or eight bits comes to the same thing for a value of 0 or 1.
fn widen_bool(s: &mut Slot, ext: Option<char>) {
    if s.ty == "i1" && ext == Some('z') {
        s.ty = "i8".into();
    }
}

fn is_arm(t: &Target) -> bool {
    t.file == "arm"
}

fn group(v: &mut Vec<Slot>) {
    if v.len() > 1 {
        let inner: Vec<_> = v.iter().map(Slot::to_string).collect();
        *v = vec![Slot::new(format!("{{{}}}", inner.join(" ")))];
    }
}

/// Target-specific equivalences.
fn normalize(sig: &mut Sig, t: &Target) {
    // arm64_32 has 32-bit pointers, but 64-bit registers.
    let native = if t.rust.starts_with("arm64_32") { 64 } else { t.ptr * 8 };
    let x86_32 = t.is_x86() && t.ptr == 4;
    if t.rust.starts_with("x86_64") && t.rust.contains("windows") && sig.cc == "win64cc" {
        sig.cc.clear();
    }
    for s in sig.ret.iter_mut().chain(&mut sig.params).filter(|s| s.inreg) {
        // Big-endian MIPS passes small structs in the upper bits, which `inreg` asks for. rustc has
        // already moved them there, and passes a whole register.
        if t.file.starts_with("mips") {
            s.inreg = false;
            if s.ty.starts_with('i') {
                (s.ty, s.ext) = (format!("i{native}"), None);
            }
        }
        // Only FastISel looks at it here, and leaves the function to SelectionDAG.
        if t.file.starts_with("powerpc") {
            s.inreg = false;
        }
        // `this` goes to ECX and integers to the stack. Vectors use XMM registers anyway.
        let int = s.ty.starts_with('i') || s.ty == "ptr";
        if x86_32 && (s.ty.starts_with('v') || sig.cc == "x86_thiscallcc" && int) {
            s.inreg = false;
        }
        // With vectorcall, floats use XMM registers anyway as well.
        if sig.cc == "x86_vectorcallcc" && !int {
            s.inreg = false;
        }
    }
    // The way in which the backends return what does not fit into the return registers.
    if t.file == "wasm" && matches!(&sig.ret[..], [s] if s.ty == "i128" || s.ty == "fp128") {
        sig.ret.clear();
        sig.params.insert(0, Slot::new("sret".into()));
    }
    // Without floating-point registers, all of these are passed like integers of the same size.
    if t.name == "aarch64-softfloat" || t.name == "s390x-softfloat" {
        for s in sig.ret.iter_mut().chain(&mut sig.params) {
            match s.ty.as_str() {
                "half" | "bfloat" | "float" | "double" => s.ty = format!("i{native}"),
                "fp128" => s.ty = "i128".into(),
                _ => {}
            }
        }
    }
    if t.name == "x86_64-softfloat" && matches!(&sig.ret[..], [s] if s.ty == "v16") {
        sig.ret = vec![Slot::new("i64".into()); 2];
    }
    // The psABI's name for the default convention.
    if sig.cc == "x86_64_sysvcc" && !t.rust.contains("windows") {
        sig.cc.clear();
    }
    // On Arm, spelling out the default convention changes nothing either.
    let hf = t.rust.ends_with("hf") || t.rust.contains("watchos");
    if is_arm(t) && sig.cc == if hf { "arm_aapcs_vfpcc" } else { "arm_aapcscc" } {
        sig.cc.clear();
    }
    // On x86-64, LLVM only takes the caller's word for System V arguments. The upper bits of return
    // values and of arguments in the Windows convention are never relied on.
    if t.rust.starts_with("x86_64") {
        sig.ret.iter_mut().for_each(|s| s.ext = None);
        if t.rust.contains("windows") || matches!(sig.cc.as_str(), "win64cc" | "x86_vectorcallcc") {
            sig.params.iter_mut().for_each(|s| s.ext = None);
        }
    }
    let mut params = vec![];
    for s in std::mem::take(&mut sig.params) {
        if let Some((size, align)) = s.ty.strip_prefix("byval").and_then(|b| b.split_once('@')) {
            let (size, align): (usize, usize) = (size.parse().unwrap(), align.parse().unwrap());
            // These pass a pointer to a copy, which is what rustc spells out.
            if matches!(t.file, "powerpc" | "sparc" | "wasm") {
                params.push(Slot::new("ptr".into()));
                continue;
            }
            // An empty `byval` occupies no space. PTX is the exception: it is a declared parameter.
            if size == 0 && !t.rust.starts_with("nvptx") {
                continue;
            }
            // 64-bit PowerPC treats `byval` like the doublewords it consists of.
            if t.file == "powerpc64" {
                let word = if align >= 16 { 16 } else { 8 };
                params.extend(vec![Slot::new(format!("i{}", word * 8)); size.div_ceil(word)]);
                continue;
            }
            // The Arm backend assigns `byval` to core registers and stack like an array of words.
            if is_arm(t) {
                let word = if align >= 8 { 8 } else { 4 };
                let mut v = vec![Slot::new(format!("i{}", word * 8)); size.div_ceil(word)];
                group(&mut v);
                params.extend(v);
                continue;
            }
            // Stack slots on x86-64 are 8 bytes and aligned accordingly, whatever `byval` says.
            if t.rust.starts_with("x86_64") && size > 8 && align < 8 {
                params.push(Slot::new(format!("byval{size}@8")));
                continue;
            }
            // Once the registers are used up, a small struct takes one stack slot either way.
            if t.rust.starts_with("x86_64") && size <= 8 && align <= 8 {
                params.push(Slot::new(format!("i{native}")));
                continue;
            }
            // 32-bit x86 passes everything on the stack, so only the resulting bytes matter.
            if x86_32 && align <= 4 {
                params.extend(vec![Slot::new("i32".into()); size.div_ceil(4)]);
                continue;
            }
        }
        // Vectorcall uses XMM registers for floats, but integers without `inreg` are on the stack, too.
        if x86_32 && !s.inreg && (sig.cc != "x86_vectorcallcc" || s.ty.starts_with('i')) {
            let words = match s.ty.as_str() {
                "ptr" | "float" => 1,
                "i64" | "double" => 2,
                _ => 0,
            };
            if words > 0 {
                params.extend(vec![Slot::new("i32".into()); words]);
                continue;
            }
        }
        params.push(s);
    }
    sig.params = params;
    for (is_ret, s) in
        sig.ret.iter_mut().map(|s| (true, s)).chain(sig.params.iter_mut().map(|s| (false, s)))
    {
        // All of these are returned in st(0).
        if is_ret && x86_32 && matches!(s.ty.as_str(), "float" | "double" | "x86_fp80") {
            s.ty = "st0".into();
        }
        // Pointers and pointer-sized integers travel identically.
        if s.ty == "ptr" && !t.rust.starts_with("amdgcn") {
            s.ty = format!("i{native}");
        }
        let Some(bits) = s.ty.strip_prefix('i').and_then(|n| n.parse::<u32>().ok()) else {
            continue;
        };
        // Extending a value to the size it already has does nothing.
        let reg = if t.file == "avr" { 8 } else { native };
        if bits >= reg {
            s.ext = None;
        }
        // On little-endian targets, a narrow integer and a wider one with undefined upper bits are
        // the same thing. (Whether the upper bits *are* defined is tracked by `ext`.) Registers are
        // smaller than 32 bits on AVR and MSP430, where the width does change the assignment.
        if t.ptr >= 4 && !t.rust.contains("aix") && !t.rust.starts_with("amdgcn") && bits < native {
            s.ty = format!("i{native}");
        }
    }
    // Everything up to 16 bytes that is not an integer goes into one SSE register.
    if t.rust.starts_with("x86_64") || t.rust.starts_with("arm64ec") {
        for s in sig.ret.iter_mut().chain(&mut sig.params) {
            let sse = ["half", "bfloat", "float", "double", "fp128", "v2", "v4", "v8", "v16"];
            if sse.contains(&s.ty.as_str()) {
                s.ty = "sse".into();
            }
        }
    }
    // Wide values that the backend splits into words, with no rules about register pairs.
    let split = |v: &mut Vec<Slot>| {
        *v = std::mem::take(v)
            .into_iter()
            .flat_map(|s| {
                let n = match s.ty.as_str() {
                    "i128"
                        if t.rust.starts_with("x86_64") || matches!(t.file, "bpf" | "mips64") =>
                    {
                        2
                    }
                    "i64" | "double" if t.file == "csky" => 2,
                    "float" if t.file == "csky" => 1,
                    _ => 0,
                };
                if n == 0 { vec![s] } else { vec![Slot::new(format!("i{native}")); n] }
            })
            .collect()
    };
    split(&mut sig.ret);
    split(&mut sig.params);
    // Return values wider than a register always occupy consecutive registers from the first.
    sig.ret = std::mem::take(&mut sig.ret)
        .into_iter()
        .flat_map(|s| match (native, s.ty.as_str()) {
            (32, "i64") | (64, "i128") => vec![Slot::new(format!("i{native}")); 2],
            _ => vec![s],
        })
        .collect();
    if t.file == "mips64" {
        // Eight arguments go in registers, of one kind or the other. On the stack, the kind does not
        // matter. rustc only looks for doubles in the first eight words of a struct.
        let mut used = 0;
        for s in &mut sig.params {
            if used >= 8 && s.ty == "double" {
                s.ty = "i64".into();
            }
            used += if s.ty == "fp128" { 2 } else { 1 };
        }
    }
    if t.file == "xtensa" {
        // Six argument registers. rustc spells out what does not fit as `byval`, whereas clang
        // leaves that to the backend; the bytes on the stack are the same.
        let mut used = 0u32;
        for s in &mut sig.params {
            let words = match s.ty.as_str() {
                "i64" | "double" | "byval8@8" => 2,
                "fp128" | "i128" | "byval16@16" => 4,
                _ => 1,
            };
            used = used.next_multiple_of(words) + words;
            if used > 6 && !s.ty.starts_with('{') {
                s.ty = format!("stack{words}");
            }
        }
    }
    if matches!(t.file, "loongarch" | "aarch64" | "riscv") {
        // `half` and `bfloat` are both simply the low 16 bits of a floating-point register.
        for s in sig.ret.iter_mut().chain(&mut sig.params).filter(|s| s.ty == "bfloat") {
            s.ty = "half".into();
        }
    }
}

/// Is what the producer of these values provides enough for the consumer?
fn provides(producer: &[Slot], consumer: &[Slot]) -> bool {
    producer.len() == consumer.len()
        && producer
            .iter()
            .zip(consumer)
            .all(|(p, c)| p.ty == c.ty && p.inreg == c.inreg && (c.ext.is_none() || c.ext == p.ext))
}

fn compatible(caller: &Sig, callee: &Sig, variadic: bool) -> bool {
    // The caller of a variadic function passes more than the callee declares.
    let n = callee.params.len();
    let args =
        if variadic && caller.params.len() > n { &caller.params[..n] } else { &caller.params };
    caller.cc == callee.cc && provides(args, &callee.params) && provides(&callee.ret, &caller.ret)
}

fn split_top(s: &str) -> Vec<&str> {
    let (mut depth, mut start, mut out) = (0, 0, vec![]);
    for (i, c) in s.char_indices() {
        match c {
            '(' | '[' | '{' | '<' => depth += 1,
            ')' | ']' | '}' | '>' => depth -= 1,
            ',' if depth == 0 => {
                out.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&s[start..]);
    out
}

/// Compare every function that crosses the language boundary. Returns how many were compared.
pub fn compare(t: &Target, case: &Case, rust: &str, c_ir: &str) -> Result<usize, Vec<Fail>> {
    let (r, c) = (Module::new(rust, t.ptr), Module::new(c_ir, t.ptr));
    let mut fails = vec![];
    let mut n = 0;
    for (k, f) in case.funcs.iter().enumerate() {
        let variadic = f.va.is_some();
        let list = |v: &[crate::ty::Ty]| v.iter().map(|t| t.shape()).collect::<Vec<_>>().join("; ");
        let shape = format!(
            "({}{}) -> {}",
            list(&f.params),
            f.va.as_ref().map(|v| format!("; ...{}", list(v))).unwrap_or_default(),
            f.ret.as_ref().map(|t| t.shape()).unwrap_or_default()
        );
        let mut fail = |dir: &str, path: String| {
            fails.push(Fail { func: k, dir: dir.into(), path, shape: shape.clone() })
        };
        let (to_c, in_c) = (format!("c_callee_{k}"), format!("rs_callee_{k}"));
        let rust_call = r.call(&to_c, t);
        let c_call = c.call(&in_c, t);
        match (&rust_call, c.define(&to_c, t)) {
            (Some(a), Some(b)) if compatible(a, &b, variadic) => n += 1,
            (Some(a), Some(b)) => fail("RustToC", format!("rustc calls {a}, clang expects {b}")),
            (a, b) => fail("RustToC", format!("not found: {} {}", a.is_none(), b.is_none())),
        }
        match (&c_call, r.define(&in_c, t)) {
            (Some(a), Some(b)) if compatible(a, &b, variadic) => n += 1,
            (Some(a), Some(b)) => fail("CToRust", format!("clang calls {a}, rustc expects {b}")),
            // Functions that Rust cannot define are only tested in one direction.
            (None, None) => {}
            (a, b) => fail("CToRust", format!("not found: {} {}", a.is_none(), b.is_none())),
        }
        // Both languages call a function with this signature, with the same variadic arguments.
        if let (true, Some(a), Some(b)) = (variadic, &rust_call, &c_call) {
            let fixed = c.define(&to_c, t).map_or(0, |d| d.params.len());
            // `va_arg` only reads as much as the type has, so the upper bits do not matter.
            let rest = |s: &Sig| {
                let v = s.params.get(fixed..)?.iter();
                Some(v.map(|s| Slot { ext: None, ..s.clone() }).collect::<Vec<_>>())
            };
            match (rest(a), rest(b)) {
                (Some(x), Some(y)) if provides(&x, &y) => n += 1,
                _ => fail("Variadic", format!("rustc calls {a}, clang calls {b}")),
            }
        }
    }
    let (a, b) = (constants(rust, "RS_LAYOUT"), constants(c_ir, "C_LAYOUT"));
    if a.is_empty() || a != b {
        let f = |path| Fail { func: usize::MAX, dir: "Layout".into(), path, shape: String::new() };
        fails.insert(0, f(format!("(size, align) pairs: rustc {a:?}, clang {b:?}")));
    }
    if fails.is_empty() { Ok(n) } else { Err(fails) }
}

/// The values of a constant array of `u32`.
fn constants(ir: &str, name: &str) -> Vec<u32> {
    let head = format!("@{name} = ");
    let Some(l) = ir.lines().find(|l| l.starts_with(&head)) else { return vec![] };
    if l.contains("zeroinitializer") {
        return vec![0];
    }
    let Some((_, body)) = l.split_once(" x i32] ") else {
        // rustc writes `<{ [N x i8] }> <{ [N x i8] c"\\04\\00..." }>`.
        let Some(s) = l.split_once("c\"").and_then(|(_, s)| s.rsplit_once('"')) else {
            return vec![];
        };
        let mut bytes = vec![];
        let mut it = s.0.bytes();
        while let Some(b) = it.next() {
            if b == b'\\' {
                // Two hexadecimal digits, or another backslash.
                let Some(first) = it.next().filter(|b| *b != b'\\') else {
                    bytes.push(b);
                    continue;
                };
                let hex: String = [first].into_iter().chain(it.next()).map(char::from).collect();
                bytes.push(u8::from_str_radix(&hex, 16).unwrap_or(0));
            } else {
                bytes.push(b);
            }
        }
        let le = !ir.contains("target datalayout = \"E");
        return bytes
            .chunks_exact(4)
            .map(|c| {
                let c = c.try_into().unwrap();
                if le { u32::from_le_bytes(c) } else { u32::from_be_bytes(c) }
            })
            .collect();
    };
    body.split("i32 ")
        .skip(1)
        .map(|n| n.trim_end_matches(|c: char| !c.is_ascii_digit()))
        .filter_map(|n| n.split(|c: char| !c.is_ascii_digit()).next().unwrap().parse().ok())
        .collect()
}
