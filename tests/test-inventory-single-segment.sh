#!/usr/bin/env bash
# Regression tests for single-segment identities in the device inventory.
#
# The real S24+ inventory contains "package:android". The inventory grammar
# must accept it (it is a valid Android identity), while the profile grammar
# stays strict and URAAM protection keeps it non-selectable and non-mutable.
set -uo pipefail

ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT
mkdir -p "$TMP_DIR/mockbin"

cat > "$TMP_DIR/mockbin/adb" <<'MOCK'
#!/usr/bin/env bash
case "$*" in
    devices)
        printf 'List of devices attached\nTEST-SERIAL\tdevice\n'
        ;;
    '-s TEST-SERIAL get-state')
        printf 'device\n'
        ;;
    '-s TEST-SERIAL shell pm list packages --user 0')
        if [[ "${MOCK_INVENTORY:-valid}" == "malformed" ]]; then
            printf 'package:android\nunexpected truncated output\n'
        else
            printf 'package:android\npackage:com.example.alpha\npackage:com.example.beta\n'
        fi
        ;;
    '-s TEST-SERIAL shell pm list packages -s --user 0')
        printf 'package:android\npackage:com.example.system\n'
        ;;
    '-s TEST-SERIAL shell pm list packages -3 --user 0')
        printf 'package:com.example.alpha\npackage:com.example.beta\n'
        ;;
    '-s TEST-SERIAL shell pm path --user 0 com.example.alpha')
        printf 'package:/data/app/com.example.alpha/base.apk\n'
        ;;
    '-s TEST-SERIAL shell dumpsys package com.example.alpha')
        printf 'Package [com.example.alpha]:\n    versionName=1.0\n'
        ;;
    '-s TEST-SERIAL shell getprop '*)
        printf '\n'
        ;;
    *)
        printf 'Unexpected mocked ADB call: %s\n' "$*" >&2
        exit 2
        ;;
esac
MOCK
chmod +x "$TMP_DIR/mockbin/adb"

pass=0
fail=0
pass_test() { pass=$((pass + 1)); printf 'PASS: %s\n' "$1"; }
fail_test() { fail=$((fail + 1)); printf 'FAIL: %s\n' "$1"; }

export PATH="$TMP_DIR/mockbin:$PATH"
export ANDROID_SERIAL=TEST-SERIAL
export URAAM_TESTING=1
# shellcheck source=/dev/null
source "$ROOT/uraam.sh" >/dev/null 2>&1
EXEC_TYPE="ADB"
BACKEND_SERIAL="TEST-SERIAL"

# --- protection rules -------------------------------------------------------
is_whitelisted android && pass_test "android is protected" || fail_test "android is protected"
is_whitelisted unknownframework && pass_test "unknown single-segment identity is reserved" || fail_test "unknown single-segment identity is reserved"
is_whitelisted nfc && pass_test "single-segment nfc is reserved" || fail_test "single-segment nfc is reserved"
if is_whitelisted com.example.alpha; then fail_test "ordinary app is not protected"; else pass_test "ordinary app is not protected"; fi
is_whitelisted com.android.systemui.overlay && pass_test "existing pattern protection is unchanged" || fail_test "existing pattern protection is unchanged"

# --- inventory grammar ------------------------------------------------------
inventory="$(device_package_list active 2>/dev/null)"
[[ "$inventory" == *"android"* ]] && pass_test "device inventory accepts package:android" || fail_test "device inventory accepts package:android"
[[ "$inventory" == *"com.example.alpha"* ]] && pass_test "device inventory keeps ordinary packages" || fail_test "device inventory keeps ordinary packages"

MOCK_INVENTORY=malformed
export MOCK_INVENTORY
if device_package_list active >/dev/null 2>&1; then
    fail_test "one malformed line still rejects the whole inventory"
else
    pass_test "one malformed line still rejects the whole inventory"
fi
unset MOCK_INVENTORY

# --- profile grammar is not widened ----------------------------------------
cat > "$TMP_DIR/profile-single.json" <<'JSON'
{"name":"x","description":"d","author":"a","version":"1","apps":[{"packageName":"android"}]}
JSON
if load_packages_from_json "$TMP_DIR/profile-single.json" >/dev/null 2>&1; then
    fail_test "a profile still cannot name a single-segment identity"
else
    pass_test "a profile still cannot name a single-segment identity"
fi

cat > "$TMP_DIR/profile-valid.json" <<'JSON'
{"name":"x","description":"d","author":"a","version":"1","apps":[{"packageName":"com.example.alpha"}]}
JSON
if load_packages_from_json "$TMP_DIR/profile-valid.json" >/dev/null 2>&1; then
    pass_test "a normal profile still loads"
else
    fail_test "a normal profile still loads"
fi

# --- API payload ------------------------------------------------------------
packages_json="$(bash "$ROOT/uraam-api.sh" list-packages 2>/dev/null)"
if jq -e '
    .status == "ok" and
    .count == 3 and
    (.packages | index("android") != null) and
    .protected_packages == ["android"] and
    .package_types["android"] == "system" and
    .system_count == 1 and
    .user_count == 2 and
    .unclassified_count == 0 and
    .classification_available == true
' <<< "$packages_json" >/dev/null 2>&1; then
    pass_test "list-packages reports android and its protection"
else
    fail_test "list-packages reports android and its protection"
fi

if bash "$ROOT/uraam-api.sh" package-info:android >/dev/null 2>&1; then
    fail_test "package-info keeps its dotted grammar"
else
    pass_test "package-info keeps its dotted grammar"
fi

printf '\n%d passed, %d failed\n' "$pass" "$fail"
(( fail == 0 ))
