# abi-fuzz

A coverage-guided differential fuzzer for rustc's `extern "C"` (and other) calling conventions.

It generates function signatures, writes the same program in Rust and in C, compiles one half with
rustc and the other with clang, and checks that every scalar inside every argument and return value
survives the trip, in both directions. rustc is built with coverage instrumentation of the crates
that contain ABI code, which guides the fuzzer and shows which ABI code has *not* been tested.

See [NOTES.md](NOTES.md) for the state of things, the findings so far, and what is left to do.

## Setup

This needs an x86-64 Linux host, about 15 GB of disk space including the sources, a recent cargo (from
rustup, for example), cmake, ninja, make, a C++ compiler, python3, curl, and `qemu-user-static`
(tested with 11.2; if it is not in the `PATH`, set `ABIFUZZ_QEMU` to the directory with the
`qemu-*-static` binaries when running the script). The repository has to be cloned into a
rust-lang/rust checkout. It was developed against commit `143bfab4aedf6c025c0becfe9fb73f928b2c56f9` (1.103.0-nightly, 2026-12-26):

    git clone https://github.com/rust-lang/rust && cd rust
    git checkout 143bfab4aedf6c025c0becfe9fb73f928b2c56f9
    git submodule update --init --depth 1 src/llvm-project library/backtrace
    git clone https://github.com/saethbot/abi-fuzzer src/tools/abi-fuzz
    src/tools/abi-fuzz/scripts/setup.sh

That builds an instrumented rustc, clang and lld from the matching LLVM sources, and GNU ld, all in
`build/abi-fuzz`. It does not touch a regular `build/` directory. Individual steps can be run by
name, for example `setup.sh compiler` after changing the compiler, followed by `setup.sh tool`.

## Use

    abifuzz=build/abi-fuzz/tool/release/abi-fuzz
    $abifuzz fuzz --seconds 600    # systematic sweep first, then random; exit code 1 on findings
    $abifuzz known                 # do all known disagreements still fail as described?
    $abifuzz reproduce             # do the minimal examples in reproducers/ still fail as described?
    $abifuzz report                # ABI code that the last run did not reach
    $abifuzz run FILE              # one test case or finding, with the LLVM signatures
    $abifuzz targets               # how each target is tested

`--seconds` counts from the start, but the sweep always runs to its end, which takes one to two
minutes with 60 jobs.

## How it works

**Two oracles.** Where a target can be run (natively, with user-mode QEMU, or in wasmi), the test
programs are linked and executed, and each checks how many values it was supposed to compare. The
other targets are only compared by their LLVM IR signatures (`src/irsig.rs`), which is weaker: it
does not notice bugs in the LLVM backends, and target-specific equivalences have to be spelled out.
`abi-fuzz targets` lists which is which.

**Controls.** Every failure is repeated from C to C and from Rust to Rust. That separates
disagreements between the compilers from bugs in clang or LLVM.

**Audit.** A wrong register can contain the right value by accident, so a program that passes does not
prove that the compilers agree. `abi-fuzz audit --seconds N` compares the signatures on the executed targets
as well, first of the systematic part and then of random programs, and lists the differences that no known
disagreement explains. Each comes with a program for `abi-fuzz run`. A difference is either a disagreement,
or something that LLVM's backend treats alike; the latter belongs into `normalize` in `irsig.rs`, with the
reason.

**Known disagreements** are listed in `src/known.rs`, with an explanation and whose side the problem
is on. They are recognised, counted, and mostly avoided by the random generator, so that they do not
hide other problems. `known-witnesses.jsonl` has a minimal test case for each. `abi-fuzz known`
requires every one of them to fail, which also proves that both oracles do catch mismatches.

**GCC.** If rustc and clang disagree, the question is who is right. `scripts/gcc.sh` tests rustc against GCC
instead of clang on x86-64 and 32-bit x86 Linux. It needs a GCC that can compile for both (`gcc -m32`; no
libraries are necessary).

**Coverage** of the ABI code decides which test cases are worth keeping and mutating, and shows what
has not been tested. See below.

**Constructs that C does not have** (closures, coroutines, trait objects, `extern "tail"`, unsized
arguments, ...) are in `src/extra.rs`. Those run from Rust to Rust, or are only compiled.

| File | Contents |
|---|---|
| `src/target.rs` | The targets, their flags, and how to run them |
| `src/ty.rs`, `src/case.rs` | Types, values, signatures; random generation and mutation |
| `src/sweep.rs` | The systematic part: every leaf type × shape × calling convention |
| `src/extra.rs` | Rust-only constructs |
| `src/emit.rs`, `rt/` | The Rust and C code, and its freestanding runtime |
| `src/run.rs`, `src/image.rs` | Compiling, linking, running, judging |
| `src/irsig.rs` | Comparison of LLVM signatures |
| `src/fuzz.rs`, `src/reduce.rs` | The fuzzing loop and the reducer |
| `src/known.rs` | Known disagreements |
| `reproducers/`, `src/repro.rs` | Minimal examples of unreported problems on tier 1 targets, and their check |
| `src/cov.rs`, `scripts/coverage.sh` | Coverage |
| `scripts/instrument-wrapper.sh`, `bootstrap.toml` | How the instrumented compiler is built |
| `dev/` | Helper scripts from development |

## Coverage

**Instrumentation.** `setup.sh compiler` builds rustc with `scripts/instrument-wrapper.sh` as
`RUSTC_WRAPPER`, which adds `-Cinstrument-coverage -Zcoverage-options=branch` to some crates:

- those that contain ABI code. `SCOPE` in `src/cov.rs` lists the exact files;
- those that use it, because small and generic functions are compiled into the crates that call them;
- `rustc_driver`, because the profiler runtime is only linked if that is instrumented.

Such a compiler writes a profile to `$LLVM_PROFILE_FILE` whenever it runs. `setup.sh tool` stops with
an error if it does not. It also looks up which counters belong to ABI code, and saves that in
`build/abi-fuzz/covmap.json`. So run `setup.sh compiler tool` after every change to rustc.

**While fuzzing,** there is a line every ten seconds. `cov 1904/2051` means that 1904 of the 2051
counters in ABI code have been hit. A test case that hits a new one, or hits one more often than any
before, is kept as a starting point for others.

**At the end,** and again with `abi-fuzz report`, there is a table of covered regions per file, and a list
of all regions that were not reached. A campaign only succeeds if that list is empty. It leaves out:

- regions that can only panic, since reaching those is a bug that is reported as such;
- what `expected-uncovered.txt` gives a reason for. Entries that no longer apply are reported.

**In detail,** `scripts/coverage.sh` shows the last campaign's coverage with `llvm-cov`:

    scripts/coverage.sh                  # table with regions, functions, lines and branches
    scripts/coverage.sh sparc64.rs       # source with execution counts
    scripts/coverage.sh --html DIR       # everything as web pages

The table can show slightly less than `abi-fuzz report`. Generic functions such as `compute_abi` exist once
per architecture, of which `llvm-cov` only counts the best covered one; `report` counts what any of
them reaches.

The raw data is in `build/abi-fuzz/total.proftext`. It covers one campaign, not all of them; the saved
corpus is replayed at the start of each.

**To measure other code,** add its path to `SCOPE`, and its crate to `instrument-wrapper.sh` if it is not
there yet. Cargo does not notice changes to the wrapper: delete the crate's directory and that of
`rustc_driver` in `build/abi-fuzz/rust/x86_64-unknown-linux-gnu/stage1-rustc/*/release/build`, and run
`setup.sh compiler tool`.
