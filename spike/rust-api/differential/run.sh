#!/usr/bin/env bash
# Rust API tests + Bash differential. No device, ADB, Shizuku or root.
set -euo pipefail

HERE="$(cd -P "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
CRATE="$(cd -P "$HERE/.." && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"

cargo test --locked --manifest-path "$CRATE/Cargo.toml"
cargo test --locked --features simulation --manifest-path "$CRATE/Cargo.toml"
cargo clippy --locked --manifest-path "$CRATE/Cargo.toml" --all-targets -- -D warnings
cargo clippy --locked --features simulation --manifest-path "$CRATE/Cargo.toml" --all-targets -- -D warnings
cargo build --release --locked --features simulation --manifest-path "$CRATE/Cargo.toml"
python3 "$HERE/api_diff.py"
