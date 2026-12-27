# abi-fuzz

A coverage-guided differential fuzzer for rustc's `extern "C"` (and other) calling conventions.

It generates function signatures, writes the same program in Rust and in C, compiles one half with
rustc and the other with clang, and checks that every scalar inside every argument and return value
survives the trip, in both directions. rustc is built with coverage instrumentation of the crates
that contain ABI code, which guides the fuzzer and shows which ABI code has *not* been tested.

**Status: work in progress.** See [NOTES.md](NOTES.md) for the state of things, the open items and
the findings so far.

## Setup

This needs an x86-64 Linux host, about 40 GB of disk space, cmake, ninja, a C++ compiler and
`qemu-user-static`. The repository has to be cloned into a rust-lang/rust checkout. It was developed
against commit `143bfab4aedf6c025c0becfe9fb73f928b2c56f9` (1.103.0-nightly, 2026-12-26):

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

**Known disagreements** are listed in `src/known.rs`, with an explanation and whose side the problem
is on. They are recognised, counted, and mostly avoided by the random generator, so that they do not
hide other problems. `known-witnesses.jsonl` has a minimal test case for each. `abi-fuzz known`
requires every one of them to fail, which also proves that both oracles do catch mismatches.

**Coverage** is measured by region (`src/cov.rs`). The report ignores regions that can only panic,
and is supposed to fail if anything else is not reached, unless `expected-uncovered.txt` gives a
reason. (That file is still missing.) Small and generic functions are compiled into the crates that
use them, so those are instrumented as well; see `scripts/instrument-wrapper.sh`.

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
| `src/cov.rs` | Coverage |
| `dev/` | Helper scripts from development |
