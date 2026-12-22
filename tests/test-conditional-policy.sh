#!/usr/bin/env bash
# Conditional-reversibility policy: refusal by default, reinforced
# confirmation, no protection bypass. ADB is a host-side mock; no device.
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
        printf 'package:com.example.a\n' ;;
    '-s TEST-SERIAL shell pm list packages -u --user 0')
        printf 'package:com.example.a\n' ;;
    '-s TEST-SERIAL shell pm list packages -d --user 0') printf '' ;;
    '-s TEST-SERIAL shell pm list packages -s --user 0') printf '' ;;
    '-s TEST-SERIAL shell pm list packages -3 --user 0') printf '' ;;
    '-s TEST-SERIAL shell pm path --user 0 '*)
        printf 'package:%s\n' "${MOCK_CODE_PATH:-/system/app/A/A.apk}" ;;
    '-s TEST-SERIAL shell test -e '*)
        [[ "${MOCK_CODE_EXISTS:-1}" == "1" ]] && exit 0
        exit 1 ;;
    '-s TEST-SERIAL shell pm uninstall '*)
        printf 'Success\n' ;;
    '-s TEST-SERIAL shell getprop ro.product.manufacturer') printf 'Samsung\n' ;;
    '-s TEST-SERIAL shell getprop ro.product.brand') printf 'samsung\n' ;;
    '-s TEST-SERIAL shell getprop ro.product.model') printf 'SM-S926B\n' ;;
    '-s TEST-SERIAL shell getprop ro.build.version.release') printf '16\n' ;;
    '-s TEST-SERIAL shell getprop ro.build.version.oneui') printf '8.0\n' ;;
    '-s TEST-SERIAL shell getprop ') printf '\n' ;;
    *) printf '\n' ;;
esac
MOCK
chmod +x "$MOCKBIN/adb"

cat > "$MOCKBIN/timeout" <<'MOCK'
#!/usr/bin/env bash
[[ "$1" == "--signal=TERM" ]] || exit 2
shift
case "$1" in
    --kill-after=1) shift; [[ "$1" == "1s" && "$2 $3" == "sh -c" ]] || exit 2; exit 0 ;;
    --kill-after=5) shift; [[ "$1" == "30s" ]] || exit 2; shift; exec "$@" ;;
    *) exit 2 ;;
esac
MOCK
chmod +x "$MOCKBIN/timeout"

export PATH="$MOCKBIN:$PATH"
unset ANDROID_SERIAL
export URAAM_TESTING=1
# shellcheck source=../uraam.sh
source "$ROOT/uraam.sh"

pause() { :; }
start_log() { LOGFILE="$TMP_DIR/test.log"; }
EXEC_TYPE="ADB"
BACKEND_SERIAL="TEST-SERIAL"
CURRENT_MODEL="SM-S926B"
LOGD_DIR="$TMP_DIR/logs"
URAAM_OPERATION_JOURNAL="$LOGD_DIR/active-operation.json"
URAAM_APPLY_LOCK="$LOGD_DIR/apply.lock"
mkdir -p "$LOGD_DIR"

CONFIGS_DIR="$TMP_DIR/configs"
mkdir -p "$CONFIGS_DIR"
cat > "$CONFIGS_DIR/Test.json" <<'JSON'
{"name":"test","description":"test","author":"test","version":"1.0","apps":[{"packageName":"com.example.a"}]}
JSON
UAD_METADATA_FILE="$TMP_DIR/uad_lists.json"
cat > "$UAD_METADATA_FILE" <<'JSON'
{"com.example.a": {"removal": "Recommended", "list": "Oem"}}
JSON

count_uninstall() { grep -c 'pm uninstall' "$MOCK_ADB_LOG" || true; }
reset_log() { : > "$MOCK_ADB_LOG"; }

run_debloat() { # confirmation
    printf '1\nu\n1\na\n%s\n' "$1" | uraam_debloat >"$TMP_DIR/out.log" 2>&1 || true
}

# 1. Writable APK: refused with the ordinary confirmation, warned by name.
reset_log
MOCK_CODE_PATH="/data/app/A/base.apk" run_debloat "APPLY 1"
[[ "$(count_uninstall)" -eq 0 ]] || fail "a conditional package was uninstalled with APPLY 1"
grep -q 'Conditional reversibility: com.example.a' "$TMP_DIR/out.log" ||
    fail "the conditional warning did not name the package"
grep -q 'APPLY 1 CONDITIONAL' "$TMP_DIR/out.log" ||
    fail "the reinforced confirmation was not requested"
pass "a conditional package is refused with the ordinary confirmation"

# 2. Writable APK: the reinforced phrase proceeds.
reset_log
MOCK_CODE_PATH="/data/app/A/base.apk" run_debloat "APPLY 1 CONDITIONAL"
[[ "$(count_uninstall)" -eq 1 ]] || fail "the reinforced confirmation did not apply"
pass "the reinforced CONDITIONAL confirmation applies a conditional package"

# 3. Read-only APK: the ordinary confirmation is enough.
reset_log
MOCK_CODE_PATH="/system/app/A/A.apk" run_debloat "APPLY 1"
[[ "$(count_uninstall)" -eq 1 ]] || fail "a guaranteed package was not applied with APPLY 1"
grep -q 'CONDITIONAL' "$TMP_DIR/out.log" && fail "a guaranteed package asked for CONDITIONAL"
pass "a guaranteed package keeps the ordinary confirmation"

# 4. Missing APK: refused whatever the confirmation.
reset_log
MOCK_CODE_PATH="/data/app/A/base.apk" MOCK_CODE_EXISTS=0 run_debloat "APPLY 1 CONDITIONAL"
[[ "$(count_uninstall)" -eq 0 ]] || fail "a package without APK code was uninstalled"
grep -q 'APK code missing for com.example.a' "$TMP_DIR/out.log" ||
    fail "the missing code was not named"
pass "a package without APK code is refused even with CONDITIONAL"
