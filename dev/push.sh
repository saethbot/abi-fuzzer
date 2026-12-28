#!/bin/bash
# dev helper: push.sh < message: check, commit and push. Stops at the first check that fails.
set -euo pipefail
R=$(cd "$(dirname "$0")/../../../.." && pwd); T=$R/src/tools/abi-fuzz; B=$R/build/abi-fuzz
G="git --git-dir=$B/publish.git --work-tree=$T"
msg=$(cat); cd "$T"
# With the rustfmt that `x.py fmt` has downloaded, if it has been used.
F=$R/build/host/rustfmt
[ ! -x "$F/bin/rustfmt" ] ||
    LD_LIBRARY_PATH=$F/lib "$F/bin/rustfmt" --edition 2024 --config-path "$R" src/main.rs
CARGO_TARGET_DIR=$B/tool cargo test --release 2>&1 | grep -E "^test result|^error|FAILED|panicked" || true
CARGO_TARGET_DIR=$B/tool cargo test --release > /dev/null 2>&1
CARGO_TARGET_DIR=$B/tool cargo build --release 2>&1 | tail -1
"$B/tool/release/abi-fuzz" reproduce > "$B/logs/reproduce.txt" & repro=$!
"$B/tool/release/abi-fuzz" known > "$B/logs/known.txt" || { sed -n '/disagreements reproduce/,$p' "$B/logs/known.txt"; exit 1; }
tail -1 "$B/logs/known.txt"
wait $repro || { cat "$B/logs/reproduce.txt"; exit 1; }
tail -1 "$B/logs/reproduce.txt"
for s in scripts/*.sh dev/*.sh; do bash -n "$s"; done
# Nothing about this machine or its user belongs into a public repository.
private="$(cd ~ && pwd)/|$(basename "$(dirname "$R")")"
if mail=$(git -C "$R" config user.email) && [ -n "$mail" ]; then private+="|$mail"; fi
if grep -rnE "$private" .; then echo "private paths or addresses"; exit 1; fi
$G add -A .
$G commit -q -F - <<<"$msg"
$G -c credential.helper= -c credential.helper='!gh auth git-credential' push origin main 2>&1 | tail -1
