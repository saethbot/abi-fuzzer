#!/bin/bash
# dev helper: dis.sh <finding-prefix-or-json> [functions-regex]: rebuild and disassemble
R=$(cd "$(dirname "$0")/../../../.." && pwd)
cd $R/build/abi-fuzz; f=$1; [ -f "$f" ] || f=$(ls findings/$1*.json | head -1); d=work/dis-$BASHPID; mkdir -p $d
echo "##### $f"; tool/release/abi-fuzz run $f --emit $d | grep -v "^files" | tr -d '\n ' | cut -c1-300; echo
for o in r.o c.o; do [ -f $d/$o ] && llvm/bin/llvm-objdump -dr --no-show-raw-insn --no-leading-addr --mattr=${MA:-} $d/$o 2>/dev/null | awk -v re="${2:-callee|caller|x_}" '/^<\.L/{next} /^</{p=($0 ~ re)} /^[0-9a-f]* *</{p=($0 ~ re)} p' | grep -v '^$' | head -${N:-60}; done
