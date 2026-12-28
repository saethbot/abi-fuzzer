//! Check the hand-written examples in `reproducers/`, which do not depend on the fuzzer.
//!
//! `NAME.rs` and `NAME.c`, or `NAME.ll`, make up a program whose `main` returns 0 unless something is
//! wrong. Comments at the top of the first file say how to build it and what happens:
//!
//! * `target`: the name of the target, as in `abi-fuzz targets`
//! * `rustc`, `clang`: options, if any
//! * `result`: see `describe`

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::run::{self, Kind};
use crate::target::Target;
use crate::tools::Tools;

const EXTENSIONS: [&str; 3] = ["rs", "c", "ll"];

fn describe(k: Option<&Kind>) -> String {
    match k {
        None => "works".into(),
        Some(Kind::Mismatch(_) | Kind::Crash(..)) => "wrong code".into(),
        Some(Kind::RustIce(_)) => "rustc crashes".into(),
        Some(Kind::ClangCrash(_)) => "clang crashes".into(),
        Some(Kind::LinkError(e)) if e.contains("undefined symbol") => "undefined symbol".into(),
        Some(k) => k.class(),
    }
}

fn check(tools: &Tools, stem: &Path, dir: &Path) -> Result<(), String> {
    let files: Vec<PathBuf> =
        EXTENSIONS.iter().map(|e| stem.with_extension(e)).filter(|f| f.exists()).collect();
    let text = std::fs::read_to_string(&files[0]).map_err(|e| e.to_string())?;
    let get = |key: &str| {
        let line = |l: &str| {
            Some(
                l.trim_start_matches(['/', ';', ' '])
                    .strip_prefix(key)?
                    .strip_prefix(": ")?
                    .to_string(),
            )
        };
        text.lines().take_while(|l| l.starts_with(['/', ';'])).find_map(line)
    };
    let t = get("target").ok_or("no target")?;
    let t = Target::get(&t).ok_or("unknown target")?;
    let want = get("result").ok_or("no result")?;
    let options =
        |k| get(k).unwrap_or_default().split_whitespace().map(str::to_string).collect::<Vec<_>>();
    let got =
        describe(run::pair(tools, t, &files, &options("rustc"), &options("clang"), dir).as_ref());
    if got == want { Ok(()) } else { Err(format!("expected \"{want}\", but got \"{got}\"")) }
}

pub fn all(tools: &Tools, names: &[String], jobs: usize) -> Result<bool, String> {
    let dir = tools.src.join("reproducers");
    let mut stems: Vec<PathBuf> = std::fs::read_dir(&dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| EXTENSIONS.iter().any(|e| x == *e)))
        .map(|p| p.with_extension(""))
        .filter(|p| names.is_empty() || names.iter().any(|n| p.ends_with(n)))
        .collect();
    stems.sort();
    stems.dedup();
    let next = AtomicUsize::new(0);
    let bad = Mutex::new(vec![]);
    std::thread::scope(|s| {
        for _ in 0..jobs.min(stems.len()) {
            s.spawn(|| {
                while let Some(p) = stems.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let name = p.file_name().unwrap().to_string_lossy();
                    let work = tools.root.join("work").join(format!("repro-{name}"));
                    std::fs::create_dir_all(&work).expect("create work directory");
                    if let Err(e) = check(tools, p, &work) {
                        bad.lock().unwrap().push(format!("{name}: {e}"));
                    }
                }
            });
        }
    });
    let mut bad = bad.into_inner().unwrap();
    bad.sort();
    println!("{} of {} reproducers behave as described", stems.len() - bad.len(), stems.len());
    for b in &bad {
        println!("  {b}");
    }
    Ok(bad.is_empty() && !stems.is_empty())
}
