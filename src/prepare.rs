//! One-time preparation of each target: build `libcore` metadata and the C runtime, then probe which
//! types the two compilers have in common.

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::case::{Case, Func};
use crate::cov::CovMap;
use crate::run::{self, Kind};
use crate::target::{Conv, TARGETS, Target};
use crate::tools::{Tools, run as exec};
use crate::ty::{ALL_SCALARS, Agg, Palette, Sc, Ty};

/// What `prepare` learned about a target.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Info {
    pub palette: Palette,
    /// How this target's clang spells IEEE binary128, if it can.
    pub f128: Option<String>,
}

impl Info {
    pub fn load(tools: &Tools, t: &Target) -> Result<Info, String> {
        let p = tools.target_dir(t.name).join("info.json");
        let s = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        serde_json::from_str(&s).map_err(|e| format!("{}: {e}", p.display()))
    }

    pub fn c_defines(&self) -> String {
        let mut s = String::new();
        let mut def = |sc: Sc, d: &str| {
            if self.palette.scalars.contains(&sc) {
                s += &format!("#define {d}\n");
            }
        };
        def(Sc::F16, "HAVE_F16 1");
        def(Sc::Bf16, "HAVE_BF16 1");
        def(Sc::F80, "HAVE_F80 1");
        def(Sc::PpcF128, "HAVE_PPCF128 1");
        if let Some(f) = &self.f128 {
            def(Sc::F128, &format!("F128_TY {f}"));
        }
        s
    }
}

pub fn build_core(tools: &Tools, t: &Target) -> Result<(), String> {
    let dir = tools.target_dir(t.name);
    let lib = dir.join("sysroot/lib/rustlib").join(t.rust).join("lib");
    std::fs::create_dir_all(&lib).map_err(|e| e.to_string())?;
    // Metadata can only be read by the exact compiler that wrote it, and each crate only works with
    // the build of the previous ones that it was compiled against.
    let age = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let mut newest = age(&tools.driver);
    let mut up_to_date = |name: &str, src: &Path| {
        let meta = age(&lib.join(format!("lib{name}-abi.rmeta")));
        let ok = meta.is_some() && meta >= newest && meta >= age(src);
        // Whatever comes next is out of date as well if this has to be built now.
        newest = if ok { meta } else { Some(std::time::SystemTime::now()) };
        ok
    };
    // rustc insists on linking `compiler_builtins`. Its functions have C ABIs of their own and would
    // only add noise, so an empty crate stands in for it; `rt.c` has the few routines needed.
    let src = tools.src.join("rt/compiler_builtins.rs");
    let mut b = Command::new(&tools.rustc);
    b.env("RUSTC_BOOTSTRAP", "1")
        .env("LLVM_PROFILE_FILE", "/dev/null")
        .args(["--edition=2024", "--crate-name=compiler_builtins", "--crate-type=rlib"])
        .args(["--emit=metadata", "-Cpanic=abort", "--cap-lints=allow", "--target", t.rust])
        .args(["-Zforce-unstable-if-unmarked", "-Cmetadata=abi", "-Cextra-filename=-abi"])
        .args(t.rflags)
        .arg(&src)
        .arg("--out-dir")
        .arg(&lib);
    if !up_to_date("compiler_builtins", &src) {
        let o = exec(&mut b, &dir, "builtins", Duration::from_secs(60));
        if !o.ok() {
            return Err(format!("compiler_builtins for {}:\n{}", t.name, tail(&o.stderr)));
        }
    }
    // Metadata only: with every function inlinable across crates, test programs carry their own copy
    // of whatever they use, and there is no need to generate code for the rest.
    for name in ["core", "alloc"] {
        let src = tools.src.join(format!("../../../library/{name}/src/lib.rs"));
        if up_to_date(name, &src) {
            continue;
        }
        let mut c = Command::new(&tools.rustc);
        c.env("RUSTC_BOOTSTRAP", "1")
            .env("LLVM_PROFILE_FILE", "/dev/null")
            .args(["--edition=2024", "--crate-type=rlib", "--emit=metadata"])
            .arg(format!("--crate-name={name}"))
            .arg(&src)
            .args(["--target", t.rust, "--cap-lints=allow", "-Cpanic=abort", "-Copt-level=2"])
            .args(["-Cdebug-assertions=off", "-Zforce-unstable-if-unmarked", "-Zalways-encode-mir"])
            .args([
                "-Zcross-crate-inline-threshold=always",
                "-Cmetadata=abi",
                "-Cextra-filename=-abi",
            ])
            .args(t.rflags)
            .arg("--sysroot")
            .arg(dir.join("sysroot"))
            .arg("--out-dir")
            .arg(&lib);
        let o = exec(&mut c, &dir, name, Duration::from_secs(300));
        if !o.ok() {
            return Err(format!("lib{name} for {}:\n{}", t.name, tail(&o.stderr)));
        }
    }
    Ok(())
}

pub fn build_rt(tools: &Tools, t: &Target) -> Result<(), String> {
    if !t.executes() {
        return Ok(());
    }
    let dir = tools.target_dir(t.name);
    let mut c = Command::new(&tools.clang);
    run::clang_args(&mut c, tools, t);
    c.args(["-O1", "-fno-builtin", "-c"])
        .arg(tools.src.join("rt/rt.c"))
        .arg("-o")
        .arg(dir.join("rt.o"));
    let o = exec(&mut c, &dir, "rt", Duration::from_secs(60));
    if o.ok() { Ok(()) } else { Err(format!("runtime for {}:\n{}", t.name, tail(&o.stderr))) }
}

/// Build LLVM's own support library, for operations a target has no instructions for. An archive
/// member is only linked when something refers to it.
pub fn build_builtins(tools: &Tools, t: &Target) -> Result<(), String> {
    let dir = tools.target_dir(t.name);
    let out = dir.join("builtins.a");
    if !t.executes() || out.exists() {
        return Ok(());
    }
    let objs = dir.join("builtins");
    std::fs::create_dir_all(&objs).map_err(|e| e.to_string())?;
    let src = tools.src.join("../../llvm-project/compiler-rt/lib/builtins");
    let list = |d: &Path| -> Vec<std::path::PathBuf> {
        std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()).collect()
    };
    let mut files = list(&src);
    if t.rust.starts_with("hexagon") {
        files.extend(list(&src.join("hexagon")));
    }
    files.sort();
    let res = tools.llvm_bin.join("../lib/clang");
    let headers = list(&res).first().map(|p| p.join("include")).unwrap_or_default();
    let mut ar = Command::new(tools.llvm_bin.join("llvm-ar"));
    ar.arg("rcs").arg(&out);
    for f in &files {
        let stem = f.file_stem().unwrap().to_string_lossy().into_owned();
        // Hosted-only parts, and C versions of routines that Hexagon has in assembly.
        let hosted =
            ["emutls", "gcc_personality", "eprintf", "atomic", "clear_cache", "enable_exec"]
                .iter()
                .any(|h| stem.starts_with(h));
        if !["c", "S"].iter().any(|e| f.extension().is_some_and(|x| x == *e)) || hosted {
            continue;
        }
        let o = objs.join(format!("{stem}.o"));
        let mut c = Command::new(&tools.clang);
        run::clang_args(&mut c, tools, t);
        c.args(["-O1", "-c"]).arg("-isystem").arg(&headers).arg("-I").arg(&src);
        c.arg(f).arg("-o").arg(&o);
        // Not everything builds everywhere (e.g. 128-bit helpers on 32-bit targets). If something
        // is missing that a test needs, linking that test fails, which does not go unnoticed.
        if exec(&mut c, &objs, "cc", Duration::from_secs(60)).ok() {
            ar.arg(&o);
        }
    }
    let o = exec(&mut ar, &dir, "ar", Duration::from_secs(60));
    if o.ok() { Ok(()) } else { Err(format!("builtins for {}:\n{}", t.name, tail(&o.stderr))) }
}

fn tail(s: &str) -> String {
    let lines: Vec<&str> = s.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[..lines.len().min(12)].join("\n")
}

/// Does a function taking and returning `ty` compile on both sides?
fn accepts(tools: &Tools, t: &Target, info: &Info, dir: &Path, ty: Ty, va: bool) -> bool {
    let f = Func {
        conv: Conv::C,
        params: vec![if va { Ty::S(Sc::I32) } else { ty.clone() }],
        ret: (!va).then(|| ty.clone()),
        va: va.then(|| vec![ty]),
        va_fwd: false,
        via_ptr: false,
        seed: 1,
    };
    let case = Case {
        target: t.name.into(),
        rust_opt: 0,
        c_opt: 0,
        funcs: vec![f],
        extras: vec![],
        flag: None,
    };
    !matches!(
        run::compile_only(tools, t, info, &case, dir),
        Some(Kind::RustReject(_) | Kind::ClangReject(_) | Kind::RustIce(_) | Kind::ClangCrash(_))
    )
}

pub fn probe(tools: &Tools, t: &Target) -> Result<Info, String> {
    let dir = tools.target_dir(t.name).join("probe");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let mut info = Info::default();
    for &s in ALL_SCALARS {
        let spellings: &[Option<&str>] = if s == Sc::F128 {
            // `long double` only counts where it is IEEE quad; rt.h's size checks catch the rest.
            &[Some("_Float128"), Some("__float128"), Some("long double")]
        } else {
            &[None]
        };
        for sp in spellings {
            let mut trial = info.clone();
            trial.palette.scalars.push(s);
            trial.f128 = sp.map(str::to_string).or(trial.f128);
            if *sp == Some("long double") && !long_double_is_quad(tools, t, &dir) {
                continue;
            }
            if accepts(tools, t, &trial, &dir, Ty::S(s), false) {
                info = trial;
                break;
            }
        }
    }
    info.palette.msvc = t.rust.ends_with("msvc");
    let scalars = info.palette.scalars.clone();
    for &s in scalars.iter().filter(|s| s.is_int() || s.is_float()) {
        if accepts(tools, t, &info, &dir, Ty::Complex(s), false) {
            info.palette.complex.push(s);
        }
        for &n in t.vec {
            let elem = s.size(t.ptr);
            // Unsigned lanes are redundant, and the exotic long doubles cannot be vector elements.
            if n as u32 % elem == 0
                && !matches!(s, Sc::U8 | Sc::U16 | Sc::U32 | Sc::U64 | Sc::U128)
                && !matches!(s, Sc::F80 | Sc::PpcF128)
                && accepts(tools, t, &info, &dir, Ty::Vector(s, n), false)
            {
                info.palette.vectors.push((s, n));
            }
        }
    }
    for n in [8, 16].into_iter().filter(|n| !t.vec.contains(n)) {
        for s in [Sc::I16, Sc::I32, Sc::F32, Sc::F64] {
            let mut trial = info.clone();
            trial.palette.nested_vectors.push((s, n));
            let ty = Ty::Struct(Agg { f: vec![Ty::Vector(s, n)], ..Agg::default() });
            if scalars.contains(&s) && accepts(tools, t, &trial, &dir, ty, false) {
                info = trial;
            }
        }
    }
    // For variadics, claim support first, then see whether a Rust definition really compiles.
    let mut all = info.clone();
    all.palette.va_scalars = scalars.clone();
    all.palette.va_complex = info.palette.complex.clone();
    for &s in &scalars {
        if Ty::S(s).va_ok() && accepts(tools, t, &all, &dir, Ty::S(s), true) {
            info.palette.va_scalars.push(s);
        }
    }
    for &s in &all.palette.va_complex {
        if accepts(tools, t, &all, &dir, Ty::Complex(s), true) {
            info.palette.va_complex.push(s);
        }
    }
    if info.palette.scalars.is_empty() {
        return Err(format!("{}: not even `i8` can be passed; is the setup broken?", t.name));
    }
    let p = tools.target_dir(t.name).join("info.json");
    std::fs::write(&p, serde_json::to_string(&info).unwrap()).map_err(|e| e.to_string())?;
    Ok(info)
}

fn long_double_is_quad(tools: &Tools, t: &Target, dir: &Path) -> bool {
    let src = dir.join("ld.c");
    std::fs::write(&src, "_Static_assert(__LDBL_MANT_DIG__ == 113, \"\");\n").unwrap();
    let mut c = Command::new(&tools.clang);
    run::clang_args(&mut c, tools, t);
    c.arg("-fsyntax-only").arg(&src);
    exec(&mut c, dir, "ld", Duration::from_secs(30)).ok()
}

pub fn build_covmap(tools: &Tools) -> Result<CovMap, String> {
    let sample = tools.root.join("template.profraw");
    let o = Command::new(&tools.rustc)
        .arg("--version")
        .env("LLVM_PROFILE_FILE", &sample)
        .output()
        .map_err(|e| e.to_string())?;
    if !o.status.success() || !sample.exists() {
        return Err("the compiler did not write a profile; is it instrumented?".into());
    }
    let map = CovMap::build(tools, &sample)?;
    std::fs::write(tools.root.join("covmap.json"), serde_json::to_string(&map).unwrap())
        .map_err(|e| e.to_string())?;
    Ok(map)
}

/// Prepare every selected target, `jobs` at a time. Targets are independent of each other.
pub fn all(tools: &Tools, only: &[String], jobs: usize) -> Result<(), String> {
    let map = build_covmap(tools)?;
    println!("watching {} counters in {} files", map.watch.len(), map.files.len());
    let list: Vec<&Target> =
        TARGETS.iter().filter(|t| only.is_empty() || only.iter().any(|o| o == t.name)).collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let failed = std::sync::Mutex::new(vec![]);
    std::thread::scope(|s| {
        for _ in 0..jobs.min(list.len()) {
            s.spawn(|| {
                while let Some(t) =
                    list.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
                {
                    let r = build_core(tools, t)
                        .and_then(|()| build_rt(tools, t))
                        .and_then(|()| build_builtins(tools, t))
                        .and_then(|()| probe(tools, t));
                    match r {
                        Ok(i) => println!(
                            "{:24} {:2} scalars, {:2} complex, {:2} vectors, {:2} variadic",
                            t.name,
                            i.palette.scalars.len(),
                            i.palette.complex.len(),
                            i.palette.vectors.len(),
                            i.palette.va_scalars.len() + i.palette.va_complex.len(),
                        ),
                        Err(e) => failed.lock().unwrap().push(e),
                    }
                }
            });
        }
    });
    let failed = failed.into_inner().unwrap();
    if failed.is_empty() { Ok(()) } else { Err(failed.join("\n\n")) }
}
