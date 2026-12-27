#!/bin/bash
# dev helper: sig.sh <finding-prefix>...: IR signatures, in parallel
R=$(cd "$(dirname "$0")/../../../.." && pwd)
cd $R/build/abi-fuzz; i=0
for f in "$@"; do i=$((i+1)); j=$f; [ -f "$j" ] || j=$(ls findings/$f*.json | head -1); (d=work/sig-$BASHPID; mkdir -p $d; { echo "## $f"; tool/release/abi-fuzz run $j --emit $d | sed -n '/^LLVM sig/,$p' | grep -vE "^LLVM|^files"; } > $d/log; cat $d/log; rm -r $d) & done; wait
