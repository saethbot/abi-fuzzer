# Reproducers

Minimal examples for the entries in `src/known.rs` that affect tier 1 targets and that nobody seems to
have reported, as of 2026-12-28. They have nothing to do with the fuzzer's generated programs. `NOTES.md` has
the reports for the other entries.

The comment at the top of each file says what goes wrong, and with which options. `NAME.rs` and `NAME.c`
belong together. The program should return 0, but returns 1 or crashes:

```
rustc +nightly --edition=2024 --crate-type=lib -Cpanic=abort --emit=obj=r.o <rustc options> NAME.rs
clang <clang options> NAME.c r.o && ./a.out; echo $?
```

If there is only one file, it crashes the compiler that it is written for. "Stable" means that no unstable
feature is needed. `abi-fuzz reproduce [NAME]...` checks that all of them still behave as described, with an
emulator if necessary.

## Bugs in rustc

| Name | Target | Result | Stable |
|---|---|---|---|
| `x86-fastcall-i64-msvc` | i686-windows-msvc | wrong code | yes |
| `aarch64-windows-variadic-vector` | aarch64-windows | wrong code | yes |
| `enum-scalar-alignment` | i686-linux | rustc crashes | yes |
| `vectorcall-hva` | x86_64-windows-msvc | wrong code | no |
| `vectorcall-vector-overflow` | i686-linux | wrong code | no |
| `x86-inreg-f128` | i686-linux | wrong code | no |
| `transparent-union-alignment` | aarch64-linux | wrong code | no |
| `swift-lowering` | aarch64-darwin | wrong code | no |
| `x86-64-bit-vector-return` | i686-windows-msvc | wrong code | no |
| `win32-decoration-decay` | i686-windows-msvc | undefined symbol | no |

## Bugs in clang or LLVM

| Name | Target | Result | Stable |
|---|---|---|---|
| `x86-union-expansion` | i686-linux | wrong code | yes |
| `aarch64-darwin-variadic-vector-struct` | aarch64-darwin | wrong code | C only |
| `x86-thiscall-struct-crash` | i686-linux | clang crashes | C only |
| `aarch64-windows-variadic-half` | aarch64-windows | clang crashes | C only |
| `vectorcall-i128-vector` | x86_64-windows-msvc | clang crashes | C only |
| `vectorcall-long-double` | i686-linux | clang crashes | C only |
| `x86_64-union-f128-doubles` | x86_64-linux | wrong code | no |

## Differences without a clear culprit

| Name | Target | Result | Stable |
|---|---|---|---|
| `x86-thiscall-struct` | i686-windows-msvc | wrong code | yes |
| `x86-32-return-odd-fields` | i686-windows-msvc | wrong code | yes |
| `x86-msvc-explicit-alignment` | i686-windows-msvc | wrong code | yes |
| `x86-windows-variadic-vector` | i686-windows-msvc | wrong code | no |
| `vector-of-128-bit-elements` | x86_64-linux | wrong code | no |
| `x86_64-one-double-vector` | x86_64-linux | wrong code | no |
| `x86_64-win64-long-double` | x86_64-windows-gnu | wrong code | no |
| `vectorcall-x86_64-sysv` | x86_64-linux | wrong code | no |
| `x86-complex-f128` | i686-linux | wrong code | no |

Notes:

- `x86-thiscall-struct-crash` aborts at the same place as llvm/llvm-project#254126, which is about
  vectorcall. Stable Rust code runs into it as well with `-Copt-level=2`: on Windows, and on Linux with
  `-Crelocation-model=static`.
- `aarch64-darwin-variadic-vector-struct`: a call from stable Rust with `-Copt-level=2` has the same problem.
- `aarch64-windows-variadic-half`: rustc crashes on such a call, too, with `f16` and `-Copt-level=2`.
- `vectorcall-vector-overflow`: rust-lang/rust#164749 (open) is about vectors on i686 in general, but the
  fix (#166363) only covers Windows.
- `vectorcall-long-double`: `long double` was reported (llvm/llvm-project#227448) and fixed. `__float128`
  was not.
- `win32-decoration-decay`: rust-lang/rust#165299 is about wrong suffixes in general. The fix (#165881) does
  not cover types with this attribute. The standard library only uses it for `VaList`, and not on Windows.
- `swift-lowering`: the tracking issue, rust-lang/rust#156481, has the open question of whether this
  convention needs its own `classify_arg`. This example shows that it does.
- `transparent-union-alignment`: there is only the tracking issue of the feature, rust-lang/rust#60405.
- Only the compilers described in the main `README.md` have been tried, clang 23.1.8 and rustc
  1.103.0-nightly, and not the current state of LLVM. The examples for x86-64 Linux also fail with the official
  nightly of 2026-12-25.
