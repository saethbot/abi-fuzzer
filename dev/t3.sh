#!/bin/bash
# dev helper: t3.sh <case-json>: run a case and print verdict plus rustc/clang IR lines, calls included
R=$(cd "$(dirname "$0")/../../../.." && pwd)
cd $R/build/abi-fuzz; d=work/t3-$BASHPID; mkdir -p $d; echo "$1" > $d/case.json
echo "### $1"; tool/release/abi-fuzz run $d/case.json --emit $d 2>&1 | grep -E '^pass|C to C|path|Crash|signal|error' | sort -u | head -${N:-6} | tr '\n' ' '; echo
[ -f $d/r.ll ] || true; tool/release/abi-fuzz run $d/case.json --emit $d 2>&1 | grep -E "rustc:|clang:" | cut -c1-260
