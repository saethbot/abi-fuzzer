#!/bin/bash
# Look at the coverage of rustc's ABI code from the last `abi-fuzz fuzz`.
#   scripts/coverage.sh                 table: regions, functions, lines and branches per file
#   scripts/coverage.sh sparc64.rs ...  source of the files that match, with execution counts
#   scripts/coverage.sh --html DIR      the same for all files, as web pages
set -euo pipefail

tool=$(cd "$(dirname "$0")/.." && pwd)
rust=$(cd "$tool/../../.." && pwd)
root=${ABIFUZZ_ROOT:-$rust/build/abi-fuzz}
bin=${ABIFUZZ_LLVM_BIN:-$root/llvm/bin}
die() { echo "coverage.sh: $*" >&2; exit 1; }
[ -f "$root/total.proftext" ] || die "no coverage in $root; run \`abi-fuzz fuzz\` first"
driver=$(ls "$root"/rust/x86_64-unknown-linux-gnu/stage1/lib/librustc_driver-*.so)

"$bin/llvm-profdata" merge -o "$root/total.profdata" "$root/total.proftext"
# What counts as ABI code is defined in one place.
mapfile -t scope < <(sed -n 's/^    "\(compiler\/.*\)",$/\1/p' "$tool/src/cov.rs")
mapfile -t files < <(cd "$rust" && find "${scope[@]}" -name '*.rs' ! -name tests.rs | sort)
cd "$rust"
case ${1-} in
    '') "$bin/llvm-cov" report "$driver" -instr-profile="$root/total.profdata" "${files[@]}" ;;
    --html)
        [ $# = 2 ] || die "usage: coverage.sh --html DIR"
        "$bin/llvm-cov" show "$driver" -instr-profile="$root/total.profdata" -format=html \
            -output-dir="$2" -show-instantiations=false -show-branches=count "${files[@]}"
        echo "open $2/index.html"
        ;;
    *)
        for want; do
            hits=$(printf '%s\n' "${files[@]}" | grep -F -- "$want") || die "no ABI code matches $want"
            # shellcheck disable=SC2086
            "$bin/llvm-cov" show "$driver" -instr-profile="$root/total.profdata" \
                -show-instantiations=false -show-regions $hits
        done
        ;;
esac
