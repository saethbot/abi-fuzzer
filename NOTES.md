# Working notes

Everything needed to continue. The goal: a coverage-guided fuzzer that uses coverage instrumentation
of rustc's ABI code to ensure that **all ABI logic is reached**, and that asserts that **rustc and
clang can pass types back and forth correctly**. Findings are to be reported, not fixed in rustc.

## State

The last campaign that ran to its end passes (`dev/last-campaign.txt`; seed 111, 60 jobs, 260 s, exit
code 0):

- 20292 programs with 2.1 million value checks, no new findings, and none that fail to compile, except for
  34 that are too large for m68k's branches. 2548 programs fail in a way that `src/known.rs` explains,
  most of them on purpose, as samples.
- 5564 of 5727 regions of ABI code are covered (97.2%). Of the others, 92 can only panic, and
  `expected-uncovered.txt` gives a reason for the remaining 71.

All 100 entries of `src/known.rs` have a witness that still fails as described (`abi-fuzz known`).
Everything that the following runs found has been explained or fixed as well, except for the last one,
whose findings are lost:

| Run on 2026-12-27 | Programs | New findings |
|---|---|---|
| Campaign, 1200 s, seed 41 | 93478 | 7 |
| Campaign, 1500 s, seed 51 | 132618 | 7 |
| Campaign, 1500 s, seed 61 | 130025 | 3 |
| Campaign, 240 s, seed 71 | 19915 | 0 |
| Audit, 300 s, seed 9 | 44032 | 0 |
| Campaign, 2700 s, seed 81 | 263804 | 11 |
| Campaign, 60 s, seed 91 | 19887 | 0 |
| Campaign, 3600 s, seed 101 | 357913 | 4 |
| Campaign, 60 s, seed 111 | 20292 | 0 |
| Campaign, 3600 s, seed 121, stopped after 1253 s | 120874 | unknown |

The run with seed 121 was stopped on request, and a campaign saves its findings and its corpus only at the
end. What its log says: 114349 programs passed, 6124 failed, 36 were rejected (the reason was not saved),
and the coverage did not grow (1907 of 2051 counters). It had 63 distinct findings, 41 of them from the
replay. The other 22 can be signatures that clang cannot pass to itself, like all 44 in the run before, or
new disagreements. Another run with the same seed does not repeat them, because the choice of programs
also depends on the timing of the threads.

52 of the 68 targets are executed. These 16 are only compared by their LLVM signatures: arm64ec-windows,
amdgcn, armv7k-watchos, avr, bpf, csky-linux, i686-darwin, loongarch32-none, msp430, nvptx64,
powerpc-netbsd, powerpc64-aix, thumbv7a-vexos, thumbv8m-none, xtensa-none, and x86_64-linux-avx512
(which is executed if the host has AVX-512).

This was reproduced from scratch on 2026-12-27 by following the README: fresh clones, an empty cargo
cache, and none of the earlier builds. The coverage was the same to the region, all 82 disagreements
that were known then failed as described, and there were no new findings. With 64 processors, LLVM took 12
minutes, rustc 3 (at the same time), `setup.sh tool` 3, and the campaign 3. It was the same machine
and distribution (Arch Linux), so other systems are untested.

`dev/fz.sh 1 8` runs only the sweep (about 100 s with 60 jobs) and prints a summary; its arguments are
seconds and seed. `dev/kinds.sh KIND...` tries the given `extra.rs` constructs on all targets,
including ones where they are not supported and therefore fail.

## Open items

- A clean campaign means that *this* seed and duration found nothing. Every run of 20 minutes or more has
  turned up something so far, so run more of them:
  `abi-fuzz fuzz --seconds 3600 --seed N`.
- Up to 22 findings of the interrupted run with seed 121 have not been looked at (see above). To make up
  for it, start with a new campaign of an hour.
- A campaign that is interrupted loses its findings and its corpus. It should save them when it gets
  SIGINT or SIGTERM, or as it goes (`Fuzzer::go` and `Fuzzer::save` in `src/fuzz.rs`).
- No audit of all targets has been made since the one with seed 9. Entries in `known.rs` and rules in
  `irsig.rs` have changed since: `abi-fuzz audit --seconds 300 --seed 12`.
- Entries in `known.rs` match by signature, so they can hide other problems in the same function.
  `only(...)` restricts an entry to arguments of certain types; four entries use it. When that was
  added, two disagreements on mips64 came to light. `x86-regparm` and `powerpc-sparc-complex` are
  broad. Anything that the former hides should also show up on the i686 targets without regparm. Conversely, many entries match signatures that work (see the "passed"
  column). A wrong return value is no longer blamed on entries about arguments:
  `x86-fastcall-small-struct` had hidden `vectorcall-hva` on Linux that way.
- Nothing has been reported upstream yet. `reproducers/` has minimal examples for the 26 entries that affect
  tier 1 targets and that nobody seems to have reported. See "Upstream" below for the others.
- Once, clang ran for over 20 seconds on an arm64-apple-macosx program. Not reproduced.
- `irsig.rs` treats narrow integers as whole registers on big-endian targets other than MIPS, too, so
  the audit cannot tell on which side of a register a value is.

## Findings worth reporting

`src/known.rs` has the full list with explanations. The most important ones for rustc:

- **`mixed-vector-aggregate`, a regression on stable:** structs of same-sized vectors with different
  element types, such as `{ float32x4_t, uint32x4_t }`, are not recognised as homogeneous vector
  aggregates. Values arrive wrong on aarch64-linux, aarch64-darwin, aarch64-windows, aarch64_be, armv7
  hard-float, powerpc64le-linux and powerpc64-musl. `HomogeneousAggregate::merge` in
  `compiler/rustc_abi/src/callconv.rs` compares whole `Reg`s, including `hint_vector_elem`, a field
  that came with commit `6f428df8dfe` (2026-04-08) and is documented to be an optimisation hint.
  Reported as rust-lang/rust#167592; #167595 is an open pull request that fixes it.
- **`sparc64-hidden-pointer`:** `extern "C" fn(S) -> Big` on sparc64-linux, where `S` is aligned to 16
  bytes and `Big` is larger than 32 bytes, for example `#[repr(C, align(16))] struct S(u64, u64)` and
  `[u64; 5]` in a struct. All of `S` arrives wrong, in both directions. `compute_ret_abi` in
  `callconv/sparc64.rs` passes `&mut 0` as the argument position, so the register for the hidden
  return pointer is not counted.
- **`transparent-union-alignment`:** with `#[repr(C, align(16))] struct S(i32)`, the AAPCS ignores the
  explicit alignment, and rustc does so for `S`, but not for `#[repr(transparent)] union U { s: S }`.
  Such a union arrives wrong on aarch64-linux and on 32-bit Arm, if an odd number of registers is in
  use before it. `layout_of_union` in `compiler/rustc_abi/src/layout.rs` lacks the special case for
  `unadjusted_abi_align` that `univariant` has. Needs the unstable `transparent_unions`.
- **`avr-dropped-varargs`:** rustc silently leaves out all variadic arguments of a call on AVR, without
  optimisation. Both functions have to be in the same codegen unit, in this order:

  ```rust
  unsafe extern "C" {
      fn takes_fn(f: Option<extern "C" fn()>);
      fn variadic(p: Option<&'static u8>, ...);
  }
  pub unsafe fn first() { takes_fn(None) }
  pub unsafe fn second(x: i32) { variadic(None, x) }
  ```

  The second call becomes `call void (ptr, ...) @variadic(ptr null)`. There are two causes. The first is
  specific to targets with several address spaces: `scalar_lltypes` in rustc_codegen_llvm/src/type_of.rs
  caches LLVM types by Rust type, but `Primitive::to_ty` in rustc_middle/src/ty/layout.rs returns
  `*mut ()` for the tag of an `Option` of a pointer in any address space. The second is not: if a fixed
  argument has an unexpected type, `check_call` in rustc_codegen_llvm/src/builder.rs uses `iter::zip` with
  the parameter types, which stops at the end of the fixed ones. No other way to get there is known.
- `mips64-missing-extension`, `riscv-loongarch-stack-extension`: narrow integers are not extended.
- `riscv-loongarch-float-pointer-pair`: `struct { float; void * }`.
- `x86-fastcall-small-struct`, `x86-fastcall-i64-msvc`: which arguments use up `ecx` and `edx` depends
  on the target. rustc treats 64-bit integers like GCC and structs like MSVC, on all targets. GCC and
  clang do not agree about 64-bit integers (`x86-fastcall-i64`), so on GNU targets, rustc is right.
- `x86-regparm`: `-Zregparm=3`, which exists for the Linux kernel, passes structs, 64-bit integers and the
  hidden return pointer on the stack. With `-mregparm=3`, both GCC and clang use registers for them.
- `softfloat-varargs`, `x86_64-softfloat-float-pair`: bare-metal soft-float targets.
- `x86_64-windows-empty-return`: an ICE when calling a function that returns an empty struct. On x86-64
  Windows, GNU and MSVC, this includes `extern "C"`; on other x86-64 targets, it takes a Windows
  convention, such as `extern "win64"` or `extern "efiapi"`. `extern "sysv64"` works everywhere.
- `empty-struct` (including arguments on powerpc-netbsd), `empty-struct-over-aligned`.
- `aarch64_be-vector-return`, `s390x-transparent-vector`, `s390x-vector-in-union-or-array`, `wasm-vector-struct`.
- `avr-aggregates`: `callconv/avr.rs` says that it does the same as clang, but clang has changed.
  `amdgcn-aggregates`: a known gap, see the FIXME in `callconv/amdgpu.rs`.
- `powerpc-small-struct-return`: the BSDs and other 32-bit PowerPC ELF targets except Linux. Seen in
  the IR and in clang's source (`PPC32TargetCodeGenInfo::isStructReturnInRegABI`), not executed.
- `enum-scalar-alignment`: `#[repr(i64)] enum E { A(Z) }` with `#[repr(align(8))] struct Z;` on 32-bit x86
  fails an assertion about layouts, if rustc was built with debug assertions.
- ICEs: `nvptx-overaligned`, `xtensa-unsized`, `llvm-intrinsic-elementtype` (SIGSEGV).

For clang and LLVM:

- **`x86_64-union-f128-doubles`:** `union { __float128 q; double d[2]; }`, with the two doubles in a
  struct or as a `_Complex double`, belongs in `xmm0` and `xmm1`. GCC 16.2.1 and rustc do that, clang
  puts the first half in `rdi`. An assertion in `GetX86_64ByValArgumentPair` would catch it, but
  release builds have none.
- **`sparc64-slot-count`:** `void f(float, struct S)` on sparc64-linux, where `S` is aligned to 16 bytes,
  for example `struct { __int128 i; }`. Clang does not count the `float` as an argument slot (`Size / 64`
  in `SparcV9ABIInfo::classifyType`) and does not skip one to align `S`. With `void f(int, __int128,
  struct S)`, it skips one too many, because it does not count the one that LLVM skips for the `__int128`.
- `x86-interrupt-fpo`: interrupt handlers with debug information for `i686-pc-windows-msvc`. This needs a
  build of LLVM with `LLVM_UNREACHABLE_OPTIMIZE=OFF`, like rustc's, or with assertions.
- `vectorcall-i128-vector`: on x86-64 Windows, clang crashes on a call with `struct { v1ti v; }`.
- `hexagon-variadic-empty`: `va_arg` for empty structs, which are not passed.
- `x86_64-softfloat-register-count`: without SSE, LLVM passes floats in integer registers, but clang does
  not expect that, and is not even consistent with itself as a result. GCC passes them on the stack.
- `x86_64-avx-union`, `aarch64-darwin-variadic-vector-struct`, `mips-empty-struct-alignment`, and
  the others marked `Llvm`.
- **`preserve_most`, which is `extern "rust-cold"`.** On 32-bit x86, LLVM saves the registers of 64-bit
  mode. That corrupts the return value (`x86-32-preserve-most-return`), and crashes LLVM if it has to
  write unwind or debug information (`x86-32-preserve-most-unwind`). For the latter, this is enough
  with `clang --target=i686-linux-gnu -g1`: `void g(int);
  __attribute__((preserve_most)) int f(int a) { g(a); return a; }`.
  On RISC-V and LoongArch, at `-O0`, the register with the return value is restored to what it was
  before the call (`preserve-most-return`).
- **`vectorcall-tail-call`:** `clang -O2` crashes on x86-64 Linux with `struct S { long a[3]; };
  __attribute__((vectorcall)) int g(struct S); int f(struct S *s) { return g(*s); }`.
- Two miscompilations on M68k, not related to ABIs, at all optimisation levels. If a 16-bit integer is in
  an address register, the wrong register is extended: `move.l %d0, %a0; ext.l %d0`, and then `%a0` is
  used. And between a comparison and the branch that uses its flags, there can be a register copy, which
  on this architecture sets the flags. If values arrive wrong on m68k, the fuzzer therefore compares the
  LLVM signatures. If they are the same, it blames `m68k-miscompilation` instead of reporting a finding.

Unless it says otherwise, what the entries say about GCC and MSVC is from memory, and neither was run.

### Tier 1

These are the entries that matter for the eight targets with `tier: Some(1)` in `rustc_target` as of
2026-12-28: aarch64 and x86-64 Linux, aarch64 macOS, aarch64 and x86-64 Windows (MSVC), x86-64 Windows (GNU),
i686 Linux and i686 Windows (MSVC). To find them, every witness was run with its target replaced by each of
these, and compared with the campaigns' lists of targets. (On its own, the former is misleading: some
witnesses fail elsewhere for other reasons.) "Stable" means that rustc accepts a small example
with `RUSTC_BOOTSTRAP=-1`, which turns unstable features off.

Bugs in rustc that stable code can run into:

| Entry | Targets | Effect |
|---|---|---|
| `mixed-vector-aggregate` | aarch64: Linux, macOS, Windows | wrong values or a crash |
| `x86_64-windows-empty-return` | x86-64 Windows; Linux with `extern "win64"` or `"efiapi"` | ICE |
| `x86-fastcall-i64-msvc` | i686 Windows | wrong values |
| `x86-fastcall-small-struct` | i686 Linux | wrong values |
| `aarch64-windows-variadic-vector` | aarch64 Windows | wrong values |
| `empty-struct` (return values, a GNU C extension) | i686 Linux | crash |
| `enum-scalar-alignment` | i686 Linux | ICE, only if rustc has debug assertions |

Bugs in rustc that need an unstable feature:

- vectorcall on x86: `vectorcall-hva`, `vectorcall-vector-overflow`, `x86-inreg-f128`, and
  `win32-decoration-decay`, which needs an internal attribute as well.
- i686: `x86-regparm` (`-Zregparm`), `x86-64-bit-vector-return` (`repr(simd)`).
- aarch64: `transparent-union-alignment` (Linux), `swift-lowering` (macOS).

Bugs in clang or LLVM that stable code can run into:

- `x86-thiscall-struct-crash` (i686): with optimisation, rustc aborts, too. An example for MSVC is a call
  of `extern "thiscall" fn(S)` with `#[repr(C)] struct S(i32)`.
- `x86-union-expansion` (i686), `x86_64-avx-union` (x86-64 Linux with AVX),
  `aarch64-darwin-variadic-vector-struct` (macOS).

Those that need an unstable feature: `x86-32-preserve-most-return`, `x86-32-preserve-most-unwind`,
`x86-tailcc-aligned-stack`, `aarch64-tailcc-reload`, `x86-interrupt-fpo`, `aarch64-windows-variadic-half`,
`vectorcall-i128-vector`, `vectorcall-long-double`, `vectorcall-tail-call`, `x86_64-union-f128-doubles`.

Nobody is clearly wrong about `zero-size-member` (likely the most relevant one, since a member of type
`[T; 0]` is enough), `x86-fastcall-i64` (i686 Linux), `x86-thiscall-struct`, `x86-32-return-odd-fields`, `x86-msvc-explicit-alignment`,
`x86-windows-variadic-vector`, `vector-of-128-bit-elements`, `x86_64-one-double-vector`,
`x86_64-win64-long-double`, `vectorcall-x86_64-sysv` and `x86-complex-f128`.

### GCC on x86 Linux

`scripts/gcc.sh` tests rustc against GCC (16.2.1 when this was written). On x86-64, everything else that
differs is a type or convention without a specification (`vector-of-128-bit-elements`,
`zero-size-member`, `x86_64-one-double-vector`, `__bf16` with `ms_abi`). On 32-bit x86, rustc and clang agree with each other but not
with GCC about these, so they do not show up in campaigns:

- Structs that contain a 16-byte vector or a `__float128` are aligned to 16 bytes on the stack by GCC, and
  to 4 by clang and rustc. `X86_32ABIInfo::getTypeStackAlignInBytes` in clang says that this is on purpose.
- If a fastcall function returns a struct, GCC passes the hidden pointer in `ecx`, clang on the stack.
- The first argument of a thiscall function, if it is a 64-bit integer: GCC passes it on the stack, clang
  passes half of it in `ecx`.
- `union { v2i v; }`, with a vector of 8 bytes, is aligned to 4 bytes by GCC, although it aligns
  `struct { v2i v; }` to 8.

Entries marked `Deliberate` or `Unspecified` are not rustc bugs, and `Llvm` ones are not rustc's.

### Upstream

What several rounds of searches on 2026-12-27 and 2026-12-28 found, about 200 queries in total.

**Tier 1.** Of the 40 entries, 14 are reported or fixed:

| Entry | Issue or pull request |
|---|---|
| `mixed-vector-aggregate` | rust-lang/rust#167592 (open); #167595 fixes it (open) |
| `x86_64-windows-empty-return` | rust-lang/rust#164207 (open); #164912 is a duplicate |
| `x86-fastcall-small-struct` | rust-lang/rust#91167 (open), where GCC was suspected |
| `empty-struct` on i686 | rust-lang/rust#161117 (open) |
| `x86-regparm` | rust-lang/rust#145694 (open); #161027 fixes it (open) |
| `zero-size-member` | rust-lang/rust#58487 (open), a question left over from #56877 |
| `x86-fastcall-i64` | llvm/llvm-project#109987, closed as not planned: considered a bug in GCC |
| `x86-32-preserve-most-return` | llvm/llvm-project#122648 and #39759 (open) |
| `x86-32-preserve-most-unwind` | llvm/llvm-project#113401 (open), a comment has the same example |
| `x86-interrupt-fpo` | llvm/llvm-project#63958 (open), the same assertion, but with regcall |
| `vectorcall-tail-call` | llvm/llvm-project#254126 (open) |
| `x86_64-avx-union` | llvm/llvm-project#183723 (open); #221746 rewrites the classification (open, not tried) |
| `aarch64-tailcc-reload` | llvm/llvm-project#247777 (open); #250910 fixes it (open, not tried) |
| `x86-tailcc-aligned-stack` | fixed by llvm/llvm-project#235417 on 2026-10-27, judging by the code; not tried |

Nothing was found for the other 26. They are in `reproducers/`, whose `README.md` also mentions related reports.
Search again before reporting one: `zero-size-member` and `x86-fastcall-i64` only turned up late, in the
references of another issue and with different words.

**Others.** Entries that are not listed may still have been reported, since only a few phrases were tried:

| Entry | Issue or pull request |
|---|---|
| `preserve-most-return` | llvm/llvm-project#248319; #248816 fixes RISC-V. LoongArch was said to be unfixed |
| `avr-dropped-varargs` | not found |
| `m68k-miscompilation` (flags) | llvm/llvm-project#152816, meant to be fixed by #168485, but seen with LLVM 23.1.8; #213564 (open) |
| variadic functions on Hexagon | llvm/llvm-project#251324 (open); does not mention empty structs |
| `empty-struct` on sparc64 | llvm/llvm-project#217065 (open) is about how clang passes these |
| `sparc64-slot-count` | not found. The code came with llvm/llvm-project#155829 |

## Lessons

- After changing `scripts/instrument-wrapper.sh`, cargo does not rebuild anything by itself. Delete
  the affected crates and `rustc_driver` from `build/abi-fuzz/rust/*/stage1-rustc/*/release/build`.
- The IR oracle needs machine code as a reference: when it disagrees with the executed targets,
  compare assembly before believing it. 32-bit PowerPC `byval`, for example, is just a pointer.
- A construct whose programs never compile looks like one that never fails. Trait objects were not
  tested at all for a while because of that; now a campaign fails if programs are rejected.
- A program can pass by accident: with AVX, clang looked for a union in `ymm0` that rustc had put on
  the stack, and found it there because the caller had just copied it through that register. Whether
  this happened depended on the element type. `abi-fuzz audit` looks for such cases by comparing
  signatures on targets that are executed. To check that it works, disable the entry for this union:
  the audit has to report it.
- A crash that only rustc has, and clang does not with the same IR, can still be LLVM's fault: only rustc's
  LLVM traps in `llvm_unreachable`.
- "It fails at some optimisation levels only, so it is a miscompilation" does not work as a rule: the
  ones on m68k fail at all levels.
- For a while, `gpu-and-micro-aggregates` covered six targets with one explanation and blamed rustc for
  all of them. That was wrong for three: on nvptx64 there is no disagreement about aggregates, since
  the PTX is the same; clang has no ABI for Xtensa; and LLVM cannot pass large structs on BPF. An
  entry should say what each compiler does and why, with a reference to the code.
- `extern "rust-cold"` functions were tested with a single argument, which they return. On RISC-V, it
  arrives in the register for the return value, so a function that does not return anything passes. The
  systematic part now has an argument in front of it.
- The control group can pass by accident, too, as it did for `x86_64-softfloat-register-count`. "C to C
  works" does not mean that clang is right.
- Clang leaves two files in `/tmp` whenever it crashes, unless it gets `-fno-crash-diagnostics`.
- A tool that prints its findings at the end looks clean if it was interrupted. `audit` says how many
  programs it compared; look for that line.
- An entry in `known.rs` that lumps different causes together hides bugs. `arm-explicit-alignment`
  covered both a clang quirk on aarch64-softfloat and `transparent-union-alignment` on 32-bit Arm.
- The GitHub repository uses SHA-256, so a local one needs `git init --object-format=sha256`.
- Crashing test programs used to leave gigabytes of core dumps; `disable_core_dumps` prevents that.
- `gh search issues -- "several words"` searches for that exact phrase and finds next to nothing. Pass the words as
  separate arguments.
- A small example can work by accident, like a generated program, or fail for another reason than intended. For each
  pair in `reproducers/`, the LLVM signatures of both sides were compared as well.
- Writing small examples showed that three explanations in `known.rs` were wrong, although their witnesses failed as
  expected: `aarch64-tailcc-reload` had been attributed to the size of the arguments, `x86_64-avx-union`
  to arrays of vectors, and `x86-64-bit-vector-return` had rustc and clang the wrong way round.
