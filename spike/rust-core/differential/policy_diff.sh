#!/usr/bin/env bash
# Differential test: Bash engine oracle vs the Rust policy core.
#
# This harness may use Bash because it *is* the oracle. The Rust binary never
# invokes Bash. Covers:
#   1. is_whitelisted vs uraam-core is-protected on a generated corpus
#   2. uad_metadata_for_package risk labels vs uraam-core classify
#      (real catalogue, a synthetic malformed catalogue, absent packages)
#   3. load_packages_from_json vs uraam-core load-profile on all 31 profiles
#
# The interactive selection parser is not driven here (it has no standalone
# function in the engine); it is covered by native Rust unit tests.

set -uo pipefail

HERE="$(cd -P "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO="$(cd -P "$HERE/../../.." && pwd)"
RUST="${URAAM_CORE_BIN:-$REPO/spike/rust-core/target/release/uraam-core}"
UAD="$REPO/Configs/uad/uad_lists.json"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

failures=0

export URAAM_TESTING=1 NO_COLOR=1
# Default is the branch's engine. Point URAAM_BASH_ENGINE at the separate Bash
# fix checkout to verify the corrected inventory/protection rules; against
# un-fixed main the single-segment protection cases are expected to differ.
ENGINE="${URAAM_BASH_ENGINE:-$REPO/uraam.sh}"
# shellcheck source=/dev/null
source "$ENGINE"

if [[ ! -x "$RUST" ]]; then
    echo "missing Rust binary: $RUST (run cargo build --release)" >&2
    exit 2
fi

# ---------------------------------------------------------------------------
# 1. Safety protection
# ---------------------------------------------------------------------------
corpus="$TMP/corpus"
: > "$corpus"
for p in "${SAFETY_WHITELIST[@]}"; do
    printf '%s\n' "$p" "$p.x" "$p.x.y" "x.$p" "${p}X" "${p}2" "x${p}" "x.${p}.y"
done >> "$corpus"
cat >> "$corpus" <<'EOF'
android
android.x
com.android.providers.settings
com.android.providers.settingsX
com.android.providers.settings.overlay
com.android.providers.telephonyX.overlay
com.android.emergencyXoverlay
com.android.systemuiX
com.android.other.overlay
x.telephony
x.telephonyFoo.bar
x.telecom
x.telecom2
x.ims
x.imsservice
x.ril
x.bluetooth
x.bluetoothagent
x.nfc
com.samsung.android.knox.attestation
com.samsung.android.knox.kpecore.foo
com.samsung.android.knox.attestationX
EOF

vocab=(com android providers settings telephony media telecom ims imsservice ril telephonyX bluetooth nfc overlay knox samsung attestation kpecore systemui permissioncontroller emergency setupwizard keyguard foo 2bar X x-y _a)
seed=42
for _ in $(seq 1 1200); do
    seed=$(( (seed * 1103515245 + 12345) & 0x7fffffff ))
    n=$(( seed % 5 + 1 ))
    value=""
    for _ in $(seq 1 "$n"); do
        seed=$(( (seed * 1103515245 + 12345) & 0x7fffffff ))
        segment=${vocab[$((seed % ${#vocab[@]}))]}
        if [[ -z "$value" ]]; then value=$segment; else value="$value.$segment"; fi
    done
    printf '%s\n' "$value"
done >> "$corpus"

mapfile -t corpus_packages < "$corpus"
"$RUST" is-protected "${corpus_packages[@]}" > "$TMP/protection.out" || {
    echo "is-protected failed" >&2
    exit 2
}
declare -A rust_protected=()
while IFS=$'\t' read -r pkg flag _match; do
    rust_protected["$pkg"]=$flag
done < "$TMP/protection.out"

protection_cases=0
protection_mismatches=0
for pkg in "${corpus_packages[@]}"; do
    protection_cases=$((protection_cases + 1))
    if is_whitelisted "$pkg"; then expected=1; else expected=0; fi
    observed=${rust_protected[$pkg]:-missing}
    if [[ "$observed" != "$expected" ]]; then
        protection_mismatches=$((protection_mismatches + 1))
        (( protection_mismatches <= 20 )) && printf 'PROTECTION MISMATCH %q: bash=%s rust=%s\n' "$pkg" "$expected" "$observed"
    fi
done
echo "== protection differential =="
echo "cases: $protection_cases, mismatches: $protection_mismatches"
(( protection_mismatches == 0 )) || failures=$((failures + 1))

# ---------------------------------------------------------------------------
# 2. Risk classification
# ---------------------------------------------------------------------------
# UAD_METADATA_FILE is normally set by the engine's path resolution.
UAD_METADATA_FILE="$UAD"
synthetic="$TMP/synthetic.json"
cat > "$synthetic" <<'EOF'
{
  "syn.good": {"removal": "Recommended", "list": "Oem"},
  "syn.adv": {"removal": "Advanced", "list": "Oem"},
  "syn.exp": {"removal": "Expert", "list": "Oem"},
  "syn.unsafe": {"removal": "Unsafe", "list": "Oem"},
  "syn.missing": {"list": "Oem"},
  "syn.null": {"removal": null},
  "syn.number": {"removal": 3},
  "syn.lower": {"removal": "recommended"},
  "syn.array": {"removal": ["Recommended"]},
  "syn.string": "not an object"
}
EOF

# Stratified sample of the real catalogue (80 per removal label), plus the
# synthetic entries and one absent package.
jq -r 'to_entries | sort_by(.value.removal) | group_by(.value.removal) | .[] | .[0:80][] | .key' "$UAD" > "$TMP/real-sample"
{
    cat "$TMP/real-sample"
    jq -r 'keys[]' "$synthetic"
    echo "com.example.absent"
} | sort -u > "$TMP/risk-candidates"

# The Rust CLI classifies profile-grammar IDs from a device inventory, so keep
# only IDs that both grammars accept and that are not protected.
profile_grammar='^[A-Za-z][A-Za-z0-9_]*(\.[A-Za-z][A-Za-z0-9_]*)+$'
inventory_grammar='^[A-Za-z][A-Za-z0-9_]*(\.[A-Za-z0-9_]+)+$'
: > "$TMP/risk-packages"
: > "$TMP/installed"
excluded=0
while IFS= read -r pkg; do
    [[ "$pkg" =~ $profile_grammar && "$pkg" =~ $inventory_grammar ]] || { excluded=$((excluded + 1)); continue; }
    is_whitelisted "$pkg" && { excluded=$((excluded + 1)); continue; }
    printf '%s\n' "$pkg" >> "$TMP/risk-packages"
    printf 'package:%s\n' "$pkg" >> "$TMP/installed"
done < "$TMP/risk-candidates"
mapfile -t risk_packages < "$TMP/risk-packages"

check_risk() {
    local catalogue="$1" label="$2"
    UAD_METADATA_FILE="$catalogue"
    "$RUST" classify --catalogue "$catalogue" --installed "$TMP/installed" "${risk_packages[@]}" > "$TMP/rust-risk" || return 2
    declare -A rust_verdict=()
    while IFS=$'\t' read -r pkg verdict risk; do
        case "$verdict" in
            SELECTABLE) rust_verdict["$pkg"]="$verdict $risk" ;;
            *) rust_verdict["$pkg"]="$verdict" ;;
        esac
    done < "$TMP/rust-risk"

    local cases=0 mismatches=0 pkg metadata risk expected
    for pkg in "${risk_packages[@]}"; do
        cases=$((cases + 1))
        metadata="$(uad_metadata_for_package "$pkg")"
        IFS=$'\t' read -r risk _ _ <<< "$metadata"
        case "$risk" in
            Recommended|Advanced|Expert) expected="SELECTABLE $risk" ;;
            Unsafe) expected="BLOCKED_UNSAFE" ;;
            *) expected="BLOCKED_UNKNOWN" ;;
        esac
        if [[ "${rust_verdict[$pkg]:-missing}" != "$expected" ]]; then
            mismatches=$((mismatches + 1))
            (( mismatches <= 20 )) && printf 'RISK MISMATCH [%s] %s: bash=%q rust=%q\n' "$label" "$pkg" "$expected" "${rust_verdict[$pkg]:-missing}"
        fi
    done
    echo "== risk differential ($label) =="
    echo "cases: $cases, mismatches: $mismatches"
    (( mismatches == 0 )) || failures=$((failures + 1))
}

echo "== risk sample =="
echo "candidates: $(wc -l < "$TMP/risk-candidates"), compared: ${#risk_packages[@]}, excluded (grammar/protected): $excluded"
check_risk "$UAD" "real catalogue"
check_risk "$synthetic" "synthetic catalogue"

# ---------------------------------------------------------------------------
# 3. Profile loading
# ---------------------------------------------------------------------------
mapfile -t profiles < <(find "$REPO/Configs/debloat" -maxdepth 1 -type f -name '*.json' | sort)
bash_load="$TMP/bash-load"
: > "$bash_load"
for f in "${profiles[@]}"; do
    PACKAGES=()
    if load_packages_from_json "$f" >/dev/null 2>&1; then
        list="$(printf '%s\n' "${PACKAGES[@]}" | paste -sd, -)"
        printf '%s\tOK\t%s\n' "$f" "$list" >> "$bash_load"
    else
        printf '%s\tERROR\t\n' "$f" >> "$bash_load"
    fi
done
"$RUST" load-profile "${profiles[@]}" > "$TMP/rust-load" 2>/dev/null
load_cases=0
load_mismatches=0
while IFS=$'\t' read -r path expected expected_list; do
    load_cases=$((load_cases + 1))
    observed_line="$(awk -F'\t' -v p="$path" '$1 == p { print }' "$TMP/rust-load")"
    observed_status="$(cut -f2 <<< "$observed_line")"
    observed_list="$(cut -f3- <<< "$observed_line")"
    # On ERROR the engine prints nothing to stdout and the Rust CLI adds a
    # diagnostic message; only the status is comparable. On OK the exact
    # sorted package list must match.
    mismatch=0
    [[ "$observed_status" == "$expected" ]] || mismatch=1
    if [[ "$expected" == "OK" && "$observed_list" != "$expected_list" ]]; then mismatch=1; fi
    if (( mismatch )); then
        load_mismatches=$((load_mismatches + 1))
        printf 'LOAD MISMATCH %s: bash=%q rust=%q\n' "$path" "$expected"$'\t'"$expected_list" "$observed_line"
    fi
done < "$bash_load"
echo "== profile loading differential =="
echo "cases: $load_cases, mismatches: $load_mismatches"
(( load_mismatches == 0 )) || failures=$((failures + 1))

echo
if (( failures > 0 )); then
    echo "DIFFERENTIAL FAILED ($failures section(s))"
    exit 1
fi
echo "DIFFERENTIAL OK"
