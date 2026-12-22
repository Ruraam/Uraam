# Real full-cycle test protocol (Rust apply → Rust restore)

Status: **prepared, not executed**. Every mutation below needs Rom's explicit Go
on this filled protocol. Step 8 stays suspended, Bash stays the production
reference.

## What is and is not promised

- A URAAM backup is a **restoration list of package names**, not application
  data and not APKs. It records which packages were missing for user 0.
- `pm uninstall -k --user 0 <pkg>` removes the package for user 0 and keeps the
  APK and its data on the device; `pm install-existing --user 0 <pkg>`
  reinstalls the existing APK.
- **Package state is what this protocol verifies.** Recovery of application
  data is not promised and not tested: no test here proves that data would
  survive a real uninstall, a failure, or a device change.

## Candidates and isolation

Preferred, in order:

1. **Dedicated test APK** `com.uraam.test.restorable` (committed in `test-apk/`,
   SHA-256 `1fef735e…`) plus an **isolated test catalogue**: a copy of the
   pinned `Configs/uad/uad_lists.json` with one added entry
   `{"removal": "Recommended"}` for the test package. The copy is approved by
   its exact hash:
   `--allow-unpinned-catalogue <sha256>` (printed by the refusal or by
   `sha256sum`). The bundled catalogue is never modified.
2. If Rom refuses (1): a reversible package already labelled Recommended or
   Advanced by the pinned catalogue, named here: `________________`.

The test package must be `ACTIVE`, present in `pm list packages -u --user 0`,
and have an existing APK (`pm path`).

## Preconditions (read-only, all verified before asking for Go)

| Check | Command | Expected | Filled |
|---|---|---|---|
| Device identity | `uraam-plan ... --adb` output `identity` | SM-S926B, One UI, ADB | `________` |
| Serial redaction | every saved output | no serial | `________` |
| Test package active | `pm list packages --user 0` | contains it | `________` |
| Test package in full inventory | `pm list packages -u --user 0` | contains it | `________` |
| Test package not disabled | `pm list packages -d --user 0` | absent | `________` |
| APK present | `pm path --user 0 <pkg>` | one path | `________` |
| Version | `dumpsys package <pkg>` | versionName `________` versionCode `________` | `________` |
| Saved APK hash | `adb pull <apk>` + `sha256sum` | `________` | `________` |
| Fresh Rust backup | `uraam-backup create --adb --catalogue ... --output ...` | created, verified | `________` |
| Backup catalogue pin | catalogue hash in the backup revision | `________` | `________` |
| One-operation plan | `uraam-plan --adb --profile ... --selection 1` | 1 operation, uninstall | `________` |
| Journal archived | `Logs/debloat/active-operation.json` absent or archived | `________` | `________` |
| Lock free | `flock -n Logs/debloat/apply.lock true` | exit 0 | `________` |
| Rom present | explicit | yes | `________` |

## Operation 1: apply (uninstall for user 0)

Command (serial redacted):

```bash
uraam-apply --plan <plan.json> --backup <backup.json> \
  --catalogue Configs/uad/uad_lists.json \
  [--allow-unpinned-catalogue <test-catalogue-sha256>] \
  --adb --confirm "APPLY 1" \
  --journal Logs/debloat/active-operation.json --lock Logs/debloat/apply.lock
```

Before asking Rom to type `APPLY 1`, print the plan, the backup path/hash, the
journal state and the lock state. **Rom types `APPLY 1` himself.**

After the command, verify independently (never from the engine's own report):

```bash
pm list packages --user 0 | grep -x package:<pkg>   # must be absent
pm list packages -u --user 0 | grep -x package:<pkg> # must still be present
pm list packages -d --user 0 | grep -x package:<pkg> # must be absent
pm path --user 0 <pkg>                               # must be empty
```

Record: precise before state `________`, after state `________`, journal final
`________` (expected `cleared`, event `started` then `cleared`, catalogue hash,
plan hash, backup path/hash, `package_before ACTIVE`, `package_after
UNINSTALLED_FOR_USER`), report `device_mutation.status` `________` (expected
`confirmed` on the real path).

## Operation 2: restore (guarded)

Fresh plan and backup are **not** needed for restore, but the restore plan is
rebuilt against the current state; the guarded run revalidates under the lock.
Confirm the restore plan lists exactly one operation.

```bash
uraam-backup guarded --backup <restoration-list.json> \
  --catalogue Configs/uad/uad_lists.json \
  [--allow-unpinned-catalogue <sha>] --adb \
  --confirm "RESTORE 1" \
  --journal Logs/debloat/active-operation.json --lock Logs/debloat/apply.lock
```

**Rom types `RESTORE 1` himself.**

Independent verification:

```bash
pm list packages --user 0 | grep -x package:<pkg>   # present again
pm list packages -u --user 0 | grep -x package:<pkg> # present
pm path --user 0 <pkg>                               # same APK path as before
dumpsys package <pkg> | grep versionName=            # same version
```

Record: final state `________`, APK path `________` (expected identical),
version `________` (expected identical), journal events `________` (restore
`started` with `package_before UNINSTALLED_FOR_USER`, `cleared` with
`package_after ACTIVE`).

## Stop criteria (any one: stop, report, no retry)

- journal `uncertain` or `started` at the end of either operation;
- state read failure, state mismatch, timeout, disconnection, truncated output;
- device identity changed (model, OEM, ROM, serial hash);
- package not `UNINSTALLED_FOR_USER` after apply, or not `ACTIVE` after restore;
- APK path or version different after restore;
- lock held by another process;
- catalogue hash or revision different from the approved one.

No automatic retry. No second attempt without a new explicit Go from Rom and a
manual reconciliation of the journal.

## Return net

1. `pm install-existing --user 0 <pkg>` (the same command the guarded restore
   uses).
2. If that fails: reinstall from the saved APK (`adb install -r <apk>`), verify
   its SHA-256 against the recorded hash, then **stop** and report.
3. Never delete the journal, the backup or the logs during the test.

## Cleanup (after Rom accepts the result)

- Verify the test package is `ACTIVE` with the original APK path and version.
- Remove ephemeral transfers from `/data/local/tmp` and Termux's `tmp`,
  disclose them first, verify absence.
- Keep the plan, backup, journal and logs as evidence (serial redacted).
- Remove the isolated test catalogue copy only after the report is accepted.

## Go / No-Go

- [ ] Every precondition row filled and green.
- [ ] Rom has read this protocol and the stop criteria.
- [ ] Rom types both confirmations himself.
- [ ] No merge, tag or release is part of this test.

Rom's decision: `GO` / `NO-GO` `________` (date `________`).
