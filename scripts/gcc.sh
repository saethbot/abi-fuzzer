#!/bin/bash
# A third opinion: test rustc against GCC instead of clang, on x86-64 and 32-bit x86 Linux.
#   scripts/gcc.sh [SECONDS] [SEED]
#
# If a known disagreement passes here, GCC does the same as rustc, and clang is the one that differs.
# If it fails here as well, compare the assembly of GCC and clang to see whether they agree.
# GCC ignores the vectorcall attribute, so all failures that involve it are meaningless.
set -euo pipefail
cd "$(dirname "$0")/.."
main=$(cd ../../.. && pwd)/build/abi-fuzz
root=$main/gcc
mkdir -p "$root"
# Everything but `targets`, because what is known about a target depends on the C compiler.
for f in binutils llvm pkgs rust covmap.json template.profdata template.profraw; do
    [ -e "$main/$f" ] && ln -sfn "$main/$f" "$root/$f"
done
export ABIFUZZ_CLANG=$PWD/scripts/gcc-as-clang.sh
fuzz=("$main/tool/release/abi-fuzz" --root "$root" --target x86_64-linux --target i686-linux)
"${fuzz[@]}" prepare
# This fails because of the coverage, which is low with only two targets.
"${fuzz[@]}" fuzz --seconds "${1:-30}" --seed "${2:-0}" > "$root/log.txt" || true
sed -n '/^known disagreements (/,/^$/p' "$root/log.txt" | grep -v " 0 failed    0 passed" || true
sed -n '/new findings:$/,/^$/p' "$root/log.txt" | sed 's/rustc != clang/rustc != GCC/'
echo "the complete output is in $root/log.txt"
