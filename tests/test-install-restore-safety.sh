#!/usr/bin/env bash
# Security-parity regression tests for APK installation and package restoration.
# ADB, su, rish and timeout are host-side mocks; no device is touched.
set -euo pipefail

ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
TMP_DIR="$(mktemp -d)"
trap 'rm -rf -- "$TMP_DIR"' EXIT

fail() { printf 'FAIL: %s\n' "$*" >&2; exit 1; }
pass() { printf 'PASS: %s\n' "$*"; }

export MOCK_ADB_LOG="$TMP_DIR/adb.log"
: > "$MOCK_ADB_LOG"
MOCKBIN="$TMP_DIR/mockbin"
mkdir -p "$MOCKBIN"

cat > "$MOCKBIN/adb" <<'MOCK'
#!/usr/bin/env bash
printf '%s\n' "$*" >> "$MOCK_ADB_LOG"
case "$*" in
    devices) printf 'List of devices attached\nTEST-SERIAL\tdevice\n' ;;
    '-s TEST-SERIAL get-state') printf 'device\n' ;;
    '-s TEST-SERIAL shell pm list packages --user 0')
        printf 'package:com.example.one\npackage:com.example.two\n' ;;
    '-s TEST-SERIAL shell dumpsys package '*)
        package="${!#}"
        if [[ "$package" == "${MOCK_CODE_MISSING_PACKAGE:-}" ]]; then
            printf '  codePath=/data/app/gone/base.apk\n'
        elif [[ "$package" == "${MOCK_CODE_NO_PATH_PACKAGE:-}" ]]; then
            printf '  Package [%s]:\n' "$package"
        else
            printf '  codePath=/system/app/Ok/Ok.apk\n'
        fi ;;
    '-s TEST-SERIAL shell test -e '*)
        path="${!#}"
        [[ "$path" == "/data/app/gone/base.apk" ]] && exit 1
        exit 0 ;;
    '-s TEST-SERIAL shell pm install-existing --user 0 '*)
        [[ "${MOCK_RESTORE_SLEEP:-0}" == "1" ]] && sleep 2
        package="${!#}"
        if [[ "${MOCK_RESTORE_FAIL:-}" == "$package" ]]; then
            printf 'Failure [not installed for 0]\n' >&2
            exit 1
        fi
        printf 'Success\n' ;;
    *' install '*)
        if [[ "${MOCK_INSTALL_FAIL:-0}" == "1" ]]; then
            printf 'Failure [INSTALL_FAILED_INVALID_APK]\n' >&2
            exit 1
        fi
        printf 'Success\n' ;;
    '-s TEST-SERIAL shell getprop ro.product.manufacturer') printf '%s\n' "${MOCK_MANUFACTURER:-TestCo}" ;;
    '-s TEST-SERIAL shell getprop ro.product.model') printf '%s\n' "${MOCK_MODEL:-TestPhone}" ;;
    '-s TEST-SERIAL shell getprop ro.build.version.release') printf '15\n' ;;
    '-s TEST-SERIAL shell getprop '*) printf '\n' ;;
    *) printf '\n' ;;
esac
MOCK

cat > "$MOCKBIN/timeout" <<'MOCK'
#!/usr/bin/env bash
[[ "$1" == "--signal=TERM" ]] || exit 2
shift
case "$1" in
    --kill-after=1)
        shift
        [[ "$1" == "1s" && "$2 $3" == "sh -c" ]] || exit 2
        exit 0
        ;;
    --kill-after=5)
        shift
        [[ "$1" == "30s" ]] || exit 2
        shift
        [[ "${MOCK_TIMEOUT_MODE:-success}" != "expire" ]] || exit 124
        exec "$@"
        ;;
    *) exit 2 ;;
esac
MOCK

cat > "$MOCKBIN/su" <<'MOCK'
#!/usr/bin/env bash
[[ "$1" == "-c" && -n "${2:-}" ]] || exit 2
exec bash -c "$2"
MOCK

cat > "$MOCKBIN/rish" <<'MOCK'
#!/usr/bin/env bash
[[ "$1" == "-c" && -n "${2:-}" ]] || exit 2
exec bash -c "$2"
MOCK

chmod +x "$MOCKBIN"/*
export PATH="$MOCKBIN:$PATH"
unset ANDROID_SERIAL

export URAAM_TESTING=1
# shellcheck source=../uraam.sh
source "$ROOT/uraam.sh"

pause() { :; }
start_log() { LOGFILE="$TMP_DIR/test.log"; }
EXEC_TYPE="ADB"
BACKEND_SERIAL="TEST-SERIAL"
CURRENT_MODEL="TestPhone"

APP_DIR="$TMP_DIR/apps"
BACKUPS_DIR="$TMP_DIR/backups"
LOGR_DIR="$TMP_DIR/logs"
LOGD_DIR="$TMP_DIR/logs/debloat"
URAAM_OPERATION_JOURNAL="$LOGD_DIR/active-operation.json"
URAAM_APPLY_LOCK="$LOGD_DIR/apply.lock"
mkdir -p "$APP_DIR" "$BACKUPS_DIR" "$LOGR_DIR" "$LOGD_DIR"
printf 'apk' > "$APP_DIR/fixture.apk"
cat > "$BACKUPS_DIR/restore.json" <<'JSON'
{"name":"restore","apps":[{"packageName":"com.example.one"},{"packageName":"com.example.two"}]}
JSON

count_install_existing() { grep -c 'pm install-existing' "$MOCK_ADB_LOG" || true; }
count_apk_install() { grep -c ' install ' "$MOCK_ADB_LOG" || true; }
reset_log() { : > "$MOCK_ADB_LOG"; }

# 1. No -g by default.
reset_log
GRANT_ALL_PERMISSIONS=false
install_one_apk "$APP_DIR/fixture.apk" >/dev/null
grep -q ' install -r ' "$MOCK_ADB_LOG" || fail "APK install did not run"
grep -q -- ' -g' "$MOCK_ADB_LOG" && fail "APK install granted all permissions by default"
pass "APK installation does not pass -g by default"

# 2. Explicit opt-in still grants -g.
reset_log
GRANT_ALL_PERMISSIONS=true
install_one_apk "$APP_DIR/fixture.apk" >/dev/null
grep -q ' install -r -g ' "$MOCK_ADB_LOG" || fail "explicit -g opt-in was ignored"
GRANT_ALL_PERMISSIONS=false
pass "APK installation passes -g only after explicit opt-in"

# 3. Host-side commands are bounded.
export MOCK_TIMEOUT_MODE=expire
if run_host_bounded adb -s TEST-SERIAL install -r "$APP_DIR/fixture.apk" >/dev/null 2>&1; then
    fail "a host command exceeding its timeout was reported as successful"
fi
[[ "$HOST_COMMAND_TIMED_OUT" -eq 1 ]] || fail "host timeout was not recorded"
unset MOCK_TIMEOUT_MODE
pass "host-side APK installation is bounded by the device timeout"

# 4. Restore is bounded and stops the batch on a timeout.
reset_log
export MOCK_TIMEOUT_MODE=expire
output="$(uraam_restore <<< $'1\ny' 2>&1)"
unset MOCK_TIMEOUT_MODE
[[ "$(count_install_existing)" -eq 0 ]] || fail "restore sent a command after the timeout"
grep -qi 'Code check timed out' <<< "$output" || fail "restore did not report the code-check timeout"
pass "restore times out and stops the batch"

# 5. Restore reports the cause returned by Android.
reset_log
export MOCK_RESTORE_FAIL=com.example.one
output="$(uraam_restore <<< $'1\ny' 2>&1)"
unset MOCK_RESTORE_FAIL
grep -qF 'Failure [not installed for 0]' <<< "$output" || fail "restore hid the Android error: $output"
[[ "$(count_install_existing)" -eq 2 ]] || fail "restore did not continue to the next package"
pass "restore reports the known error cause"

# 6. Restore aborts when the device identity changed before the batch.
reset_log
output="$(
    verify_device_identity() { return 1; }
    uraam_restore <<< $'1\ny' 2>&1 || true
)"
[[ "$(count_install_existing)" -eq 0 ]] || fail "restore ran despite an identity change"
grep -qi 'identity changed' <<< "$output" || fail "restore did not explain the identity abort"
pass "restore aborts when the device identity changed"

# 7. APK batch aborts when the device identity changed.
reset_log
output="$(
    verify_device_identity() { return 1; }
    uraam_installer <<< $'y\nn' 2>&1 || true
)"
[[ "$(count_apk_install)" -eq 0 ]] || fail "APK batch ran despite an identity change"
grep -qi 'identity changed' <<< "$output" || fail "APK batch did not explain the identity abort"
pass "APK batch aborts when the device identity changed"

# 8. APK failures report the cause returned by ADB.
reset_log
export MOCK_INSTALL_FAIL=1
output="$(uraam_installer <<< $'y\nn' 2>&1)"
unset MOCK_INSTALL_FAIL
grep -qF 'INSTALL_FAILED_INVALID_APK' <<< "$output" || fail "APK installer hid the ADB error"
pass "APK installer reports the known error cause"

# 9. Restore refuses while another mutation holds the shared lock.
reset_log
mkdir -p "$LOGD_DIR"
(
    exec {holder_fd}>"$URAAM_APPLY_LOCK"
    flock -n "$holder_fd" || exit 1
    : > "$TMP_DIR/lock-held"
    sleep 30
) &
holder_pid=$!
for _ in $(seq 1 100); do [[ -e "$TMP_DIR/lock-held" ]] && break; sleep 0.05; done
[[ -e "$TMP_DIR/lock-held" ]] || fail "lock holder did not start"
output="$(uraam_restore <<< $'1\ny' 2>&1 || true)"
[[ "$(count_install_existing)" -eq 0 ]] || fail "restore ran while the lock was held"
grep -q 'holds the device lock' <<< "$output" || fail "restore did not report the held lock: $output"
kill "$holder_pid" 2>/dev/null || true
wait "$holder_pid" 2>/dev/null || true
pass "restore refuses while another mutation holds the shared lock"

# 10. Restore refuses a pending journal, for both pending states, and keeps it.
for pending in started uncertain; do
    reset_log
    jq -n --arg state "$pending" '{version:1,state:$state,timestamp:"2026-01-01T00:00:00Z",backend:"ADB",serial:"TEST-SERIAL",model:"TestPhone",action:"uninstall",package:"com.example.one",index:1,total:1}' > "$URAAM_OPERATION_JOURNAL"
    output="$(uraam_restore <<< $'1\ny\nNO' 2>&1 || true)"
    [[ "$(count_install_existing)" -eq 0 ]] || fail "restore ran with a $pending journal"
    [[ -f "$URAAM_OPERATION_JOURNAL" ]] || fail "restore removed the $pending journal"
    grep -qi 'Unfinished operation' <<< "$output" || fail "restore did not report the $pending journal: $output"
done
rm -f "$URAAM_OPERATION_JOURNAL"
pass "restore refuses and keeps a pending operation journal"

# 11. Apply cannot take the lock while a restore batch runs.
reset_log
MOCK_RESTORE_SLEEP=1 uraam_restore <<< $'1\ny' >/dev/null 2>&1 &
restore_pid=$!
for _ in $(seq 1 100); do grep -q 'install-existing' "$MOCK_ADB_LOG" 2>/dev/null && break; sleep 0.05; done
if acquire_apply_lock; then
    release_apply_lock
    kill "$restore_pid" 2>/dev/null || true
    wait "$restore_pid" 2>/dev/null || true
    fail "apply acquired the lock during a restore batch"
fi
wait "$restore_pid" || true
pass "apply is excluded while a restore batch holds the lock"

# 12. The APK installer refuses while the lock is held.
reset_log
: > "$MOCK_ADB_LOG"
(
    exec {holder_fd}>"$URAAM_APPLY_LOCK"
    flock -n "$holder_fd" || exit 1
    : > "$TMP_DIR/lock-held-2"
    sleep 30
) &
holder_pid=$!
for _ in $(seq 1 100); do [[ -e "$TMP_DIR/lock-held-2" ]] && break; sleep 0.05; done
output="$(uraam_installer <<< $'y\nn' 2>&1 || true)"
[[ "$(count_apk_install)" -eq 0 ]] || fail "installer ran while the lock was held"
grep -q 'holds the device lock' <<< "$output" || fail "installer did not report the held lock: $output"
kill "$holder_pid" 2>/dev/null || true
wait "$holder_pid" 2>/dev/null || true
pass "APK installer refuses while another mutation holds the shared lock"

# 9. Restore refuses one missing APK and still restores the next package.
reset_log
export MOCK_CODE_MISSING_PACKAGE=com.example.one
output="$(uraam_restore <<< $'1\ny' 2>&1)"
unset MOCK_CODE_MISSING_PACKAGE
[[ "$(count_install_existing)" -eq 1 ]] || fail "restore did not continue after a missing APK"
grep -q 'APK_MISSING (/data/app/gone/base.apk)' <<< "$output" || fail "restore did not name APK_MISSING: $output"
grep -q 'pm install-existing --user 0 com.example.two' "$MOCK_ADB_LOG" || fail "restore skipped the next package"
pass "restore refuses a package whose APK code is gone and continues"

# 10. Restore refuses a package with no recorded code path.
reset_log
export MOCK_CODE_NO_PATH_PACKAGE=com.example.one
output="$(uraam_restore <<< $'1\ny' 2>&1)"
unset MOCK_CODE_NO_PATH_PACKAGE
[[ "$(count_install_existing)" -eq 1 ]] || fail "restore attempted a package with no code path"
grep -q 'APK_MISSING (no code path recorded)' <<< "$output" || fail "restore did not name the missing code path: $output"
pass "restore refuses a package with no recorded code path"
