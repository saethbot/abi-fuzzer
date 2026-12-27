//! A test case: a target plus a few function signatures, and mutations of it.

use serde::{Deserialize, Serialize};

use crate::extra::{Expect, Extra};
use crate::prepare::Info;
use crate::rng::Rng;
use crate::target::{Conv, Target};
use crate::ty::{Palette, Ty, gen_ty};

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Func {
    pub conv: Conv,
    pub params: Vec<Ty>,
    pub ret: Option<Ty>,
    /// Types passed through `...`, if the function is variadic.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub va: Option<Vec<Ty>>,
    /// Read the variadic arguments in the *other* language, by forwarding the `va_list`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub va_fwd: bool,
    /// Call through a function pointer rather than directly.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub via_ptr: bool,
    /// Seed for the argument values.
    pub seed: u64,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Case {
    pub target: String,
    pub rust_opt: u8,
    pub c_opt: u8,
    pub funcs: Vec<Func>,
    /// Rust-only constructs that exercise ABI code with no C counterpart.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extras: Vec<Extra>,
    /// One of [`FLAGS`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flag: Option<String>,
}

/// Compiler options that change what the ABI code emits, but not the ABI.
/// The last one is an environment variable, and makes the code print what it does.
pub const FLAGS: &[&str] =
    &["-Cdebuginfo=1", "-Zllvm-writable=yes", "-Zbox-noalias=no", "RUSTC_LOG=debug"];

/// Enough to exhaust every architecture's argument registers.
const MAX_PARAMS: usize = 14;
pub const MAX_FUNCS: usize = 3;

impl Func {
    fn gen_params(p: &Palette, r: &mut Rng) -> Vec<Ty> {
        let n = r.weighted(&[1, 5, 5, 4, 3, 2, 1, 1, 1, 1, 1, 1]);
        if r.chance(1, 5) {
            // Several arguments of one type: this is what runs a register class dry.
            let t = gen_ty(p, r, 0);
            return vec![t; n];
        }
        (0..n).map(|_| gen_ty(p, r, 0)).collect()
    }

    pub fn random(t: &Target, info: &Info, r: &mut Rng) -> Func {
        let p = &info.palette;
        let mut f = Func {
            conv: *r.pick(t.convs),
            params: Self::gen_params(p, r),
            ret: r.chance(4, 5).then(|| gen_ty(p, r, 0)),
            va: None,
            va_fwd: false,
            via_ptr: r.chance(1, 4),
            seed: r.next(),
        };
        if r.chance(1, 6) {
            f.make_variadic(p, r);
        }
        f
    }

    /// Like `random`, but certain to be expressible on `t`.
    pub fn legal(t: &Target, info: &Info, r: &mut Rng) -> Func {
        let mut f = Func::random(t, info, r);
        f.legalize(t, &info.palette);
        f
    }

    fn make_variadic(&mut self, p: &Palette, r: &mut Rng) {
        self.va = Some((0..r.range(1, 6)).map(|_| gen_va(p, r)).collect());
        self.va_fwd = r.chance(1, 4);
        self.conv = Conv::C;
    }

    fn mutate(&mut self, t: &Target, info: &Info, r: &mut Rng) {
        let p = &info.palette;
        match r.below(16) {
            0 => self.conv = *r.pick(t.convs),
            1 => self.ret = r.chance(4, 5).then(|| gen_ty(p, r, 0)),
            2 | 3 => match &mut self.ret {
                Some(t) => t.mutate(p, r),
                None => self.ret = Some(gen_ty(p, r, 0)),
            },
            4 => match self.va {
                Some(_) => self.va = None,
                None => self.make_variadic(p, r),
            },
            5 => self.via_ptr = !self.via_ptr,
            6 => self.seed = r.next(),
            7 => self.params = Self::gen_params(p, r),
            // Prefix with scalars, to shift later arguments across the register/stack boundary.
            8 => {
                let s = Ty::S(crate::ty::gen_scalar(p, r));
                for _ in 0..r.range(1, 6) {
                    self.params.insert(0, s.clone());
                }
            }
            9 if self.va.is_some() => {
                let va = self.va.as_mut().unwrap();
                if va.len() > 1 && r.chance(1, 3) {
                    let i = r.below(va.len());
                    va.remove(i);
                } else {
                    va.push(gen_va(p, r));
                }
            }
            _ => {
                let v = &mut self.params;
                match r.below(6) {
                    0 if !v.is_empty() => {
                        let i = r.below(v.len());
                        v.remove(i);
                    }
                    1 => v.insert(r.range(0, v.len()), gen_ty(p, r, 0)),
                    2 if !v.is_empty() => {
                        let i = r.below(v.len());
                        v.push(v[i].clone());
                    }
                    _ if !v.is_empty() => {
                        let i = r.below(v.len());
                        v[i].mutate(p, r)
                    }
                    _ => v.push(gen_ty(p, r, 0)),
                }
            }
        }
        self.params.truncate(MAX_PARAMS);
    }

    /// Drop anything the target cannot express. Used after mutation and when a case is moved to
    /// another target.
    fn legalize(&mut self, t: &Target, p: &Palette) {
        self.params.retain(|t| t.allowed(p));
        // C cannot return arrays, so types that mimic array decay are parameters only.
        if self.ret.as_ref().is_some_and(|t| !t.allowed(p) || t.decays()) {
            self.ret = None;
        }
        if !t.convs.contains(&self.conv) {
            self.conv = Conv::C;
        }
        // The IR comparison looks for direct calls.
        self.via_ptr &= t.executes();
        if let Some(va) = &mut self.va {
            va.retain(|t| t.allowed(p) && t.va_ok());
            va.truncate(8);
            if !matches!(self.conv, Conv::C | Conv::Sysv64 | Conv::Win64)
                || p.va_scalars.is_empty()
                // Clang does not have `__builtin_sysv_va_list` there.
                || self.conv == Conv::Sysv64 && t.rust.contains("msvc")
            {
                self.conv = Conv::C;
            }
            if p.va_scalars.is_empty() {
                self.va = None;
            }
        }
    }

    pub fn is_legal(&self, t: &Target, p: &Palette) -> bool {
        let mut f = self.clone();
        f.legalize(t, p);
        f == *self
    }

    /// Can Rust define (rather than just call) this function?
    pub fn rust_can_define(&self, p: &Palette) -> bool {
        match &self.va {
            None => true,
            Some(va) => self.conv == Conv::C && va.iter().all(|t| t.va_safe(p)),
        }
    }
}

fn gen_va(p: &Palette, r: &mut Rng) -> Ty {
    // Mostly types Rust can read back out, since then both directions get tested.
    if r.chance(3, 4) && !p.va_scalars.is_empty() {
        if !p.va_complex.is_empty() && r.chance(1, 6) {
            return Ty::Complex(*r.pick(&p.va_complex));
        }
        return Ty::S(*r.pick(&p.va_scalars));
    }
    for _ in 0..10 {
        let t = gen_ty(p, r, 0);
        if t.va_ok() {
            return t;
        }
    }
    Ty::S(crate::ty::Sc::I32)
}

impl Case {
    pub fn random(t: &Target, info: &Info, r: &mut Rng) -> Case {
        let mut c = Case {
            target: t.name.to_string(),
            rust_opt: *r.pick(&[0, 2]),
            c_opt: *r.pick(&[0, 1, 2]),
            funcs: (0..r.range(1, MAX_FUNCS)).map(|_| Func::random(t, info, r)).collect(),
            extras: vec![],
            flag: r.chance(1, 20).then(|| r.pick(FLAGS).to_string()),
        };
        if r.chance(1, 8)
            && let Some(e) = Extra::random(t, info, r)
        {
            c.extras.push(e);
        }
        c.legalize(t, info);
        c
    }

    /// Derive a new case. `donor` provides material for crossover.
    pub fn mutate(&self, donor: &Case, t: &Target, info: &Info, r: &mut Rng) -> Case {
        let mut c = self.clone();
        c.target = t.name.to_string();
        c.legalize(t, info);
        for _ in 0..r.weighted(&[0, 6, 3, 1, 1]) {
            match r.below(20) {
                0 if r.chance(1, 4) => {
                    c.flag = match c.flag {
                        None => Some(r.pick(FLAGS).to_string()),
                        Some(_) => None,
                    }
                }
                0 => c.rust_opt = *r.pick(&[0, 2]),
                1 => c.c_opt = *r.pick(&[0, 1, 2]),
                2 => c.funcs.push(Func::random(t, info, r)),
                3 if c.funcs.len() > 1 => {
                    let i = r.below(c.funcs.len());
                    c.funcs.remove(i);
                }
                4 | 5 if !donor.funcs.is_empty() => {
                    // Crossover: splice in a donor signature, or part of one.
                    let d = r.pick(&donor.funcs).clone();
                    if c.funcs.is_empty() || r.chance(1, 2) {
                        c.funcs.push(d);
                    } else {
                        let i = r.below(c.funcs.len());
                        c.funcs[i].params.extend(d.params);
                    }
                }
                6 => {
                    if c.extras.is_empty() || r.chance(1, 2) {
                        c.extras.extend(Extra::random(t, info, r));
                    } else {
                        c.extras.pop();
                    }
                }
                7 if !c.extras.is_empty() => {
                    let i = r.below(c.extras.len());
                    c.extras[i].mutate(&info.palette, r);
                }
                _ if !c.funcs.is_empty() => {
                    let i = r.below(c.funcs.len());
                    c.funcs[i].mutate(t, info, r);
                }
                _ => c.funcs.push(Func::random(t, info, r)),
            }
        }
        while c.funcs.len() > MAX_FUNCS {
            let i = r.below(c.funcs.len());
            c.funcs.remove(i);
        }
        c.extras.truncate(2);
        c.legalize(t, info);
        c
    }

    pub fn legalize(&mut self, t: &Target, info: &Info) {
        for f in &mut self.funcs {
            f.legalize(t, &info.palette);
        }
        self.extras.retain(|e| e.supported(t, info));
        for e in &mut self.extras {
            e.tys.retain(|t| t.allowed(&info.palette) && !t.decays());
        }
        self.flag.take_if(|f| !FLAGS.contains(&f.as_str()));
        if let Some(i) = self.extras.iter().position(|e| e.kind.solo().is_some()) {
            self.extras = vec![self.extras.swap_remove(i)];
            self.funcs.clear();
        }
    }

    /// Whether the case is unchanged by [`Case::legalize`], i.e. expressible on `t`.
    pub fn legal(&self, t: &Target, info: &Info) -> bool {
        let mut c = self.clone();
        c.legalize(t, info);
        c == *self
    }

    /// Extra compiler flags that this case asks for.
    pub fn rflags(&self) -> Vec<String> {
        let extra = self.extras.iter().flat_map(|e| e.kind.rflags()).map(|f| f.to_string());
        let flag = self.flag.iter().filter(|f| f.starts_with('-')).cloned();
        flag.chain(extra).collect()
    }

    /// What to log.
    pub fn log(&self) -> &'static str {
        match self.flag.as_deref() {
            Some("RUSTC_LOG=debug") => "rustc_ty_utils::abi=debug,rustc_target::callconv=debug",
            _ => "off",
        }
    }

    /// Set if this is a solo program: what rustc is supposed to do with it.
    pub fn solo(&self) -> Option<Expect> {
        self.extras.iter().find_map(|e| e.kind.solo())
    }

    pub fn hash(&self) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut h = DefaultHasher::new();
        serde_json::to_string(self).unwrap().hash(&mut h);
        h.finish()
    }
}
