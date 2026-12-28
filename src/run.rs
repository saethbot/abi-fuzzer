//! Compiles, links and runs one test case, and classifies the result.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::case::Case;
use crate::cov::{Global, Trace};
use crate::emit::{self, Check, Dir, Mode, Program};
use crate::extra::Expect;
use crate::prepare::Info;
use crate::target::{Link, Run, Target};
use crate::tools::{Output, Tools, run as exec};
use crate::{image, irsig};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Kind {
    /// An ordinary error from rustc. The generator produced something this target does not support;
    /// not a finding, but tracked, because too many of these would mean the fuzzer is not testing
    /// anything.
    RustReject(String),
    ClangReject(String),
    ClangCrash(String),
    /// Internal compiler error or LLVM crash in rustc.
    RustIce(String),
    LinkError(String),
    /// The program is too large for the branches of its target. Nobody's fault.
    TooLarge,
    /// These checks failed.
    Mismatch(Vec<Fail>),
    /// The test program died or hung before finishing.
    Crash(String, Vec<Fail>),
    /// The program finished but performed the wrong number of checks.
    Incomplete {
        got: usize,
        want: usize,
    },
    /// These checks failed on a target with an unreliable LLVM backend, but the LLVM signatures are
    /// the same, so the reason is neither in rustc's nor in clang's ABI code.
    Miscompiled(Vec<Fail>),
    /// The LLVM signatures differ (targets that cannot be executed).
    Signature(Vec<Fail>),
    /// rustc accepted something it should have rejected, or the other way around.
    Unexpected(String),
}

/// A failed check, in a form that can be stored.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Fail {
    pub func: usize,
    pub dir: String,
    pub path: String,
    pub shape: String,
}

impl Fail {
    pub fn of(c: &Check) -> Fail {
        Fail {
            func: c.func,
            dir: format!("{:?}", c.dir),
            path: c.path.clone(),
            shape: c.shape.clone(),
        }
    }
}

impl Kind {
    pub fn is_finding(&self) -> bool {
        !matches!(self, Kind::RustReject(_) | Kind::ClangReject(_) | Kind::TooLarge)
    }

    pub fn fails(&self) -> &[Fail] {
        match self {
            Kind::Mismatch(f) | Kind::Crash(_, f) | Kind::Signature(f) | Kind::Miscompiled(f) => f,
            _ => &[],
        }
    }

    /// Coarse class. Reduction must not turn one class into another.
    pub fn class(&self) -> String {
        let first = |s: &str| s.lines().next().unwrap_or("").chars().take(100).collect::<String>();
        match self {
            Kind::RustReject(m) => format!("rust-reject: {}", first(m)),
            Kind::ClangReject(m) => format!("clang-reject: {}", first(m)),
            Kind::ClangCrash(m) => format!("clang-crash: {}", first(m)),
            Kind::RustIce(m) => format!("rustc-ice: {}", first(m)),
            Kind::LinkError(m) => format!("link-error: {}", first(m)),
            // A crash and a mismatch are two symptoms of the same thing: a disagreement.
            Kind::Mismatch(f) | Kind::Crash(_, f) | Kind::Signature(f) => {
                let layout = f.first().is_some_and(|f| f.dir == "Layout");
                if layout { "layout".into() } else { "disagreement".into() }
            }
            Kind::Miscompiled(_) => "miscompiled".into(),
            Kind::Incomplete { .. } => "incomplete".into(),
            Kind::TooLarge => "too large".into(),
            Kind::Unexpected(m) => format!("unexpected: {}", first(m)),
        }
    }
}

pub struct Outcome {
    pub kind: Option<Kind>,
    pub trace: Option<Trace>,
    /// Checks that were performed and passed.
    pub passed: usize,
}

pub fn clang_args(c: &mut Command, tools: &Tools, t: &Target) {
    c.arg(format!("--target={}", t.clang))
        .args(["-std=gnu23", "-ffreestanding", "-nostdinc", "-w", "-Wno-error"])
        .args(["-fno-stack-protector", "-fno-asynchronous-unwind-tables", "-fno-unwind-tables"])
        // Clang would otherwise turn copies into calls the test did not ask for.
        .args(["-fno-builtin", "-ffp-contract=off"])
        // Clang would otherwise leave two files in /tmp whenever it crashes.
        .arg("-fno-crash-diagnostics")
        .arg("-I")
        .arg(tools.src.join("rt"))
        .args(t.cflags);
    if t.static_reloc() {
        c.arg("-fno-pic");
    }
}

const COMPILE_TIMEOUT: Duration = Duration::from_secs(60);
const RUN_TIMEOUT: Duration = Duration::from_secs(20);

fn rustc_cmd(tools: &Tools, t: &Target, opt: u8, case: &Case, dir: &Path) -> Command {
    let mut c = Command::new(&tools.rustc);
    c.env("RUSTC_BOOTSTRAP", "1")
        .env("RUST_BACKTRACE", "0")
        .env("RUSTC_ICE", "0")
        .env("RUSTC_LOG", case.log())
        .env("TMPDIR", dir)
        .env("LLVM_PROFILE_FILE", dir.join("cov.profraw"))
        .current_dir(dir)
        .args(["--edition=2024", "--crate-name=t", "--crate-type=lib", "--cap-lints=allow"])
        .args(["-Cpanic=abort", "-Ccodegen-units=1", "-Cdebuginfo=0"])
        .args(["-Cdebug-assertions=off", "-Coverflow-checks=off"])
        .arg(format!("-Copt-level={}", t.opt(opt)))
        .arg("--sysroot")
        .arg(tools.target_dir(t.name).join("sysroot"))
        .args(["--target", t.rust])
        .args(t.rflags)
        .args(case.rflags());
    if t.static_reloc() {
        c.arg("-Crelocation-model=static");
    }
    if !t.rust.contains("windows") {
        // Windows requires them.
        c.arg("-Cforce-unwind-tables=no");
    }
    c.arg("t.rs");
    c
}

fn first_error(stderr: &str) -> String {
    let mut lines = stderr.lines().filter(|l| l.contains("error") || l.contains("panicked"));
    let first = lines.next().or(stderr.lines().next()).unwrap_or("(no output)").trim();
    // Strip the path prefix that clang puts in front.
    first.rsplit_once(": error: ").map_or(first, |(_, m)| m).to_string()
}

fn rustc_failure(o: &Output) -> Kind {
    let e = &o.stderr;
    if o.timed_out {
        return Kind::RustIce("rustc timed out".into());
    }
    let ice = e.contains("internal compiler error") || e.contains("panicked at");
    if ice || o.signal.is_some() || o.code == Some(101) || e.contains("LLVM ERROR") {
        // The panic message names the culprit better than the ICE banner does.
        let mut it = e.lines();
        let msg = it
            .by_ref()
            .find(|l| l.contains("panicked at") || l.contains("LLVM ERROR"))
            .map(|l| format!("{l} {}", it.next().unwrap_or("")))
            .or_else(|| {
                e.lines().find(|l| l.contains("internal compiler error")).map(str::to_string)
            })
            .unwrap_or_else(|| format!("killed by signal {:?}", o.signal));
        // Thread ids are not stable.
        let msg = match (msg.find("' ("), msg.find(") panicked")) {
            (Some(a), Some(b)) if a < b => format!("{}{}", &msg[..a + 1], &msg[b + 1..]),
            _ => msg,
        };
        return Kind::RustIce(msg);
    }
    Kind::RustReject(first_error(e))
}

fn clang_failure(o: &Output) -> Kind {
    let e = &o.stderr;
    if o.timed_out {
        return Kind::ClangCrash("clang timed out".into());
    }
    if o.signal.is_some() || e.contains("PLEASE submit a bug report") || e.contains("LLVM ERROR") {
        let msg = e
            .lines()
            .find(|l| l.contains("Assertion") || l.contains("LLVM ERROR") || l.contains("UNREACH"))
            .map(str::to_string)
            .or_else(|| {
                // What follows this are addresses.
                e.contains("Cannot select").then(|| "clang crashed: Cannot select".to_string())
            })
            .or_else(|| {
                let pass = e.lines().rev().find_map(|l| l.split_once("Running pass '"))?.1;
                Some(format!("clang crashed in pass '{}'", pass.split('\'').next()?))
            })
            .unwrap_or_else(|| "clang crashed".into());
        return Kind::ClangCrash(msg);
    }
    Kind::ClangReject(first_error(e))
}

fn write_sources(p: &Program, dir: &Path) {
    let _ = std::fs::remove_file(dir.join("cov.profraw"));
    std::fs::write(dir.join("t.rs"), &p.rust).expect("write t.rs");
    std::fs::write(dir.join("t.c"), &p.c).expect("write t.c");
}

/// Compile both halves to object files. Returns the first failure.
fn compile_objects(tools: &Tools, t: &Target, case: &Case, dir: &Path) -> Option<Kind> {
    let mut r = rustc_cmd(tools, t, case.rust_opt, case, dir);
    r.args(["--emit=obj=r.o"]);
    let o = exec(&mut r, dir, "rustc", COMPILE_TIMEOUT);
    if !o.ok() {
        return Some(rustc_failure(&o));
    }
    let mut c = Command::new(&tools.clang);
    clang_args(&mut c, tools, t);
    c.current_dir(dir).arg(format!("-O{}", t.opt(case.c_opt))).args(["-c", "t.c", "-o", "c.o"]);
    let o = exec(&mut c, dir, "clang", COMPILE_TIMEOUT);
    if !o.ok() { Some(clang_failure(&o)) } else { None }
}

/// Used by `prepare` to find out what a target supports.
pub fn compile_only(
    tools: &Tools,
    t: &Target,
    info: &Info,
    case: &Case,
    dir: &Path,
) -> Option<Kind> {
    let p = emit::emit(case, t, info, Mode::Cross);
    write_sources(&p, dir);
    if t.executes() {
        compile_objects(tools, t, case, dir).or_else(|| link(tools, t, &["r.o", "c.o"], dir))
    } else {
        compile_ir(tools, t, case, dir).err()
    }
}

fn compile_ir(
    tools: &Tools,
    t: &Target,
    case: &Case,
    dir: &Path,
) -> Result<(String, String), Kind> {
    let mut r = rustc_cmd(tools, t, 0, case, dir);
    r.args(["--emit=llvm-ir=r.ll", "-Cno-prepopulate-passes"]);
    let o = exec(&mut r, dir, "rustc", COMPILE_TIMEOUT);
    if !o.ok() {
        return Err(rustc_failure(&o));
    }
    let mut c = Command::new(&tools.clang);
    clang_args(&mut c, tools, t);
    c.current_dir(dir).args([
        "-O1",
        "-Xclang",
        "-disable-llvm-passes",
        "-S",
        "-emit-llvm",
        "t.c",
        "-o",
        "c.ll",
    ]);
    let o = exec(&mut c, dir, "clang", COMPILE_TIMEOUT);
    if !o.ok() {
        return Err(clang_failure(&o));
    }
    let read = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap_or_default();
    Ok((read("r.ll"), read("c.ll")))
}

fn link(tools: &Tools, t: &Target, objects: &[&str], dir: &Path) -> Option<Kind> {
    let rt = tools.target_dir(t.name).join("rt.o");
    let builtins = tools.target_dir(t.name).join("builtins.a");
    let lld = |flavor: &str| {
        let mut c = Command::new(&tools.lld);
        c.args(["-flavor", flavor]);
        c
    };
    let mut c = match t.link {
        Link::Elf => {
            let mut c = lld("gnu");
            c.args(["-static", "--no-dynamic-linker", "-z", "norelro", "--gc-sections"]);
            c.args(["-o", "t.exe"]).args(objects).arg(&rt).arg(&builtins);
            c
        }
        Link::Bfd(emu) => {
            let mut c = Command::new(&tools.bfd);
            c.args(["-m", emu, "-static", "--gc-sections", "--no-warn-rwx-segments"]);
            c.args(["-o", "t.exe"]).args(objects).arg(&rt).arg(&builtins);
            c
        }
        Link::Pe(machine) => {
            let mut c = lld("link");
            c.arg(format!("/machine:{machine}"))
                .args(["/entry:_start", "/subsystem:console", "/nodefaultlib", "/base:0x10000000"])
                .args(["/largeaddressaware", "/safeseh:no", "/opt:ref"])
                .arg("/out:t.pe")
                .args(objects)
                .arg(&rt)
                .arg(&builtins);
            if machine != "arm64" {
                // Not allowed for arm64, and only a matter of file size: the image is always
                // mapped at its preferred base, so relocations are never applied.
                c.args(["/dynamicbase:no", "/fixed"]);
            }
            c
        }
        Link::MachO(arch) => {
            let mut c = lld("darwin");
            let (os, v) =
                if t.name.contains("watchos") { ("watchos", "8.0") } else { ("macos", "11.0") };
            c.args(["-arch", arch, "-platform_version", os, v, v, "-e", "_start"])
                // Linux does not allow mappings at the low addresses that 32-bit watchOS uses.
                .args(["-pagezero_size", if t.ptr == 4 { "0x10000000" } else { "0x100000000" }])
                .args(["-no_fixup_chains", "-dead_strip", "-o", "t.macho"])
                .args(objects)
                .arg(&rt)
                .arg(&builtins);
            c
        }
        Link::Wasm => {
            let mut c = lld("wasm");
            if t.ptr == 8 {
                c.arg("-mwasm64");
            }
            c.args(["--no-entry", "--export=run", "-o", "t.exe"])
                .args(objects)
                .arg(&rt)
                .arg(&builtins);
            c
        }
        Link::None => return None,
    };
    c.current_dir(dir);
    let o = exec(&mut c, dir, "link", COMPILE_TIMEOUT);
    if !o.ok() {
        // LLVM's m68k backend only uses branches with a 16-bit displacement.
        if o.stderr.contains("relocation truncated to fit") {
            return Some(Kind::TooLarge);
        }
        let e = o.stderr.lines().find(|l| l.contains("error") || l.contains("undefined"));
        let e = e.or(o.stderr.lines().next()).unwrap_or("(no output)");
        return Some(Kind::LinkError(e.to_string()));
    }
    let convert = |from: &str, f: fn(&[u8]) -> Result<Vec<u8>, String>| {
        let r = std::fs::read(dir.join(from)).map_err(|e| e.to_string()).and_then(|b| f(&b));
        match r {
            Ok(b) => {
                write_exe(&dir.join("t.exe"), &b);
                None
            }
            Err(e) => Some(Kind::LinkError(e)),
        }
    };
    match t.link {
        Link::Pe(_) => convert("t.pe", image::pe_to_elf),
        Link::MachO(_) => convert("t.macho", image::macho_to_elf),
        _ => None,
    }
}

/// Compile files that were not generated, and run the program if they contain a `main`. It is wrong if that
/// does not return 0. The options have to select the target, so that a comment can quote them.
pub fn pair(
    tools: &Tools,
    t: &Target,
    files: &[PathBuf],
    rustc: &[String],
    clang: &[String],
    dir: &Path,
) -> Option<Kind> {
    let mut objects = vec![];
    let mut runs = false;
    let compile_c = |source: &Path, args: &[&str], object: &str| {
        let mut c = Command::new(&tools.clang);
        c.current_dir(dir).args(clang).args(["-w", "-fno-crash-diagnostics", "-c"]).args(args);
        let o = exec(c.arg(source).args(["-o", object]), dir, "clang", COMPILE_TIMEOUT);
        (!o.ok()).then(|| clang_failure(&o))
    };
    // The runtime does not call `main`, and has a check to report instead of an exit code.
    let wrapper = "extern int repro_main(void);\nextern void abi_check(__UINTPTR_TYPE__, __UINTPTR_TYPE__);\n\
                   void abi_main(void) { abi_check(repro_main() == 0, 0); }\n";
    for f in files {
        let text = std::fs::read_to_string(f).expect("read reproducer");
        let failure = if f.extension().is_some_and(|x| x == "rs") {
            let mut c = Command::new(&tools.rustc);
            c.env("RUSTC_BOOTSTRAP", "1")
                .env("RUSTC_ICE", "0")
                .env("LLVM_PROFILE_FILE", "/dev/null");
            c.current_dir(dir).args(["--edition=2024", "--crate-type=lib", "-Cpanic=abort"]);
            c.args(rustc).arg("--sysroot").arg(tools.target_dir(t.name).join("sysroot"));
            let o = exec(c.arg("--emit=obj=r.o").arg(f), dir, "rustc", COMPILE_TIMEOUT);
            objects.push("r.o");
            (!o.ok()).then(|| rustc_failure(&o))
        } else {
            runs |= text.contains("main(");
            if f.extension().is_some_and(|x| x == "ll") {
                let copy = dir.join("t.ll");
                std::fs::write(&copy, text.replace("@main(", "@repro_main(")).expect("write t.ll");
                objects.push("ll.o");
                compile_c(&copy, &[], "ll.o")
            } else {
                objects.push("c.o");
                compile_c(f, &["-Dmain=repro_main"], "c.o")
            }
        };
        if failure.is_some() {
            return failure;
        }
    }
    if !runs {
        return None;
    }
    std::fs::write(dir.join("main.c"), wrapper).expect("write main.c");
    objects.push("main.o");
    let failure = compile_c(&dir.join("main.c"), &[], "main.o");
    let check = Check { func: 0, dir: Dir::CToRustRet, path: "main".into(), shape: "i32".into() };
    let p =
        Program { rust: String::new(), c: String::new(), checks: vec![check], layout_checks: 0 };
    failure.or_else(|| link(tools, t, &objects, dir)).or_else(|| execute(tools, t, &p, dir).0)
}

fn write_exe(path: &Path, bytes: &[u8]) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::remove_file(path);
    std::fs::write(path, bytes).expect("write executable");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
}

fn run_wasm(dir: &Path) -> Result<Vec<u8>, String> {
    use wasmi::{Caller, Config, Engine, Linker, Module, Store};
    let bytes = std::fs::read(dir.join("t.exe")).map_err(|e| e.to_string())?;
    let mut cfg = Config::default();
    cfg.consume_fuel(true).wasm_memory64(true);
    let engine = Engine::new(&cfg);
    let module = Module::new(&engine, &bytes[..]).map_err(|e| e.to_string())?;
    let mut store = Store::new(&engine, Vec::<u8>::new());
    store.set_fuel(500_000_000).map_err(|e| e.to_string())?;
    let mut linker = Linker::<Vec<u8>>::new(&engine);
    linker
        .func_wrap("abi", "out", |mut c: Caller<'_, Vec<u8>>, kind: u32, v: u32| {
            c.data_mut().extend(format!("{} {v:x}\n", kind as u8 as char).bytes());
        })
        .map_err(|e| e.to_string())?;
    let inst = linker.instantiate_and_start(&mut store, &module).map_err(|e| e.to_string())?;
    let run = inst.get_typed_func::<(), ()>(&store, "run").map_err(|e| e.to_string())?;
    match run.call(&mut store, ()) {
        Ok(()) => Ok(store.into_data()),
        // Keep what was printed before the trap: it says which check failed first.
        Err(e) => {
            let mut out = store.into_data();
            out.extend(format!("T {e}\n").bytes());
            Ok(out)
        }
    }
}

fn execute(tools: &Tools, t: &Target, p: &Program, dir: &Path) -> (Option<Kind>, usize) {
    let (stdout, death) = match t.run {
        Run::Wasm => match run_wasm(dir) {
            Ok(b) => (b, None),
            Err(e) => return (Some(Kind::Crash(e, vec![])), 0),
        },
        Run::Native | Run::Qemu(..) => {
            let exe = dir.join("t.exe");
            let mut c = if let Run::Qemu(arch, args) = t.run {
                let mut c = Command::new(tools.qemu.join(format!("qemu-{arch}-static")));
                c.args(args).arg(&exe);
                c
            } else {
                Command::new(&exe)
            };
            c.current_dir(dir);
            let o = exec(&mut c, dir, "run", RUN_TIMEOUT);
            let death = if o.ok() {
                None
            } else if o.timed_out {
                Some("timed out".to_string())
            } else {
                // qemu reports a guest signal as its own.
                Some(match o.signal {
                    Some(s) => format!("signal {s}"),
                    None => format!("exit code {:?}", o.code),
                })
            };
            (o.stdout, death)
        }
        Run::IrOnly => unreachable!("target is not executable"),
    };
    let text = String::from_utf8_lossy(&stdout);
    let mut fails = vec![];
    let mut done = None;
    let mut trap = death;
    for l in text.lines() {
        let Some((k, v)) = l.split_once(' ') else { continue };
        match k {
            "F" => {
                if let Some(c) = usize::from_str_radix(v, 16).ok().and_then(|i| p.checks.get(i)) {
                    fails.push(Fail::of(c));
                }
            }
            "D" => done = usize::from_str_radix(v, 16).ok(),
            "T" => trap = Some(v.to_string()),
            _ => {}
        }
    }
    let want = p.checks.len();
    let kind = match (done, trap) {
        (Some(_), None) if !fails.is_empty() => Kind::Mismatch(fails),
        (Some(got), None) if got == want => return (None, want),
        (Some(got), None) => Kind::Incomplete { got, want },
        (_, why) => Kind::Crash(why.unwrap_or("no output".into()), fails),
    };
    (Some(kind), 0)
}

/// Compile a program that is only supposed to be accepted, or to be rejected with a certain error.
fn check_solo(tools: &Tools, t: &Target, case: &Case, expect: Expect, dir: &Path) -> Option<Kind> {
    let mut r = rustc_cmd(tools, t, case.rust_opt, case, dir);
    r.args(["--emit=obj=r.o"]);
    let o = exec(&mut r, dir, "rustc", COMPILE_TIMEOUT);
    if o.ok() {
        return match expect {
            Expect::Rejected(_) | Expect::Panics(_) => {
                Some(Kind::Unexpected("compiled without an error".into()))
            }
            Expect::Compiles | Expect::MayReject(_) => None,
        };
    }
    match (rustc_failure(&o), expect) {
        (Kind::RustReject(_), Expect::Rejected(m) | Expect::MayReject(m)) => {
            // Any *other* error means that the program does not test what it is meant to.
            let other = o.stderr.lines().find(|l| {
                l.starts_with("error") && !l.contains(m) && !l.starts_with("error: aborting due to")
            });
            other.map(|l| Kind::Unexpected(l.to_string()))
        }
        (Kind::RustReject(m), Expect::Compiles) => Some(Kind::Unexpected(m)),
        (_, Expect::Panics(m)) if o.stderr.contains(m) && o.stderr.contains("panicked at") => None,
        (k, _) => Some(k),
    }
}

/// Compare the signatures of a case whether or not its target can be executed.
pub fn compare_ir(tools: &Tools, info: &Info, case: &Case, dir: &Path) -> Result<usize, Kind> {
    let t = Target::get(&case.target).expect("unknown target in test case");
    write_sources(&emit::emit(case, t, info, Mode::Cross), dir);
    let (r, c) = compile_ir(tools, t, case, dir)?;
    irsig::compare(t, case, &r, &c).map_err(Kind::Signature)
}

/// Do rustc and clang agree about all functions of a case, going by the LLVM signatures?
fn same_signatures(tools: &Tools, info: &Info, case: &Case, dir: &Path) -> bool {
    let mut case = case.clone();
    case.extras.clear();
    // Only direct calls can be compared.
    case.funcs.iter_mut().for_each(|f| f.via_ptr = false);
    case.funcs.is_empty() || compare_ir(tools, info, &case, dir).is_ok()
}

/// Run a case end to end.
pub fn run(tools: &Tools, info: &Info, case: &Case, dir: &Path, cov: Option<&Global>) -> Outcome {
    let t = Target::get(&case.target).expect("unknown target in test case");
    let p = emit::emit(case, t, info, Mode::Cross);
    write_sources(&p, dir);
    let (kind, passed) = if let Some(expect) = case.solo() {
        let k = check_solo(tools, t, case, expect, dir);
        let ok = k.is_none() as usize;
        (k, ok)
    } else if t.executes() {
        match compile_objects(tools, t, case, dir).or_else(|| link(tools, t, &["r.o", "c.o"], dir))
        {
            Some(k) => (Some(k), 0),
            None => execute(tools, t, &p, dir),
        }
    } else {
        match compare_ir(tools, info, case, dir) {
            Ok(n) => (None, n),
            Err(k) => (Some(k), 0),
        }
    };
    // An ICE still flushes counters; a hard crash may not.
    let trace = cov.and_then(|g| g.read(&dir.join("cov.profraw")).ok());
    let kind = match kind {
        Some(Kind::Mismatch(f) | Kind::Crash(_, f))
            if t.file == "m68k"
                && f.first().is_none_or(|f| f.dir != "Layout")
                && same_signatures(tools, info, case, dir) =>
        {
            Some(Kind::Miscompiled(f))
        }
        k => k,
    };
    Outcome { kind, trace, passed }
}

/// Whether each compiler at least agrees with itself. `None` if there is no way to tell.
#[derive(Clone, Copy, PartialEq, Debug, Default, Serialize, Deserialize)]
pub struct Controls {
    pub c: Option<bool>,
    pub rust: Option<bool>,
}

pub fn controls(tools: &Tools, info: &Info, case: &Case, dir: &Path) -> Controls {
    let t = Target::get(&case.target).unwrap();
    if !t.executes() || case.solo().is_some() || case.funcs.is_empty() {
        return Controls::default();
    }
    let ok = |mode| {
        let p = emit::emit(case, t, info, mode);
        write_sources(&p, dir);
        if compile_objects(tools, t, case, dir)
            .or_else(|| link(tools, t, &["r.o", "c.o"], dir))
            .is_some()
        {
            return Some(false);
        }
        // Only one half of the checks runs in this mode, so the count is off by design. But if there
        // were none at all, the control has not shown anything.
        match execute(tools, t, &p, dir).0 {
            Some(Kind::Incomplete { got, .. }) => (got > p.layout_checks).then_some(true),
            None => Some(true),
            Some(_) => Some(false),
        }
    };
    // Some variadic functions cannot be written in Rust, so there is nothing for Rust to call.
    let rust = case.funcs.iter().all(|f| f.rust_can_define(&info.palette));
    Controls { c: ok(Mode::COnly), rust: if rust { ok(Mode::RustOnly) } else { None } }
}

/// The LLVM signatures of everything that crosses the language boundary, for diagnosis.
pub fn signatures(tools: &Tools, info: &Info, case: &Case, dir: &Path) -> String {
    let t = Target::get(&case.target).unwrap();
    write_sources(&emit::emit(case, t, info, Mode::Cross), dir);
    let Ok((r, c)) = compile_ir(tools, t, case, dir) else { return String::new() };
    let mut out = String::new();
    for (who, ir) in [("rustc", r), ("clang", c)] {
        for l in ir.lines() {
            let ours = l.contains("_callee_") || l.contains("x_callee");
            if ours && (l.starts_with("define") || l.contains("call ")) {
                let l = l.split(" #").next().unwrap().split(" unnamed_addr").next().unwrap();
                out += &format!("  {who}: {}\n", l.trim());
            }
        }
        for l in ir.lines().filter(|l| l.starts_with('%') && l.contains(" = type ")) {
            out += &format!("         {l}\n");
        }
    }
    out
}
