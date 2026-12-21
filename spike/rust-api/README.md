# URAAM Rust API spike (read-only JSON API)

Isolated spike on `spike/rust-api`, branched from `spike/rust-core` at
`77e1cf5`. It reuses the typed policy core (`../rust-core`) and exposes the
three read-only commands of `uraam-api.sh` over a simulated device session.
It is **not** a release, and the GUI is untouched.

## Read-only by construction

- No transport: the only input is a fixture JSON file.
- No `std::process::Command`, no `exec`/`spawn`/`fork`/`popen`/`system`, no
  socket, no write call. This is checked by
  `sources_have_no_external_process_or_write_path` in `tests/contract.rs`,
  which scans every `src/**/*.rs` for the forbidden tokens.
- Mutating or unknown commands (`apply`, `install`, `uninstall`, `restore`,
  …) are refused with the contract error and exit 2, never ignored.
- `#![forbid(unsafe_code)]` in the library and the binary.

## Layout

| Path | Role |
|---|---|
| `CONTRACT.md` | Frozen contract of `uraam-api.sh`, including its ambiguities |
| `src/limits.rs` | Output ceilings and bounded capture semantics |
| `src/fixture.rs` | Bounded fixture input, simulated device session |
| `src/device.rs` | OEM/ROM/model identity, ported from the engine |
| `src/package_info.rs` | `pm path` and `dumpsys package` parsers |
| `src/api.rs` | The three read-only commands and the error contract |
| `src/cli.rs` | Exactly-one-command argument rules |
| `src/bin/uraam-api-rs.rs` | CLI |
| `differential/api_diff.py` | Bash API oracle vs Rust API, same fixtures |
| `differential/bench_api.py` | Command latency, median of 31 runs |

## Fixture format

```json
{
  "engine_version": "5.3.0",
  "backend": {"type": "ADB", "serial": "TEST-SERIAL", "available": true},
  "responses": {
    "getprop ro.product.model": {"stdout": "SM-S926B\n"},
    "pm list packages --user 0": {"stdout": "package:com.example.a\n"},
    "pm path --user 0 com.example.a": {"stdout": "package:/data/app/a/base.apk\n"},
    "dumpsys package com.example.a": {"stdout": "...", "status": 0}
  }
}
```

`backend` may be `null` (disconnected) or `ROOT`/`SHIZUKU` with a null/empty
serial. A missing response behaves like a missing command (status 127, empty
stdout). The fixture is capped at 16 MiB by default
(`URAAM_API_MAX_FIXTURE_BYTES`, hard maximum 64 MiB) before parsing.

## Commands

```bash
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
bash differential/run.sh          # tests + differential
python3 differential/bench_api.py # timings
./target/release/uraam-api-rs device-info --fixture fixture.json
```

## Targets and sizes

Release profile: Cargo defaults (opt-level 3, no LTO, 16 codegen units,
panic=unwind, no strip). Sizes are `llvm-strip-19` on copies.

| Target | Unstripped | Stripped | Status |
|---|---:|---:|---|
| aarch64-unknown-linux-gnu (glibc) | 4 881 480 B | **529 144 B** | built, executed |
| x86_64-unknown-linux-gnu (glibc) | 4 756 144 B | **549 776 B** | built (cross), not executed here |
| aarch64-linux-android (Bionic, dynamic) | 4 835 488 B | **509 592 B** | built with NDK r28c sysroot + rust-lld, executed under qemu with a Bionic root |

The Bionic recipe is the same as the core spike's
`../../rust-core/differential/bionic-build.sh`: NDK sysroot stubs, crt
objects, libunwind, `rust-lld`, `--dynamic-linker=/system/bin/linker64`.
No crate or Cargo setting was added for it. `cargo build --locked` was used for
all three targets; `Cargo.lock` is committed and unchanged by the builds.

## Measurements

Latency on this ARM64 Debian proot, 31 runs after 3 warm-ups, whole process,
median in ms (min/max in the harness output). The machine is noisy.

| Command | Bash API | Rust API |
|---|---:|---:|
| baseline (`bash -c true` / `uraam-api-rs --help`) | 3.735 | 2.034 |
| device-info | 3361.686 | **6.227** |
| list-packages | 1543.454 | **8.976** |
| package-info:com.example.alpha | 1732.397 | **20.871** |

The Bash figures include sourcing the 82 KiB engine and one host process per
device command in the mock transport; that architecture cost is real, but it
stands in for ADB round-trips. Do not read the ratio as a device benchmark.

## Differential

`api_diff.py` runs the same fixture through `uraam-api.sh` (mock `adb`, and for
ROOT mock `su`/`getprop`/`pm`/`dumpsys`) and through `uraam-api-rs`. Outputs are
compared as parsed JSON, so key order and whitespace are normalized; exit codes
are compared exactly.

- 120 cases: ADB and ROOT backends, valid and malformed inventories, empty
  inventory, subset failures, both-subset classification, exact size
  boundaries and overflows for inventory/paths/dumpsys, partial path failures,
  failed dumpsys, absent vs empty sections, invalid IDs, mutating and unknown
  commands, zero/two arguments, help, 60 deterministic dumpsys mutations and
  30 getprop mutations.
- Result: **120/120 same exit code, 120/120 same parsed body, 0 divergence**,
  on glibc ARM64 and on the Bionic binary under qemu.

## Known limits

- No real transport, no ADB/Shizuku/root call, no device data: this step uses
  fixtures only, as required.
- SHIZUKU is now covered differentially too: the Bash oracle is re-executed
  as `nobody` (setpriv) with a world-readable copy of `uraam.sh`/
  `uraam-api.sh`, a denying mock `su` and a mock `rish`. This is a uid trick in
  the proot, not a device. Without it, `id -u` is 0 and ROOT wins.
- The fixture transport is text; raw non-UTF-8 device bytes are not
  representable. Invalid UTF-8 in the fixture file itself is refused.
- A final Termux smoke of this API binary could not be re-run: the authorised
  ADB connection to the S24+ disappeared after an environment restart. The
  Bionic binary was executed under qemu with a Bionic root instead, and the
  earlier Porte 0 smoke of the core binary on the real Termux passed.
- CI: `.github/workflows/rust-api-spike.yml` runs the glibc tests and the
  differential on ubuntu-latest. It could not be executed here; the Bionic
  target cannot run on a standard GitHub runner without an emulator.
