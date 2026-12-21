#!/bin/sh
# Everything this project claims, checked in one go. `./check.sh quick` leaves out the slow half.
set -eu
cd "$(dirname "$0")"
antt=toolchain/rattle/antt/target/release/antt
step() { printf '\n== %s\n' "$1"; }

step "The Rust: format, lints and tests"
cargo fmt --all --check
cargo clippy --release --locked --all-targets --all-features -- -D warnings
cargo test --release --locked

if [ ! -x "$antt" ]; then
    echo "AnTT isn't built, so no proof was checked. The README says how to build it." >&2
    exit 1
fi

step "The proofs, from nothing and with no cache"
"$antt" check --no-cache spec/src
# No gap, and nothing taken on trust.
"$antt" report spec/src/Lib.antt | python3 -c '
import json, sys
r = json.load(sys.stdin); t = r["trust"]
bad = [k for k in ("assumed", "on_trust", "on_trust_elsewhere") if t[k]]
if r["verdict"] != "accepted" or bad: sys.exit("not what the README says: %s, %s" % (r["verdict"], bad))
print("accepted, with no axiom and nothing on trust")'
python3 lab/recheck.py
[ "${1:-}" = quick ] && exit 0

step "The spec on real and damaged input, and the model against the Rust"
before=$(cat spec/src/Sui.antt spec/src/SuiTable.antt sui/src/table.rs | cksum)
cargo run --release --locked -p bcs-lab --bin spec
after=$(cat spec/src/Sui.antt spec/src/SuiTable.antt sui/src/table.rs | cksum)
[ "$before" = "$after" ] || { echo "a generated file was out of date" >&2; exit 1; }

step "Real and damaged transactions for 20 seconds, against the official decoders"
cargo run --release --locked -p bcs-lab -- 20

step "Does anything notice when the proofs or the code are broken?"
python3 lab/break_the_spec.py
python3 lab/break_the_code.py
printf '\nAll checks passed.\n'
