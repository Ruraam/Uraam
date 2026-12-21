#!/usr/bin/env bash
# Run the Rust test suite and both differential harnesses.
set -euo pipefail

HERE="$(cd -P "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
CRATE="$(cd -P "$HERE/.." && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"

cargo build --release --manifest-path "$CRATE/Cargo.toml"
cargo test --manifest-path "$CRATE/Cargo.toml"
bash "$HERE/policy_diff.sh"
python3 "$HERE/validator_diff.py"
