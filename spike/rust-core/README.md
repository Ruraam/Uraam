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
| `aarch64-linux-android` | built and executed (Bionic) | NDK r28c sysroot + `rust-lld` (`differential/bionic-build.sh`); dynamic run under qemu with a Bionic root, plus a native static variant |

## Bionic proof

Method: local NDK cross-build, **not** CI and **not** a Termux on-device build.
No device was accessed. The NDK's x86_64 clang cannot run on this aarch64
host, so the link uses the NDK sysroot (Bionic stubs, crt objects, libunwind)
with the host's `rust-lld`; `differential/bionic-build.sh` reproduces the
dynamic build. No crate or Cargo setting was added.

| Artifact (llvm-strip-19 for stripped copies) | Unstripped | Stripped |
|---|---:|---:|
| Dynamic Bionic, interpreter `/system/bin/linker64` | 4 847 784 B | **513 792 B** |
| Static Bionic (execution variant, not a shipping shape) | 7 338 696 B | **745 136 B** |

Execution:
- **Dynamic Bionic**: `linker64` and `/system/lib64` extracted from the
  Android 24 arm64 default emulator image, run with
  `qemu-aarch64 -L <bionic-root>` and `LD_PRELOAD` unset. The 31 profiles give
  the same output as Python and glibc, and both differential harnesses pass
  with `URAAM_CORE_BIN` pointing at it. qemu translates syscalls; Bionic
  itself runs as guest code. The linker warning
  `unsupported flags DT_FLAGS_1=0x8000001` is benign.
- **Static Bionic**: linked against the NDK `libc.a` and `crtbegin_static.o`
  (`-C target-feature=+crt-static`, empty `libdl.a`/`libm.a`/`liblog.a` stubs)
  and run natively in this proot, i.e. on the Android kernel. Same output and
  same differential results. This is a proof harness, not a packaging
  recommendation: Termux ships dynamically linked binaries.
- **Not done**: a run on a real Termux installation or device. That remains
  the honest limit.

Reproduction sketch for the dynamic run:

```bash
# API 24 arm64 default image (306 MB); system.img is plain ext4
curl -LO https://dl.google.com/android/repository/sys-img/android/arm64-v8a-24_r09.zip
# after extracting system.img:
debugfs -R "dump /bin/linker64 ROOT/system/bin/linker64" system.img
debugfs -R "rdump /lib64 ROOT/system" system.img
env -u LD_PRELOAD qemu-aarch64 -L ROOT ./uraam-core validate-profiles --root .
```

Timing (median of 31 runs, same method as the spike; repeated sessions):
static Bionic 43.2-53.0 ms, glibc Rust 25.4-36.2 ms, Python 54.7-72.4 ms.
Dynamic Bionic under qemu measures 294.5 ms and is **not** representative of
Termux. The machine is noisy, so ranges are reported rather than one number.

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
- Bionic execution is proven through an emulator system image under qemu
  (dynamic) and a static variant run natively; neither is a Termux install.
  The static Bionic timing is indicative, not a Termux benchmark.
