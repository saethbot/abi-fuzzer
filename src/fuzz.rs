//! The fuzzing loop: pick a parent, mutate it, run it, keep it if it reached something new.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::Write as _;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, RwLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::case::{Case, FLAGS, Func, MAX_FUNCS};
use crate::cov::{CovMap, Global};
use crate::extra::{self, Extra, X};
use crate::known::{self, KNOWN};
use crate::prepare::Info;
use crate::rng::Rng;
use crate::run::{self, Controls, Kind};
use crate::target::{TARGETS, Target};
use crate::tools::Tools;
use crate::ty::Ty;
use crate::{emit, reduce, sweep};

/// A failure, as stored on disk.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Finding {
    pub class: String,
    pub case: Case,
    pub kind: Kind,
    /// Does the same signature work from C to C and from Rust to Rust?
    #[serde(default)]
    pub controls: Controls,
    /// What each compiler makes of the signature.
    #[serde(default)]
    pub llvm: Vec<String>,
    /// How many times an equivalent failure was seen.
    #[serde(default)]
    pub count: usize,
}

impl Finding {
    /// Clang fails to pass this to *itself*, so there is no right answer for rustc to get wrong.
    pub fn clang_only(&self) -> bool {
        self.class == "disagreement"
            && !self.case.funcs.is_empty()
            && self.controls.c == Some(false)
    }

    /// Identifies equivalent findings after reduction.
    pub fn key(&self) -> String {
        let funcs = self.case.funcs.iter().map(|f| {
            let ps: Vec<_> = f.params.iter().map(|t| t.shape()).collect();
            let va = f.va.as_ref().map(|v| {
                format!("; ...{}", v.iter().map(|t| t.shape()).collect::<Vec<_>>().join("; "))
            });
            format!(
                "{:?} fn({}{}) -> {}",
                f.conv,
                ps.join("; "),
                va.unwrap_or_default(),
                f.ret.as_ref().map_or("()".into(), |t| t.shape())
            )
        });
        let extras = self.case.extras.iter().map(|x| {
            format!(
                "{:?}({})",
                x.kind,
                x.tys.iter().map(|t| t.shape()).collect::<Vec<_>>().join("; ")
            )
        });
        let sig: Vec<String> = funcs.chain(extras).collect();
        format!("{} | {} | {}", self.case.target, self.class, sig.join(" && "))
    }
}

/// Explain the result of the control experiments.
pub fn verdict(c: Controls) -> &'static str {
    match (c.c, c.rust) {
        (None, None) => "no control",
        (Some(false), Some(false)) => "both broken",
        (Some(false), _) => "clang != clang",
        (_, Some(false)) => "rustc != rustc",
        _ => "rustc != clang",
    }
}

struct Entry {
    case: Case,
    target: usize,
    /// Reached code that no other target had reached before.
    global: bool,
}

#[derive(Default)]
struct Stats {
    execs: AtomicUsize,
    passed: AtomicUsize,
    checks: AtomicUsize,
    rejected: AtomicUsize,
    failing: AtomicUsize,
    /// Executions spent on shrinking failures, on top of `execs`.
    reducing: AtomicUsize,
}

/// Per-target tallies, for the final table. A target whose programs never run would otherwise look
/// exactly like one with no bugs.
#[derive(Clone, Copy, Default, Serialize, Deserialize)]
pub struct Tally {
    pub execs: usize,
    pub passed: usize,
    pub checks: usize,
    pub rejected: usize,
    pub failing: usize,
}

/// How a known disagreement fared.
#[derive(Clone, Default)]
pub struct KnownTally {
    /// Affected programs that failed, and that passed.
    pub failed: usize,
    pub passed: usize,
    /// Targets on which it was seen to fail.
    pub targets: BTreeSet<&'static str>,
}

pub struct Fuzzer<'a> {
    tools: &'a Tools,
    targets: Vec<(&'static Target, Info)>,
    pub cov: Global,
    corpus: RwLock<Vec<Entry>>,
    stats: Stats,
    tally: Mutex<Vec<Tally>>,
    rejects: Mutex<HashMap<String, (usize, String)>>,
    findings: Mutex<BTreeMap<String, Finding>>,
    known: Mutex<HashMap<&'static str, KnownTally>>,
    /// Coarse keys of failures already reduced, so that one bug is not reduced a thousand times.
    seen: Mutex<HashMap<String, usize>>,
    stop: AtomicBool,
}

/// The smallest known test case for an entry of `KNOWN`.
#[derive(Deserialize)]
struct Witness {
    id: String,
    case: Case,
}

fn load_witnesses(tools: &Tools) -> Result<Vec<Witness>, String> {
    let path = tools.src.join("known-witnesses.jsonl");
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    text.lines()
        .map(|l| serde_json::from_str(l).map_err(|e| format!("{}: {e}: {l}", path.display())))
        .collect()
}

/// Run the witness of every entry in [`KNOWN`]: a minimal case that demonstrates it. All of them are
/// supposed to fail in the way that the entry describes. This is also the test that the oracles work.
/// If one passes, the problem was fixed, and the entry has to go: it hides whatever it matches.
pub fn check_witnesses(tools: &Tools, jobs: usize) -> Result<bool, String> {
    let list = load_witnesses(tools)?;
    let next = AtomicUsize::new(0);
    let bad = Mutex::new(vec![]);
    for k in KNOWN.iter().filter(|k| list.iter().all(|w| w.id != k.id)) {
        bad.lock().unwrap().push(format!("{}: has no witness", k.id));
    }
    std::thread::scope(|s| {
        for id in 0..jobs.min(list.len()) {
            let (next, bad, list) = (&next, &bad, &list);
            s.spawn(move || {
                let dir = tools.root.join("work").join(format!("w{id}"));
                std::fs::create_dir_all(&dir).expect("create work directory");
                while let Some(w) = list.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let check = || -> Result<(), String> {
                        let t = Target::get(&w.case.target).ok_or("unknown target")?;
                        let info = Info::load(tools, t)?;
                        if !w.case.legal(t, &info) {
                            return Err("not a legal test case for its target".into());
                        }
                        let kind = run::run(tools, &info, &w.case, &dir, None).kind;
                        let kind = kind.ok_or("passes; remove the entry if this was fixed")?;
                        match known::explain(t, &w.case, &kind) {
                            Some(k) if k.id == w.id => Ok(()),
                            Some(k) => Err(format!("is attributed to {} instead", k.id)),
                            None => Err(format!("fails in some other way: {}", kind.class())),
                        }
                    };
                    if let Err(e) = check() {
                        bad.lock().unwrap().push(format!("{}: {e}", w.id));
                    }
                }
            });
        }
    });
    let mut bad = bad.into_inner().unwrap();
    bad.sort();
    for k in KNOWN {
        println!("{:?}: {}: {}\n", k.side, k.id, k.why);
    }
    println!("{} of {} known disagreements reproduce", KNOWN.len() - bad.len(), KNOWN.len());
    for b in &bad {
        println!("  {b}");
    }
    Ok(bad.is_empty())
}

/// Compare the LLVM signatures on targets where programs are executed: first those of the systematic
/// part, then those of random programs for `seconds`.
///
/// A program can pass by accident, because a register that the callee wrongly looks at happens to
/// contain a copy of the argument. This lists signatures that differ although no entry in [`KNOWN`]
/// says so. That is either such an accident, or something that LLVM's backend treats alike and that
/// [`irsig`] does not know about yet.
pub fn audit(
    tools: &Tools,
    only: &[String],
    seconds: u64,
    seed: u64,
    jobs: usize,
) -> Result<bool, String> {
    let start = Instant::now();
    let mut targets = vec![];
    let mut work = vec![];
    for t in TARGETS.iter().filter(|t| t.executes()) {
        if only.is_empty() || only.iter().any(|o| o == t.name) {
            let info = Info::load(tools, t)?;
            let mut seen = HashSet::new();
            for mut c in sweep::programs(t, &info) {
                // The signatures do not depend on the optimization level.
                (c.rust_opt, c.c_opt) = (0, 0);
                if seen.insert(serde_json::to_string(&c).unwrap()) {
                    work.push((targets.len(), c));
                }
            }
            targets.push((t, info));
        }
    }
    if targets.is_empty() {
        return Err("programs are not executed on any of these targets".into());
    }
    let next = AtomicUsize::new(0);
    let (compared, failed) = (AtomicUsize::new(0), AtomicUsize::new(0));
    // By what differs: how often, the types, and a program with just that function.
    let found = Mutex::new(BTreeMap::<String, (usize, String, String)>::new());
    std::thread::scope(|s| {
        for id in 0..jobs {
            let (next, compared, failed) = (&next, &compared, &failed);
            let (found, targets, work) = (&found, &targets, &work);
            let mut r = Rng::new(seed ^ (id as u64 + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15));
            s.spawn(move || {
                let dir = tools.root.join("work").join(format!("a{id}"));
                std::fs::create_dir_all(&dir).expect("create work directory");
                loop {
                    let (ti, mut c) = if let Some((ti, c)) =
                        work.get(next.fetch_add(1, Ordering::Relaxed))
                    {
                        (*ti, c.clone())
                    } else if start.elapsed().as_secs() < seconds {
                        let ti = r.below(targets.len());
                        let (t, info) = &targets[ti];
                        let mut c = Fuzzer::steer(Case::random(t, info, &mut r), t, info, &mut r);
                        c.extras.clear();
                        (ti, c)
                    } else {
                        break;
                    };
                    // Only direct calls can be matched with the function they call.
                    c.funcs.iter_mut().for_each(|f| f.via_ptr = false);
                    let (t, info) = &targets[ti];
                    let fails = match run::compare_ir(tools, info, &c, &dir) {
                        Ok(_) => vec![],
                        Err(Kind::Signature(fails)) => fails,
                        // Programs that do not compile are a matter for `fuzz`.
                        Err(_) => {
                            failed.fetch_add(1, Ordering::Relaxed);
                            continue;
                        }
                    };
                    compared.fetch_add(1, Ordering::Relaxed);
                    for f in fails {
                        if known::explain(t, &c, &Kind::Signature(vec![f.clone()])).is_some() {
                            continue;
                        }
                        let mut one = c.clone();
                        one.extras.clear();
                        one.funcs = c.funcs.get(f.func).cloned().into_iter().collect();
                        let one = serde_json::to_string(&one).unwrap();
                        let mut m = found.lock().unwrap();
                        let key = format!("{} {}: {}", t.name, f.dir, f.path);
                        m.entry(key).or_insert((0, f.shape, one)).0 += 1;
                    }
                }
            });
        }
    });
    let found = found.into_inner().unwrap();
    for (k, (n, shape, case)) in &found {
        println!("{n:4}x {k}\n        {shape}\n        {case}");
    }
    println!(
        "compared {} programs on {} targets, {} did not compile, {} unexplained differences",
        compared.into_inner(),
        targets.len(),
        failed.into_inner(),
        found.len()
    );
    Ok(found.is_empty())
}

pub fn load_corpus(path: &Path) -> Result<Vec<Case>, String> {
    let Ok(text) = std::fs::read_to_string(path) else { return Ok(vec![]) };
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).map_err(|e| format!("{}: {e}", path.display())))
        .collect()
}

impl<'a> Fuzzer<'a> {
    pub fn new(tools: &'a Tools, only: &[String]) -> Result<Fuzzer<'a>, String> {
        let map = std::fs::read_to_string(tools.root.join("covmap.json"))
            .map_err(|_| "no coverage map; run `abi-fuzz prepare` first".to_string())?;
        let map: CovMap = serde_json::from_str(&map).map_err(|e| e.to_string())?;
        let mut targets = vec![];
        for t in TARGETS {
            if only.is_empty() || only.iter().any(|o| o == t.name) {
                targets.push((t, Info::load(tools, t)?));
            }
        }
        if targets.is_empty() {
            return Err("no such target; see `abi-fuzz targets`".into());
        }
        let n = targets.len();
        Ok(Fuzzer {
            tools,
            cov: Global::new(map, n),
            targets,
            corpus: RwLock::default(),
            stats: Stats::default(),
            tally: Mutex::new(vec![Tally::default(); n]),
            rejects: Mutex::default(),
            findings: Mutex::default(),
            known: Mutex::default(),
            seen: Mutex::default(),
            stop: AtomicBool::new(false),
        })
    }

    fn target_index(&self, name: &str) -> Option<usize> {
        self.targets.iter().position(|(t, _)| t.name == name)
    }

    /// Run one case and record everything about it. Returns whether it passed.
    fn step(&self, case: &Case, ti: usize, dir: &Path, reduce_budget: usize) -> bool {
        let (_, info) = &self.targets[ti];
        let o = run::run(self.tools, info, case, dir, Some(&self.cov));
        let s = &self.stats;
        s.execs.fetch_add(1, Ordering::Relaxed);
        {
            let mut t = self.tally.lock().unwrap();
            let t = &mut t[ti];
            t.execs += 1;
            t.checks += o.passed;
            match &o.kind {
                None => t.passed += 1,
                Some(k) if k.is_finding() => t.failing += 1,
                Some(_) => t.rejected += 1,
            }
        }
        // Rejected programs are only worth keeping for code that nothing else has reached: error
        // paths in ABI code still count, but such inputs make poor parents.
        let rejected = o.kind.as_ref().is_some_and(|k| !k.is_finding());
        if let Some(tr) = &o.trace {
            let nov = self.cov.absorb(ti, tr);
            // Large programs are bad parents too, and `sweep` generates them anyway.
            if case.funcs.len() <= MAX_FUNCS && (nov.global > 0 || (nov.local > 0 && !rejected)) {
                self.corpus.write().unwrap().push(Entry {
                    case: case.clone(),
                    target: ti,
                    global: nov.global > 0,
                });
            }
        }
        // One bad function can hide the others in a large program, so look at them separately.
        if let Some(k) = &o.kind
            && case.funcs.len() > MAX_FUNCS
            && known::explain(self.targets[ti].0, case, k).is_none()
        {
            let (a, b) = case.funcs.split_at(case.funcs.len() / 2);
            let half = |f: &[Func]| Case { funcs: f.to_vec(), ..case.clone() };
            // Not short-circuiting. If both halves pass, the failure needs all of the program.
            if !self.step(&half(a), ti, dir, reduce_budget)
                | !self.step(&half(b), ti, dir, reduce_budget)
            {
                return false;
            }
        }
        let passed = o.kind.is_none();
        match o.kind {
            None => {
                s.passed.fetch_add(1, Ordering::Relaxed);
                s.checks.fetch_add(o.passed, Ordering::Relaxed);
                for k in known::predicted(self.targets[ti].0, case) {
                    self.known.lock().unwrap().entry(k.id).or_default().passed += 1;
                }
            }
            Some(k) if !k.is_finding() => {
                s.rejected.fetch_add(1, Ordering::Relaxed);
                let mut r = self.rejects.lock().unwrap();
                let e = r.entry(format!("{}: {}", case.target, k.class())).or_default();
                e.0 += 1;
                if e.0 == 1 {
                    e.1 = serde_json::to_string(case).unwrap();
                }
            }
            Some(k) => {
                s.failing.fetch_add(1, Ordering::Relaxed);
                self.finding(case, ti, k, dir, reduce_budget);
            }
        }
        passed
    }

    fn finding(&self, case: &Case, ti: usize, kind: Kind, dir: &Path, budget: usize) {
        let (t, info) = &self.targets[ti];
        let shrink = |case: &Case, kind: &Kind| {
            let n = &self.stats.reducing;
            let (case, kind) = reduce::reduce(self.tools, info, case, kind, dir, budget, n);
            let controls = run::controls(self.tools, info, &case, dir);
            let llvm = run::signatures(self.tools, info, &case, dir);
            let llvm = llvm.lines().map(str::to_string).collect();
            Finding { class: kind.class(), case, kind, controls, llvm, count: 1 }
        };
        if let Some(k) = known::explain(t, case, &kind) {
            // No need to reduce it: that is what `known-witnesses.jsonl` is for.
            let mut m = self.known.lock().unwrap();
            let e = m.entry(k.id).or_default();
            e.failed += 1;
            e.targets.insert(t.name);
            return;
        }
        // Group by which direction failed for which shape of argument. This is deliberately coarse;
        // the precise key is computed after reduction.
        let coarse = match kind.fails().first() {
            Some(f) => format!("{} {} {}", case.target, f.dir, erase(&f.shape)),
            None => format!("{} {}", case.target, kind.class()),
        };
        {
            let mut seen = self.seen.lock().unwrap();
            let n = seen.entry(coarse).or_default();
            *n += 1;
            // A second and third look, in case different bugs share a coarse key.
            if *n > 3 {
                return;
            }
        }
        let f = shrink(case, &kind);
        if let Some(k) = known::explain(t, &f.case, &f.kind) {
            let mut m = self.known.lock().unwrap();
            let e = m.entry(k.id).or_default();
            e.failed += 1;
            e.targets.insert(t.name);
            return;
        }
        let mut m = self.findings.lock().unwrap();
        m.entry(f.key()).and_modify(|f| f.count += 1).or_insert(f);
    }

    fn worker(&self, id: usize, mut r: Rng, seeds: &[Case], next: &AtomicUsize, budget: usize) {
        let dir = self.tools.root.join("work").join(id.to_string());
        std::fs::create_dir_all(&dir).expect("create work directory");
        // First replay the corpus. Every worker helps, then they all move on to fuzzing.
        while let Some(c) = seeds.get(next.fetch_add(1, Ordering::Relaxed)) {
            if self.stop.load(Ordering::Relaxed) {
                return;
            }
            if let Some(ti) = self.target_index(&c.target) {
                self.step(c, ti, &dir, budget);
            }
        }
        while !self.stop.load(Ordering::Relaxed) {
            let (case, ti) = self.next_case(&mut r);
            self.step(&case, ti, &dir, budget);
        }
    }

    fn next_case(&self, r: &mut Rng) -> (Case, usize) {
        let corpus = self.corpus.read().unwrap();
        let ti = r.below(self.targets.len());
        if corpus.is_empty() || r.chance(1, 5) {
            let (t, info) = &self.targets[ti];
            return (Self::steer(Case::random(t, info, r), t, info, r), ti);
        }
        // Inputs that reached code no other input had are the most promising parents.
        let pick = |r: &mut Rng| {
            let mut e = &corpus[r.below(corpus.len())];
            for _ in 0..3 {
                if e.global {
                    break;
                }
                e = &corpus[r.below(corpus.len())];
            }
            (e.case.clone(), e.target)
        };
        let (parent, pt) = pick(r);
        let (donor, _) = pick(r);
        // Mostly stay on the parent's target; otherwise transplant the idea to another one.
        let ti = if r.chance(2, 3) { pt } else { ti };
        let (t, info) = &self.targets[ti];
        (Self::steer(parent.mutate(&donor, t, info, r), t, info, r), ti)
    }

    /// What every campaign starts with: the systematic part of [`sweep`], and every Rust-only
    /// construct. Those need a particular target or a precise shape, so chance would take a long time
    /// to try them all.
    pub fn starters(&self, r: &mut Rng) -> Vec<Case> {
        let mut v: Vec<Case> =
            self.targets.iter().flat_map(|(t, info)| sweep::programs(t, info)).collect();
        let mut add =
            |kind, t: &Target, info: &Info, tys: Option<Vec<Ty>>, j: usize, r: &mut Rng| {
                let mut c = Case::random(t, info, r);
                let mut x = Extra::of(kind, info, r);
                x.tys = tys.unwrap_or(x.tys);
                c.extras = vec![x];
                c.funcs.clear();
                // At both optimisation levels, because most attributes are only emitted when optimising,
                // and then also with each of the flags.
                c.rust_opt = [0, 2][j % 2];
                c.flag = [None, None, None, Some(1), None, Some(0), None, Some(2), None, Some(3)]
                    [j % 10]
                    .map(|i: usize| FLAGS[i].to_string());
                c.legalize(t, info);
                v.push(c);
            };
        for (i, &kind) in extra::ALL.iter().enumerate() {
            let on: Vec<_> = self.targets.iter().filter(|(t, _)| kind.supported(t)).collect();
            // What the solo programs do depends on the target more than on the types.
            let n = if kind.solo().is_some() { on.len() } else { on.len().min(6) };
            for j in 0..n.max(if n == 0 { 0 } else { 10 }) {
                let (t, info) = on[(i * 7 + j * on.len() / n) % on.len()];
                add(kind, t, info, None, j, r);
            }
        }
        for (t, info) in &self.targets {
            for (j, tys) in sweep::rust_abi_types(&info.palette).into_iter().enumerate() {
                add(X::Rust, t, info, Some(tys), j, r);
            }
            // These return their last argument. If it is the only one, it can arrive in the register
            // that the result is returned in, and then the result is right by accident.
            for kind in [X::Cold, X::PreserveNone, X::Tail] {
                for tys in sweep::second_argument() {
                    for j in 0..if kind.supported(t) { 2 } else { 0 } {
                        add(kind, t, info, Some(tys.clone()), j, r);
                    }
                }
            }
        }
        // Everything that is known to fail, to find out whether it still does, and because the code
        // involved would otherwise be avoided.
        // First its witness, on every target that the entry applies to, and then some at random.
        let witnesses = load_witnesses(self.tools).unwrap_or_default();
        for w in &witnesses {
            let Some(k) = KNOWN.iter().find(|k| k.id == w.id) else { continue };
            for (t, info) in &self.targets {
                let mut c = Case { target: t.name.into(), ..w.case.clone() };
                c.legalize(t, info);
                if c.funcs.iter().any(|f| (k.func)(t, f))
                    || c.extras.iter().any(|e| (k.extra)(t, e.kind))
                {
                    v.push(c);
                }
            }
        }
        for k in KNOWN {
            let mut left = 8;
            let first = r.below(self.targets.len());
            for i in 0..self.targets.len() {
                let (t, info) = &self.targets[(first + i) % self.targets.len()];
                let tries = (0..400).map(|_| Func::legal(t, info, r));
                let hits: Vec<_> = tries.filter(|f| (k.func)(t, f)).take(2.min(left)).collect();
                left -= hits.len();
                for f in hits {
                    let mut c = Case::random(t, info, r);
                    c.extras.clear();
                    c.funcs = vec![f];
                    c.legalize(t, info);
                    v.push(c);
                }
            }
        }
        v
    }

    /// Mostly keep away from signatures that are known to fail, since they mask everything else in
    /// the same program.
    fn steer(mut case: Case, t: &Target, info: &Info, r: &mut Rng) -> Case {
        if r.chance(1, 12) {
            return case;
        }
        for f in &mut case.funcs {
            for _ in 0..20 {
                if !known::func(t, f) {
                    break;
                }
                *f = Func::legal(t, info, r);
            }
        }
        case.extras.retain(|x| !known::extra(t, x.kind));
        case
    }

    pub fn status(&self, start: Instant) -> String {
        let s = &self.stats;
        let g = |a: &AtomicUsize| a.load(Ordering::Relaxed);
        format!(
            "{:5}s {:7} execs +{} reducing ({:.0}/s)  {} pass  {} rejected  {} failing \
             ({} distinct)  corpus {}  cov {}/{}",
            start.elapsed().as_secs(),
            g(&s.execs),
            g(&s.reducing),
            (g(&s.execs) + g(&s.reducing)) as f64 / start.elapsed().as_secs_f64().max(0.001),
            g(&s.passed),
            g(&s.rejected),
            g(&s.failing),
            self.findings.lock().unwrap().len(),
            self.corpus.read().unwrap().len(),
            self.cov.covered(),
            self.cov.map.watch.len(),
        )
    }

    /// Replay `seeds`, then fuzz until the deadline (or stop right after the replay if there is
    /// none).
    pub fn go(&self, seeds: &[Case], seconds: u64, jobs: usize, seed: u64, budget: usize) {
        let start = Instant::now();
        println!("replaying {} programs", seeds.len());
        let replay_done = AtomicBool::new(false);
        let next = AtomicUsize::new(0);
        let live = AtomicUsize::new(jobs);
        std::thread::scope(|s| {
            for id in 0..jobs {
                let (next, live) = (&next, &live);
                let r = Rng::new(seed ^ (id as u64 + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15));
                s.spawn(move || {
                    struct Leave<'a>(&'a AtomicUsize);
                    impl Drop for Leave<'_> {
                        fn drop(&mut self) {
                            self.0.fetch_sub(1, Ordering::Relaxed);
                        }
                    }
                    let _leave = Leave(live);
                    self.worker(id, r, seeds, next, budget)
                });
            }
            let mut last = Instant::now();
            while live.load(Ordering::Relaxed) > 0 {
                std::thread::sleep(Duration::from_millis(100));
                let replayed = next.load(Ordering::Relaxed) >= seeds.len();
                if replayed && !replay_done.swap(true, Ordering::Relaxed) {
                    println!("{}  (replay done)", self.status(start));
                }
                if replayed && start.elapsed().as_secs() >= seconds {
                    self.stop.store(true, Ordering::Relaxed);
                }
                if last.elapsed().as_secs() >= 10 {
                    last = Instant::now();
                    println!("{}", self.status(start));
                }
            }
        });
        println!("{}", self.status(start));
    }

    pub fn save(&self, corpus: &Path, findings: &Path) -> Result<(), String> {
        let io = |e: std::io::Error| e.to_string();
        let tmp = corpus.with_extension("tmp");
        let mut f = std::fs::File::create(&tmp).map_err(io)?;
        for e in self.corpus.read().unwrap().iter() {
            writeln!(f, "{}", serde_json::to_string(&e.case).unwrap()).map_err(io)?;
        }
        std::fs::rename(&tmp, corpus).map_err(io)?;
        std::fs::create_dir_all(findings).map_err(io)?;
        // Results of earlier runs would be mistaken for current ones. Only ever delete files that
        // this function wrote.
        for e in std::fs::read_dir(findings).map_err(io)?.flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "json" || x == "rs" || x == "c") {
                std::fs::remove_file(&p).map_err(io)?;
            }
        }
        for f in self.findings.lock().unwrap().values() {
            let name = format!("{}-{:016x}", f.case.target, f.case.hash());
            let t = Target::get(&f.case.target).unwrap();
            let info = &self.targets[self.target_index(t.name).unwrap()].1;
            let stem = findings.join(name);
            let p = emit::emit(&f.case, t, info, emit::Mode::Cross);
            std::fs::write(stem.with_extension("json"), serde_json::to_string_pretty(f).unwrap())
                .and_then(|()| std::fs::write(stem.with_extension("rs"), p.rust))
                .and_then(|()| std::fs::write(stem.with_extension("c"), p.c))
                .map_err(io)?;
        }
        self.cov.write_profile(
            &self.tools.root.join("template.profraw"),
            &self.tools.root.join("total.proftext"),
        )
    }

    pub fn tallies(&self) -> Vec<(&'static Target, Tally)> {
        let t = self.tally.lock().unwrap();
        self.targets.iter().zip(t.iter()).map(|((t, _), y)| (*t, *y)).collect()
    }

    pub fn findings(&self) -> Vec<Finding> {
        self.findings.lock().unwrap().values().cloned().collect()
    }

    pub fn known(&self) -> Vec<(&'static known::Known, KnownTally)> {
        let m = self.known.lock().unwrap();
        KNOWN.iter().map(|k| (k, m.get(k.id).cloned().unwrap_or_default())).collect()
    }

    pub fn is_legal(&self, case: &Case) -> bool {
        self.targets.iter().any(|(t, info)| t.name == case.target && case.legal(t, info))
    }

    pub fn rejects(&self) -> Vec<(usize, String, String)> {
        let r = self.rejects.lock().unwrap();
        let mut v: Vec<_> = r.iter().map(|(k, (n, c))| (*n, k.clone(), c.clone())).collect();
        v.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        v
    }
}

/// Reduce a shape to its skeleton: digits removed, scalars merged into int/float classes.
fn erase(s: &str) -> String {
    let mut out = String::new();
    for w in s.split_inclusive(|c: char| !c.is_ascii_alphanumeric()) {
        let (word, sep) = match w.char_indices().last() {
            Some((i, c)) if !c.is_ascii_alphanumeric() => (&w[..i], &w[i..]),
            _ => (w, ""),
        };
        out += match word {
            "i8" | "u8" | "i16" | "u16" | "i32" | "u32" | "bool" | "nonzero" => "small",
            "i64" | "u64" | "ptr" | "optref" | "optfn" => "word",
            w => w,
        };
        out += sep;
    }
    out
}
