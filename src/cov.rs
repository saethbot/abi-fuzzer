//! Coverage feedback from the instrumented rustc.
//!
//! The compiler writes an LLVM raw profile on exit. Shelling out to `llvm-profdata` for every
//! execution would dominate the run time, so the counters are read directly: their position in the
//! file is fixed for a given compiler binary. Which counters belong to ABI code is worked out once,
//! from the coverage mapping, by `prepare`.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::tools::Tools;

/// The files that make up "rustc's ABI code". Keep in sync with `scripts/instrument-wrapper.sh`.
pub const SCOPE: &[&str] = &[
    // How each architecture's C ABI classifies arguments, plus the adjustments to the Rust ABI.
    "compiler/rustc_target/src/callconv/",
    // Which `extern "..."` strings map to which convention on which target.
    "compiler/rustc_target/src/spec/abi_map.rs",
    // Homogeneous aggregates and register descriptions.
    "compiler/rustc_abi/src/callconv.rs",
    "compiler/rustc_abi/src/callconv/",
    // `FnAbi` construction from a signature.
    "compiler/rustc_ty_utils/src/abi.rs",
    // `FnAbi` to LLVM function types, attributes and calling conventions.
    "compiler/rustc_codegen_llvm/src/abi.rs",
    // Reading C variadic arguments.
    "compiler/rustc_codegen_ssa/src/mir/va_arg.rs",
];

pub fn in_scope(path: &str) -> bool {
    SCOPE.iter().any(|s| path.contains(s))
}

const HEADER_WORDS: usize = 19;
const DATA_SIZE: usize = 72;
const MAGIC: u64 = 0xff6c_7072_6f66_7281;

/// Field offsets for `INSTR_PROF_RAW_VERSION` 11; see `InstrProfData.inc`.
struct Raw<'a> {
    bytes: &'a [u8],
    data: usize,
    num_data: usize,
    counters: usize,
    num_counters: usize,
    counters_delta: u64,
    names: usize,
    names_size: usize,
}

fn word(b: &[u8], off: usize) -> u64 {
    u64::from_le_bytes(b[off..off + 8].try_into().unwrap())
}

impl<'a> Raw<'a> {
    fn parse(bytes: &'a [u8]) -> Result<Raw<'a>, String> {
        if bytes.len() < HEADER_WORDS * 8 {
            return Err("profile is truncated".into());
        }
        let h: Vec<u64> = (0..HEADER_WORDS).map(|i| word(bytes, i * 8)).collect();
        if h[0] != MAGIC {
            return Err("not a 64-bit little-endian raw profile".into());
        }
        // The low 56 bits are the version, the rest are variant flags.
        if h[1] & 0x00ff_ffff_ffff_ffff != 11 {
            return Err(format!("raw profile version {} is not supported", h[1] & 0xff));
        }
        let us = |i: usize| h[i] as usize;
        let data = HEADER_WORDS * 8 + us(2);
        let counters = data + us(3) * DATA_SIZE + us(4);
        let names = counters + us(5) * 8 + us(6) + us(7) + us(8) + us(9) * 8 + us(10);
        if names + us(12) > bytes.len() {
            return Err("profile layout does not match the file size".into());
        }
        Ok(Raw {
            bytes,
            data,
            num_data: us(3),
            counters,
            num_counters: us(5),
            counters_delta: h[13],
            names,
            names_size: us(12),
        })
    }

    /// `(md5 of function name, first counter index, number of counters)` for each function.
    fn functions(&self) -> impl Iterator<Item = (u64, usize, usize)> + '_ {
        (0..self.num_data).map(|i| {
            let rec = self.data + i * DATA_SIZE;
            // Counter pointers are relative to their own record.
            let rel = word(self.bytes, rec + 16)
                .wrapping_sub(self.counters_delta)
                .wrapping_add((i * DATA_SIZE) as u64);
            let n = u32::from_le_bytes(self.bytes[rec + 56..rec + 60].try_into().unwrap());
            (word(self.bytes, rec), rel as usize / 8, n as usize)
        })
    }

    fn names(&self) -> Result<Vec<String>, String> {
        let mut out = vec![];
        let mut b = &self.bytes[self.names..self.names + self.names_size];
        let uleb = |b: &mut &[u8]| {
            let (mut v, mut shift) = (0usize, 0);
            loop {
                let x = b[0];
                *b = &b[1..];
                v |= ((x & 0x7f) as usize) << shift;
                shift += 7;
                if x & 0x80 == 0 {
                    return v;
                }
            }
        };
        while !b.is_empty() {
            if b[0] == 0 {
                b = &b[1..]; // padding between modules
                continue;
            }
            let raw = uleb(&mut b);
            let packed = uleb(&mut b);
            let text = if packed == 0 {
                let t = b[..raw].to_vec();
                b = &b[raw..];
                t
            } else {
                use std::io::Read;
                let mut t = Vec::with_capacity(raw);
                flate2::read::ZlibDecoder::new(&b[..packed])
                    .read_to_end(&mut t)
                    .map_err(|e| format!("profile names: {e}"))?;
                b = &b[packed..];
                t
            };
            out.extend(String::from_utf8_lossy(&text).split('\u{1}').map(str::to_string));
        }
        Ok(out)
    }
}

/// Which counters to watch. Stored on disk next to the compiler it was derived from.
#[derive(Serialize, Deserialize)]
pub struct CovMap {
    /// Total number of counters, to detect a mismatched compiler.
    pub num_counters: usize,
    /// `(counter index, index into `files`)`, sorted.
    pub watch: Vec<(u32, u16)>,
    pub files: Vec<String>,
}

fn export(tools: &Tools, profdata: &Path) -> Result<Value, String> {
    let out = Command::new(tools.llvm_bin.join("llvm-cov"))
        .args(["export", "--format=text", "--instr-profile"])
        .arg(profdata)
        .arg(&tools.driver)
        .args(SCOPE.iter().map(|s| tools.src.join("../../..").canonicalize().unwrap().join(s)))
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(format!("llvm-cov export: {}", String::from_utf8_lossy(&out.stderr)));
    }
    serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())
}

fn merge(tools: &Tools, raw: &Path, out: &Path) -> Result<(), String> {
    let o = Command::new(tools.llvm_bin.join("llvm-profdata"))
        .arg("merge")
        .arg("-sparse")
        .arg(raw)
        .arg("-o")
        .arg(out)
        .output()
        .map_err(|e| e.to_string())?;
    if o.status.success() {
        Ok(())
    } else {
        Err(format!("llvm-profdata: {}", String::from_utf8_lossy(&o.stderr)))
    }
}

impl CovMap {
    /// Derive the map from any profile written by the compiler.
    pub fn build(tools: &Tools, sample: &Path) -> Result<CovMap, String> {
        let bytes = std::fs::read(sample).map_err(|e| format!("{}: {e}", sample.display()))?;
        let raw = Raw::parse(&bytes)?;
        let profdata = sample.with_extension("profdata");
        merge(tools, sample, &profdata)?;
        let json = export(tools, &profdata)?;
        // Function name -> in-scope file. An instance may be listed under several files if macros
        // are involved; the first is where the function itself lives.
        let mut file_of: HashMap<String, String> = HashMap::new();
        for f in json["data"][0]["functions"].as_array().ok_or("no functions in export")? {
            let file = f["filenames"][0].as_str().unwrap_or("");
            if in_scope(file) {
                let name = f["name"].as_str().unwrap_or("");
                file_of.insert(name.to_string(), short(file));
            }
        }
        let by_hash: HashMap<u64, String> = raw
            .names()?
            .into_iter()
            .map(|n| (u64::from_le_bytes(md5::compute(&n).0[..8].try_into().unwrap()), n))
            .collect();
        let mut files: Vec<String> = file_of.values().cloned().collect();
        files.sort();
        files.dedup();
        let mut watch = vec![];
        for (hash, first, n) in raw.functions() {
            let Some(name) = by_hash.get(&hash) else { continue };
            // Local symbols are recorded as `file;name`.
            let bare = name.rsplit(';').next().unwrap();
            if let Some(file) = file_of.get(name).or_else(|| file_of.get(bare)) {
                let fi = files.binary_search(file).unwrap() as u16;
                assert!(first + n <= raw.num_counters, "bad counter range for {name}");
                watch.extend((first..first + n).map(|i| (i as u32, fi)));
            }
        }
        watch.sort();
        if watch.is_empty() {
            return Err("no ABI code found in the coverage mapping".into());
        }
        Ok(CovMap { num_counters: raw.num_counters, watch, files })
    }
}

pub fn short(path: &str) -> String {
    path.find("compiler/").map_or(path, |i| &path[i..]).to_string()
}

/// AFL-style hit-count buckets: `once`, `twice`, `a few`, `many` are different behaviours.
fn bucket(n: u64) -> u8 {
    match n {
        0 => 0,
        1 => 1,
        2..=3 => 2,
        4..=15 => 4,
        _ => 8,
    }
}

/// Coverage of a single compiler run: `(index into watch, bucket)` for every watched counter hit.
pub struct Trace {
    pub hits: Vec<(u32, u8)>,
}

/// Coverage accumulated over a campaign, shared by all workers.
pub struct Global {
    pub map: CovMap,
    /// Buckets seen for each `(target, watched counter)`. Keeping targets apart retains inputs that
    /// are only interesting for one of them, even in code that all targets share.
    per_target: Vec<Vec<AtomicU8>>,
    /// Sum of every counter in the compiler, for the final report.
    sum: Vec<AtomicU64>,
    /// Watched counters hit on any target.
    any: Vec<AtomicU8>,
}

#[derive(Clone, Copy, Default, Debug)]
pub struct Novelty {
    /// Counters never hit before on any target.
    pub global: usize,
    /// Counters or buckets new for this target.
    pub local: usize,
}

impl Global {
    pub fn new(map: CovMap, targets: usize) -> Global {
        let n = map.watch.len();
        let zeros = || (0..n).map(|_| AtomicU8::new(0)).collect::<Vec<_>>();
        Global {
            per_target: (0..targets).map(|_| zeros()).collect(),
            any: zeros(),
            sum: (0..map.num_counters).map(|_| AtomicU64::new(0)).collect(),
            map,
        }
    }

    pub fn read(&self, path: &Path) -> Result<Trace, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let raw = Raw::parse(&bytes)?;
        if raw.num_counters != self.map.num_counters {
            return Err("the compiler changed since `prepare`; run it again".into());
        }
        let at = |i: usize| word(raw.bytes, raw.counters + i * 8);
        for (i, s) in self.sum.iter().enumerate() {
            let n = at(i);
            if n != 0 {
                s.fetch_add(n, Ordering::Relaxed);
            }
        }
        let hits = self.map.watch.iter().enumerate().filter_map(|(k, (i, _))| {
            let b = bucket(at(*i as usize));
            (b != 0).then_some((k as u32, b))
        });
        Ok(Trace { hits: hits.collect() })
    }

    /// Fold a trace into the global state and report what was new.
    pub fn absorb(&self, target: usize, t: &Trace) -> Novelty {
        let mut nov = Novelty::default();
        for (k, b) in &t.hits {
            let old = self.per_target[target][*k as usize].fetch_or(*b, Ordering::Relaxed);
            nov.local += (old & b == 0) as usize;
            nov.global += (self.any[*k as usize].fetch_or(1, Ordering::Relaxed) == 0) as usize;
        }
        nov
    }

    pub fn covered(&self) -> usize {
        self.any.iter().filter(|a| a.load(Ordering::Relaxed) != 0).count()
    }

    /// Write the accumulated counters as a raw profile, by patching them into `template`.
    pub fn write_profile(&self, template: &Path, out: &Path) -> Result<(), String> {
        let mut bytes = std::fs::read(template).map_err(|e| e.to_string())?;
        let off = Raw::parse(&bytes)?.counters;
        for (i, s) in self.sum.iter().enumerate() {
            let n = s.load(Ordering::Relaxed);
            bytes[off + i * 8..off + i * 8 + 8].copy_from_slice(&n.to_le_bytes());
        }
        std::fs::write(out, bytes).map_err(|e| e.to_string())
    }
}

// ---------------------------------------------------------------------------------------------
// Reporting
// ---------------------------------------------------------------------------------------------

/// A source region that no instantiation of its function ever executed.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Region {
    pub file: String,
    pub line: usize,
    pub col: usize,
    pub end_line: usize,
    /// The first source line, trimmed. Used to match the allowlist, since line numbers move.
    pub text: String,
    /// The line before that, also trimmed.
    pub before: String,
    /// The first line of the function it is in.
    pub func: String,
}

pub struct Report {
    /// file -> (covered regions, total regions)
    pub files: BTreeMap<String, (usize, usize)>,
    pub uncovered: Vec<Region>,
}

pub fn report(tools: &Tools, raw: &Path) -> Result<Report, String> {
    let profdata = raw.with_extension("profdata");
    merge(tools, raw, &profdata)?;
    let json = export(tools, &profdata)?;
    // (file, l0, c0, l1, c1) -> max count over all instantiations
    let mut regions: BTreeMap<(String, usize, usize, usize, usize), u64> = BTreeMap::new();
    for f in json["data"][0]["functions"].as_array().ok_or("no functions in export")? {
        let names = f["filenames"].as_array().ok_or("no filenames")?;
        for r in f["regions"].as_array().ok_or("no regions")? {
            let g = |i: usize| r[i].as_u64().unwrap_or(0);
            // [l0, c0, l1, c1, count, file, expanded file, kind]; kind 0 is code.
            if g(7) != 0 {
                continue;
            }
            let file = names[g(5) as usize].as_str().unwrap_or("");
            if !in_scope(file) {
                continue;
            }
            let key = (short(file), g(0) as usize, g(1) as usize, g(2) as usize, g(3) as usize);
            let e = regions.entry(key).or_default();
            *e = (*e).max(g(4));
        }
    }
    let repo = tools.src.join("../../..");
    let mut text: HashMap<String, Vec<String>> = HashMap::new();
    let mut files: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    let mut uncovered = vec![];
    for ((file, l0, c0, l1, _), n) in &regions {
        let e = files.entry(file.clone()).or_default();
        e.1 += 1;
        if *n > 0 {
            e.0 += 1;
            continue;
        }
        let lines = text.entry(file.clone()).or_insert_with(|| {
            let t = std::fs::read_to_string(repo.join(file)).unwrap_or_default();
            t.lines().map(str::to_string).collect()
        });
        let at = |i: usize| lines.get(i).map_or("", |s| s.trim()).to_string();
        uncovered.push(Region {
            file: file.clone(),
            line: *l0,
            col: *c0,
            end_line: *l1,
            text: at(l0 - 1),
            before: at(l0.wrapping_sub(2)),
            func: (0..*l0).rev().map(at).find(|l| is_fn(l)).unwrap_or_default(),
        });
    }
    Ok(Report { files, uncovered })
}

/// Is this the first line of a function?
fn is_fn(line: &str) -> bool {
    line.starts_with("fn ") || line.starts_with("pub") && line.contains(" fn ")
}

/// Code that diverges by design. Reaching it would be an internal compiler error, which the fuzzer
/// reports as a finding in its own right, so *not* covering it is the expected state.
pub fn is_diverging(tools: &Tools, r: &Region) -> bool {
    let src = std::fs::read_to_string(tools.src.join("../../..").join(&r.file)).unwrap_or_default();
    let lines: Vec<&str> = src.lines().collect();
    let from = r.line.saturating_sub(1);
    let to = r.end_line.min(lines.len());
    let first = &lines[from][(r.col - 1).min(lines[from].len())..];
    let body = std::iter::once(first).chain(lines[(from + 1).min(to)..to].iter().copied());
    const DIVERGE: &[&str] = &["unreachable!(", "bug!(", "panic!(", ".fatal("];
    // The region has to *start* with the diverging call, ignoring braces and match-arm patterns.
    let mut toks = body.map(str::trim).filter(|l| !l.is_empty() && *l != "{" && !l.starts_with("//"));
    toks.next().is_some_and(|l| {
        let l = l.trim_start_matches("{").trim();
        DIVERGE.iter().any(|d| l.starts_with(d) || l.starts_with(&format!("std::{d}")))
            || l.starts_with("sess.dcx().fatal(")
            || l.starts_with("arch => panic!(")
            || l.starts_with("other => bug!(")
    })
}

/// `expected-uncovered.txt`: a reason, followed by indented lines of the form `file | source line`
/// that it applies to. If the source line is something like `return;`, it can be written as
/// `line before >> source line`, so that it does not match all others in that file. The first line of
/// a function stands for all of it.
pub struct Allowlist(Vec<Allowed>);

struct Allowed {
    file: String,
    before: Option<String>,
    text: String,
    reason: String,
}

impl Allowed {
    fn matches(&self, r: &Region) -> bool {
        r.file.ends_with(&self.file)
            && (r.text == self.text || is_fn(&self.text) && r.func == self.text)
            && self.before.as_ref().is_none_or(|b| *b == r.before)
    }
}

impl Allowlist {
    pub fn load(path: &Path) -> Result<Allowlist, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Allowlist::parse(&text).map_err(|e| format!("{}:{e}", path.display()))
    }

    fn parse(text: &str) -> Result<Allowlist, String> {
        let mut v: Vec<Allowed> = vec![];
        let (mut reason, mut used) = (String::new(), true);
        for (i, l) in text.lines().enumerate() {
            if l.trim().is_empty() || l.starts_with('#') {
                continue;
            }
            if !l.starts_with(' ') {
                if used {
                    reason.clear();
                }
                reason = format!("{reason} {l}").trim().to_string();
                used = false;
                continue;
            }
            let (file, line) =
                l.trim().split_once(" | ").ok_or(format!("{}: expected `file | line`", i + 1))?;
            if reason.is_empty() {
                return Err(format!("{}: no reason", i + 1));
            }
            let (before, text) = match line.split_once(" >> ") {
                Some((b, t)) => (Some(b.to_string()), t),
                None => (None, line),
            };
            let (file, text) = (file.to_string(), text.to_string());
            v.push(Allowed { file, before, text, reason: reason.clone() });
            used = true;
        }
        Ok(Allowlist(v))
    }

    pub fn reason(&self, r: &Region) -> Option<&str> {
        self.0.iter().find(|a| a.matches(r)).map(|a| &*a.reason)
    }

    /// Entries that no longer match anything: covered now, or the code changed.
    pub fn stale(&self, regions: &[Region]) -> Vec<String> {
        let unused = self.0.iter().filter(|a| !regions.iter().any(|r| a.matches(r)));
        unused.map(|a| format!("{} | {}", a.file, a.text)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowlist() {
        let a = "# comment\nwhy\nnot\n  a.rs | x | y => 1,\n  b.rs | if z { >> return;\nother\n  c.rs | }\n";
        let a = Allowlist::parse(a).unwrap();
        let r = |file: &str, before: &str, text: &str| Region {
            file: format!("src/{file}"),
            line: 1,
            col: 1,
            end_line: 1,
            text: text.into(),
            before: before.into(),
            func: "fn f() {".into(),
        };
        assert_eq!(a.reason(&r("a.rs", "", "x | y => 1,")), Some("why not"));
        assert_eq!(a.reason(&r("b.rs", "if z {", "return;")), Some("why not"));
        assert_eq!(a.reason(&r("b.rs", "if q {", "return;")), None);
        assert_eq!(a.reason(&r("c.rs", "", "}")), Some("other"));
        let f = Allowlist::parse("never called\n  a.rs | fn f() {\n").unwrap();
        assert_eq!(f.reason(&r("a.rs", "", "}")), Some("never called"));
        assert_eq!(f.reason(&r("b.rs", "", "}")), None);
        assert_eq!(a.stale(&[r("c.rs", "", "}")]).len(), 2);
        assert!(Allowlist::parse("  a.rs | x").is_err());
    }
}
