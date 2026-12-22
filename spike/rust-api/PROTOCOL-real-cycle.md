# Real full-cycle test protocol (Rust apply → Rust restore), system package

Status: **prepared for the last real cycle on the final candidate, submitted
for Rom's explicit agreement; not executed**. The candidate is the head of
`spike/rust-apply` after the qualification commit (reported in the delivery
report; engine code unchanged since the last full differential replay). Bash
stays the production reference, and nothing here runs without Rom's explicit
confirmation.

Previous attempt: the dedicated data APK could not be restored because a
per-user uninstall deleted its code. That failure is kept as is
(`install-existing` only restores while the APK code survives). This protocol
therefore uses a **system package whose APK lives on a read-only partition**,
where the code provably survives.

## Candidate

- Package: `com.samsung.android.app.dofviewer` (Advanced, system priv-app).
- Catalogue: the pinned production `Configs/uad/uad_lists.json` with
  `Configs/uad/source.json`; **no test catalogue** is needed or used.
- APK (last observed): `/system/priv-app/DualOutFocusViewer_V/DualOutFocusViewer_V.apk`,
  versionName 11.0.25, versionCode 1102500000.
- Rom may name another package; every field below is then re-verified.

## Why the APK code persists (proved before any mutation)

| Property | Command | Expected | Filled |
|---|---|---|---|
| APK path exists on a read-only partition | `pm path --user 0 <pkg>` | `/system/...`, mounted read-only | `________` |
| Partition is read-only | `mount \| grep ' /system '` | `ro,` | `________` |
| Code path exists | `dumpsys package <pkg> \| grep codePath=` + `adb shell ls -l <path>` | one existing file | `________` |
| Present in full inventory | `pm list packages -u --user 0` | contains it | `________` |
| Active, not disabled | `pm list packages --user 0`, `-d` | active, not disabled | `________` |
| Version | `dumpsys package <pkg>` | versionName `________` | `________` |
| Engine verdict | `uraam-plan ... --adb` operation `reversibility` | `guaranteed` | `________` |

A `guaranteed` verdict means the APK is on a read-only partition: a per-user
uninstall cannot delete it, so the restore has its code. It guarantees **APK
code persistence only**: it does not guarantee that `install-existing`
succeeds, and it promises nothing about application data.

## Preconditions

| Check | Expected | Filled |
|---|---|---|
| Device identity (model, OEM, ROM) via `uraam-plan` | SM-S926B, One UI, ADB | `________` |
| Serial never reported | all outputs redacted | `________` |
| Fresh Rust backup (`uraam-backup create --adb --catalogue Configs/uad/uad_lists.json`) | created, verified, 0600 | `________` |
| One-operation plan (`uraam-plan --adb --profile ... --selection 1`) | 1 operation, uninstall, reversibility guaranteed | `________` |
| Journal known and archived (`Logs/debloat/active-operation.json`) | absent or archived | `________` |
| Lock free (`flock -n Logs/debloat/apply.lock true`) | exit 0 | `________` |
| Rom present | yes | `________` |

## Operation 1: apply (`APPLY 1`)

```bash
uraam-apply --plan <plan.json> --backup <backup.json> \
  --catalogue Configs/uad/uad_lists.json \
  --adb --confirm "APPLY 1" \
  --journal Logs/debloat/active-operation.json --lock Logs/debloat/apply.lock
```

Before asking: print the plan (including `reversibility`), the backup path and
hash, the journal state and the lock state. **Rom types `APPLY 1` himself.**

Independent verification after:

```bash
pm list packages --user 0 | grep -x package:<pkg>   # absent
pm list packages -u --user 0 | grep -x package:<pkg> # present
pm list packages -d --user 0 | grep -x package:<pkg> # absent
pm path --user 0 <pkg>                               # empty
adb shell ls -l <apk>                                # still exists (read-only)
```

Record: before `________`, after `________`, journal `________` (expected
`cleared`), report `device_mutation.status` `________` (expected `confirmed`
with the package named).

## Operation 2: restore (`RESTORE 1`)

The restoration list must contain the package with its code path available.
Build it from the post-uninstall state (or narrow a full backup to the package)
and verify its integrity. Then:

```bash
uraam-backup guarded --backup <restoration-list.json> \
  --catalogue Configs/uad/uad_lists.json --adb \
  --confirm "RESTORE 1" \
  --journal Logs/debloat/active-operation.json --lock Logs/debloat/apply.lock
```

**Rom types `RESTORE 1` himself.**

Independent verification:

```bash
pm list packages --user 0 | grep -x package:<pkg>   # present
pm path --user 0 <pkg>                               # same APK path
dumpsys package <pkg> | grep versionName=            # same version
pm list packages -d --user 0 | grep -x package:<pkg> # absent
```

Record: final state `________`, APK path `________`, version `________`,
journal events `________` (restore `started` with
`package_before UNINSTALLED_FOR_USER`, `cleared` with `package_after ACTIVE`),
report `device_mutation.status` `________` (expected `confirmed`).

## Stop criteria (any one: stop, report, no retry)

- journal `uncertain` or `started` at the end of either operation;
- state read failure, state mismatch, timeout, disconnection, truncated output;
- device identity changed;
- package not `UNINSTALLED_FOR_USER` after apply, not `ACTIVE` after restore;
- APK path or version different after restore;
- lock held by another process;
- catalogue hash or revision different from the pinned one;
- reversibility verdict not `guaranteed` before apply.

No automatic retry and no second attempt without a new Go from Rom and a
manual journal reconciliation.

## Return net

1. `pm install-existing --user 0 <pkg>`.
2. If it fails: reinstall from the saved APK (`adb install -r`, hash verified)
   for a data app, or report a system package that cannot be restored.
3. Never delete the journal, the backup or the logs during the test.

## Cleanup (after Rom accepts the result)

- Verify the package is `ACTIVE` with the original APK path and version.
- Disclose and remove every ephemeral transfer, verify absence.
- Keep plan, backup, journal and logs as evidence (serial redacted).
- No test catalogue exists in this protocol; if one is introduced anyway,
  remove it and verify its absence.

## Data vs package state

The backup is a restoration list of package names. It restores package state
(and, for a kept data directory, whatever Android preserved). **No app-data
recovery is promised or tested**, and an APK backup is never equated with an
app-data backup.

## Go / No-Go

- [ ] Every row above filled and green.
- [ ] Rom has read this protocol and the stop criteria.
- [ ] Rom types both confirmations himself.
- [ ] No merge, tag or release is part of this test.

Rom's decision: `GO` / `NO-GO` `________` (date `________`).
