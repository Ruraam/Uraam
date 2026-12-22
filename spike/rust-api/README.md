# URAAM Rust API spike (read-only JSON API)

Isolated spike on `spike/rust-transports`, rebased on `main` `5921acf`. It
reuses the typed policy core (`../rust-core`) and exposes the three read-only
commands of `uraam-api.sh` over a closed transport interface: a simulated
fixture for tests and the **real read-only ADB** transport. It is **not** a
release, and the GUI is untouched.

## Read-only by construction

- The only process path is the ADB client in `src/transport_adb.rs`, and it
  can only run the fixed `adb` program. Commands are a closed read-only enum
  (`DeviceCommand`): getprop of a fixed property set, `pm list packages`,
  `pm path`, `dumpsys package`. There is no shell, no `-c`, no free-form
  string and no user-provided argument; package ids are grammar-validated and
  passed as one argv element.
- Every ADB invocation is bounded in time (`URAAM_API_DEVICE_TIMEOUT`, 5 s
  default, 30 s max) and in bytes (the API ceilings); the child is killed on
  the deadline or when stdout overflows. stderr is discarded.
- No socket and no write call. `sources_have_no_external_process_or_write_path`
  in `tests/contract.rs` scans the shipped part of every `src/**/*.rs` and
  allows process tokens only in `transport_adb.rs`; no other file may name
  one.
- Mutating or unknown commands (`apply`, `install`, `uninstall`, `restore`, …)
  are refused with the contract error and exit 2, never ignored.
- `#![forbid(unsafe_code)]` in the library and the binary.
- Mutating or unknown commands (`apply`, `install`, `uninstall`, `restore`, …)
  are refused with the contract error and exit 2, never ignored.
- `#![forbid(unsafe_code)]` in the library and the binary.

## Layout

| Path | Role |
|---|---|
| `CONTRACT.md` | Frozen contract of `uraam-api.sh`, its ambiguities and the additive extension |
| `src/limits.rs` | Output ceilings and bounded capture semantics |
| `src/transport.rs` | `Transport` interface, `DeviceCommand` whitelist, backend identity, identity guard |
| `src/transport_adb.rs` | The real ADB transport: the only process path, bounded; `AdbApplyTransport` for the typed apply |
| `src/fixture.rs` | Bounded fixture input and its simulated transport |
| `src/device.rs` | OEM/ROM/model identity, ported from the engine |
| `src/package_info.rs` | `pm path` and `dumpsys package` parsers |
| `src/api.rs` | The three read-only commands and the error contract |
| `src/cli.rs` | Exactly-one-command argument rules |
| `src/bin/uraam-api-rs.rs` | CLI |
| `differential/api_diff.py` | Bash API oracle vs Rust API, same fixtures |
| `differential/bench_api.py` | Command latency, median of 31 runs |
| `differential/crash_diff.py` | SIGKILL/restart/durability/concurrency harness for apply |

## Transports

`Transport` is the interface: `engine_version`, `backend`, and
`run(&DeviceCommand) -> Result<CommandOutput, TransportError>`.

**Real ADB** (`--adb`, the default without a fixture): discovery runs
`adb devices` and `adb -s SERIAL get-state`, then only the commands of the
closed enum. The serial is validated (`[A-Za-z0-9._:-]`, at most 128 bytes)
before becoming an argument. Transport time is accumulated and can be printed
on stderr with `URAAM_API_TIMING=1`, for the device measurement split.

**Shizuku and root are not covered** by a real transport in this step. They
would need `rish`/`su` on the device, i.e. a privilege path that has not been
proven without a new privilege request or mutation. They stay simulated-only
and are reported as such; nothing was silently simulated.

The **fixture-backed simulator** (`--fixture FILE`) is parameterized by
`TransportKind::{Adb, Shizuku, Root}` and can inject:

- scripted responses and **sequences** (the same command answered differently
  on successive calls);
- **latency** (`latency_ms`, capped at 60 s);
- **timeouts** (`{"timeout": true}`);
- **truncated output** (partial stdout with a non-zero status);
- **non-zero exit codes**;
- **device absent** (`backend: null` or `available: false`).

**Simulation is an opt-in Cargo feature** (`--features simulation`). A
standard build is a production build: the fixture option is refused and
`URAAM_API_FIXTURE` is never read, and the scripted apply transport is not
reachable either. The document says so, the source scan and the CI
production-build step prove it.

`Session` wraps a transport and guards device identity: two reads of the same
property must agree. A disagreement is refused with code 5 instead of emitting
mixed metadata. The Bash API reads properties independently and would emit
mixed metadata; this is a deliberate **stricter** divergence, reported in
`CONTRACT.md`, never a permissive one.

## Catalogue policy

A catalogue is only ever selected by an explicit `--catalogue PATH` (plus an
optional `--manifest`); there is no environment variable, no default path and
no hidden option. On top of that, `CatalogueSource` enforces substitution
rules:

- **Pinned**: the adjacent `source.json` carries `catalogue_sha256`, the exact
  SHA-256 of the catalogue file. The shipped catalogue is pinned
  (`Configs/uad/source.json`), and a contract test fails if the pin is not
  updated with the catalogue. A manifest that claims another hash is refused
  (`HashMismatch`), even with an approval.
- **Unpinned** (no hash in the manifest): refused by default. The exact hash
  must be approved explicitly with `--allow-unpinned-catalogue <sha256>`;
  a different approval is an error, never silently ignored.
- **Revision naming**: an unpinned catalogue is named
  `unpinned+sha256:<hash>`, never the bare `unknown` fallback, so two
  different catalogues can never share a revision. A pinned catalogue keeps
  the manifest revision (or `sha256:<hash>` if the manifest names none).
- The catalogue `{revision, sha256}` is reported by `uraam-plan` and
  `uraam-apply`, saved in the plan snapshot (revalidation compares both) and
  written in every apply journal event.

The test catalogues of the differentials are temporary files whose manifest
carries their own hash; nothing about them is implicit, and the production
catalogue path is never substituted.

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

The Bash side was merged as PR
[#26](https://github.com/Ruraam/Uraam/pull/26); `main` is `5921acf`. No
pre-merge normalization is used any more.

## Commands

```bash
cargo test --locked                     # production build
cargo test --locked --features simulation
cargo clippy --locked --all-targets -- -D warnings
cargo clippy --locked --features simulation --all-targets -- -D warnings
bash differential/run.sh          # tests + differential against the branch oracle
python3 differential/bench_api.py # timings (release binaries built with --features simulation)

# against the separate Bash fix checkout
URAAM_BASH_API=/tmp/uraam-fixed/uraam-api.sh \
URAAM_SHIZUKU_ORACLE=/tmp/shizuku-oracle \
python3 differential/api_diff.py
```

## Targets and sizes

Release profile: Cargo defaults (opt-level 3, no LTO, 16 codegen units,
panic=unwind, no strip). Sizes are `llvm-strip-19` on copies of the default
(production) build. A read-only Termux smoke of an earlier production build
ran on the S24+ (fixture refused on the device, environment variable without
effect, outputs identical to glibc); the current build has not been
re-executed because the device is offline.

| Target | Unstripped | Stripped | Status |
|---|---:|---:|---|
| aarch64-unknown-linux-gnu (glibc) | 5 080 528 B | **660 224 B** | built, executed |
| x86_64-unknown-linux-gnu (glibc) | 4 982 776 B | **721 816 B** | measured natively in CI (x86_64); not reproducible in this aarch64 proot |
| aarch64-linux-android (Bionic, dynamic) | 5 024 992 B | **626 936 B** | built with NDK r30 sysroot + rust-lld; read-only Termux smoke matched glibc |

`cargo build --locked` was used for all three targets; `Cargo.lock` is
committed and unchanged by the builds.

## Differential

`api_diff.py` runs the same fixture through `uraam-api.sh` (mock `adb`, and for
ROOT mock `su`/`getprop`/`pm`/`dumpsys`) and through `uraam-api-rs`, comparing
parsed JSON and exit codes.

- Against the fixed Bash oracle (PR #26): **131/131 same exit code and same
  parsed body, 0 divergence**, including SHIZUKU scenarios run as `nobody`.
- Against `main` (no SHIZUKU): 128 cases, **all match**.
- Cases: ADB/ROOT/SHIZUKU, valid/empty/malformed inventory, single-segment and
  mixed inventory, an anonymized real S24+ inventory, subset failures,
  both-subset classification, exact size boundaries and overflows, timeouts,
  partial failures, failed dumpsys, absent vs empty sections, invalid IDs,
  mutating/unknown commands, zero/two arguments, help, and deterministic fuzz.
- Real device (S24+, ADB, read-only): `device-info`, `list-packages` and
  `package-info:com.termux` are field-by-field identical to `uraam-api.sh` on
  `main`; the serial is redacted from every report and log.
- Final Bionic smoke in Termux on the same device: the three commands produce
  byte-identical JSON to glibc (SHA-256 compared; transfer removed and its
  absence verified).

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

Real device, 15 runs per command, S24+ over ADB, `URAAM_API_TIMING=1` (the
transport split is measured inside the ADB transport; the remainder includes
process startup, discovery and JSON parsing):

| Command | Total median | ADB transport | Non-transport |
|---|---:|---:|---:|
| device-info | 1 354.31 ms | 1 331.21 ms | 23.10 ms |
| list-packages | 309.55 ms | 286.48 ms | 23.07 ms |
| package-info:com.termux | 370.21 ms | 348.83 ms | 21.38 ms |

ADB round trips dominate; no speed-up is claimed for transport time.

## Plan preview (`uraam-plan`)

The second binary computes the ordered dry-run plan an apply would execute,
and contains no apply path.

- `PlannedOperation` has private fields and is only built from a
  `SelectablePackage` (already `SafeRisk` + `ProfileAddressableId`).
- `PlanEntry` is either `Selectable` (with the manual-selection flag and an
  optional operation) or `Refused` with a named reason
  (`SINGLE_SEGMENT`, `PROTECTED`, `NOT_INSTALLED`, `UNSAFE`, `UNKNOWN`).
  Unsafe, unknown, protected and single-segment packages therefore cannot
  enter the operation list.
- Entries keep the engine's group order: selectable, Unsafe, unknown,
  protected, absent, each in profile order (the loader sorts and dedupes).
- A plan carries the device identity, the exact sorted inventory and the
  catalogue revision it was computed from. `--check saved.json` re-reads the
  current session and answers `fresh` or `stale` with named reasons
  (`MODEL_CHANGED`, `INVENTORY_CHANGED`, …), never silently reusable.

```bash
./target/release/uraam-plan --adb --profile P.json --catalogue uad_lists.json     --selection 1,2 --action uninstall
./target/release/uraam-plan --adb --check plan.json --catalogue uad_lists.json
```

Differential against the real `uraam_debloat` preview driven through stdin:
**26/26 fixture cases identical** (groups, order, risk labels, operations,
counts). Real S24+, read-only:

| Profile | Result |
|---|---|
| `Safe-ASUS-ZenUI.json` | identical: 0 selectable, 1 protected, 9 missing, 0 operations |
| `Willie169-Samsung-Oneui8.json` | identical: 12 selectable, 6 protected, 222 missing, 2 operations |

No bundled `Safe-*` profile has a selectable package on this device; the
operation case uses a bundled Samsung profile. Normalization: descriptions,
categories and OEM advisory lines are ignored; the engine's dry-run
confirmation is ignored when there is no operation (it returns before the mode
prompt).

Plan binary sizes:

| Target | Unstripped | Stripped |
|---|---:|---:|
| aarch64 glibc | 5 274 024 B | **791 296 B** |
| x86_64 glibc | 5 113 072 B | **816 024 B** |
| aarch64 Bionic dynamic | 5 217 344 B | **758 376 B** |

Plan timing (median): real ADB 2 564.32 ms total, of which 2 431.93 ms ADB
transport and 132.39 ms outside transport (process start, discovery, parsing,
plan), 15 runs; 121.92 ms on the same inventory as a fixture with no transport,
100 runs. The earlier Bionic plan build was smoked in Termux and matched
glibc on the normalized plan (SHA-256 identical, ephemeral transfer removed
and its absence verified); the production smoke covered the API and apply
binaries, not the plan binary.

## Backup and restore (step 6)

`uraam-backup` has three explicit modes; effective restoration is absent.

```bash
uraam-backup create   --adb --catalogue uad_lists.json [--output FILE]
uraam-backup plan     --adb --catalogue uad_lists.json --backup FILE [--allow-legacy]
uraam-backup simulate --backup FILE --script SCRIPT.json --catalogue uad_lists.json [--fixture F]
```

**Format.** The document keeps the Bash fields (`name`, `description`,
`author`, `version`, `device`, `android_version`, `created_at`, `apps`) so
`uraam-api.sh`'s loader reads a Rust backup unchanged. Rust adds `schema`,
`identity`, the exact inventory, the catalogue revision and a SHA-256
`integrity` value over the document without that field. A Bash backup has none
of the extras: it is read as `legacy_unverified` and needs `--allow-legacy` for
a plan. Cross-read is proven in both directions in `backup_diff.py`.

**Integrity and refusal.** A Rust backup with a wrong hash, invalid JSON,
duplicate package, invalid identifier or unsupported schema is refused at
read. A backup from another device, inventory or catalogue revision is
`stale` with named reasons and cannot be planned silently.

**Write is local and atomic.** A `0600` temporary file is renamed into place
under an advisory lock (`std::fs::File::lock`), refusing an existing target.
The device is never written. A hard link was tried first but Termux's app
domain denies it; this is documented in the code.

**Restore plan.** Each backup entry gets a named verdict: `RESTORABLE`,
`ALREADY_PRESENT`, `ABSENT_FROM_DEVICE`, `PROTECTED`, `UNSAFE`, `UNKNOWN`,
`ABSENT_FROM_CATALOGUE`, `SINGLE_SEGMENT`. Only `RESTORABLE` entries become
`RestoreOperation`s (private fields). This is stricter than Bash restore,
which attempts every package in the list.

**Simulated restoration.** Scripted responses (`success`, `failure`,
`timeout`, `truncated`), optional identity change after N packages, no retry.
It stops on timeout/truncation/identity change and reports every package as
`RESTORED`, `FAILED`, `SKIPPED` or `UNCERTAIN`. No process and no device call
is involved: real restoration needs a mutating command that this step does
not add.

Differential (`backup_diff.py`, fixture-driven mock ADB, no device):

| Case | Result |
|---|---|
| Rust backup → Bash loader | same 3 packages |
| Bash backup → Rust (no flag) | refused `legacy_unverified` |
| Bash backup → Rust (`--allow-legacy`) | same 3 packages |
| Normal restore: Bash attempts vs Rust operations | identical |
| Forged backup (protected, Unsafe, unknown, absent, present, `android`) | Rust operations are a strict subset; `android` `SINGLE_SEGMENT`, systemui `PROTECTED`, unsafe `UNSAFE`, unknown `UNKNOWN` |
| Injected failure | Bash continues, Rust continues (1 failed, 2 restored) |
| Injected timeout | both stop after the package (Rust skips the remaining 2) |

Real S24+ (read-only, serial never printed): a Rust backup of **346** packages
is read back by Bash as **346**; a Bash backup of **346** packages is read by
Rust as **346** entries. Rust's dry-run plan allows **287** restorations and
refuses **59** (`13` protected, `1` Unsafe, `45` absent from the catalogue).
Bash restore was **not** run: it has no dry-run and would reinstall packages on
the device.

`uraam-backup` sizes:

| Target | Unstripped | Stripped |
|---|---:|---:|
| aarch64 glibc | 5 448 520 B | **922 368 B** |
| x86_64 glibc | 5 207 688 B | **893 848 B** |
| aarch64 Bionic dynamic | 5 416 512 B | **909 552 B** |

Timing (median): backup creation on the real device 1 666.12 ms total,
1 623.38 ms ADB transport, 42.74 ms outside; restore dry-run 1 570.44 ms total,
1 537.28 ms transport, 33.16 ms outside (11 runs each). Fixture dry-run:
16.17 ms (50 runs, no transport). The earlier Bionic `uraam-backup` build was
smoked in Termux and matched glibc on the normalized create and plan outputs
(SHA-256 identical, ephemeral transfer removed and its absence verified); the
latest read-only smoke covered the API and apply binaries, not the backup
binary.

## Apply engine (step 7)

`uraam-apply` runs an apply over a saved plan and backup. With a fixture the
transport is scripted and no device is touched; with `--adb` the transport is
`AdbApplyTransport` and executes only the revalidated typed operation (used for
the framed real test below, with Rom's Go).

**DeviceCommand widening.** Exactly one mutating variant was added:
`DeviceCommand::Apply(RevalidatedOperation)`. `RevalidatedOperation` has
private fields and is only created by the apply engine after revalidation
under the lock; a `compile_fail` doctest proves it cannot be built by hand.
`DeviceCommand::as_read()` returns `None` for it. `AdbApplyTransport` is the
only real `ApplyTransport`: it runs the same fixed `adb` program through the
bounded runner and accepts nothing but a `RevalidatedOperation`. The closed
read enum is unchanged. There is no `Shell(String)` and no second mutating
variant.

**Chain.** Exclusive advisory lock (`File::try_lock`) → device state is
refreshed *after* the lock → plan snapshot and backup are revalidated against
that state → every operation is re-classified (protection, risk, installed) →
exact `APPLY N` confirmation (anything else cancels without effect) → for each
operation: write `started` journal (0600, fsynced, directory synced) →
scripted apply response → on success re-read the active inventory and require
the package to be gone → `cleared`, or `uncertain` and stop. Timeout,
disconnection, truncation or state mismatch stop the batch with no retry; the
report lists every package as `APPLIED`, `UNCERTAIN` or `NOT_ATTEMPTED`.

**Guarded restore (same lock, same journal).** The Rust restore executor
(`restore::execute_guarded`) takes the *same* exclusive lock as apply,
refuses a pending `started`/`uncertain` journal, and acknowledges it only with
`--reconcile <package>` after checking the package name, the journal identity
and the observed package state; history is appended, never truncated. Under
the lock it re-reads identity and inventory, refuses a changed identity or a
package that is now active/absent, and requires the exact `RESTORE N`
confirmation. Each operation writes a `started` event (`action:
restore_existing`, before state, catalogue identity, plan hash, backup
reference), goes through the typed `RestoreTransport`, then verifies the
package is exactly `ACTIVE` before `cleared`, or leaves `uncertain` and stops
on timeout, disconnection, truncation, failure or mismatch. Acknowledging a
journal is its own step: the same invocation does not start a new mutation.

`DeviceCommand::Restore(RevalidatedRestoreOperation)` is the only restore
mutation: a private-field token, no `Shell(String)`, and `as_read()` is `None`.
`AdbRestoreTransport` is the only real implementation; `RestoreScript` is the
only simulated one, and the apply simulator has no `RestoreTransport`
implementation (nor the restore simulator an `ApplyTransport` one), so each
transport can only receive its own typed command. `uraam-backup guarded`
exposes the chain with `--confirm`, `--journal`, `--lock`, `--reconcile`, and
`--adb` or `--fixture`/`--script`.

The restore plan gets a code-availability verdict too: a package that is
uninstalled for user 0 but whose APK path is empty or nonexistent is
`APK_MISSING` (distinct from absent-from-device), never `RESTORABLE`, and the
guarded executor re-checks the code under the lock immediately before every
`started` event: a change between planning and execution is refused without
mutation. Splits are all required, invalid paths and read errors are refused.
The native cycle `ACTIVE → UNINSTALLED_FOR_USER → ACTIVE` is an integration
test on one lock and one journal; the Bash/Rust differential (`backup_diff.py`)
compares the guarded restore attempts with the Bash restore, names the
`APK_MISSING` divergence until the Bash PR lands, and proves that a timeout
leaves an uncertain journal that blocks the restart. A real restore is not
executed: it needs Rom's Go on `PROTOCOL-real-cycle.md`.

**Journal and recovery (hardened after the step-7 audit).**

- The journal is an append-only event history (`started`, `uncertain`,
  `cleared`), never truncated by `clear()`. Every event keeps the device
  identity (serial **hashed**, never stored), the plan hash, the backup path
  and checksum, the precise package state before/after and a timestamp. Large
  cleared histories are archived, not deleted.
- A pre-existing `started`/`uncertain` journal blocks a new apply **before**
  the confirmation is examined. `--reconcile <package>` acknowledges it only
  when the package matches, the journal identity matches the current device,
  and the current package state is recorded in the clearing event.
- Package state is precise: `ACTIVE`, `DISABLED`, `UNINSTALLED_FOR_USER`
  (still in the full inventory) or `ABSENT`, from the active, disabled and
  `-u` inventories.
- A failed state read after a simulated success, or a journal write failure
  mid-chain, produces an `UNCERTAIN` entry and a report; it never becomes an
  error that loses the state.
- Interruption boundaries (before `started`, after a fsynced `started`, during
  the operation, after success before `cleared`, after `cleared`) are tested
  as persisted states: a restart blocks on pending ones and never reuses them
  silently.

**Reversibility before apply.** Every selected operation carries a verdict read
from the device before any uninstall: `guaranteed` (the APK code exists on a
read-only partition, so `install-existing` can always restore it),
`conditional` (the code exists on a writable partition, so the uninstall may
delete it) or `unavailable` (no code path, a path that does not exist, an
invalid path or a read error). Presence in `pm list packages -u` is never a
proof. The plan shows the verdict (per operation and in the summary), and
apply re-reads it under the lock: a changed or unavailable verdict refuses
with `ReversibilityLost` before any journal write.

**Backup prerequisite.** Apply refuses a legacy-unverified backup and a backup
that is stale against the current identity/inventory/catalogue.

Differential against the real Bash apply driven through a mock device
(`apply_diff.py`): **5/5 scenarios identical** (attempted sequence, final
journal): success, failure on first, timeout on first, wrong confirmation and
garbage confirmation.

`uraam-apply` sizes:

| Target | Unstripped | Stripped | Status |
|---|---:|---:|---|
| aarch64 glibc | 5 368 056 B | **856 832 B** | built, executed |
| x86_64 glibc | 5 304 856 B | **975 768 B** | measured natively in CI (x86_64); not reproducible in this aarch64 proot |
| aarch64-linux-android (Bionic, dynamic) | 5 344 008 B | **852 952 B** | built with NDK r30 sysroot + rust-lld; read-only Termux smoke matched glibc |

Timing (median): fixture-driven hardened chain 61.02 ms (50 runs, no
transport). The real-device split measured in step 7 (2 645.52 ms total,
2 408.77 ms ADB transport) predates this journal hardening and the device was
disconnected for a re-run, so no new device timing is claimed. Termux Bionic
smoke of the step-7 `uraam-apply` matched glibc; the hardened binary was later
smoked read-only in Termux with identical glibc output (see the real apply
record). The current build has not been re-smoked: the device is offline, so
the Bionic rows above are sizes only.

### Audit points from step 6

1. **Restore policy**: documented per category in `restore.rs` and above. The
   conservative default is kept; a differentiated policy needs Rom's decision.
2. **Integrity is not authenticity**: the code, the backup field
   (`semantics: content_checksum_not_authenticity`), the CLI output and this
   document say SHA-256 checksum, not a signature.
3. **Atomic write**: the directory is fsynced after the rename; the
   no-overwrite property is documented as advisory-lock cooperative; an
   orphan `.<name>.tmp.<pid>` is ignored by readers and safe to delete.
4. **Debt**: named resolution below.
5. **Post-operation verification**: after every simulated success the active
   inventory is re-read; a mismatch becomes `UNCERTAIN/STATE_MISMATCH` and
   stops the batch.

### Debt with named resolution

| Debt | State (2026-12-22) | Resolution step |
|---|---|---|
| A descendant holding stdout delays the reader after kill | Open: deadline still holds, the reader is detached; the bridge kills the process group | Revisit with the API server hardening |
| `ENGINE_VERSION` vs `URAAM_VERSION` | Open: packaging checks equality and refuses to build on a mismatch, it does not inject yet | Packaging injects the version |
| Digit-leading segment grammar difference | Reserved, unchanged | Separate PR after Rom's decision |
| `Safe-TCL-AndroidTV.json` empty apps | Reserved, unchanged | Separate profile PR after Rom's decision |
| Backup timestamp and version field | Open: UTC timestamp and 5.3.0 while Bash writes local time and 4.4.6; metadata Bash does not parse | Packaging / Bash alignment |
| Backup carries the catalogue revision, not its hash | Open: apply binds the hash through the plan snapshot; the backup itself is revision-only | Extend the backup schema |

### Framed real test protocol

A dedicated signed APK is committed under `test-apk/`
(`com.uraam.test.restorable`, versionCode 1, versionName 1.0, 8 470 B,
SHA-256 `1fef735e…`). Protocol, to run only after Rom's explicit Go:

1. Install the APK, verify it is in the full and active inventories and that
   `pm path` returns an existing APK. If any check fails, stop.
2. Create and verify a fresh Rust backup; build a one-operation plan; confirm
   the journal is known and archived; confirm the device identity and that Rom
   is present; Rom types `APPLY 1`.
3. Record the precise state before, apply one real ADB operation, re-read the
   state independently, restore with `pm install-existing --user 0`, and
   compare the final state to the initial one.
4. Stop on any uncertain journal, inconsistent state, timeout, disconnect or
   identity change: report, reconcile manually, no automatic retry, no second
   attempt without a new Go.
5. Keep every existing protection: revalidation under the lock, verified prior
   backup, exact confirmation, journal before mutation, post-operation check.

Step 3 needs the separately approved widening of the ADB transport to the
typed mutating command (done for the first real run below).

### First framed real apply (2026-12-22)

The dedicated APK could not be used: `com.uraam.test.restorable` is absent from
the pinned UAD catalogue, so the fail-closed policy classified it
`BLOCKED_UNKNOWN`; nothing was installed. Rom chose another reversible
catalogue package. `com.samsung.android.app.dofviewer` (Advanced, system
priv-app, versionName 11.0.25) was prepared read-only: fresh verified backup
(346 entries), one-operation plan, journal absent and archived, lock free,
identity confirmed, saved APK SHA-256 `e7647997…`. Rom confirmed `APPLY 1`.

Result: before `ACTIVE`, after `UNINSTALLED_FOR_USER`, journal `started` then
`cleared` (0600, identity hash, plan hash, backup path and hash, before/after).
`pm install-existing --user 0` restored the package; the final state is
`ACTIVE` with the same APK path. The serial is redacted everywhere.

A defect was found by this run: the report claimed `simulated: true` and
`device_mutated: false` even for the real ADB transport. It is fixed
(`ApplyTransport::is_simulated`, regression test) after the run; the run's raw
report still carries the wrong flags, while the journal and the device state
are the authoritative record.

### Hardening complements (2026-12-22)

Two complements requested after the first real apply. No device mutation was
needed or made.

**Resilience and recovery** (`differential/crash_diff.py`, all cases pass).
The simulated transport can sleep before a state read (`state_delay_ms`) or
before an apply answer (`delays`), which opens deterministic kill windows:

| Interruption | Persisted state | Restart |
|---|---|---|
| SIGKILL before `started` | no journal | proceeds |
| SIGKILL during the mutation | `started`, with identity hash, plan hash, backup ref, before state | blocked |
| SIGKILL after success, before `cleared` | `started` | blocked |
| timeout / disconnection response | `uncertain` | blocked |
| unreadable journal location | refused before any mutation | — |
| disk full (`RLIMIT_FSIZE`, `SIGXFSZ` ignored) | `started` write fails: no journal; `cleared` write fails: `started` survives | proceeds / blocked |
| second instance | exclusive lock refuses it | — |

After each kill the journal on disk is complete, parseable JSON: the atomic
write (temporary file, fsync, rename, directory fsync) survives a process kill.
A real power loss cannot be simulated in a container; the durability argument
is the fsync order plus this kill evidence.

A pending journal blocks a new apply until `--reconcile <package>`: the
package name must match, the journal identity must match the device, and the
observed package state is recorded in the cleared event. History is preserved
(the original `started` event stays). Reconcile needs a plan and backup that
are fresh against the *current* state, so after a crash that changed the
device the operator must regenerate them: this is fail-closed but worth
knowing.

**Apply vs restore / two instances.** Two applies are excluded by the lock,
and any participant that takes the same lock (a restore that follows the
protocol) is excluded too. Finding: today's Bash `uraam_restore()` takes no
apply lock and does not inspect a pending apply journal, so a restore can
interleave with an apply. A real restore must acquire `Logs/debloat/apply.lock`
and refuse while the journal is `started`/`uncertain`; the Rust restore
executor is still simulated and mutates nothing.

**Mutation traceability.** Reports carry `device_mutation` instead of a single
boolean: `status` is `none`, `confirmed`, `potential` or `uncertain`, plus the
package lists `confirmed`, `potential` and `uncertain`. A simulated transport
is always `none`; a verified applied package is `confirmed`; a sent command
whose outcome is unproven is `potential`; a result the engine could not observe
or record is `uncertain`. A partial apply names both what is confirmed and what
is not. `potential` and `uncertain` are never a certain absence of mutation.

**Catalogue isolation.** A catalogue is only ever loaded from an explicit
`--catalogue PATH` (plus `--manifest`): no environment variable, no default
path, no hidden option. Source-scan tests assert that the only catalogue-like
option literal is `--catalogue`, that no `env::var` names a catalogue, and that
no catalogue path is compiled in. The test catalogue used by the
differentials is a temporary path passed explicitly.

### Restore preparation and coexistence (2026-12-22)

- Restore transport prepared as above (typed command, real ADB transport,
  simulated transport, guarded CLI); no real restore was executed.
- **Bash/Rust coexistence**: both engines take the same
  `Logs/debloat/apply.lock` (flock), proven in both directions in
  `tests/cross_engine_lock.rs` against the real Bash `acquire_apply_lock`; and
  neither can read the other's journal format, so each refuses a pending one
  (Rust reports `uncertain`; Bash refuses it as invalid and keeps the file).
  PR #27 brings the Bash restore and APK installer under the same lock.
- **An approved catalogue cannot unprotect**: `tests/catalogue_protections.rs`
  shows protected, single-segment, Unsafe and unknown packages stay blocked in
  classification, planning and restore even when the approved catalogue marks
  them removable; only a normal safe package becomes selectable. Approval
  authorizes data, never a relaxation.
- The real full-cycle protocol is `PROTOCOL-real-cycle.md`, prepared for Rom.

### Reversibility and APK availability (2026-12-22)

- Apply plans carry a per-operation reversibility verdict (`guaranteed`,
  `conditional`, `unavailable`) read from the device before any uninstall, and
  apply re-reads it under the lock.
- Restore plans carry a code verdict: a package whose APK path is missing is
  `APK_MISSING`, not `RESTORABLE`; the guarded executor revalidates the code
  under the lock immediately before each mutation. Splits, invalid paths and
  read errors are covered by named tests.
- The Bash restore gets the same `APK_MISSING` refusal in PR #28.
- The failed full-cycle report of the previous test is kept unrewritten; the
  reason (a data app's code does not survive a per-user uninstall) is now
  documented here and in the code.
- User APK backup/restore (splits included, integrity and identity checked) is
  tracked as [#29](https://github.com/Ruraam/Uraam/issues/29) and is never an
  app-data backup.

### Step 8 integration (2026-12-22)

- **CLI opt-in**: the Rust binaries take the same commands as the Bash steps
  2-7 (`uraam-api-rs`, `uraam-plan`, `uraam-backup`, `uraam-apply`); the
  Bash engine stays the default. The GUI selects the Rust JSON bridge with
  `URAAM_API_ENGINE=rust` (documented) and `URAAM_API_RUST_BIN` names the
  binary. The Bash/Rust CLI parity is the existing API differential
  (131/131 with the SHIZUKU oracle, 128/128 without).
- **Fallback**: `select_api_engine` falls back to Bash only for a read-only
  request when the Rust engine is technically unavailable; it raises for a
  mutating request. A refusal, a validation error or an uncertain mutation
  is not a fallback (the GUI is read-only and shows the error instead). The
  GUI displays the engine and the fallback reason.
- **Conditional policy**: refused by default (`ConditionalNotAllowed`).
  `--allow-conditional` plus the reinforced `APPLY N CONDITIONAL` confirmation
  accepts it, with a warning naming each package; `guaranteed` keeps the
  ordinary `APPLY N`, `unavailable` stays refused. No catalogue or protection
  rule is bypassed by a verdict. The Bash engine has no such policy yet: the
  apply differential records the named divergence (Bash attempts, Rust
  refuses).
- **GUI**: read-only Rust bridge opt-in, engine shown from the real payload
  (`version` field), same GTK4 window and strict decoder. No apply from the
  GUI. The strict decoder suite (130 tests) covers invalid JSON, duplicate
  keys, unsafe display strings and disconnected contracts, and the
  engine-selection rules are tested in the same suite; the GTK4 smoke test
  passes under xvfb.
- **Packaging**: `packaging/build-engine.sh` builds the `dist` profile
  (stripped, `--locked`) for glibc and Bionic, writes `SHA256SUMS` and
  verifies it; it refuses when `ENGINE_VERSION` != `URAAM_VERSION`. No
  network, token or GitHub account is needed. `packaging/uraam-engine`
  detects architecture and glibc/Bionic and execs the matching binary.
- **Bionic smoke of the integrated dist binaries** on the S24+ (read-only,
  ephemeral transfer disclosed and removed): fixture refused on device,
  `URAAM_API_FIXTURE` inert, and the API, connected device-info and apply
  usage outputs byte-identical to glibc (`572cd343…`, `051971ed…`,
  `ec2d864b…`).
- **Measured** (aarch64 host, mock device): Rust API median 804 ms versus
  Bash 1 576 ms for `device-info`; child max RSS 10 148 KiB versus
  9 528 KiB (dominated by the Python mock device, not the engine). The Rust
  engine payload is 3 150 184 B (Bionic, four binaries) or 3 231 392 B
  (glibc) against 1 812 068 B for the Bash scripts, configs and GUI, before
  runtime dependencies: Bash needs bash, jq, coreutils, adb, Python 3,
  PyGObject and GTK4; Rust is statically linked apart from libc.

### Proposed criterion to make the Rust engine the default

For Rom's decision, all of:

1. Command parity for steps 2-7 on the real device, with the differentials at
   100% and zero permissive divergence.
2. The real-device validations done for ADB, Shizuku and root (or an explicit
   dated decision to drop one).
3. The GUI read-only on the Rust bridge for one full release cycle without a
   regression, then a separate decision for GUI mutations.
4. Packaging shipped for both libcs with verified integrity and ENGINE_VERSION
   injected.
5. The `conditional` product policy (decided) and the Bash/Rust journal format
   unified or an explicit cross-engine reconciliation documented.
6. One release cycle with the Rust engine opt-in and no security incident.

## Known limits

- Real ADB is covered; **Shizuku and root are not**. A real `rish`/`su` path
  would need a privilege the step does not prove, so they remain simulated and
  are reported as uncovered, not faked.
- Real timeout, truncated output and mid-session disconnect are not injectable
  on the device without mutating it. The bounded runner is tested with a mock
  `adb` process (timeout, overflow, partial output), the API with scripted
  transports, and the device-absent path with a real non-existent serial.
- Identity change is covered in simulation; a real changing identity would
  require mutating the device.
- SHIZUKU is covered differentially through `setpriv` to `nobody` locally; the
  CI runner is not root, so CI skips those three scenarios.
- The fixture transport is text; raw non-UTF-8 device bytes are not
  representable. Invalid UTF-8 in the fixture file itself is refused.
- `ENGINE_VERSION` is a compiled constant mirroring `URAAM_VERSION`; both must
  be bumped together until packaging injects it.
- A descendant holding stdout can delay the reader thread after a kill; the
  deadline still returns. Real `adb` is a single client process.
- `Safe-TCL-AndroidTV.json` (empty `apps`) and the digit-leading
  API/engine grammar remain reserved and unchanged.
- Plan differential: the Bash oracle is the interactive preview driven by
  stdin, not the GUI; the normalization above is explicit.
- An empty or missing catalogue is refused by the Rust plan, while the Bash
  preview continues with every entry Unknown (which is still non-selectable).
  Rust is stricter here; no permissive operation results.
- The plan JSON carries the device serial because revalidation needs it;
  reports and logs must redact it.
- A plan saved before the catalogue policy has no `catalogue.sha256` and is
  refused by apply (`missing catalogue.sha256`): regenerate it. The backup
  file carries the catalogue revision, not its hash; apply binds the hash
  through the plan snapshot.
- Effective restoration is not implemented: it needs a mutating command, a
  journal and a separate Go from Rom. This step stops at dry-run/simulation.
- Bash-produced backups are legacy-unverified: no identity, inventory or
  hash. They need `--allow-legacy`, and then only the current identity check
  applies.
- The Rust restore plan is stricter than Bash restore (protected, Unsafe,
  unknown, absent-from-catalogue and already-present entries are not
  attempted).
- The backup is a restoration list, not app data or APKs, exactly like Bash.
- Backups and plans contain device identity and inventory; files are `0600`
  and the serial is never logged or reported.
- `created_at` is UTC while Bash uses local time; `version` says 5.3.0 while
  Bash still writes 4.4.6. Both are metadata that Bash does not parse.
- Real apply is implemented for ADB only (Shizuku and root have no real apply
  transport); one framed real operation was executed with Rom's Go, and any
  further real mutation needs a new Go.
- Post-operation verification reads the active inventory only; it cannot
  detect a package that is active again under another user or a partially
  changed system state.
- The journal recovery path is exercised in Rust tests and in the crash
  harness, not against a real interrupted device operation.
- The Bash and Rust engines share `Logs/debloat/active-operation.json` and the
  lock, but not the journal format. Documented and tested procedure
  (`tests/cross_engine_lock.rs`): a pending journal is reconciled only by the
  engine that wrote it (Bash `RECONCILE <pkg>`, Rust `--reconcile <pkg>`);
  each engine refuses the other's pending journal; a cleared Rust journal
  remains as history and must be archived before Bash runs. Never delete an
  unreconciled journal. Unifying the format is a separate design decision.
- The lock is advisory: a participant that does not take it is not excluded.
  PR #27 fixes the two remaining Bash participants (restore, APK installer).
- A real restore transport exists but has not been executed; the guarded
  restore is only simulated. The Bionic production smoke covered the API and
  apply binaries, not plan/backup.
- Application data is not backed up: only package state is restored, and no
  data-recovery promise is made.
- Product policy for the verdicts (decided and applied by both engines):
  `guaranteed` keeps the ordinary confirmation (no promise of data
  recovery), `conditional` is refused by default and only accepted after a
  named warning with the reinforced `APPLY N CONDITIONAL` confirmation,
  `unavailable` is always refused. UAD protections are independent of the
  verdict and take priority.
- `install-existing` restores a package only while its APK code survives the
  uninstall. On the S24+, a per-user uninstall of the last user deleted a data
  app's APK while its package record stayed in `-u`; the restore then failed
  (`NameNotFoundException`) and the journal stayed uncertain until manual
  reconciliation. The plan now names `APK_MISSING` and the Bash restore is
  fixed in PR #28. Backing up user APKs (splits included) is tracked as issue
  [#29](https://github.com/Ruraam/Uraam/issues/29); it is never an app-data
  backup.
- SIGKILL resilience is demonstrated; durability under a real power loss is
  not (the fsync order is the argument, a container cannot cut power).
- CI: `.github/workflows/rust-api-spike.yml` runs the glibc tests and the
  fixture differentials on ubuntu-latest; the real-device differentials and
  the SHIZUKU scenarios run locally.
