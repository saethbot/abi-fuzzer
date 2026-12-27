#!/bin/bash
# dev helper: t2.sh <target> <rust_opt> <c_opt> <params-json> <ret-json> [conv]
R=$(cd "$(dirname "$0")/../../../.." && pwd)
cd $R/build/abi-fuzz; d=work/t2-$BASHPID; mkdir -p $d
echo "{\"target\":\"$1\",\"rust_opt\":$2,\"c_opt\":$3,\"funcs\":[{\"conv\":\"${6:-C}\",\"params\":$4,\"ret\":$5,\"seed\":5}]}" > $d/case.json
r=$(tool/release/abi-fuzz run $d/case.json --emit $d 2>&1); echo "$1 O$2/O$3 ${6:-C} $4 -> $5: $(echo "$r" | grep -oE '^pass.*|dir: "[A-Za-z]+"|C to C:.*|path: "[^"]*"|signal [0-9]+|error.*' | sort -u | tr '\n' ' ')"
