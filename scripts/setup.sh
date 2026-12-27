#!/bin/bash
# Build everything the fuzzer needs, in `build/abi-fuzz` of the surrounding rust-lang/rust checkout:
# rustc with coverage instrumentation, clang, lld, GNU ld, and the fuzzer itself.
# Usage: scripts/setup.sh [STEP]...    Without arguments: all steps, skipping what already exists.
# Environment: JOBS (default: all processors), ABIFUZZ_QEMU (directory with qemu-*-static).
set -euo pipefail

tool=$(cd "$(dirname "$0")/.." && pwd)
rust=$(cd "$tool/../../.." && pwd)
root=${ABIFUZZ_ROOT:-$rust/build/abi-fuzz}
jobs=${JOBS:-$(nproc)}
cd "$rust"
die() { echo "setup.sh: $*" >&2; exit 1; }
[ "$tool" = "$rust/src/tools/abi-fuzz" ] && [ -f x.py ] ||
    die "this repository has to be cloned to src/tools/abi-fuzz of a rust-lang/rust checkout"
[ "$(uname -sm)" = "Linux x86_64" ] || die "only x86-64 Linux hosts are supported"
mkdir -p "$root/logs"

# rustc, with coverage instrumentation of the crates that contain ABI code.
compiler() {
    [ -f library/backtrace/Cargo.toml ] ||
        die "missing sources; run: git submodule update --init --depth 1 library/backtrace"
    # The wrapper is not part of cargo's fingerprint. After changing it, delete the affected crates
    # and rustc_driver from rust/x86_64-unknown-linux-gnu/stage1-rustc/*/release/build first.
    RUSTC_WRAPPER="$tool/scripts/instrument-wrapper.sh" ./x.py build \
        --config "$tool/bootstrap.toml" --stage 1 compiler/rustc -j "$jobs"
}

# clang and lld, from the LLVM sources that belong to this rustc.
llvm() {
    [ -x "$root/llvm/bin/clang" ] && [ -x "$root/llvm/bin/lld" ] && return
    [ -f src/llvm-project/llvm/CMakeLists.txt ] ||
        die "no LLVM sources; run: git submodule update --init --depth 1 src/llvm-project"
    cmake -G Ninja -S src/llvm-project/llvm -B "$root/llvm" -DCMAKE_BUILD_TYPE=Release \
        -DLLVM_ENABLE_PROJECTS="clang;lld" \
        -DLLVM_TARGETS_TO_BUILD="AArch64;AMDGPU;ARM;AVR;BPF;Hexagon;LoongArch;MSP430;Mips;NVPTX;PowerPC;RISCV;Sparc;SystemZ;WebAssembly;X86" \
        -DLLVM_EXPERIMENTAL_TARGETS_TO_BUILD="M68k;CSKY;Xtensa" \
        -DLLVM_ENABLE_ASSERTIONS=OFF -DLLVM_INCLUDE_TESTS=OFF -DLLVM_INCLUDE_BENCHMARKS=OFF \
        -DLLVM_INCLUDE_EXAMPLES=OFF -DLLVM_INCLUDE_DOCS=OFF -DCLANG_ENABLE_STATIC_ANALYZER=OFF \
        -DCLANG_INCLUDE_TESTS=OFF -DLLVM_ENABLE_ZSTD=OFF -DLLVM_ENABLE_LIBXML2=OFF \
        -DLLVM_PARALLEL_LINK_JOBS=8
    ninja -C "$root/llvm" -j "$jobs" \
        clang lld llvm-objdump llvm-readobj llvm-profdata llvm-cov llvm-ar
}

# GNU ld, for the targets that lld cannot link: big-endian 32-bit PowerPC, SPARC and m68k, and ELFv1.
binutils() {
    [ -x "$root/binutils/ld/ld-new" ] && return
    local tmp name=binutils-2.45
    tmp=$(mktemp -d)
    curl -fsS -o "$tmp/$name.tar.xz" "https://ftp.gnu.org/gnu/binutils/$name.tar.xz"
    echo "c50c0e7f9cb188980e2cc97e4537626b1672441815587f1eab69d2a1bfbef5d2  $tmp/$name.tar.xz" |
        sha256sum -c -
    mkdir "$tmp/src" "$root/binutils"
    tar -C "$tmp/src" --strip-components=1 -xf "$tmp/$name.tar.xz"
    (
        cd "$root/binutils"
        "$tmp/src/configure" --target=powerpc64-linux-gnu \
            --enable-targets=sparc-linux-gnu,m68k-linux-gnu,powerpc-linux-gnu \
            --disable-gdb --disable-gdbserver --disable-sim --disable-gprofng --disable-gprof \
            --disable-gas --disable-nls --disable-werror --disable-shared
        make -j "$jobs" all-ld MAKEINFO=true
    ) > "$root/logs/binutils.log" 2>&1 || die "building GNU ld failed, see $root/logs/binutils.log"
    rm -r "$tmp"
}

# User-mode QEMU. Not built here: every distribution has a package (`qemu-user-static`).
qemu() {
    local dir=${ABIFUZZ_QEMU:-}
    [ -n "$dir" ] || { [ -x "$root/pkgs/qemu/usr/bin/qemu-aarch64-static" ] && return; }
    # Link to it from where the fuzzer looks, so that the variable is only needed once.
    [ -n "$dir" ] || dir=$(dirname "$(command -v qemu-aarch64-static || true)")
    [ -x "$dir/qemu-aarch64-static" ] ||
        die "no QEMU; install qemu-user-static, or point ABIFUZZ_QEMU to where its binaries are"
    mkdir -p "$root/pkgs/qemu/usr/bin"
    ln -sf "$dir"/qemu-*-static "$root/pkgs/qemu/usr/bin/"
}

# The fuzzer, its per-target runtimes, and which types each target supports.
tool() {
    (cd "$tool" && CARGO_TARGET_DIR="$root/tool" cargo build --release)
    # Start from the saved corpus.
    [ -e "$root/corpus.jsonl" ] || cp "$tool/corpus.jsonl" "$root/corpus.jsonl"
    "$root/tool/release/abi-fuzz" prepare --jobs "$jobs"
}

for t in cargo cmake ninja make c++ python3 curl; do
    command -v $t > /dev/null || die "$t is required"
done
[ $# -gt 0 ] || set -- qemu binutils llvm compiler tool
for step; do
    case $step in
        qemu | binutils | llvm | compiler | tool) echo "== $step"; "$step" ;;
        *) die "unknown step $step" ;;
    esac
done
