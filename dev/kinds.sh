#!/bin/bash
# dev helper: kinds.sh KIND...: run Rust-only constructs on every target, print failures
R=$(cd "$(dirname "$0")/../../../.." && pwd)
cd $R/build/abi-fuzz
one(){ k=$1; t=$2; d=work/k-$k-$t; mkdir -p $d; echo "{\"target\":\"$t\",\"rust_opt\":2,\"c_opt\":0,\"funcs\":[],\"extras\":[{\"kind\":\"$k\",\"tys\":[{\"S\":\"I32\"}],\"seed\":5}]}" > $d/case.json
r=$(timeout 100 tool/release/abi-fuzz run $d/case.json --emit $d 2>&1 | grep -v "^files are" | tr '\n' ' ' | cut -c1-330); case "$r" in pass*) echo "ok $k";; *) echo "$k $t: $r";; esac; }
export R; export -f one
for k in "$@"; do for t in $(ls targets); do echo $k $t; done; done | xargs -P 50 -L1 bash -c 'one $0 $1' | sort | uniq -c
