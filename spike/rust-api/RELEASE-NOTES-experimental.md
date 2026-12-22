# URAAM experimental release - dual engine (DRAFT, NOT PUBLISHED)

Status: prepared for Rom's validation. No tag, no release, no default switch.
Bash remains the default engine; the Rust engine is explicit opt-in.

## What this release would contain

- The Bash engine, unchanged as the default, including Shizuku and root
  transports, the GUI and the installer.
- The Rust engine, opt-in: `URAAM_API_ENGINE=rust` for the GUI bridge, and the
  `uraam-api-rs`, `uraam-plan`, `uraam-backup`, `uraam-apply` binaries.
- Guarded restore (`uraam-backup guarded`) sharing the apply lock and journal.
- Catalogue pinning: `--catalogue` is the only selector; an unpinned catalogue
  needs its exact SHA-256 approval.
- Conditional-reversibility policy: refusal by default, reinforced
  `APPLY N CONDITIONAL` after a named warning.
- `device_mutation` (confirmed / potential / uncertain / none) instead of a
  single boolean.
- Packaging: stripped `dist` profile, `SHA256SUMS`, `uraam-engine` launcher,
  `install-engine.sh` install/verify/rollback.

## Validated

- Rust: unit, integration and differential suites; Bash/Rust CLI differential
  131/131 with the SHIZUKU oracle (128 without it).
- Bash/Rust apply, backup/restore, guarded restore, crash/restart harness.
- GTK4 read-only on the S24+ with both engines (15/15 checks each).
- Production Bionic binaries smoke-tested on the S24+ (read-only).
- Real full cycle on the S24+ (historical, pre-rebase head).

## Limitations and divergences

- No real Shizuku/root transport in Rust (Bash covers them).
- The real restore transport has not been executed; the guarded restore is
  simulated.
- x86_64 Bionic is not built; x86_64 glibc is CI-qualified.
- The Bash and Rust journals have different formats (documented
  reconciliation procedure).
- The backup carries the catalogue revision, not its hash.
- `guaranteed` means APK code persistence, not restore success or data
  recovery.
- Product policy (decided): The product policy is decided and applied by both engines:
`guaranteed` keeps the ordinary confirmation (no promise of data recovery),
`conditional` is refused by default and only accepted after a named warning
with the reinforced `APPLY N CONDITIONAL` confirmation, `unavailable` is
always refused. UAD protections are independent of the verdict and take
priority.
- Application data is not backed up.

## Recovery procedures

- Pending journal: reconcile with the engine that wrote it (Bash
  `RECONCILE <pkg>`, Rust `--reconcile <pkg>`); a cleared Rust history is
  archived before Bash runs; never delete an unreconciled journal.
- Rollback to Bash: unset the opt-in variable; `install-engine.sh --rollback`
  removes the Rust payload and leaves Bash untouched.
