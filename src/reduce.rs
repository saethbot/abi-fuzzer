//! Shrinks a failing case while it keeps failing in the same way.

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::case::{Case, Func};
use crate::prepare::Info;
use crate::run::{self, Kind};
use crate::target::{Conv, Target};
use crate::tools::Tools;
use crate::ty::{Sc, Ty};

fn candidates(c: &Case) -> Vec<Case> {
    let mut out = vec![];
    let mut push = |f: &dyn Fn(&mut Case)| {
        let mut d = c.clone();
        f(&mut d);
        if d != *c && !(d.funcs.is_empty() && d.extras.is_empty()) {
            out.push(d);
        }
    };
    if c.funcs.len() > 3 {
        push(&|d| d.funcs.truncate(c.funcs.len() / 2));
        push(&|d| d.funcs = c.funcs[c.funcs.len() / 2..].to_vec());
    }
    for i in 0..c.funcs.len() {
        push(&|d| {
            d.funcs.remove(i);
        });
    }
    for i in 0..c.extras.len() {
        push(&|d| {
            d.extras.remove(i);
        });
        for j in 0..c.extras[i].tys.len() {
            push(&|d| {
                d.extras[i].tys.remove(j);
            });
            for s in c.extras[i].tys[j].simpler() {
                push(&|d| d.extras[i].tys[j] = s.clone());
            }
        }
    }
    push(&|d| d.rust_opt = 0);
    push(&|d| d.c_opt = 0);
    for (i, f) in c.funcs.iter().enumerate() {
        let edit = |push: &mut dyn FnMut(&dyn Fn(&mut Case)), g: &dyn Fn(&mut Func)| {
            push(&|d| g(&mut d.funcs[i]))
        };
        edit(&mut push, &|f| f.ret = None);
        edit(&mut push, &|f| f.va = None);
        edit(&mut push, &|f| f.va_fwd = false);
        edit(&mut push, &|f| f.via_ptr = false);
        edit(&mut push, &|f| f.conv = Conv::C);
        for j in 0..f.params.len() {
            edit(&mut push, &|f| {
                f.params.remove(j);
            });
        }
        for j in 0..f.params.len() {
            if f.params[j] != Ty::S(Sc::I32) {
                edit(&mut push, &|f| f.params[j] = Ty::S(Sc::I32));
            }
            for s in f.params[j].simpler() {
                edit(&mut push, &|f| f.params[j] = s.clone());
            }
        }
        if let Some(t) = &f.ret {
            for s in t.simpler() {
                edit(&mut push, &|f| f.ret = Some(s.clone()));
            }
        }
        if let Some(va) = &f.va {
            for j in 0..va.len() {
                edit(&mut push, &|f| {
                    f.va.as_mut().unwrap().remove(j);
                });
                for s in va[j].simpler().into_iter().filter(Ty::va_ok) {
                    edit(&mut push, &|f| f.va.as_mut().unwrap()[j] = s.clone());
                }
            }
        }
    }
    out
}

/// Greedy reduction with a budget of `budget` executions.
pub fn reduce(
    tools: &Tools,
    info: &Info,
    case: &Case,
    kind: &Kind,
    dir: &Path,
    mut budget: usize,
    execs: &AtomicUsize,
) -> (Case, Kind) {
    let t = Target::get(&case.target).unwrap();
    let (mut best, mut best_kind) = (case.clone(), kind.clone());
    'outer: loop {
        for c in candidates(&best) {
            if budget == 0 {
                break 'outer;
            }
            if !c.legal(t, info) {
                continue;
            }
            budget -= 1;
            execs.fetch_add(1, Ordering::Relaxed);
            if let Some(k) = run::run(tools, info, &c, dir, None).kind
                && k.class() == kind.class()
            {
                (best, best_kind) = (c, k);
                continue 'outer;
            }
        }
        break;
    }
    (best, best_kind)
}
