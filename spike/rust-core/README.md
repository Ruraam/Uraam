# URAAM Rust-core spike

Isolated spike on `spike/rust-core`: a pure, offline policy core and profile
validator in Rust, measured against the Bash engine and the Python validator.
It is **not** a rewrite of the engine and **not** a release. Nothing outside
this directory is modified.

## Layout

| Path | Role |
|---|---|
| `src/package.rs` | `PackageId`, the profile and inventory grammars, typed errors |
| `src/risk.rs` | `RiskLevel` (4 labels + `Unknown`), `SafeRisk`, `BlockReason` |
| `src/protection.rs` | Safety whitelist and the six ERE patterns as explicit predicates |
| `src/catalogue.rs` | Runtime catalogue view, Python-compatible record walk, pinned revision |
| `src/policy.rs` | Preview classification, apply revalidation, `SelectablePackage` |
| `src/inventory.rs` | Fail-closed `pm list packages` parsing |
| `src/selection.rs` | Manual package-number selection rules |
| `src/profile_loader.rs` | Port of `load_packages_from_json` (jq semantics included) |
| `src/profile.rs` | Port of `scripts/validate-debloat-json.py` |
| `src/bin/uraam-core.rs` | Offline demonstration CLI |
| `differential/` | Bash/Python oracle harnesses and the timing benchmark |

## Fail-closed invariants carried by types

- `SelectablePackage` has private fields and no public constructor; only
  `classify` builds it, and only from a `SafeRisk`.
- `SafeRisk` has no `Unsafe`/`Unknown` variant and no infallible conversion
  from `RiskLevel` (a `compile_fail` doctest proves `.into()` does not compile).
- A missing catalogue is `None`; every lookup is then `Unknown`, which is
  blocked. Applying additionally requires a real `Catalogue`, which cannot be
  empty.
- `PackageId` distinguishes the strict profile grammar from the looser device
  inventory grammar.

## Commands

```bash
# from spike/rust-core
cargo test
cargo clippy --all-targets -- -D warnings

# Rust suite + both differential harnesses
bash differential/run.sh

# timing (31 profiles, median of 31 runs)
bash differential/bench.sh
```

## Targets

| Target | Feasibility in this environment | Notes |
|---|---|---|
| `aarch64-unknown-linux-gnu` | built (native) | Debian ARM64, glibc |
| `x86_64-unknown-linux-gnu` | built (cross) | `rust-std` added; `gcc-x86-64-linux-gnu` + `libc6-dev-amd64-cross`; linker `x86_64-linux-gnu-gcc` |
| `aarch64-linux-android` | `cargo check` only | `rust-std` installed, but no NDK/Bionic sysroot, so linking a binary is infeasible here; a Termux/NDK CI job is required |

## Dependencies

One direct dependency: `serde_json = "=1.0.157"` (JSON parsing; the standard
library has none). Transitive: `serde_core 1.0.230`, `itoa 1.0.19`,
`memchr 2.8.4`, `zmij 1.0.23`. No regex crate (the six patterns are explicit
predicates validated against Bash), no clap (the CLI is a few dozen lines of
std argument parsing), no anyhow/thiserror (small hand-written error enums).

## Known limits

- Rust's JSON parser is strict (RFC 8259): it rejects `NaN`/`Infinity`, which
  Python's `json` accepts. The differential harness reports this as the only
  verdict divergence, in favour of Rust.
- Invalid UTF-8 makes the Python validator crash; Rust reports a clean error.
  Both fail, but the messages differ.
- JSON-parser error text differs between Python and serde_json; verdicts,
  error counts and normalized categories match.
- `serde_json` maps are sorted while Python dicts keep insertion order. Only a
  catalogue naming the same package twice in different object positions could
  observe the difference; the bundled catalogue has no duplicate top-level
  keys.
- `Safe-TCL-AndroidTV.json` has an empty `apps` array: the Python validator
  accepts it, the engine's loader refuses it. The Rust loader ports the engine.
