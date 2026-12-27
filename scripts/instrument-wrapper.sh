#!/bin/sh
# RUSTC_WRAPPER used while building the fuzzer's compiler: add source-based coverage to the crates
# that contain ABI logic, and to nothing else. Instrumenting everything would make the compiler
# several times slower and bury the ABI counters in unrelated ones.
#
# `rustc_driver` contains no ABI code, but it is where librustc_driver.so gets linked, and rustc only
# pulls in the profiler runtime when the crate being linked is itself instrumented.
#
# The second line of crates contains no ABI code either, but small and generic functions are compiled
# into the crate that *uses* them, and their counters silently disappear unless that crate is
# instrumented too. For example, `FnAbi::eq_abi` only exists in `rustc_const_eval` and `rustc_passes`.
#
# Keep the first line in sync with `SCOPE` in `src/cov.rs`.
case "$CARGO_CRATE_NAME" in
    rustc_abi | rustc_target | rustc_ty_utils | rustc_codegen_ssa | rustc_codegen_llvm | rustc_driver | \
    rustc_ast_passes | rustc_const_eval | rustc_hir_analysis | rustc_hir_typeck | rustc_interface | \
    rustc_monomorphize | rustc_passes)
        exec "$@" -Cinstrument-coverage -Zcoverage-options=branch
        ;;
    *)
        exec "$@"
        ;;
esac
