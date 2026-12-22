# URAAM JSON API contract (frozen for the Rust spike)

Reference implementation: `uraam-api.sh` at `54fe068` (URAAM 5.3.0), read-only.
This document records the *actual* contract, including its ambiguities. The
Rust API must match it; differences are listed explicitly, never silently
aligned.

## Commands

Exactly one argument is required.

| Argument | Result |
|---|---|
| `device-info` | JSON device/backend identity, or a disconnected payload |
| `list-packages` | JSON inventory for Android user 0 |
| `package-info:<id>` | JSON metadata for one package |
| `-h`, `--help`, `help` | Plain-text usage on stdout, exit 0 |
| anything else | `{"status":"error","error":"Unsupported command. Use --help."}`, exit 2 |
| zero or several arguments | `{"status":"error","error":"Expected exactly one API command. Use --help for usage."}`, exit 2 |

`package-info:<id>` uses the dotted API grammar
`^[A-Za-z][A-Za-z0-9_]*(\.[A-Za-z0-9_]+)+$` (a later segment may start with a
digit, unlike the profile grammar; a single-segment identity is still refused
here). Invalid: `{"status":"error","error":"Invalid Android package identifier."}`, exit 2.

The *device inventory* grammar is wider: it accepts zero or more dotted
segments, because a real Android inventory contains framework identities such
as `package:android`. Inventory validity does not imply selectability or
mutability; see below.

The API is read-only: no debloat, install, restore, uninstall, disable, or
shell command is exposed. Unknown/mutating commands are refused with exit 2,
never ignored.

## Payloads

### device-info, connected

| Field | Type | Notes |
|---|---|---|
| `status` | `"connected"` | |
| `version` | string | `URAAM_VERSION` from the engine |
| `backend` | `"ADB"`, `"ROOT"`, `"SHIZUKU"` | |
| `serial` | string or null | null when the serial is empty (ROOT/SHIZUKU) |
| `model` | string | e.g. `Samsung SM-S926B (Android 16)` |
| `oem` | string | conservative family, `unknown` if not recognized |
| `rom` | object `{name, version}` | always an object when connected |

### device-info, disconnected

`{"status":"disconnected","version":"…","backend":null,"serial":null,"model":null,"oem":"unknown","rom":null}`,
exit 0.

### list-packages

| Field | Type | Notes |
|---|---|---|
| `status` | `"ok"` | |
| `backend`, `serial` | string, string or null | |
| `user` | number | always 0 |
| `count` | number | length of `packages` |
| `packages` | array of string | sorted, unique |
| `package_types` | object string → `"system"`/`"user"`/`"unknown"` | one key per package |
| `classification_available` | boolean | true iff no `unknown` |
| `system_count`, `user_count`, `unclassified_count` | number | sum equals `count` |
| `protected_packages` | array of string | additive extension: inventory entries URAAM protects (e.g. `android`) |

`system` and `user` subsets are best-effort: a failed subset query is treated
as empty, so its packages become `unknown`. A package present in both subsets
is also `unknown`.

`protected_packages` is the only additive field. The GUI decoder ignores
unknown keys and already accepts single-segment package identifiers, so it is
unchanged. The Bash fix was merged as PR #26 (`main` `5921acf`), so the
differential runs without any pre-merge normalization.

### package-info

| Field | Type | Notes |
|---|---|---|
| `status` | `"ok"` | |
| `package` | string | echoed request |
| `backend` | string | |
| `paths` | array of string | non-empty, validated absolute APK paths, input order |
| `version_name` | string or null | null when absent/empty |
| `version_code` | string or null | **string**, not a number |
| `requested_permissions` | array of string or null | null when the section is absent; `[]` when present but empty |
| `permissions_semantics` | `"requested_only_not_grant_status"` | |
| `components` | object with `activities`, `services`, `receivers`, `providers` | each array of string or null |
| `components_semantics` | `"entries_from_matching_dumpsys_sections_only"` | |
| `metadata_source` | `"dumpsys package"` | |
| `metadata_limited` | boolean | true only when dumpsys output exceeded the size limit |
| `read_only` | `true` | |

`components.*` is null when the dumpsys section is absent and `[]` when the
section exists but holds no valid entry. A failed dumpsys is non-fatal: paths
are still returned, metadata fields become null, and `metadata_limited` is
false unless the failure was a size limit.

## Errors and exit codes

Error payload: `{"status":"error","error":"<message>"}` only.

| Code | Meaning | Messages |
|---|---|---|
| 2 | usage / invalid command or package id | see above |
| 3 | engine unavailable / cannot load | `URAAM Bash engine not found: <path>`, `Could not load the URAAM Bash engine.` |
| 4 | no usable backend | `No active Android device backend is available.` |
| 5 | device data unavailable | inventory: `Android returned no reliable installed-package inventory.`; paths: `Android could not resolve this package or its APK paths exceeded the API limit.`, `Package is not installed for Android user 0, or Android returned an invalid APK path.` |
| 6 | inventory size limit | `Android package inventory exceeds the API size limit; no partial inventory was returned.` |
| 127 | jq missing | `{"status":"error","error":"jq is required"}` (no engine error path in Rust) |

## Rust real-transport notes

- `--adb` (the default when no fixture is configured) runs the fixed `adb`
  program only, through the closed `DeviceCommand` whitelist. Discovery is
  `adb devices` then `adb -s SERIAL get-state`.
- The serial is validated before use and is never written to a log or report.
- Per-command timeout: `URAAM_API_DEVICE_TIMEOUT`, same grammar as the Bash
  API (default 5 s, maximum 30 s). Output ceilings are the same as below.
- `URAAM_API_TIMING=1` prints `transport_us=<n>` on **stderr**; stdout is
  unchanged.
- Shizuku and root are not implemented. No new privilege path was requested.
- `ENGINE_VERSION` mirrors `URAAM_VERSION` from `uraam.sh` until packaging
  injects it.

## Size limits

Environment variables (same names in Rust), each accepting only a positive
decimal integer with no leading zero and no sign, at most the maximum;
anything else silently falls back to the default.

| Variable | Default | Maximum | Applies to |
|---|---:|---:|---|
| `URAAM_API_MAX_INVENTORY_BYTES` | 1 048 576 | 8 388 608 | stdout bytes of each `pm list packages` call |
| `URAAM_API_MAX_DUMPSYS_BYTES` | 2 097 152 | 8 388 608 | stdout bytes of `dumpsys package` |
| `URAAM_API_MAX_PATHS_BYTES` | 65 536 | 1 048 576 | stdout bytes of `pm path` |
| `URAAM_API_DEVICE_TIMEOUT` | 5 | 30 | transport timeout (Rust fixture: not applicable) |

A response of exactly the limit is accepted; limit + 1 is refused. The check
is on captured stdout bytes, before parsing; an oversized response wins over
a non-zero command status. stderr is discarded and never counted.

## Ambiguities recorded, not fixed

1. `version` may be an empty string if `URAAM_VERSION` is empty; the GUI
   rejects it. Real engine versions are non-empty.
2. `serial` is `null` for ROOT/SHIZUKU but a string for ADB.
3. `package-info` `version_code` is a string, so consumers must not treat it as
   a number.
4. `metadata_limited` is true only for size-limit failures, not for a generic
   dumpsys failure that also loses metadata.
5. `requested_permissions`/`components.*` distinguish "absent" (null) from
   "present but empty" ([]).
6. `list-packages` classification is best-effort and can silently degrade to
   `unknown`.
7. `device-info` connected always has a `rom` object; disconnected has `rom:
   null` and `model: null`.
8. The error payload carries no version or backend.
9. Exit code 127 is specific to a missing jq in the Bash implementation; the
   Rust API has no jq dependency and no equivalent path.
10. The Bash API's output is produced by jq and may escape strings differently
    from serde_json; consumers must compare parsed JSON, not raw text.
11. APK path validation is a whitelist of characters; a path containing a
    space or a non-ASCII character is silently dropped, even if Android
    returned it.
12. `pm path` output is line-oriented; CRLF lines are dropped because `\r`
    is not in the path whitelist.
13. The real S24+ inventory contains `package:android`. Before the fix, the
    whole inventory was refused (code 5). The inventory grammar now accepts
    it, `is_whitelisted` reserves it, and `protected_packages` reports it.
14. A transport that changes a device property between two reads is refused by
    the Rust identity guard (code 5), while the Bash API would emit mixed
    metadata. This is a deliberate stricter divergence, never permissive.
