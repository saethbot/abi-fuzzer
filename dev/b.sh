#!/bin/sh
# dev helper: build the tool
R=$(cd "$(dirname "$0")/../../../.." && pwd)
cd $R/src/tools/abi-fuzz && CARGO_TARGET_DIR=$R/build/abi-fuzz/tool cargo build --release 2>&1 | grep -E "^error" -A12 | head -60
