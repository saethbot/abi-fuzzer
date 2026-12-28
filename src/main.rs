//! Coverage-guided differential fuzzer for rustc's C ABI implementation, with clang as the oracle.
//!
//! See `README.md` for how it works and how to set it up.

mod case;
mod cov;
mod emit;
mod extra;
mod fuzz;
mod image;
mod irsig;
mod known;
mod prepare;
mod reduce;
mod repro;
mod rng;
mod run;
mod sweep;
mod target;
mod tools;
mod ty;

use std::path::PathBuf;
use std::process::ExitCode;

use tools::Tools;

const USAGE: &str = "\
usage: abi-fuzz [--root DIR] [--jobs N] [--target NAME]... COMMAND

commands:
  prepare              build per-target runtimes and probe which types each target supports
  fuzz [--seconds N] [--seed N] [--corpus FILE]
                       fuzz, then save the corpus, the findings and the coverage
  known                check that every known disagreement still fails as described
  reproduce [NAME]...  check that the examples in reproducers/ still fail as described
  audit [--seconds N] [--seed N]
                       list signatures that differ on targets where programs are executed, and that
                       no known disagreement explains
  report               show which ABI code the last run did not reach
  run FILE [--emit DIR]
                       run a single test case or finding (JSON)
  targets              list targets and how each one is tested";

struct Args {
    root: PathBuf,
    jobs: usize,
    targets: Vec<String>,
    seconds: u64,
    seed: u64,
    corpus: Option<PathBuf>,
    emit: Option<PathBuf>,
    rest: Vec<String>,
}

fn parse() -> Result<Args, String> {
    let src = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut a = Args {
        root: src.join("../../../build/abi-fuzz"),
        jobs: std::thread::available_parallelism().map_or(4, |n| n.get()),
        targets: vec![],
        seconds: 60,
        seed: 0,
        corpus: None,
        emit: None,
        rest: vec![],
    };
    let mut it = std::env::args().skip(1);
    while let Some(x) = it.next() {
        let mut val = || it.next().ok_or(format!("{x} needs a value"));
        let num = |s: String| s.parse::<u64>().map_err(|_| format!("not a number: {s}"));
        match x.as_str() {
            "--root" => a.root = val()?.into(),
            "--jobs" => a.jobs = num(val()?)?.max(1) as usize,
            "--target" => a.targets.push(val()?),
            "--seconds" => a.seconds = num(val()?)?,
            "--seed" => a.seed = num(val()?)?,
            "--corpus" => a.corpus = Some(val()?.into()),
            "--emit" => a.emit = Some(val()?.into()),
            _ if x.starts_with('-') => return Err(format!("unknown option {x}\n{USAGE}")),
            _ => a.rest.push(x),
        }
    }
    Ok(a)
}

fn report(tools: &Tools) -> Result<bool, String> {
    let r = cov::report(tools, &tools.root.join("total.proftext"))?;
    let allow = cov::Allowlist::load(&tools.src.join("expected-uncovered.txt"))?;
    println!("\nregion coverage of rustc's ABI code:");
    let (mut c, mut n) = (0, 0);
    for (f, (a, b)) in &r.files {
        println!("  {a:4}/{b:4} {:5.1}%  {f}", 100.0 * *a as f64 / *b as f64);
        c += a;
        n += b;
    }
    println!("  {c:4}/{n:4} {:5.1}%  total", 100.0 * c as f64 / n as f64);
    let (mut diverging, mut allowed, mut missing) = (0, 0, vec![]);
    for u in &r.uncovered {
        if cov::is_diverging(tools, u) {
            diverging += 1;
        } else if allow.reason(u).is_some() {
            allowed += 1;
        } else {
            missing.push(u);
        }
    }
    println!(
        "uncovered: {diverging} regions that only panic, {allowed} on the allowlist, {} unexplained",
        missing.len()
    );
    for u in &missing {
        println!("  {}:{}:{}: {}", u.file, u.line, u.col, u.text);
    }
    for s in allow.stale(&r.uncovered) {
        println!("  stale allowlist entry (covered now, or the code changed): {s}");
    }
    Ok(missing.is_empty())
}

fn main_() -> Result<bool, String> {
    let a = parse()?;
    let cmd = a.rest.first().map(String::as_str).ok_or(USAGE)?;
    if cmd == "targets" {
        for t in target::TARGETS {
            println!("{:24} {:36} {:?}", t.name, t.rust, t.run);
        }
        return Ok(true);
    }
    tools::disable_core_dumps();
    let tools = Tools::new(&a.root)?;
    match cmd {
        "prepare" => prepare::all(&tools, &a.targets, a.jobs).map(|()| true),
        "fuzz" => {
            let corpus = a.corpus.unwrap_or_else(|| tools.root.join("corpus.jsonl"));
            let findings = tools.root.join("findings");
            let f = fuzz::Fuzzer::new(&tools, &a.targets)?;
            let mut seeds = f.starters(&mut rng::Rng::new(a.seed));
            // Targets, types and constructs may have changed since it was saved.
            seeds.extend(fuzz::load_corpus(&corpus)?.into_iter().filter(|c| f.is_legal(c)));
            f.go(&seeds, a.seconds, a.jobs, a.seed, 300);
            f.save(&corpus, &findings)?;
            println!(
                "\n{:24} {:>7} {:>7} {:>9} {:>8} {:>7}",
                "target", "execs", "pass", "checks", "rejected", "failing"
            );
            for (t, y) in f.tallies() {
                println!(
                    "{:24} {:7} {:7} {:9} {:8} {:7}{}",
                    t.name,
                    y.execs,
                    y.passed,
                    y.checks,
                    y.rejected,
                    y.failing,
                    if t.executes() { "" } else { "  (IR only)" }
                );
            }
            println!("\nmost common rejections:");
            for (n, k, _) in f.rejects().iter().take(15) {
                println!("  {n:6} {k}");
            }
            // One of each, to find out why.
            let text: String = f.rejects().iter().map(|(_, _, c)| format!("{c}\n")).collect();
            std::fs::write(tools.root.join("rejected.jsonl"), text).map_err(|e| e.to_string())?;
            println!("\nknown disagreements (see src/known.rs):");
            for (k, y) in f.known() {
                let ts: Vec<_> = y.targets.iter().copied().collect();
                println!(
                    "  {:4} failed {:4} passed  {:?} {}  [{}]",
                    y.failed,
                    y.passed,
                    k.side,
                    k.id,
                    ts.join(" ")
                );
            }
            let (clang, fs): (Vec<_>, Vec<_>) =
                f.findings().into_iter().partition(|f| f.clang_only());
            println!("\n{} signatures that clang cannot pass to itself:", clang.len());
            for x in &clang {
                println!("  {:4}x {}", x.count, x.key());
            }
            println!("\n{} new findings:", fs.len());
            for x in &fs {
                println!("  {:4}x [{}] {}", x.count, fuzz::verdict(x.controls), x.key());
            }
            // Programs that do not compile test nothing, so they must not go unnoticed.
            let broken: usize =
                f.rejects().iter().filter(|r| !r.1.ends_with("too large")).map(|r| r.0).sum();
            if broken > 0 {
                println!("\n{broken} programs do not compile; see rejected.jsonl");
            }
            let covered = report(&tools)?;
            Ok(covered && fs.is_empty() && broken == 0)
        }
        "report" => report(&tools),
        "known" => fuzz::check_witnesses(&tools, a.jobs),
        "reproduce" => repro::all(&tools, &a.rest[1..], a.jobs),
        "audit" => fuzz::audit(&tools, &a.targets, a.seconds, a.seed, a.jobs),
        "run" => {
            let path = a.rest.get(1).ok_or(USAGE)?;
            let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
            let case: case::Case = serde_json::from_str::<fuzz::Finding>(&text)
                .map(|f| f.case)
                .or_else(|_| serde_json::from_str(&text))
                .map_err(|e| format!("{path}: {e}"))?;
            let t = target::Target::get(&case.target).ok_or("unknown target")?;
            let info = prepare::Info::load(&tools, t)?;
            let dir = a.emit.unwrap_or_else(|| tools.root.join("work/run"));
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let dir = dir.canonicalize().map_err(|e| e.to_string())?;
            let o = run::run(&tools, &info, &case, &dir, None);
            match &o.kind {
                None => println!("pass ({} checks)", o.passed),
                Some(k) => {
                    println!("{k:#?}\nLLVM signatures (unoptimised):");
                    print!("{}", run::signatures(&tools, &info, &case, &dir));
                    match known::explain(t, &case, k) {
                        Some(k) => println!("known: {}: {}", k.id, k.why),
                        None => println!("not explained by any known disagreement"),
                    }
                    // In a separate directory, to keep the files of the failing program.
                    let sub = dir.join("controls");
                    std::fs::create_dir_all(&sub).map_err(|e| e.to_string())?;
                    let c = run::controls(&tools, &info, &case, &sub);
                    let says = |b| match b {
                        Some(true) => "works",
                        Some(false) => "fails too",
                        None => "cannot be tested",
                    };
                    println!(
                        "same signature, C to C: {}; Rust to Rust: {}",
                        says(c.c),
                        says(c.rust)
                    );
                }
            }
            println!("files are in {}", dir.display());
            Ok(o.kind.is_none())
        }
        _ => Err(format!("unknown command {cmd}\n{USAGE}")),
    }
}

fn main() -> ExitCode {
    match main_() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(2)
        }
    }
}
