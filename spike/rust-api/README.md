# URAAM Rust API spike (read-only JSON API)

Isolated spike on `spike/rust-transports`, branched from `spike/rust-api` at
`77c26c7`. It reuses the typed policy core (`../rust-core`) and exposes the
three read-only commands of `uraam-api.sh` over a **simulated** transport. It
is **not** a release, and the GUI is untouched.

## Read-only by construction

- No real transport: device answers come from a fixture-backed simulated
  transport. No ADB, Shizuku, root, socket or process.
- No `std::process::Command`, no `exec`/`spawn`/`fork`/`popen`/`system`, no
  write call. Checked by `sources_have_no_external_process_or_write_path` in
  `tests/contract.rs`, which scans every `src/**/*.rs`.
- Mutating or unknown commands (`apply`, `install`, `uninstall`, `restore`, …)
  are refused with the contract error and exit 2, never ignored.
- `#![forbid(unsafe_code)]` in the library and the binary.

## Layout

| Path | Role |
|---|---|
| `CONTRACT.md` | Frozen contract of `uraam-api.sh`, its ambiguities and the additive extension |
| `src/limits.rs` | Output ceilings and bounded capture semantics |
| `src/transport.rs` | `Transport` interface, backend identity, identity guard |
| `src/fixture.rs` | Bounded fixture input and its simulated transport |
| `src/device.rs` | OEM/ROM/model identity, ported from the engine |
| `src/package_info.rs` | `pm path` and `dumpsys package` parsers |
| `src/api.rs` | The three read-only commands and the error contract |
| `src/cli.rs` | Exactly-one-command argument rules |
| `src/bin/uraam-api-rs.rs` | CLI |
| `differential/api_diff.py` | Bash API oracle vs Rust API, same fixtures |
| `differential/bench_api.py` | Command latency, median of 31 runs |

## Transports (simulated only)

`Transport` is the interface: `engine_version`, `backend`, and
`run(command) -> Result<CommandOutput, TransportError>`. The only
implementation is the fixture-backed simulator, parameterized by
`TransportKind::{Adb, Shizuku, Root}`. It can inject:

- scripted responses and **sequences** (the same command answered differently
  on successive calls);
- **latency** (`latency_ms`, capped at 60 s);
- **timeouts** (`{"timeout": true}`);
- **truncated output** (partial stdout with a non-zero status);
- **non-zero exit codes**;
- **device absent** (`backend: null` or `available: false`).

`Session` wraps a transport and guards device identity: two reads of the same
property must agree. A disagreement is refused with code 5 instead of emitting
mixed metadata. The Bash API reads properties independently and would emit
mixed metadata; this is a deliberate **stricter** divergence, reported in
`CONTRACT.md`, never a permissive one.

## Fixture format

```json
{
  "engine_version": "5.3.0",
  "backend": {"type": "ADB", "serial": "TEST-SERIAL", "available": true},
  "latency_ms": 0,
  "responses": {
    "getprop ro.product.model": {"stdout": "SM-S926B\n"},
    "pm list packages --user 0": {"stdout": "package:android\npackage:com.example.a\n"},
    "pm path --user 0 com.example.a": {"stdout": "package:/data/app/a/base.apk\n"},
    "dumpsys package com.example.a": {"stdout": "...", "status": 0}
  },
  "sequences": {
    "getprop ro.product.manufacturer": [
      {"stdout": "Samsung\n"},
      {"stdout": "Evil\n"}
    ]
  }
}
```

The fixture is capped at 16 MiB by default (`URAAM_API_MAX_FIXTURE_BYTES`, hard
maximum 64 MiB) before parsing.

## Single-segment identities

The real S24+ inventory contains `package:android`. Inventory validity,
selectability and mutability are now separate:

- the device inventory grammar accepts single-segment framework identities;
- URAAM protection reserves every single-segment identity, so it is never
  selectable or mutable; the profile grammar is unchanged (a profile still
  cannot name it);
- `list-packages` reports the protected subset in the additive
  `protected_packages` field.

The Bash side is a separate PR, [#26](https://github.com/Ruraam/Uraam/pull/26),
because it changes the 5.3.0 product. Until it is merged, the differential
against `main` runs with `URAAM_ALLOW_PRE_MERGE=1`, which normalizes the new
field and marks the two single-segment cases as expected. Against the fixed
Bash oracle there is no divergence.

## Commands

```bash
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
bash differential/run.sh          # tests + differential against the branch oracle
python3 differential/bench_api.py # timings

# against the separate Bash fix checkout
URAAM_BASH_API=/tmp/uraam-fixed/uraam-api.sh \
URAAM_SHIZUKU_ORACLE=/tmp/shizuku-oracle \
python3 differential/api_diff.py
```

## Targets and sizes

Release profile: Cargo defaults (opt-level 3, no LTO, 16 codegen units,
panic=unwind, no strip). Sizes are `llvm-strip-19` on copies.

| Target | Unstripped | Stripped | Status |
|---|---:|---:|---|
| aarch64-unknown-linux-gnu (glibc) | 4 891 440 B | **529 144 B** | built, executed |
| x86_64-unknown-linux-gnu (glibc) | 4 797 056 B | **582 544 B** | built (cross); executed natively in CI |
| aarch64-linux-android (Bionic, dynamic) | 4 873 704 B | **536 608 B** | built with NDK r28c sysroot + rust-lld |

`cargo build --locked` was used for all three targets; `Cargo.lock` is
committed and unchanged by the builds.

## Differential

`api_diff.py` runs the same fixture through `uraam-api.sh` (mock `adb`, and for
ROOT mock `su`/`getprop`/`pm`/`dumpsys`) and through `uraam-api-rs`, comparing
parsed JSON and exit codes.

- Against the fixed Bash oracle (PR #26): **131/131 same exit code and same
  parsed body, 0 divergence**, including SHIZUKU scenarios run as `nobody`.
- Against `main` with `URAAM_ALLOW_PRE_MERGE=1` (no SHIZUKU): 128 cases,
  125 match, **3 expected** single-segment differences, 0 unexpected.
- Cases: ADB/ROOT/SHIZUKU, valid/empty/malformed inventory, single-segment and
  mixed inventory, an anonymized real S24+ inventory, subset failures,
  both-subset classification, exact size boundaries and overflows, timeouts,
  partial failures, failed dumpsys, absent vs empty sections, invalid IDs,
  mutating/unknown commands, zero/two arguments, help, and deterministic fuzz.

The policy-core differential (`../../rust-core/differential/policy_diff.sh`)
is also green against the fixed engine (1 414 protection, 302+302 risk, 31
profile-loading cases) and shows the 115 expected single-segment protection
differences against `main`.

## Measurements

Latency on this ARM64 Debian proot, 31 runs after 3 warm-ups, whole process,
median in ms (the machine is noisy; ranges are honest):

| Command | Bash API | Rust API |
|---|---:|---:|
| baseline (`bash -c true` / `uraam-api-rs --help`) | 11.1 | 18.0 |
| device-info | 2 751.3 | **4.5** |
| list-packages | 1 460.5 | **6.1** |
| package-info:com.example.alpha | 721.2 | **2.3** |

The Rust baseline being slower than a full Rust command in this run shows the
noise floor: at single-digit milliseconds, proot scheduling noise dominates.
Only the order of magnitude against the Bash path is meaningful.

The Bash figures include sourcing the 82 KiB engine and one host process per
device command in the mock transport. This is a simulated-fixture benchmark,
not a device benchmark.

## Known limits

- No real transport, no device access in this step: fixtures only.
- SHIZUKU is covered differentially through `setpriv` to `nobody` locally; the
  CI runner is not root, so CI skips those three scenarios.
- The fixture transport is text; raw non-UTF-8 device bytes are not
  representable. Invalid UTF-8 in the fixture file itself is refused.
- The Termux smoke of the API binary passed at `77c26c7`; this step's binary
  was not re-smoked on the device because the step forbids device access.
- Bionic timing under qemu is not representative of Termux; no device timings
  are claimed.
- `Safe-TCL-AndroidTV.json` (empty `apps`) and the digit-leading
  API/engine grammar remain reserved and unchanged.
- CI: `.github/workflows/rust-api-spike.yml` runs the glibc tests and the
  differential on ubuntu-latest with `URAAM_ALLOW_PRE_MERGE=1`; it has not been
  run for this head yet.
