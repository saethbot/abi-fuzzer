#!/bin/bash
# dev helper: t1.sh <target> <type-json>: run a one-parameter/one-return function and show errors
R=$(cd "$(dirname "$0")/../../../.." && pwd)
cd $R/build/abi-fuzz; d=work/t1-$1-$BASHPID; mkdir -p $d
[ -f targets/$1/info.json ] || echo '{"palette":{"scalars":["I8","I32"],"complex":[],"vectors":[],"va_scalars":[],"va_complex":[]},"f128":null}' > targets/$1/info.json
echo "{\"target\":\"$1\",\"rust_opt\":0,\"c_opt\":0,\"funcs\":[{\"conv\":\"${3:-C}\",\"params\":[$2],\"ret\":$2,\"seed\":1}]}" > $d/case.json
{ echo "=== $1 $2"; tool/release/abi-fuzz run $d/case.json --emit $d | head -${L:-8}; for f in rustc clang link; do [ -s $d/$f.err ] && { echo "-- $f"; grep -v '^$' $d/$f.err | head -6; }; done; } > $d/log 2>&1; cat $d/log
