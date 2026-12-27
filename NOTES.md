# Working notes

Everything needed to continue. The goal: a coverage-guided fuzzer that uses coverage instrumentation
of rustc's ABI code to ensure that **all ABI logic is reached**, and that asserts that **rustc and
clang can pass types back and forth correctly**. Findings are to be reported, not fixed in rustc.

## State

Last campaign (`dev/last-campaign.txt`; seed 8, 60 jobs, 100 s): 8105 programs, 6310 pass, 1560 fail
(nearly all of them on purpose, as samples of known disagreements), 10 new findings; 5562 of 5727
regions covered (97.1%), plus 92 that only panic, which leaves 73 to cover or explain. 72 entries in
`src/known.rs`; 70 have a witness, and those were last checked, successfully, before the most recent
changes to `irsig.rs` and `known.rs`.

`dev/fz.sh 1 8` runs only the sweep and prints a summary. `dev/kinds.sh KIND...` tries the given
`extra.rs` constructs on all targets, including ones where they are not supported and therefore fail.

## Open items

1. Witnesses are missing for `empty-struct-over-aligned`, `powerpc-small-struct-return` and
   `nvptx-overaligned-kernel`, so `abi-fuzz known` currently fails. Signatures that show them:
   powerpc64le `fn(i32, struct{} align 16, i32)`, powerpc-netbsd `fn() -> struct{i32}`, nvptx64
   kernel with a `struct align 32`.
2. The 10 new findings of the last campaign:
   - **i586/i686 thiscall, `fn(struct{i32})`, clang at -O1 and up:** clang itself crashes on the
     calling side, in `TargetLowering::LowerCallTo`. Any small struct does it; stdcall and fastcall
     are fine. Needs an entry in `known.rs` (side `Llvm`, `Symptom::Crash`).
   - **thumbv7a-vexos, struct with a vector after `i32`/`i64` fields:** false alarm. `irsig.rs`
     aligns vectors to 16 bytes when computing the size of a `byval`, but on Arm it is 8.
   - **msp430 and AIX, `fn() -> transparent union of bool`:** false alarm. `i1 zeroext` and
     `i8 zeroext` mean the same for 0 and 1. Already handled for parameters, not for return values.
   - **avr, `Deduce`:** a stale corpus entry. `load_corpus` should drop cases that are not legal.
3. A few programs are rejected with `E0308: mismatched types`: in the `Method` template in
   `extra.rs`, `self.0` finds the field of the smart pointer instead of that of the pointee.
4. Write `expected-uncovered.txt` (`file | source line | reason`), see below.
5. Rerun `cargo test --release`, `abi-fuzz known`, and a longer campaign with a random phase.
6. Once, clang ran for over 20 seconds on an arm64-apple-macosx program. Not reproduced.

`scripts/setup.sh`: the `binutils` step was tested from scratch. The commands of the `compiler` and
`llvm` steps are the ones the tools were built with, but the script itself has not been run from
scratch on a clean machine.

## Uncovered regions

Can still be reached:
- `callconv/mod.rs` 1049 (`layout_is_noundef`): a struct of at most 8 bytes, with `Memory`
  representation and padding inside, such as `{i8, i16, i8}`, passed with the Rust ABI.

Unreachable, with the reason (checked in the code unless marked with `?`):
- `rustc_abi/callconv.rs` 31: a sized type without data has size 0 and is ignored before that. 191:
  all callers handle unsized types first.
- `rustc_codegen_llvm/abi.rs` 112: only for LLVM before 23. 285: `store` is never called for ignored
  values; `make_return_place` and `store_fn_arg` handle them. 584 and `callconv/mod.rs` 482-490:
  `make_indirect_addrspace` has no callers. 808: `PassMode::Pair` is only made from `ScalarPair`.
  889-893: kernels cannot be called. 939-945: needs an `extern "C"` function with an `llvm.*` name,
  which `rustc_monomorphize/src/mono_checks/abi_check.rs` rejects.
- `rustc_codegen_ssa/mir/va_arg.rs` 419, 444: `is_indirect` is a constant `false`. 494: `f128` is
  `indirect`, so `is_single_fp_element` is not evaluated. 507, 639, 640, 677, 1137, 1168, 1215, 1230:
  no type of that kind implements `VaArgSafe` there (`Complex` only does on x86). 1294: only custom
  targets, and it panics right after.
- `callconv/mod.rs` 219: whether an argument is `inreg` follows from the arguments before it, which
  have been compared already. 224 `?`: extension follows from the primitive type and from being
  `bool`, which `LayoutData::eq_abi` compares first. 501: only called for ignored arguments.
  622-628: `is_sized_indirect` and `is_unsized_indirect` are only used by the GCC backend.
- `bpf.rs` 10, `nvptx64.rs` 104, 109, 134, `xtensa.rs` 23, 60: zero-sized types never get there unless
  `passes_zsts` returns true. `nvptx64.rs` 129, 130: the type is `()` or `!`, which are zero-sized.
- `loongarch.rs` 429: no built-in target has the `f` ABI. `sparc64.rs` 75: scalable vectors only exist
  on AArch64 and RISC-V. `abi_map.rs` 63: no built-in SPIR-V target.
- `x86.rs` 320: `free_regs == 0` returned earlier. 346: zero-sized types are ignored. `x86_win32.rs`
  52, 61: all targets that use it have `abi_return_struct_as_int`. `x86_64.rs` 154: `X87Up` only
  follows `X87`, and misaligned fields have been moved to memory.
- `rustc_ty_utils/abi.rs` 611, 618 `?`: neither code generation nor the interpreter asks for the ABI
  of an intrinsic. `count_ones` in a constant did not reach it.

When matching generic lines such as `return;` or `}`, the allowlist should also look at the line
before, or an entry would hide unrelated code.

## Findings worth reporting

`src/known.rs` has the full list with explanations. The most important ones for rustc:

- **`mixed-vector-aggregate`, a regression on stable:** structs of same-sized vectors with different
  element types, such as `{ float32x4_t, uint32x4_t }`, are not recognised as homogeneous vector
  aggregates. Values arrive wrong on aarch64-linux, aarch64-darwin, aarch64_be, armv7 hard-float,
  powerpc64le-linux and powerpc64-musl. `HomogeneousAggregate::merge` in
  `compiler/rustc_abi/src/callconv.rs` compares whole `Reg`s, including `hint_vector_elem`, a field
  that came with commit `6f428df8dfe` (2026-04-08) and is documented to be an optimisation hint.
- `mips64-missing-extension`, `riscv-loongarch-stack-extension`: narrow integers are not extended.
- `riscv-loongarch-float-pointer-pair`: `struct { float; void * }`.
- `x86-fastcall-i64`, `x86-fastcall-small-struct`: registers are counted differently.
- `softfloat-varargs`, `x86_64-softfloat-float-pair`: bare-metal soft-float targets.
- `empty-struct`, `empty-struct-over-aligned`, `x86_64-windows-empty-return` (an ICE).
- `aarch64_be-vector-return`, `s390x-transparent-vector`, `s390x-vector-union`, `wasm-vector-struct`.
- `powerpc-small-struct-return`: the BSDs and other 32-bit PowerPC ELF targets except Linux. Seen in
  the IR and in clang's source (`PPC32TargetCodeGenInfo::isStructReturnInRegABI`), not executed.
- ICEs: `nvptx-overaligned`, `xtensa-unsized`, `llvm-intrinsic-elementtype` (SIGSEGV).

What the entries say about GCC and MSVC is from memory unless they cite something; neither was run.
Entries marked `Deliberate` or `Unspecified` are not rustc bugs, and `Llvm` ones are not rustc's.

## Lessons

- After changing `scripts/instrument-wrapper.sh`, cargo does not rebuild anything by itself. Delete
  the affected crates and `rustc_driver` from `build/abi-fuzz/rust/*/stage1-rustc/*/release/build`.
- The IR oracle needs machine code as a reference: when it disagrees with the executed targets,
  compare assembly before believing it. 32-bit PowerPC `byval`, for example, is just a pointer.
- Crashing test programs used to leave gigabytes of core dumps; `disable_core_dumps` prevents that.
