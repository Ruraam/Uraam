# Qualification, native transports and experimental release

Every result is labelled: **hardware validation** (real device), **CI**
(GitHub runner), **simulated** (fixture/script, no device) or **not
available**. They are never conflated.

## Qualification matrix

| Platform | libc | Build | Execution | Evidence |
|---|---|---|---|---|
| ARM64 (aarch64) | glibc | local `--locked` | local proot aarch64: unit, integration, differentials | **hardware validation** (this device is the host) |
| ARM64 (aarch64) | Bionic (dynamic) | local NDK r30 sysroot + rust-lld | S24+ Termux, read-only smoke of the integrated `dist` binaries | **hardware validation** (read-only) |
| x86_64 | glibc | GitHub runner | CI: tests + fixture differentials | **CI** (not reproducible in this aarch64 proot: no x86_64 linker) |
| x86_64 | Bionic | not built (no x86_64 Android target installed) | none | **not available** |

The qualification is complete for the shipped targets (ARM64 glibc and
Bionic); x86_64 glibc is CI-qualified; x86_64 Bionic is not a shipped target.

## Shizuku and root: prepared, not activated

- **Mocks exist**: the fixture transport is parameterized by
  `TransportKind::{Adb, Shizuku, Root}`; the API differential runs the ROOT
  scenarios, and the SHIZUKU ones when `URAAM_SHIZUKU_ORACLE` is present
  (non-root uid required).
- **No mutating transport is activated** for them. `tests/contract.rs`
  (`mutation_transports_are_adb_only`) asserts that the only
  `ApplyTransport`/`RestoreTransport` implementations are the ADB ones and the
  scripted simulators.
- **What a real validation would need**, separately for Shizuku and root and
  only with Rom's authorization: a real device with the privilege, a bounded
  `rish -c` / `su -c` runner carrying the same typed
  `RevalidatedOperation`/`RevalidatedRestoreOperation` (never
  `Shell(String)`), the same lock, journal, revalidation and post-state check,
  and a differential against the Bash transport before any mutation.

## GTK4 on a real device: protocol for Rom's validation

Read-only, no apply:

1. Device connected over ADB; `adb devices` shows one device.
2. Launch the GUI with `URAAM_API_ENGINE=rust` (Rust bridge) under a display.
3. Verify the dashboard shows the device model, backend, ROM and the engine
   version from the real payload (`version` field), and the engine subtitle
   `Rust engine · GTK4 frontend`.
4. Open the applications view, load the inventory, open one package detail;
   confirm counts and displayed fields against `pm list packages` / `pm path`
   / `dumpsys` read independently.
5. Disconnect ADB, press refresh: the GUI must show the disconnected state
   without freezing. Reconnect, refresh: the device returns.
6. Press refresh repeatedly during a load: latest-wins, no unbounded queue.
7. Feed an invalid JSON answer (test harness): a bounded error is shown, no
   crash, no fallback after the refusal.
8. Check the GTK4 main loop stays responsive (window moves, cancel works).
9. No apply button or mutation is used.

Rom's confirmation to run it: `________`.

## Experimental release conditions (Rust opt-in, Bash default)

Prepared, **not published**:

- [ ] `ENGINE_VERSION` injected from `URAAM_VERSION` at packaging, and the
      binary's reported version checked.
- [ ] glibc and Bionic artifacts built `--locked` with the `dist` profile,
      `SHA256SUMS` generated and verified.
- [ ] `packaging/uraam-engine` selects architecture and libc, and refuses an
      unknown pair.
- [ ] Bash remains the default engine; the Rust engine is opt-in
      (`URAAM_API_ENGINE=rust`) and documented.
- [ ] No Bash removal: that is step 9, a separate decision.
- [ ] Rollback is trivial: unset the opt-in variable.
- [ ] Release notes state "experimental, opt-in" and list the known limits
      (no real Shizuku/root transport, simulated restore transport,
      conditional policy, journal formats).
- [ ] No tag or release without Rom's explicit validation.

## Restore evidence: historical hardware proof vs current build

- **Hardware validation (historical)**: the real ADB cycle
  `ACTIVE → UNINSTALLED_FOR_USER → ACTIVE` on `com.samsung.android.app.dofviewer`
  was validated on the S24+ on the pre-rebase head `00eb9c0`: apply and
  guarded restore both `device_mutation.confirmed`, precise states verified
  independently, journal complete.
- **Current build (after the rebase and the conditional policy)**: qualified
  by unit, integration and differential tests plus the read-only Bionic
  smoke. It has **not** been re-validated with a real mutation. No new
  mutant test runs without a separate explicit Go from Rom.

This distinction is never collapsed in a report: a green test on the current
build is not a new hardware proof of mutation.

## Remaining limits

- Real Shizuku and root transports are not implemented in Rust.
- The real restore transport exists but has not been executed.
- x86_64 Bionic is not built.
- The GUI device protocol above has not been run.
- Product policy for the verdicts (decided):
  The product policy is decided and applied by both engines:
`guaranteed` keeps the ordinary confirmation (no promise of data recovery),
`conditional` is refused by default and only accepted after a named warning
with the reinforced `APPLY N CONDITIONAL` confirmation, `unavailable` is
always refused. UAD protections are independent of the verdict and take
priority.
