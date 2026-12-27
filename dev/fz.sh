#!/bin/bash
# dev helper: fz.sh <seconds> <seed> [args]: fuzz and summarise
R=$(cd "$(dirname "$0")/../../../.." && pwd)
cd $R; s=$1; seed=$2; shift 2
# A copy, so that the tool can be rebuilt in the meantime.
cp build/abi-fuzz/tool/release/abi-fuzz build/abi-fuzz/campaign-tool
(nice -n 5 timeout $((s+400)) build/abi-fuzz/campaign-tool "$@" fuzz --seconds $s --jobs 60 --seed $seed) > build/abi-fuzz/logs/fuzz.log 2>&1; echo "exit $?"
grep "execs +" build/abi-fuzz/logs/fuzz.log | tail -1; sed -n '/most common rej/,/region coverage/p' build/abi-fuzz/logs/fuzz.log | cut -c1-${W:-210}; grep -E "%  total|^uncovered" build/abi-fuzz/logs/fuzz.log
