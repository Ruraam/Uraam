#!/usr/bin/env bash
#
# URAAM - Universal Ruvomain ADB App-Manager
# Hardened maintenance release based on v4.4.7
#
# Compatible with: Debian/Linux, Android Termux
# Backends: ADB, local ROOT, Shizuku (rish)
#
# Existing data layout is preserved:
#   portable: <script-dir>/Apps, Configs, Logs
#   installed: ~/.local/share/uraam and ~/.config/uraam
#
# NOTE: Package operations are destructive. Review each selected list before
# applying it. Android system-package removal is performed for user 0 only.

set -o pipefail
umask 077

URAAM_VERSION="5.4.0"
SOURCE="${BASH_SOURCE[0]}"
while [[ -h "$SOURCE" ]]; do
    DIR="$(cd -P "$(dirname "$SOURCE")" >/dev/null 2>&1 && pwd)"
    LINK="$(readlink "$SOURCE")"
    [[ "$LINK" != /* ]] && LINK="$DIR/$LINK"
    SOURCE="$LINK"
done
SCRIPT_DIR="$(cd -P "$(dirname "$SOURCE")" >/dev/null 2>&1 && pwd)"

# Resolve install/data locations without changing the legacy portable layout.
if [[ "$SCRIPT_DIR" == */bin || "$SCRIPT_DIR" == */bin/* || "$SCRIPT_DIR" == /usr/* ]]; then
    USER_DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/uraam"
    USER_CONFIG_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/uraam"
else
    USER_DATA_DIR="$SCRIPT_DIR"
    USER_CONFIG_DIR="$SCRIPT_DIR/Configs"
fi

REPO_DIR="$SCRIPT_DIR"
APP_DIR="$USER_DATA_DIR/Apps"
USER_DEBLOAT_DIR="$USER_CONFIG_DIR/debloat"
CONFIGS_DIR="$USER_DEBLOAT_DIR"
USER_BACKUPS_DIR="$USER_DATA_DIR/Configs/backup-restore"
BACKUPS_DIR="$USER_BACKUPS_DIR"

# Shared payload installed beside the executable (UAD-NG catalogue, curated
# profiles, GUI). A binary in <prefix>/bin uses <prefix>/share/uraam, which
# matches Debian (/usr), Termux ($PREFIX) and the standalone installer
# (/usr/local). A portable checkout keeps everything next to the script.
resolve_share_dir() {
    local candidate
    local -a candidates=()
    if [[ -r "$SCRIPT_DIR/Configs/uad/uad_lists.json" ]]; then
        printf '%s\n' "$SCRIPT_DIR"
        return 0
    fi
    [[ "$SCRIPT_DIR" == */bin ]] && candidates+=("${SCRIPT_DIR%/bin}/share/uraam")
    candidates+=("${PREFIX:-/usr}/share/uraam" "/usr/local/share/uraam" "/usr/share/uraam")
    for candidate in "${candidates[@]}"; do
        if [[ -r "$candidate/Configs/uad/uad_lists.json" ]]; then
            printf '%s\n' "$candidate"
            return 0
        fi
    done
    printf '%s\n' "${candidates[0]}"
}
URAAM_SHARE_DIR="$(resolve_share_dir)"
SYSTEM_DEBLOAT_DIR="$URAAM_SHARE_DIR/Configs/debloat"
UAD_METADATA_FILE="$URAAM_SHARE_DIR/Configs/uad/uad_lists.json"

LOGD_DIR="$USER_DATA_DIR/Logs/debloat"
LOGB_DIR="$USER_DATA_DIR/Logs/backup"
LOGR_DIR="$USER_DATA_DIR/Logs/restore"

REPO_OWNER="Ruraam"
REPO_NAME="Uraam"
REPO_URL="https://github.com/${REPO_OWNER}/${REPO_NAME}"
# Keep the invocation arguments so the updater can restart with the same ones.
URAAM_ORIGINAL_ARGS=("$@")
EXEC_TYPE=""
CURRENT_MODEL=""
LOGFILE=""
BACKEND_SERIAL="${ANDROID_SERIAL:-}"

# ---------------------------------------------------------------------------
# Strict Safety Whitelist (Anti-Bootloop & Critical Framework Guard)
# ---------------------------------------------------------------------------
SAFETY_WHITELIST=(
    # Core Android Framework & System UI
    "android"
    "com.android.systemui"
    "com.android.settings"
    "com.android.settings.intelligence"
    "com.android.keyguard"
    "com.android.wallpaper.livepicker"

    # Package & Permission Managers (Critical to install/manage anything)
    "com.android.packageinstaller"
    "com.android.permissioncontroller"
    "com.google.android.permissioncontroller"
    "com.google.android.packageinstaller"

    # Core Telecom & Emergency Layer
    "com.android.phone"
    "com.android.server.telecom"
    "com.android.providers.telephony"
    "com.android.emergency"

    # Core Data Providers & Cryptographic Store
    "com.android.providers.settings"
    "com.android.providers.media"
    "com.android.providers.downloads"
    "com.android.providers.contacts"
    "com.android.keychain"
    "com.android.certinstaller"
    "com.android.inputdevices"

    # Google Play Core Architecture
    "com.google.android.gms"
    "com.google.android.gsf"
    "com.android.vending"
)

# Terminal colors (disabled automatically when output is not a terminal).
if [[ -t 1 && -z "${NO_COLOR:-}" ]]; then
    BLUE=$'\033[0;34m'; BOLD=$'\033[1m'; CYAN=$'\033[0;36m'
    PURPLE=$'\033[0;35m'; GREEN=$'\033[0;32m'; RED=$'\033[1;31m'
    WHITE=$'\033[0;37m'; YELLOW=$'\033[0;33m'; NC=$'\033[0m'
else
    BLUE=""; BOLD=""; CYAN=""; PURPLE=""; GREEN=""; RED=""
    WHITE=""; YELLOW=""; NC=""
fi

# ---------------------------------------------------------------------------
# Common helpers
# ---------------------------------------------------------------------------

msg()  { printf '%b\n' "$*"; }
info() { msg "${CYAN}[*]${NC} $*"; }
ok()   { msg "${GREEN}[✓]${NC} $*"; }
warn() { msg "${YELLOW}[!]${NC} $*" >&2; }
err()  { msg "${RED}[X]${NC} $*" >&2; }

pause() {
    read -r -p "Press Enter to continue..." _ || true
}

SAFETY_PACKAGE_PATTERNS=(
    '^com\.android\.providers\.(settings|telephony|media|downloads|contacts)(\.|$)'
    '(^|\.)(telephony[^.]*|telecom|ims|imsservice|ril)(\.|$)'
    '(^|\.)(setupwizard|permissioncontroller|packageinstaller|systemui|keyguard|emergency)(\.|$)'
    '(^|\.)(bluetooth|bluetoothagent|bluetoothservice|nfc)(\.|$)'
    '^com\.android\.(providers\.(settings|telephony)|server\.telecom|emergency|systemui|permissioncontroller).*overlay'
    '^com\.samsung\.android\.knox\.(attestation|containercore|kpecore)(\.|$)'
)

is_whitelisted() {
    local target="$1"
    local safe_pkg pattern
    # A single-segment name is an Android framework identity, not an app
    # identifier: it can appear in the real package inventory (for example
    # "android") but is always reserved. Profiles cannot name it (their
    # grammar requires a dot), and it can never be selected or mutated.
    [[ "$target" == *.* ]] || return 0
    for safe_pkg in "${SAFETY_WHITELIST[@]}"; do
        [[ "$safe_pkg" == "$target" ]] && return 0
    done
    for pattern in "${SAFETY_PACKAGE_PATTERNS[@]}"; do
        [[ "$target" =~ $pattern ]] && return 0
    done
    return 1
}

show_logo() {
    [[ -t 1 ]] && clear
    msg "${PURPLE}"
    cat <<'EOF'
         _    _  _____   ___    ___   _   _
        |:|  |:||:::::\ /:::\  /:::\ |:\ /:|
        |:|\_|:||:|,|:||:|,|:||:|,|:||:|"|:|
         \:::::||:| |:\|:| |:||:| |:||:| |:|
EOF
    msg "${NC}"
}

is_termux() {
    [[ -d /data/data/com.termux ]] || [[ "${PREFIX:-}" == *com.termux* ]]
}

is_installed_via_deb() {
    local package_name="${1:-uraam-debian}" status
    is_termux && return 1
    command -v dpkg-query >/dev/null 2>&1 || return 1
    status="$(dpkg-query -W -f='${Status}' "$package_name" 2>/dev/null || true)"
    [[ "$status" == *"install ok installed"* ]]
}

init_directories() {
    local dir
    for dir in "$USER_DEBLOAT_DIR" "$BACKUPS_DIR" "$APP_DIR" \
        "$LOGD_DIR" "$LOGB_DIR" "$LOGR_DIR"; do
        if ! mkdir -p -- "$dir"; then
            err "Cannot create directory: $dir"
            return 1
        fi
    done

    # Seed bundled configurations only when the user's directory is empty.
    if [[ -d "$SYSTEM_DEBLOAT_DIR" ]] &&
        ! find "$USER_DEBLOAT_DIR" -mindepth 1 -maxdepth 1 -print -quit 2>/dev/null | grep -q .; then
        find "$SYSTEM_DEBLOAT_DIR" -maxdepth 1 -type f -name '*.json' \
            -exec cp -n -- '{}' "$USER_DEBLOAT_DIR/" \; 2>/dev/null || true
    fi
}

term_set_storage() {
    is_termux || return 0
    [[ -n "${PREFIX:-}" ]] || PREFIX="/data/data/com.termux/files/usr"

    if [[ ! -d "$HOME/storage" ]] && command -v termux-setup-storage >/dev/null 2>&1; then
        msg "${BLUE}---------------------------------------${NC}"
        info "Requesting Termux storage access. Confirm the Android permission dialog."
        termux-setup-storage || warn "Storage permission was not granted."
    fi
}

start_log() {
    local kind="$1" dir="$2" prefix="$3"
    mkdir -p -- "$dir" || return 1
    find "$dir" -maxdepth 1 -type f -name "${prefix}-*.log" -mtime +30 -delete 2>/dev/null || true
    LOGFILE="$dir/${prefix}-$(date +%Y%m%d_%H%M%S).log"
    exec > >(tee -a "$LOGFILE") 2>&1
}

URAAM_OPERATION_JOURNAL="$LOGD_DIR/active-operation.json"
URAAM_APPLY_LOCK="$LOGD_DIR/apply.lock"
URAAM_LOCK_FD=""

acquire_apply_lock() {
    mkdir -p -- "$LOGD_DIR" || return 1
    command -v flock >/dev/null 2>&1 || { err "flock (util-linux) is required for safe apply locking."; return 1; }
    exec {URAAM_LOCK_FD}>"$URAAM_APPLY_LOCK" || return 1
    chmod 600 "$URAAM_APPLY_LOCK" 2>/dev/null || true
    if ! flock -n "$URAAM_LOCK_FD"; then
        exec {URAAM_LOCK_FD}>&-
        URAAM_LOCK_FD=""
        err "Another URAAM mutation (apply, restore or install) holds the device lock."
        return 1
    fi
}

release_apply_lock() {
    [[ -n "$URAAM_LOCK_FD" ]] || return 0
    flock -u "$URAAM_LOCK_FD" 2>/dev/null || true
    exec {URAAM_LOCK_FD}>&-
    URAAM_LOCK_FD=""
}

write_operation_journal() {
    local state="$1" action="$2" package="$3" index="$4" total="$5" temp_file
    mkdir -p -- "$LOGD_DIR" || return 1
    temp_file="$(mktemp "$LOGD_DIR/.active-operation.XXXXXX")" || return 1
    if ! jq -n --arg state "$state" --arg timestamp "$(date -u +%Y-%m-%dT%H:%M:%SZ)" \
        --arg backend "$EXEC_TYPE" --arg serial "$BACKEND_SERIAL" --arg model "$CURRENT_MODEL" \
        --arg action "$action" --arg package "$package" --argjson index "$index" --argjson total "$total" \
        '{version:1,state:$state,timestamp:$timestamp,backend:$backend,serial:$serial,model:$model,action:$action,package:$package,index:$index,total:$total}' > "$temp_file"; then
        rm -f -- "$temp_file"
        return 1
    fi
    chmod 600 "$temp_file" || { rm -f -- "$temp_file"; return 1; }
    # Flush the journal contents before the destructive command can run.
    sync >/dev/null 2>&1 || {
        rm -f -- "$temp_file"
        err "Cannot flush the operation journal to storage; refusing the device command."
        return 1
    }
    mv -f -- "$temp_file" "$URAAM_OPERATION_JOURNAL" || { rm -f -- "$temp_file"; return 1; }
    # Persist the rename itself so a power loss cannot silently lose the entry.
    sync >/dev/null 2>&1 || {
        err "Cannot flush the operation-journal directory; refusing the device command."
        return 1
    }
}

clear_operation_journal() { rm -f -- "$URAAM_OPERATION_JOURNAL"; }

recover_pending_operation() {
    [[ -e "$URAAM_OPERATION_JOURNAL" ]] || return 0
    local state action package backend serial model observed answer inventory
    if ! jq -e 'type == "object" and .version == 1 and
        (.state == "started" or .state == "uncertain") and
        (.action == "uninstall" or .action == "disable") and
        (.package | type == "string" and test("^[A-Za-z][A-Za-z0-9_]*(\\.[A-Za-z0-9_]+)+$")) and
        (.backend == "ADB" or .backend == "ROOT" or .backend == "SHIZUKU")' \
        "$URAAM_OPERATION_JOURNAL" >/dev/null 2>&1; then
        err "Pending-operation journal is invalid or corrupted: $URAAM_OPERATION_JOURNAL"
        err "Destructive operations are blocked until it is inspected manually."
        return 1
    fi
    state="$(jq -r '.state' "$URAAM_OPERATION_JOURNAL")"
    action="$(jq -r '.action' "$URAAM_OPERATION_JOURNAL")"
    package="$(jq -r '.package' "$URAAM_OPERATION_JOURNAL")"
    backend="$(jq -r '.backend' "$URAAM_OPERATION_JOURNAL")"
    serial="$(jq -r '.serial' "$URAAM_OPERATION_JOURNAL")"
    model="$(jq -r '.model' "$URAAM_OPERATION_JOURNAL")"
    warn "Unfinished operation found ($state): $action $package"
    printf 'Recorded backend: %s | device: %s | serial: %s\n' "$backend" "${model:-unknown}" "${serial:-local}"
    warn "URAAM will not replay this operation automatically."
    if [[ "$backend" != "$EXEC_TYPE" || ( "$backend" == "ADB" && "$serial" != "$BACKEND_SERIAL" ) || ( -n "$model" && "$model" != "$CURRENT_MODEL" ) ]]; then
        err "Current backend/device identity differs from the journal; reconnect the original device."
        return 1
    fi
    # Refuse reconciliation while the selected transport is already offline.
    # The inventory command below is still authoritative because the transport
    # can disappear immediately after this preflight check.
    backend_is_available || {
        err "Device backend is unavailable; journal retained."
        return 1
    }
    if [[ "$action" == uninstall ]]; then
        inventory="$(device_package_list active)" || { err "Cannot obtain a reliable inventory; journal retained."; return 1; }
        if package_is_installed "$package" "$inventory"; then observed="still present in installed inventory"
        else observed="absent from installed inventory"; fi
    else
        inventory="$(device_package_list disabled)" || { err "Cannot obtain a reliable disabled inventory; journal retained."; return 1; }
        if package_is_installed "$package" "$inventory"; then observed="listed as disabled by Android"
        else observed="not listed as disabled by Android"; fi
    fi
    printf 'Current inventory: %s\n' "$observed"
    warn "Inventory is evidence, not proof. Inspect the device manually before acknowledging."
    printf 'Type exactly "RECONCILE %s" after inspection: ' "$package"
    read -r answer || return 1
    [[ "$answer" == "RECONCILE $package" ]] || { warn "Journal retained; reconciliation not confirmed."; return 1; }
    clear_operation_journal || return 1
    ok "Journal acknowledged. No command was replayed."
}

# ---------------------------------------------------------------------------
# Dependency handling
# ---------------------------------------------------------------------------

install_package() {
    local package="$1"
    if is_termux; then
        command -v pkg >/dev/null 2>&1 || { err "Termux pkg is unavailable."; return 1; }
        pkg install -y "$package"
    elif command -v apt-get >/dev/null 2>&1; then
        sudo apt-get install -y "$package"
    elif command -v pacman >/dev/null 2>&1; then
        sudo pacman -S --needed --noconfirm "$package"
    elif command -v dnf >/dev/null 2>&1; then
        sudo dnf install -y "$package"
    elif command -v brew >/dev/null 2>&1; then
        brew install "$package"
    else
        err "No supported package manager found. Install $package manually."
        return 1
    fi
}

ensure_command() {
    local command_name="$1" package_name="$2" answer
    if command -v "$command_name" >/dev/null 2>&1; then
        ok "$command_name is installed."
        return 0
    fi

    warn "$command_name is not installed."
    read -r -p "Install $package_name now? [y/N]: " answer
    [[ "$answer" =~ ^[yY]$ ]] || return 1
    install_package "$package_name" || return 1
    command -v "$command_name" >/dev/null 2>&1 || {
        err "$command_name is still unavailable after installation."
        return 1
    }
    ok "$command_name installed successfully."
}

ensure_adb() {
    ensure_command adb android-tools
}

ensure_jq() {
    ensure_command jq jq
}

# ---------------------------------------------------------------------------
# Device execution layer
# ---------------------------------------------------------------------------

shell_quote_args() {
    local arg
    printf -v _QUOTED_ARGS '%q ' "$@"
    printf '%s' "${_QUOTED_ARGS% }"
}

run_adb() {
    local -a cmd=(adb)
    [[ -n "$BACKEND_SERIAL" ]] && cmd+=(-s "$BACKEND_SERIAL")
    cmd+=(shell "$@")
    "${cmd[@]}"
}

run_root() {
    local command_string
    command_string="$(shell_quote_args "$@")"
    su -c "$command_string"
}

run_shizuku() {
    local command_string
    command_string="$(shell_quote_args "$@")"
    rish -c "$command_string"
}

run_device() {
    case "$EXEC_TYPE" in
        ADB)     run_adb "$@" ;;
        ROOT)    run_root "$@" ;;
        SHIZUKU) run_shizuku "$@" ;;
        *)       err "No valid device backend selected."; return 1 ;;
    esac
}

# Run potentially blocking device commands with a bounded host-side timeout.
# GNU timeout is available via coreutils; macOS users can install gtimeout.
COMMAND_TIMED_OUT=0
DEVICE_COMMAND_TIMED_OUT=0
HOST_COMMAND_TIMED_OUT=0

bounded_timeout_seconds() {
    local seconds="${URAAM_DEVICE_TIMEOUT:-30}"
    if [[ ! "$seconds" =~ ^[1-9][0-9]*$ ]] || (( seconds > 300 )); then
        err "URAAM_DEVICE_TIMEOUT must be an integer between 1 and 300 seconds."
        return 1
    fi
    printf '%s\n' "$seconds"
}

# BusyBox and other reduced timeout implementations may not support the GNU
# signal/kill-after interface. Probe locally before sending anything to
# Android, and fall back from timeout to gtimeout when available.
find_timeout_bin() {
    local candidate candidate_path
    for candidate in timeout gtimeout; do
        candidate_path="$(command -v "$candidate" 2>/dev/null)" || continue
        if "$candidate_path" --signal=TERM --kill-after=1 1s sh -c ":" >/dev/null 2>&1; then
            printf '%s\n' "$candidate_path"
            return 0
        fi
    done
    return 1
}

record_timeout_status() {
    local status="$1"
    if (( status == 124 || status == 137 )); then
        COMMAND_TIMED_OUT=1
        return 0
    fi
    COMMAND_TIMED_OUT=0
    return 1
}

run_device_bounded() {
    local seconds timeout_bin status command_string
    DEVICE_COMMAND_TIMED_OUT=0
    COMMAND_TIMED_OUT=0
    seconds="$(bounded_timeout_seconds)" || return 125
    if ! timeout_bin="$(find_timeout_bin)"; then
        err "A compatible GNU timeout is required (coreutils timeout/gtimeout). No device command was sent."
        return 125
    fi
    case "$EXEC_TYPE" in
        ADB)
            [[ -n "$BACKEND_SERIAL" ]] || { err "No ADB serial selected."; return 1; }
            "$timeout_bin" --signal=TERM --kill-after=5 "${seconds}s" adb -s "$BACKEND_SERIAL" shell "$@"
            status=$?
            ;;
        ROOT)
            command_string="$(shell_quote_args "$@")"
            "$timeout_bin" --signal=TERM --kill-after=5 "${seconds}s" su -c "$command_string"
            status=$?
            ;;
        SHIZUKU)
            command_string="$(shell_quote_args "$@")"
            "$timeout_bin" --signal=TERM --kill-after=5 "${seconds}s" rish -c "$command_string"
            status=$?
            ;;
        *) err "No valid device backend selected."; return 1 ;;
    esac
    if record_timeout_status "$status"; then
        DEVICE_COMMAND_TIMED_OUT=1
    fi
    return "$status"
}

# Host-side counterpart for commands such as "adb install", which cannot run
# through "adb shell".
run_host_bounded() {
    local seconds timeout_bin status
    HOST_COMMAND_TIMED_OUT=0
    COMMAND_TIMED_OUT=0
    seconds="$(bounded_timeout_seconds)" || return 125
    if ! timeout_bin="$(find_timeout_bin)"; then
        err "A compatible GNU timeout is required (coreutils timeout/gtimeout). No command was sent."
        return 125
    fi
    "$timeout_bin" --signal=TERM --kill-after=5 "${seconds}s" "$@"
    status=$?
    if record_timeout_status "$status"; then
        HOST_COMMAND_TIMED_OUT=1
    fi
    return "$status"
}

# Check the transport independently from the package command. A package-level
# failure must not be confused with a disconnected ADB/Shizuku/root backend.
backend_is_available() {
    case "$EXEC_TYPE" in
        ADB)
            [[ -n "$BACKEND_SERIAL" ]] || return 1
            [[ "$(adb -s "$BACKEND_SERIAL" get-state 2>/dev/null)" == "device" ]]
            ;;
        ROOT)
            if [[ "$(id -u)" -eq 0 ]]; then
                return 0
            fi
            command -v su >/dev/null 2>&1 && su -c id >/dev/null 2>&1
            ;;
        SHIZUKU)
            command -v rish >/dev/null 2>&1 && rish -c id >/dev/null 2>&1
            ;;
        *)
            return 1
            ;;
    esac
}

device_getprop() {
    local property="$1"
    case "$EXEC_TYPE" in
        ADB)     run_adb getprop "$property" 2>/dev/null ;;
        ROOT)    run_root getprop "$property" 2>/dev/null ;;
        SHIZUKU) run_shizuku getprop "$property" 2>/dev/null ;;
        *)       getprop "$property" 2>/dev/null ;;
    esac
}

device_brand() {
    local brand model android_ver
    brand="$(device_getprop ro.product.manufacturer || true)"
    model="$(device_getprop ro.product.model || true)"
    android_ver="$(device_getprop ro.build.version.release || true)"

    if [[ -n "$brand$model" ]]; then
        CURRENT_MODEL="${brand^} $model"
        [[ -n "$android_ver" ]] && CURRENT_MODEL+=" (Android $android_ver)"
    elif is_installed_via_deb; then
        CURRENT_MODEL="$(cat /sys/devices/virtual/dmi/id/sys_vendor 2>/dev/null) $(cat /sys/devices/virtual/dmi/id/product_name 2>/dev/null) $(uname -s) $(uname -m)"
    else
        CURRENT_MODEL="Unknown device"
    fi
}

# Compare the current device identity with the one captured before a batch.
verify_device_identity() {
    local model="$1" oem="$2" rom="$3" current_model current_oem current_rom
    device_brand
    current_model="$CURRENT_MODEL"
    current_oem="$(device_oem_family)"
    current_rom="$(device_rom_info)"
    [[ "$current_model" == "$model" && "$current_oem" == "$oem" && "$current_rom" == "$rom" ]]
}

# Normalize the Android manufacturer into a conservative profile family.
# This is informational only: Safe-* profiles are candidate lists, not
# authoritative critical-package blocklists.
device_oem_family() {
    local manufacturer brand identity
    manufacturer="$(device_getprop ro.product.manufacturer || true)"
    brand="$(device_getprop ro.product.brand || true)"
    identity="${manufacturer} ${brand}"
    identity="${identity,,}"
    case "$identity" in
        *samsung*) printf '%s\n' samsung ;;
        *xiaomi*|*redmi*|*poco*) printf '%s\n' xiaomi ;;
        *google*|*pixel*) printf '%s\n' google ;;
        *oneplus*) printf '%s\n' oneplus ;;
        *oppo*|*realme*|*heytap*) printf '%s\n' oppo ;;
        *motorola*|*moto*) printf '%s\n' motorola ;;
        *huawei*) printf '%s\n' huawei ;;
        *honor*) printf '%s\n' honor ;;
        *asus*) printf '%s\n' asus ;;
        *sony*) printf '%s\n' sony ;;
        *lenovo*) printf '%s\n' lenovo ;;
        *nothing*) printf '%s\n' nothing ;;
        *blackview*) printf '%s\n' blackview ;;
        *tecno*|*infinix*|*transsion*) printf '%s\n' transsion ;;
        *vivo*|*iqoo*) printf '%s\n' vivo ;;
        *zte*|*nubia*|*redmagic*) printf '%s\n' zte ;;
        *) printf '%s\n' unknown ;;
    esac
}

# Identify the vendor ROM from build properties. Detection is advisory and
# deliberately falls back to "Unknown ROM" instead of guessing from OEM alone.
device_rom_info() {
    local family oneui miui hyperos oxygen color realme emui harmony magic
    local zen myux funtouch originos lineage nothing android_ver rom version

    family="$(device_oem_family)"
    oneui="$(device_getprop ro.build.version.oneui || true)"
    miui="$(device_getprop ro.miui.ui.version.name || true)"
    hyperos="$(device_getprop ro.mi.os.version.name || true)"
    oxygen="$(device_getprop ro.oxygen.version || true)"
    color="$(device_getprop ro.build.version.opporom || true)"
    realme="$(device_getprop ro.build.version.realmeui || true)"
    emui="$(device_getprop ro.build.version.emui || true)"
    harmony="$(device_getprop hw_sc.build.platform.version || true)"
    magic="$(device_getprop ro.build.version.magic || true)"
    zen="$(device_getprop ro.build.version.zenui || true)"
    myux="$(device_getprop ro.build.version.myux || true)"
    funtouch="$(device_getprop ro.vivo.os.version || true)"
    originos="$(device_getprop ro.vivo.os.name || true)"
    lineage="$(device_getprop ro.lineage.version || true)"
    nothing="$(device_getprop ro.nothing.version || true)"
    android_ver="$(device_getprop ro.build.version.release || true)"

    rom="Unknown ROM"
    version=""
    case "$family" in
        samsung)
            if [[ -n "$oneui" ]]; then rom="One UI"; version="$oneui"; fi
            ;;
        xiaomi)
            if [[ -n "$hyperos" ]]; then rom="HyperOS"; version="$hyperos"
            elif [[ -n "$miui" ]]; then rom="MIUI"; version="$miui"; fi
            ;;
        oneplus)
            if [[ -n "$oxygen" ]]; then rom="OxygenOS"; version="$oxygen"; fi
            ;;
        oppo)
            if [[ -n "$realme" ]]; then rom="realme UI"; version="$realme"
            elif [[ -n "$color" ]]; then rom="ColorOS"; version="$color"; fi
            ;;
        huawei)
            if [[ -n "$harmony" ]]; then rom="HarmonyOS"; version="$harmony"
            elif [[ -n "$emui" ]]; then rom="EMUI"; version="$emui"; fi
            ;;
        honor)
            if [[ -n "$magic" ]]; then rom="MagicOS"; version="$magic"; fi
            ;;
        asus)
            if [[ -n "$zen" ]]; then rom="ZenUI"; version="$zen"; fi
            ;;
        motorola)
            if [[ -n "$myux" ]]; then rom="My UX"; version="$myux"; fi
            ;;
        vivo)
            if [[ -n "$originos" ]]; then rom="OriginOS"; version="$originos"
            elif [[ -n "$funtouch" ]]; then rom="Funtouch OS"; version="$funtouch"; fi
            ;;
        google)
            rom="Pixel Android"
            ;;
        nothing)
            if [[ -n "$nothing" ]]; then rom="Nothing OS"; version="$nothing"; fi
            ;;
    esac

    if [[ -n "$lineage" ]]; then rom="LineageOS"; version="$lineage"; fi
    [[ -n "$version" ]] || version="$android_ver"
    printf '%s|%s\n' "$rom" "${version:-unknown version}"
}


# Return MATCH, NOT_LISTED or UNKNOWN. Never treats absence from a curated
# profile as evidence that a package is unsafe.
oem_profile_status_for_package() {
    local package="$1" family="$2" dir file found=0
    [[ "$family" != unknown ]] || { printf '%s\n' UNKNOWN; return 0; }
    local -a profile_dirs=("$SCRIPT_DIR/Configs/debloat" "$SYSTEM_DEBLOAT_DIR")
    for dir in "${profile_dirs[@]}"; do
        [[ -d "$dir" ]] || continue
        while IFS= read -r -d '' file; do
            local profile_name="${file##*/}"
            profile_name="${profile_name,,}"
            case "$family:$profile_name" in
                samsung:*samsung*|samsung:*s[0-9][0-9]*|samsung:*z-fold*) ;;
                xiaomi:*xiaomi*|google:*pixel*|oneplus:*oneplus*|oppo:*oppo*|oppo:*realme*|motorola:*motorola*|huawei:*huawei*|honor:*honor*|asus:*asus*|sony:*sony*|lenovo:*lenovo*|nothing:*nothing*|blackview:*blackview*|transsion:*tecno*|transsion:*infinix*|transsion:*transsion*|vivo:*vivo*|vivo:*iqoo*|zte:*zte*|zte:*nubia*|zte:*redmagic*) ;;
                *) continue ;;
            esac
            found=1
            if command -v jq >/dev/null 2>&1 &&
                jq -e --arg package "$package" \
                    'any(.apps[]?; .packageName == $package)' "$file" >/dev/null 2>&1; then
                printf '%s\n' MATCH
                return 0
            fi
        done < <(find "$dir" -maxdepth 1 -type f -name '*.json' -print0 2>/dev/null)
    done
    if (( found )); then printf '%s\n' NOT_LISTED; else printf '%s\n' UNKNOWN; fi
}

detect_backend_status() {
    EXEC_TYPE=""
    BACKEND_SERIAL="${ANDROID_SERIAL:-}"

    if command -v adb >/dev/null 2>&1; then
        local devices serial
        devices="$(adb devices 2>/dev/null | awk 'NR>1 && $2=="device" {print $1}')"
        if [[ -n "$BACKEND_SERIAL" ]]; then
            if printf '%s\n' "$devices" | grep -Fxq "$BACKEND_SERIAL"; then
                EXEC_TYPE="ADB"
            fi
        else
            serial="$(printf '%s\n' "$devices" | head -n1)"
            if [[ -n "$serial" ]]; then
                BACKEND_SERIAL="$serial"
                EXEC_TYPE="ADB"
            fi
        fi
    fi

    if [[ -z "$EXEC_TYPE" ]] && is_termux; then
        if [[ "$(id -u)" -eq 0 ]]; then
            EXEC_TYPE="ROOT"
        elif command -v su >/dev/null 2>&1 && su -c id >/dev/null 2>&1; then
            EXEC_TYPE="ROOT"
        elif [[ -z "${BACKEND:-}" ]] && command -v rish >/dev/null 2>&1 &&
            printf 'exit\n' | rish >/dev/null 2>&1; then
            EXEC_TYPE="SHIZUKU"
        fi
    fi

    if [[ -n "$EXEC_TYPE" ]]; then
        device_brand
        msg "${PURPLE}[Target]${NC} $CURRENT_MODEL"
        ok "Execution backend: $EXEC_TYPE"
        return 0
    fi

    if is_installed_via_deb; then
        CURRENT_MODEL="$(uname -s) $(uname -m)"
        msg "${PURPLE}[Host]${NC} $CURRENT_MODEL"
    fi
    warn "No execution backend detected."
    return 1
}

require_backend() {
    show_logo
    ensure_adb || return 1
    ensure_jq || return 1

    if ! detect_backend_status; then
        msg "${BLUE}--------------------------------------------------------${NC}"
        err "Action aborted: no active backend detected."
        msg "  1. Enable and authorize USB/Wireless debugging."
        msg "  2. Check 'adb devices'."
        msg "  3. On Termux, start ROOT or Shizuku (rish)."
        msg "${BLUE}--------------------------------------------------------${NC}"
        pause
        return 1
    fi
}

# ---------------------------------------------------------------------------
# Wireless ADB / Shizuku
# ---------------------------------------------------------------------------

check_adb_menu() {
    adb devices -l
}

wireless_adb() {
    show_logo
    msg "${BLUE}---------------------------------------------------${NC}"
    msg "         ${CYAN}=== URAAM | WIRELESS ADB SETUP ===${NC}"
    msg "${BLUE}---------------------------------------------------${NC}"
    msg "1. Open Developer Options > Wireless debugging."
    msg "2. Choose 'Pair device with pairing code' if not paired."
    ensure_adb || return 1
    check_adb_menu

    local need_pair pair_host pair_code conn_input conn_host
    read -r -p "Do you need to pair first? [y/N]: " need_pair

    if [[ "$need_pair" =~ ^[yY]$ ]]; then
        read -r -p "Pairing host:port (or port only): " pair_host
        [[ "$pair_host" =~ ^[0-9]+$ ]] && pair_host="127.0.0.1:$pair_host"
        read -r -s -p "6-digit pairing code: " pair_code
        printf '\n'
        if [[ -z "$pair_host" || -z "$pair_code" ]]; then
            err "Pairing host and code are required."
            pause
            return 1
        fi
        adb pair "$pair_host" "$pair_code" || {
            err "ADB pairing failed."
            pause
            return 1
        }
        ok "Pairing completed."
    fi

    read -r -p "Connection host:port (or port only): " conn_input
    conn_host="$conn_input"
    [[ "$conn_input" =~ ^[0-9]+$ ]] && conn_host="127.0.0.1:$conn_input"
    [[ -n "$conn_host" ]] || { err "Connection host is empty."; pause; return 1; }

    info "Connecting to $conn_host..."
    if adb connect "$conn_host" && adb devices | awk -v h="$conn_host" '$1==h && $2=="device" {found=1} END {exit !found}'; then
        ok "Wireless ADB connected: $conn_host"
        BACKEND_SERIAL="$conn_host"
        pause
        return 0
    fi

    err "Connection failed. Check the IP address, port and debugging state."
    pause
    return 1
}

wireless_shizuku() {
    show_logo
    msg "${BLUE}------------------------------------------------${NC}"
    msg "       ${CYAN}=== URAAM | SHIZUKU SETUP ===${NC}"
    msg "${BLUE}------------------------------------------------${NC}"

    if ! is_termux; then
        warn "Shizuku local mode is intended for Android/Termux."
        pause
        return 1
    fi
    if ! command -v rish >/dev/null 2>&1; then
        err "rish was not found. Install/configure the Shizuku shell integration first."
        pause
        return 1
    fi

    if ! rish -c id >/dev/null 2>&1; then
        err "Shizuku is not active. Start it from the Shizuku app first."
        pause
        return 1
    fi

    ok "Shizuku is active."
    info "Shizuku already provides the local privileged shell; no legacy ADB TCP port is forced."
    pause
    return 0
}

wireless_menu() {
    show_logo
    msg "${BLUE}==================================================${NC}"
    msg "       ${CYAN}=== URAAM | WIRELESS CONNECTION ===${NC}"
    msg "${BLUE}==================================================${NC}"
    ensure_adb || return 1
    printf ' [a] Standard Wireless ADB\n'
    is_termux && printf ' [s] Check Shizuku (rish)\n'
    printf ' [r] Return\n [e] Exit\n'
    read -r -p "Select: " choice
    case "$choice" in
        a|A) wireless_adb ;;
        s|S) wireless_shizuku ;;
        r|R) return 0 ;;
        e|E) exit 0 ;;
        *) warn "Invalid option."; sleep 1 ;;
    esac
}

# ---------------------------------------------------------------------------
# JSON configuration parsing
# ---------------------------------------------------------------------------

validate_json_file() {
    local file="$1"
    [[ -f "$file" ]] || { err "File not found: $file"; return 1; }
    jq empty "$file" >/dev/null 2>&1 || { err "Invalid JSON: $file"; return 1; }
}

load_packages_from_json() {
    local file="$1" parsed
    validate_json_file "$file" || return 1
    parsed="$(jq -r '
        def extract:
            if type == "string" then
                select(test("^[A-Za-z][A-Za-z0-9_]*(\\.[A-Za-z][A-Za-z0-9_]*)+$"))
            elif type == "object" then
                (.packageName // .package // .id // empty) |
                select(type == "string" and test("^[A-Za-z][A-Za-z0-9_]*(\\.[A-Za-z][A-Za-z0-9_]*)+$"))
            elif type == "array" then
                .[] | extract
            else empty end;
        if type == "object" and (.apps | type) == "array" then
            .apps[] | extract
        elif type == "object" and (.packages | type) == "array" then
            .packages[] | extract
        elif type == "array" then .[] | extract
        else extract end
    ' "$file" 2>/dev/null | sort -u)" || {
        err "Could not parse package IDs from $file."
        return 1
    }
    [[ -n "$parsed" ]] || { err "No valid Android package IDs found in $file."; return 1; }
    mapfile -t PACKAGES <<< "$parsed"
}

select_json_file() {
    local directory="$1" prompt="$2" file
    local -a files=()
    shopt -s nullglob
    files=("$directory"/*.json)
    shopt -u nullglob

    ((${#files[@]} > 0)) || { err "No JSON files found in $directory."; return 1; }

    printf '%s\n' "$prompt"
    local i
    for i in "${!files[@]}"; do
        printf '  [%d] %s\n' "$((i+1))" "$(basename "${files[$i]}")"
    done
    local selection
    read -r -p "Select file number (1-${#files[@]}): " selection
    [[ "$selection" =~ ^[0-9]+$ ]] || { err "Invalid selection."; return 1; }
    (( selection >= 1 && selection <= ${#files[@]} )) || { err "Selection out of range."; return 1; }
    SELECTED_FILE="${files[$((selection-1))]}"
}

# ---------------------------------------------------------------------------
# Device package operations
# ---------------------------------------------------------------------------

device_package_list() {
    local mode="${1:-active}" raw allow_empty=0
    case "$mode" in
        all) raw="$(run_device_bounded pm list packages -u --user 0)" || return 1 ;;
        active) raw="$(run_device_bounded pm list packages --user 0)" || return 1 ;;
        system) raw="$(run_device_bounded pm list packages -s --user 0)" || return 1; allow_empty=1 ;;
        user) raw="$(run_device_bounded pm list packages -3 --user 0)" || return 1; allow_empty=1 ;;
        disabled) raw="$(run_device_bounded pm list packages -d --user 0)" || return 1; allow_empty=1 ;;
        *) return 2 ;;
    esac
    if ! printf '%s\n' "$raw" | tr -d '\r' | awk -v allow_empty="$allow_empty" '
        NF == 0 { next }
        /^package:[A-Za-z][A-Za-z0-9_]*(\.[A-Za-z0-9_]+)*$/ { count++; next }
        { invalid = 1 }
        END { if (invalid || (!allow_empty && count == 0)) exit 1 }
    '; then
        err "Android returned an incomplete or malformed package inventory; refusing to continue."
        return 1
    fi
    printf '%s\n' "$raw" | tr -d '\r' | sed -n 's/^package://p' | sort -u
}

package_is_installed() {
    local package="$1" installed="$2"
    grep -Fxq -- "$package" <<< "$installed"
}

uad_metadata_for_package() {
    local package="$1"
    if [[ -r "$UAD_METADATA_FILE" ]] && command -v jq >/dev/null 2>&1; then
        jq -r --arg package "$package" '
            if has($package) then
                .[$package] |
                [
                    (.removal // "Unknown"),
                    (.list // "Unlisted"),
                    ((.description // "No UAD description available.") | gsub("[\r\n\t]+"; " "))
                ] | @tsv
            else
                ["Unknown", "Unlisted", "Not present in the bundled UAD-NG catalogue."] | @tsv
            end
        ' "$UAD_METADATA_FILE" 2>/dev/null
    else
        printf '%s\t%s\t%s\n' "Unknown" "Unlisted" \
            "UAD metadata unavailable; review this package manually."
    fi
}
 
# UAD-NG relationship fields are advisory and intentionally non-exhaustive.
# "dependencies" are packages required by this package; "neededBy" lists
# reverse dependencies (packages that may rely on this package).
uad_relationships_for_package() {
    local package="$1" relation="$2"
    [[ "$relation" == "dependencies" || "$relation" == "neededBy" ]] || return 2
    [[ -r "$UAD_METADATA_FILE" ]] && command -v jq >/dev/null 2>&1 || return 0
    jq -r --arg package "$package" --arg relation "$relation" '
        def valid_package:
            type == "string" and
            test("^[A-Za-z][A-Za-z0-9_]*(\\.[A-Za-z][A-Za-z0-9_]*)+$");
        .[$package][$relation] // empty
        | if type == "array" then .[] | select(valid_package)
          elif valid_package then .
          else empty end
    ' "$UAD_METADATA_FILE" 2>/dev/null
}

uraam_debloat() {
    show_logo
    msg "${BLUE}------------------------------------------${NC}"
    msg "        ${CYAN}=== URAAM | DEBLOATER ===${NC}"
    msg "Configurations: $USER_DEBLOAT_DIR"
    msg "${BLUE}------------------------------------------${NC}"
    require_backend || return 1
    acquire_apply_lock || return 1
    if ! recover_pending_operation; then
        release_apply_lock
        return 1
    fi
    release_apply_lock
    select_json_file "$CONFIGS_DIR" "Available debloat configurations:" || return 1
    local file="$SELECTED_FILE"
    info "Selected: $(basename "$file")"
    load_packages_from_json "$file" || { pause; return 1; }

    local action mode confirm installed pkg operation_count ready_count initial_device_model
    local selection token risk category description metadata index relation oem_family oem_status rom_info rom_name rom_version initial_rom_info
    local success=0 skipped=0 failed=0 remaining
    local -a pkg_dependencies=() pkg_needed_by=()
    local -a PREVIEW_PROTECTED=() PREVIEW_MISSING=()
    local -a PREVIEW_UNSAFE=() PREVIEW_UNKNOWN=() CANDIDATE_PACKAGES=() CANDIDATE_RISKS=()
    local -a CANDIDATE_CATEGORIES=() CANDIDATE_DESCRIPTIONS=()
    local -a SELECTED_PACKAGES=() requested_indices=()
    local -A selected_indices=()

    printf 'Choose action: [u] Uninstall for user 0 / [d] Disable / [c] Cancel: '
    read -r action
    case "$action" in
        u|U) action="uninstall" ;;
        d|D) action="disable" ;;
        *) warn "Operation cancelled."; return 0 ;;
    esac

    installed="$(device_package_list active)" || {
        err "Cannot obtain a reliable package inventory; no changes made."
        return 1
    }
    # Record the visible hardware identity as well as OEM/ROM properties. This
    # helps detect a device swap on a reused wireless ADB address.
    device_brand
    initial_device_model="$CURRENT_MODEL"
    oem_family="$(device_oem_family)"
    rom_info="$(device_rom_info)"
    initial_rom_info="$rom_info"
    IFS='|' read -r rom_name rom_version <<< "$rom_info"
    for pkg in "${PACKAGES[@]}"; do
        if is_whitelisted "$pkg"; then
            PREVIEW_PROTECTED+=("$pkg")
        elif package_is_installed "$pkg" "$installed"; then
            metadata="$(uad_metadata_for_package "$pkg")" || return 1
            IFS=$'\t' read -r risk category description <<< "$metadata"
            case "$risk" in
                Unsafe) PREVIEW_UNSAFE+=("$pkg") ;;
                Recommended|Advanced|Expert)
                    CANDIDATE_PACKAGES+=("$pkg")
                    CANDIDATE_RISKS+=("$risk")
                    CANDIDATE_CATEGORIES+=("${category:-Unlisted}")
                    CANDIDATE_DESCRIPTIONS+=("${description:-No description available.}")
                    ;;
                *) PREVIEW_UNKNOWN+=("$pkg") ;;
            esac
        else
            PREVIEW_MISSING+=("$pkg")
        fi
    done

    msg ""
    msg "${BOLD}=== URAAM | UAD RISK REVIEW ===${NC}"
    printf 'Device: %s' "${CURRENT_MODEL:-Unknown device}"
    [[ -n "$BACKEND_SERIAL" ]] && printf ' (%s)' "$BACKEND_SERIAL"
    printf '\nBackend: %s | Android user: 0\n' "${EXEC_TYPE:-unknown}"
    printf 'Action requested: %s\n' "$action"
    printf 'Detected OEM family: %s (profile cross-check is advisory)\n' "$oem_family"
    printf 'Detected ROM: %s | Version: %s (build-property detection; advisory)\n\n' "$rom_name" "$rom_version"
    printf 'Risk guide: Recommended (UAD recommendation; still manual) | Advanced (review caveats) | Expert (technical review) | Unsafe/Unknown (blocked)\n'
    if [[ -r "$UAD_METADATA_FILE" ]]; then
        printf 'UAD-NG metadata: bundled catalogue available\n'
    else
        warn "UAD-NG catalogue missing; packages will be marked Unknown."
    fi

    for index in "${!CANDIDATE_PACKAGES[@]}"; do
        printf '\n  [%d] [%s] [%s] %s\n' \
            "$((index+1))" "${CANDIDATE_RISKS[$index]}" \
            "${CANDIDATE_CATEGORIES[$index]}" "${CANDIDATE_PACKAGES[$index]}"
        printf '      %s\n' "${CANDIDATE_DESCRIPTIONS[$index]}"
        oem_status="$(oem_profile_status_for_package "${CANDIDATE_PACKAGES[$index]}" "$oem_family")"
        case "$oem_status" in
            MATCH) printf '      [OEM PROFILE MATCH] Present in a curated Safe-%s profile.\n' "$oem_family" ;;
            NOT_LISTED) printf '      [OEM PROFILE NOT LISTED] Not in the matching Safe-%s profile; this is not an unsafe verdict.\n' "$oem_family" ;;
            UNKNOWN) printf '      [OEM PROFILE UNKNOWN] No matching curated profile or OEM identity unavailable.\n' ;;
        esac
    done
    for pkg in "${PREVIEW_UNSAFE[@]}"; do
        metadata="$(uad_metadata_for_package "$pkg")"
        IFS=$'\t' read -r risk category description <<< "$metadata"
        printf '\n  [BLOCKED] [UNSAFE] [%s] %s\n' "$category" "$pkg"
        printf '      %s\n' "$description"
    done
    for pkg in "${PREVIEW_UNKNOWN[@]}"; do
        metadata="$(uad_metadata_for_package "$pkg")"
        IFS=$'\t' read -r risk category description <<< "$metadata"
        printf '\n  [BLOCKED] [UNKNOWN] [%s] %s\n' "$category" "$pkg"
        printf '      %s\n' "$description"
    done
    for pkg in "${PREVIEW_PROTECTED[@]}"; do
        printf '\n  [PROTECTED BY URAAM] %s\n' "$pkg"
    done
    for pkg in "${PREVIEW_MISSING[@]}"; do
        printf '\n  [NOT INSTALLED] %s\n' "$pkg"
    done

    msg ""
    printf 'Catalogue: %d selectable, %d Unsafe blocked, %d unknown blocked, %d protected, %d absent.\n' \
        "${#CANDIDATE_PACKAGES[@]}" "${#PREVIEW_UNSAFE[@]}" "${#PREVIEW_UNKNOWN[@]}" \
        "${#PREVIEW_PROTECTED[@]}" "${#PREVIEW_MISSING[@]}"
    (( ${#CANDIDATE_PACKAGES[@]} > 0 )) || {
        warn "No selectable installed packages. Nothing can be changed."
        return 0
    }

    printf '\nSelect package numbers separated by commas (example: 1,3). Empty/C cancels: '
    read -r selection
    [[ -n "$selection" ]] || {
        warn "No packages selected. Nothing changed."
        return 0
    }
    [[ "$selection" != "c" && "$selection" != "C" ]] || {
        warn "Operation cancelled."
        return 0
    }
    [[ "$selection" =~ ^[0-9]+([[:space:]]*,[[:space:]]*[0-9]+)*$ ]] || {
        err "Invalid selection. Enter comma-separated package numbers only."
        return 1
    }
    IFS=',' read -r -a requested_indices <<< "$selection"
    for token in "${requested_indices[@]}"; do
        token="${token//[[:space:]]/}"
        (( ${#token} <= 6 )) || {
            err "Selection number is too long."
            return 1
        }
        token=$((10#$token))
        [[ "$token" =~ ^[0-9]+$ ]] || {
            err "Invalid selection '$token'. Use comma-separated numbers only; no bulk keyword is accepted."
            return 1
        }
        (( token >= 1 && token <= ${#CANDIDATE_PACKAGES[@]} )) || {
            err "Selection '$token' is outside the available range."
            return 1
        }
        [[ -z "${selected_indices[$token]:-}" ]] || {
            err "Duplicate selection '$token'."
            return 1
        }
        selected_indices[$token]=1
        SELECTED_PACKAGES+=("${CANDIDATE_PACKAGES[$((token-1))]}")
    done

    operation_count="${#SELECTED_PACKAGES[@]}"
    msg ""
    msg "${BOLD}=== URAAM | FINAL OPERATION PREVIEW ===${NC}"
    for pkg in "${SELECTED_PACKAGES[@]}"; do
        metadata="$(uad_metadata_for_package "$pkg")"
        IFS=$'\t' read -r risk category description <<< "$metadata"
        printf '  [WILL %s] [%s] %s\n' "${action^^}" "$risk" "$pkg"
        oem_status="$(oem_profile_status_for_package "$pkg" "$oem_family")"
        printf '      OEM cross-check: %s\n' "$oem_status"

        mapfile -t pkg_dependencies < <(uad_relationships_for_package "$pkg" dependencies)
        mapfile -t pkg_needed_by < <(uad_relationships_for_package "$pkg" neededBy)

        if (( ${#pkg_dependencies[@]} > 0 )); then
            printf '      UAD-listed dependencies (required by this package):\n'
            for relation in "${pkg_dependencies[@]}"; do
                if package_is_installed "$relation" "$installed"; then
                    printf '        [DEPENDENCY INSTALLED] %s\n' "$relation"
                else
                    printf '        [DEPENDENCY NOT PRESENT] %s\n' "$relation"
                fi
            done
        else
            printf '      UAD-listed dependencies: none recorded (not proof of no dependencies).\n'
        fi

        if (( ${#pkg_needed_by[@]} > 0 )); then
            printf '      Packages UAD says may depend on this package (reverse dependencies):\n'
            for relation in "${pkg_needed_by[@]}"; do
                if package_is_installed "$relation" "$installed"; then
                    warn "Installed dependent may be affected: $relation relies on $pkg"
                else
                    printf '        [DEPENDENT NOT PRESENT] %s\n' "$relation"
                fi
            done
        else
            printf '      UAD-listed reverse dependencies: none recorded (not proof of no dependents).\n'
        fi
    done
    printf '\nDependency metadata is advisory and non-exhaustive; Android/OEM runtime dependencies may be missing.\n'
    for index in "${!CANDIDATE_PACKAGES[@]}"; do
        pkg="${CANDIDATE_PACKAGES[$index]}"
        if [[ -z "${selected_indices[$((index+1))]:-}" ]]; then
            printf '  [NOT SELECTED] [%s] %s\n' "${CANDIDATE_RISKS[$index]}" "$pkg"
        fi
    done
    printf '\nExact selected operations: %d\n' "$operation_count"
    (( operation_count > 0 )) || {
        warn "No packages selected. Nothing can be changed."
        return 0
    }

    printf '\nChoose mode: [d] Dry-run only (no changes) / [a] Apply / [c] Cancel: '
    read -r mode
    case "$mode" in
        d|D)
            ok "DRY RUN complete: $operation_count manually selected package(s) would be $action."
            info "No uninstall, disable, install, or package-state command was executed."
            return 0
            ;;
        a|A)
            if [[ ! -r "$UAD_METADATA_FILE" ]] ||
                ! jq -e 'type == "object" and length > 0' "$UAD_METADATA_FILE" >/dev/null 2>&1; then
                err "Cannot apply changes without a valid bundled UAD-NG risk catalogue."
                return 1
            fi
            ;;
        *) warn "Operation cancelled; no changes made."; return 0 ;;
    esac

    # Reversibility before any uninstall, same policy as the Rust engine:
    # no APK code is a refusal, a writable APK needs the reinforced phrase.
    local conditional_count=0 unavailable_count=0 code_path raw_path expected_confirm
    for pkg in "${SELECTED_PACKAGES[@]}"; do
        if ! raw_path="$(run_device_bounded pm path --user 0 "$pkg" 2>/dev/null)"; then
            ((unavailable_count+=1))
            err "Cannot read the APK code path: $pkg"
            continue
        fi
        code_path="$(printf '%s\n' "$raw_path" | sed -n 's/^package://p')"
        code_path="${code_path%%$'\n'*}"
        if [[ -z "$code_path" ]]; then
            ((unavailable_count+=1))
            err "No APK code path for $pkg: restore would be unavailable."
            continue
        fi
        if ! valid_device_path "$code_path"; then
            ((unavailable_count+=1))
            err "Invalid APK code path for $pkg."
            continue
        fi
        if ! run_device_bounded test -e "$code_path" >/dev/null 2>&1; then
            if (( DEVICE_COMMAND_TIMED_OUT )); then
                err "APK code check timed out; no changes made."
                return 1
            fi
            ((unavailable_count+=1))
            err "APK code missing for $pkg ($code_path): restore would be unavailable."
            continue
        fi
        case "$code_path" in
            /system/*|/system_ext/*|/product/*|/vendor/*|/odm/*|/apex/*|/cust/*|/my_*/*) ;;
            *)
                ((conditional_count+=1))
                warn "Conditional reversibility: $pkg ($code_path) is on a writable partition."
                warn "The uninstall may delete the APK; restore is not guaranteed."
                ;;
        esac
    done
    if (( unavailable_count > 0 )); then
        err "Refusing: $unavailable_count package(s) have no restorable APK code. No changes made."
        return 1
    fi
    expected_confirm="APPLY $operation_count"
    if (( conditional_count > 0 )); then
        expected_confirm="APPLY $operation_count CONDITIONAL"
        warn "Type CONDITIONAL only if you accept that the APK of $conditional_count package(s) may be deleted."
    fi

    printf 'Type exactly "%s" to confirm these %s operation(s): ' "$expected_confirm" "$operation_count"
    read -r confirm
    [[ "$confirm" == "$expected_confirm" ]] || {
        warn "Confirmation did not match. No changes made."
        return 0
    }

    installed="$(device_package_list active)" || {
        err "Cannot refresh package inventory; no changes made."
        return 1
    }
    device_brand
    if [[ "$CURRENT_MODEL" != "$initial_device_model" ||
        "$(device_oem_family)" != "$oem_family" ||
        "$(device_rom_info)" != "$initial_rom_info" ]]; then
        warn "Device model, OEM or ROM identity changed after preview. Run Preview again; no changes made."
        return 1
    fi
    ready_count=0
    for pkg in "${SELECTED_PACKAGES[@]}"; do
        metadata="$(uad_metadata_for_package "$pkg")" || return 1
        IFS=$'\t' read -r risk _ _ <<< "$metadata"
        if ! is_whitelisted "$pkg" &&
            [[ "$risk" == "Recommended" || "$risk" == "Advanced" || "$risk" == "Expert" ]] &&
            package_is_installed "$pkg" "$installed"; then
            ((ready_count+=1))
        fi
    done
    if (( ready_count != operation_count )); then
        warn "Device or UAD safety state changed after preview ($operation_count planned, $ready_count still eligible)."
        warn "Run Preview again; no changes made."
        return 1
    fi

    start_log debloat "$LOGD_DIR" uraam-debloat || return 1
    acquire_apply_lock || return 1
    if [[ -e "$URAAM_OPERATION_JOURNAL" ]]; then
        release_apply_lock
        err "A pending operation appeared before apply; run preview/reconciliation again."
        return 1
    fi

    # Revalidate after acquiring the exclusive lock: another URAAM process
    # may have changed the device while this process waited.
    installed="$(device_package_list active)" || {
        release_apply_lock
        err "Cannot verify package inventory under the apply lock; no changes made."
        return 1
    }
    device_brand
    if [[ "$CURRENT_MODEL" != "$initial_device_model" ||
        "$(device_oem_family)" != "$oem_family" ||
        "$(device_rom_info)" != "$initial_rom_info" ]]; then
        release_apply_lock
        warn "Device model, OEM or ROM identity changed while acquiring the apply lock. Run Preview again; no changes made."
        return 1
    fi
    ready_count=0
    for pkg in "${SELECTED_PACKAGES[@]}"; do
        metadata="$(uad_metadata_for_package "$pkg")" || {
            release_apply_lock
            return 1
        }
        IFS=$'\t' read -r risk _ _ <<< "$metadata"
        if ! is_whitelisted "$pkg" &&
            [[ "$risk" == "Recommended" || "$risk" == "Advanced" || "$risk" == "Expert" ]] &&
            package_is_installed "$pkg" "$installed"; then
            ((ready_count+=1))
        fi
    done
    if (( ready_count != operation_count )); then
        release_apply_lock
        warn "Device or UAD safety state changed while acquiring the apply lock ($operation_count planned, $ready_count still eligible)."
        warn "Run Preview again; no changes made."
        return 1
    fi

    # Revalidate APK code availability under the lock: the verdict shown
    # before the confirmation must still hold.
    for pkg in "${SELECTED_PACKAGES[@]}"; do
        raw_path="$(run_device_bounded pm path --user 0 "$pkg" 2>/dev/null)" || raw_path=""
        code_path="$(printf '%s\n' "$raw_path" | sed -n 's/^package://p')"
        code_path="${code_path%%$'\n'*}"
        if [[ -z "$code_path" ]] || ! valid_device_path "$code_path" ||
            ! run_device_bounded test -e "$code_path" >/dev/null 2>&1; then
            release_apply_lock
            err "The APK code of $pkg is no longer available; no changes made."
            return 1
        fi
    done

    for index in "${!SELECTED_PACKAGES[@]}"; do
        pkg="${SELECTED_PACKAGES[$index]}"
        if ! backend_is_available; then
            remaining=$((${#SELECTED_PACKAGES[@]} - index))
            warn "Backend disconnected before operation; stopping the batch."
            warn "$remaining operation(s) not attempted."
            ((skipped+=remaining))
            break
        fi
        printf '%s: ' "$pkg"
        if is_whitelisted "$pkg"; then
            err "became protected; skipped"
            ((skipped+=1))
            continue
        fi
        if ! write_operation_journal started "$action" "$pkg" "$((index+1))" "$operation_count"; then
            err "Could not persist the operation journal; no device command was sent."
            remaining=$((${#SELECTED_PACKAGES[@]} - index))
            ((skipped+=remaining))
            break
        fi
        if [[ "$action" == uninstall ]]; then
            if run_device_bounded pm uninstall -k --user 0 "$pkg" >/dev/null 2>&1; then
                clear_operation_journal || {
                    err "Operation succeeded but journal cleanup failed; inspect device before continuing."
                    ((success+=1))
                    remaining=$((${#SELECTED_PACKAGES[@]} - index - 1))
                    ((skipped+=remaining))
                    break
                }
                ok "uninstalled for user 0"
                ((success+=1))
            else
                write_operation_journal uncertain "$action" "$pkg" "$((index+1))" "$operation_count" || true
                ((failed+=1))
                if (( DEVICE_COMMAND_TIMED_OUT )); then
                    warn "Uninstall timed out; its outcome is unknown. Do not retry this package; inspect the device and refresh inventory."
                    remaining=$((${#SELECTED_PACKAGES[@]} - index - 1))
                    warn "$remaining remaining operation(s) not attempted."
                    ((skipped+=remaining))
                    break
                fi
                err "uninstall failed"
                if ! backend_is_available; then
                    remaining=$((${#SELECTED_PACKAGES[@]} - index - 1))
                    warn "Backend disconnected during operation; stopping the batch."
                    warn "$remaining remaining operation(s) not attempted."
                    ((skipped+=remaining))
                    break
                else
                    warn "Package command failed; outcome may be uncertain. Stopping the batch for manual inspection."
                    remaining=$(("${#SELECTED_PACKAGES[@]}" - index - 1))
                    ((skipped+=remaining))
                    break
                fi
            fi
        else
            if run_device_bounded pm disable-user --user 0 "$pkg" >/dev/null 2>&1; then
                clear_operation_journal || {
                    err "Operation succeeded but journal cleanup failed; inspect device before continuing."
                    ((success+=1))
                    remaining=$((${#SELECTED_PACKAGES[@]} - index - 1))
                    ((skipped+=remaining))
                    break
                }
                ok "disabled"
                ((success+=1))
            else
                write_operation_journal uncertain "$action" "$pkg" "$((index+1))" "$operation_count" || true
                ((failed+=1))
                if (( DEVICE_COMMAND_TIMED_OUT )); then
                    warn "Disable timed out; its outcome is unknown. Do not retry this package; inspect the device and refresh inventory."
                    remaining=$((${#SELECTED_PACKAGES[@]} - index - 1))
                    warn "$remaining remaining operation(s) not attempted."
                    ((skipped+=remaining))
                    break
                fi
                err "disable failed"
                if ! backend_is_available; then
                    remaining=$((${#SELECTED_PACKAGES[@]} - index - 1))
                    warn "Backend disconnected during operation; stopping the batch."
                    warn "$remaining remaining operation(s) not attempted."
                    ((skipped+=remaining))
                    break
                else
                    warn "Package command failed; outcome may be uncertain. Stopping the batch for manual inspection."
                    remaining=$(("${#SELECTED_PACKAGES[@]}" - index - 1))
                    ((skipped+=remaining))
                    break
                fi
            fi
        fi
    done
    release_apply_lock
    msg "${BLUE}----------------------------------------${NC}"
    msg "Summary: ${GREEN}$success succeeded${NC}, ${YELLOW}$skipped skipped${NC}, ${RED}$failed failed${NC}."
    msg "Log: $LOGFILE"
    pause
}

ubackup() {
    local output_dir="$BACKUPS_DIR" date_str output_file
    mkdir -p "$output_dir" || return 1
    date_str="$(date +%Y%m%d_%H%M%S)"
    output_file="$output_dir/Uraam_Restoration_List_${date_str}.json"

    local all_pkgs active_pkgs model android_ver
    all_pkgs="$(device_package_list all)" || return 1
    active_pkgs="$(device_package_list active)" || return 1
    [[ -n "$all_pkgs" ]] || { err "Unable to retrieve installed packages."; return 1; }

    model="$(device_getprop ro.product.model || true)"
    android_ver="$(device_getprop ro.build.version.release || true)"

    comm -23 <(printf '%s\n' "$all_pkgs") <(printf '%s\n' "$active_pkgs") |
        jq -R -s --arg date "$date_str" --arg model "$model" --arg android "$android_ver" '
            [split("\n")[] | select(test("^[A-Za-z][A-Za-z0-9_]*(\\.[A-Za-z0-9_]+)+$")) | {packageName:.}] as $apps
            | {
                name:("Uraam_Restore_List_"+$date),
                description:"Packages not currently installed for Android user 0",
                author:"URAAM", version:"4.4.6",
                device:$model, android_version:$android, created_at:$date, apps:$apps
            }
        ' > "$output_file" || { rm -f "$output_file"; return 1; }

    local count
    count="$(jq '.apps | length' "$output_file" 2>/dev/null)" || count=0
    if (( count == 0 )); then
        rm -f "$output_file"
        warn "No disabled or user-uninstalled packages were found."
        return 0
    fi
    ok "Saved $count package(s) to $output_file"
}

uraam_backup() {
    show_logo
    msg "${BLUE}===============================================${NC}"
    msg "${CYAN}URAAM | BACKUP CREATOR${NC}"
    msg "${BLUE}===============================================${NC}"
    require_backend || return 1
    read -r -p "Create a restoration list of packages missing for user 0? [y/N]: " confirm
    [[ "$confirm" =~ ^[yY]$ ]] || { warn "Cancelled."; return 0; }
    start_log backup "$LOGB_DIR" uraam-backup || return 1
    ubackup
    pause
}

# Absolute device path with no shell metacharacter, safe as one argument.
valid_device_path() {
    [[ "$1" =~ ^(/[A-Za-z0-9._~+=,@%-]+)+$ ]]
}

uraam_restore() {
    show_logo
    msg "${BLUE}=========================================${NC}"
    msg "${CYAN}URAAM | RESTORER${NC}"
    msg "${BLUE}=========================================${NC}"
    require_backend || return 1

    # Mutating operations share one lock: refuse a pending operation journal
    # before the user is asked anything, exactly like the debloater.
    acquire_apply_lock || return 1
    if ! recover_pending_operation; then
        release_apply_lock
        return 1
    fi
    release_apply_lock

    select_json_file "$BACKUPS_DIR" "Available restoration lists:" || return 1
    load_packages_from_json "$SELECTED_FILE" || { pause; return 1; }

    warn "The selected list contains ${#PACKAGES[@]} package(s)."
    read -r -p "Restore these packages for Android user 0? [y/N]: " confirm
    [[ "$confirm" =~ ^[yY]$ ]] || { warn "Cancelled."; return 0; }

    local initial_device_model oem_family rom_info
    device_brand
    initial_device_model="$CURRENT_MODEL"
    oem_family="$(device_oem_family)"
    rom_info="$(device_rom_info)"
    if ! verify_device_identity "$initial_device_model" "$oem_family" "$rom_info"; then
        warn "Device model, OEM or ROM identity changed before the restore batch; no package was restored."
        return 1
    fi

    start_log restore "$LOGR_DIR" uraam-restore || return 1
    local success=0 failed=0 pkg output output_file
    output_file="$(mktemp)" || { err "Cannot allocate an output file."; return 1; }
    acquire_apply_lock || { rm -f -- "$output_file"; return 1; }
    if [[ -e "$URAAM_OPERATION_JOURNAL" ]]; then
        release_apply_lock
        rm -f -- "$output_file"
        err "A pending operation appeared before restore; run reconciliation again."
        return 1
    fi
    # Revalidate under the lock: another URAAM process may have changed the
    # device between the pre-batch check and the lock.
    if ! verify_device_identity "$initial_device_model" "$oem_family" "$rom_info"; then
        release_apply_lock
        rm -f -- "$output_file"
        warn "Device model, OEM or ROM identity changed while acquiring the apply lock; no package restored."
        return 1
    fi
    local code_path reversibility
    for pkg in "${PACKAGES[@]}"; do
        printf '%s: ' "$pkg"
        # Presence in the inventory is not proof: install-existing only works
        # while the APK code still exists. Refuse a package whose code is gone
        # instead of sending a command that must fail.
        # Run the dump directly (not in a command substitution) so the
        # timeout flag stays in this shell.
        if ! run_device_bounded dumpsys package "$pkg" >"$output_file" 2>&1; then
            if (( DEVICE_COMMAND_TIMED_OUT )); then
                warn "Code check timed out; stopping the batch. Inspect the device before retrying."
                ((failed+=1))
                break
            fi
            if ! backend_is_available; then
                warn "Backend disconnected during the code check; stopping the batch."
                ((failed+=1))
                break
            fi
            err "not restored: CODE_CHECK_FAILED"
            ((failed+=1))
            continue
        fi
        code_path="$(sed -n 's/^[[:space:]]*codePath=//p' "$output_file")"
        code_path="${code_path%%$'\n'*}"
        if [[ -z "$code_path" ]]; then
            err "not restored: APK_MISSING (no code path recorded)"
            ((failed+=1))
            continue
        fi
        if ! valid_device_path "$code_path"; then
            err "not restored: INVALID_CODE_PATH"
            ((failed+=1))
            continue
        fi
        if ! run_device_bounded test -e "$code_path" >/dev/null 2>&1; then
            if (( DEVICE_COMMAND_TIMED_OUT )); then
                warn "Code check timed out; stopping the batch. Inspect the device before retrying."
                ((failed+=1))
                break
            fi
            err "not restored: APK_MISSING ($code_path)"
            ((failed+=1))
            continue
        fi
        case "$code_path" in
            /system/*|/system_ext/*|/product/*|/vendor/*|/odm/*|/apex/*|/cust/*|/my_*/*)
                reversibility="read-only code" ;;
            *) reversibility="writable code" ;;
        esac
        if run_device_bounded pm install-existing --user 0 "$pkg" >"$output_file" 2>&1; then
            ok "restored ($reversibility)"
            ok "restored"
            ((success+=1))
        else
            output="$(cat "$output_file" 2>/dev/null || true)"
            err "not restored: ${output:-not present on device, or operation denied}"
            ((failed+=1))
            if (( DEVICE_COMMAND_TIMED_OUT )); then
                warn "Restore timed out; stopping the batch. Inspect the device before retrying."
                break
            fi
            if ! backend_is_available; then
                warn "Backend disconnected; stopping the batch."
                break
            fi
        fi
    done
    release_apply_lock
    rm -f -- "$output_file"
    msg "${BLUE}----------------------------------------${NC}"
    msg "Summary: ${GREEN}$success restored${NC}, ${RED}$failed failed${NC}."
    msg "Log: $LOGFILE"
    pause
}

# ---------------------------------------------------------------------------
# APK installation
# ---------------------------------------------------------------------------

# -g (grant every runtime permission) is opt-in and warned about; the default
# keeps Android's per-application permission prompts.
GRANT_ALL_PERMISSIONS=false
install_one_apk() {
    local apk="$1"
    local remote="/data/local/tmp/uraam-$(date +%s)-$(basename "$apk")"
    local -a install_args=(-r)

    [[ "$GRANT_ALL_PERMISSIONS" == true ]] && install_args+=(-g)

    case "$EXEC_TYPE" in
        ADB)
            local -a cmd=(adb)
            [[ -n "$BACKEND_SERIAL" ]] && cmd+=(-s "$BACKEND_SERIAL")
            run_host_bounded "${cmd[@]}" install "${install_args[@]}" "$apk"
            ;;
        ROOT)
            su -c "cp $(printf '%q' "$apk") $(printf '%q' "$remote")" || return 1
            run_device_bounded pm install "${install_args[@]}" "$remote"
            local result=$?
            su -c "rm -f $(printf '%q' "$remote")" >/dev/null 2>&1 || true
            return "$result"
            ;;
        SHIZUKU)
            local shared_dir="$HOME/storage/downloads/URAAM"
            local shared_apk="$shared_dir/$(basename "$apk")"
            [[ -d "$HOME/storage" ]] || {
                err "Termux storage is not set up. Run termux-setup-storage first."
                return 1
            }
            mkdir -p "$shared_dir" || return 1
            cp -- "$apk" "$shared_apk" || return 1
            run_device_bounded pm install "${install_args[@]}" "$shared_apk"
            local result=$?
            rm -f -- "$shared_apk"
            return "$result"
            ;;
        *)
            return 1
            ;;
    esac
}

request_grant_all_permissions() {
    local answer
    if [[ "${URAAM_GRANT_ALL_PERMISSIONS:-0}" == "1" ]]; then
        warn "URAAM_GRANT_ALL_PERMISSIONS=1: every runtime permission will be granted automatically (-g)."
        GRANT_ALL_PERMISSIONS=true
        return 0
    fi
    warn "Option -g grants EVERY runtime permission to the installed APK, bypassing Android's prompts."
    read -r -p "Grant all runtime permissions automatically for this batch? [y/N]: " answer
    if [[ "$answer" =~ ^[yY]$ ]]; then
        GRANT_ALL_PERMISSIONS=true
    else
        GRANT_ALL_PERMISSIONS=false
    fi
}

uraam_installer() {
    show_logo
    msg "${BLUE}==========================================${NC}"
    msg "${CYAN}URAAM | APK INSTALLER${NC}"
    msg "Place APK files in: $APP_DIR"
    msg "${BLUE}----------------------------------------${NC}"
    require_backend || return 1

    acquire_apply_lock || return 1
    if ! recover_pending_operation; then
        release_apply_lock
        return 1
    fi
    release_apply_lock

    local -a apks=()
    shopt -s nullglob
    apks=("$APP_DIR"/*.apk)
    shopt -u nullglob
    ((${#apks[@]} > 0)) || { err "No APK files found in $APP_DIR."; pause; return 1; }

    local confirm apk output output_file ok_count=0 fail_count=0
    local initial_device_model oem_family rom_info
    printf 'Found %d APK(s).\n' "${#apks[@]}"
    read -r -p "Install all of them? [y/N]: " confirm
    [[ "$confirm" =~ ^[yY]$ ]] || return 0

    request_grant_all_permissions

    device_brand
    initial_device_model="$CURRENT_MODEL"
    oem_family="$(device_oem_family)"
    rom_info="$(device_rom_info)"
    if ! verify_device_identity "$initial_device_model" "$oem_family" "$rom_info"; then
        warn "Device model, OEM or ROM identity changed before the installation batch; no APK was installed."
        pause
        return 1
    fi

    output_file="$(mktemp)" || { err "Cannot allocate an output file."; return 1; }
    acquire_apply_lock || { rm -f -- "$output_file"; return 1; }
    if [[ -e "$URAAM_OPERATION_JOURNAL" ]]; then
        release_apply_lock
        rm -f -- "$output_file"
        err "A pending operation appeared before installation; run reconciliation again."
        return 1
    fi
    if ! verify_device_identity "$initial_device_model" "$oem_family" "$rom_info"; then
        release_apply_lock
        rm -f -- "$output_file"
        warn "Device model, OEM or ROM identity changed while acquiring the apply lock; no APK was installed."
        return 1
    fi
    for apk in "${apks[@]}"; do
        printf 'Installing %s... ' "$(basename "$apk")"
        if install_one_apk "$apk" >"$output_file" 2>&1; then
            ok "installed"
            ((ok_count+=1))
        else
            output="$(cat "$output_file" 2>/dev/null || true)"
            err "installation failed"
            [[ -n "$output" ]] && printf '      %s\n' "$output"
            if (( HOST_COMMAND_TIMED_OUT || DEVICE_COMMAND_TIMED_OUT )); then
                warn "Installation timed out; stopping the batch. Inspect the device before retrying."
                ((fail_count+=1))
                break
            fi
            ((fail_count+=1))
        fi
    done
    release_apply_lock
    rm -f -- "$output_file"
    msg "Summary: ${GREEN}$ok_count installed${NC}, ${RED}$fail_count failed${NC}."
    pause
}

# ---------------------------------------------------------------------------
# Logs
# ---------------------------------------------------------------------------

view_logs() {
    local directory="$1" label="$2"
    show_logo
    local -a logs=()
    shopt -s nullglob
    logs=("$directory"/*.log)
    shopt -u nullglob
    ((${#logs[@]} > 0)) || { warn "No $label logs found."; pause; return 0; }

    if command -v less >/dev/null 2>&1; then
        less -R "${logs[@]}"
    elif command -v nano >/dev/null 2>&1; then
        nano -v "${logs[@]}"
    else
        cat "${logs[@]}"
        pause
    fi
}

vl_menu() {
    show_logo
    printf ' [1] Debloat logs\n [2] Restore logs\n [3] Backup logs\n [4] Return\n [5] Exit\n'
    read -r -p "Choice: " choice
    case "$choice" in
        1) view_logs "$LOGD_DIR" debloat ;;
        2) view_logs "$LOGR_DIR" restore ;;
        3) view_logs "$LOGB_DIR" backup ;;
        4) return 0 ;;
        5) exit 0 ;;
        *) warn "Invalid option."; sleep 1 ;;
    esac
}

# ---------------------------------------------------------------------------
# Update engine
# ---------------------------------------------------------------------------

# ---------------------------------------------------------------------------
# Release resolution without the GitHub API
# ---------------------------------------------------------------------------
# The stable /releases/latest redirect names the current tag. Unlike the
# api.github.com endpoint it needs no account, token or shared API quota.
resolve_latest_release_tag() {
    local effective repo_path
    repo_path="${REPO_URL#https://github.com/}"
    repo_path="${repo_path%.git}"
    effective="$(curl --fail --location --silent --show-error --retry 2 \
        --connect-timeout 15 --max-time 45 \
        --output /dev/null --write-out '%{url_effective}' \
        "https://github.com/${repo_path}/releases/latest")" || return 1
    case "$effective" in
        */releases/tag/*) printf '%s\n' "${effective##*/}" ;;
        *) return 1 ;;
    esac
}

# Deterministic asset names: never infer the Debian package from an unordered
# GitHub asset list that may contain the Termux package first.
release_asset_name() {
    local version="$1"
    if is_termux; then
        printf 'uraam-termux_%s_all.deb\n' "$version"
    else
        printf 'uraam-debian_%s_all.deb\n' "$version"
    fi
}

# Debian version ordering when dpkg is available; numeric-suffix fallback.
version_compare() {
    local remote="$1" op="$2" local_ver="$3" sorted
    if command -v dpkg >/dev/null 2>&1; then
        dpkg --compare-versions "$remote" "$op" "$local_ver" 2>/dev/null
        return $?
    fi
    sorted="$(printf '%s\n%s\n' "$local_ver" "$remote" | sort -V | tail -n1)"
    case "$op" in
        gt) [[ "$remote" != "$local_ver" && "$sorted" == "$remote" ]] ;;
        ge) [[ "$sorted" == "$remote" ]] ;;
        eq) [[ "$remote" == "$local_ver" ]] ;;
        lt) [[ "$remote" != "$local_ver" && "$sorted" == "$local_ver" ]] ;;
        le) [[ "$sorted" == "$local_ver" ]] ;;
        *) return 2 ;;
    esac
}

installed_deb_version() {
    local package_name version=""
    command -v dpkg-query >/dev/null 2>&1 || return 0
    for package_name in uraam uraam-debian; do
        version="$(dpkg-query -W -f='${Version}' "$package_name" 2>/dev/null || true)"
        [[ -n "$version" ]] && { printf '%s\n' "${version#v}"; return 0; }
    done
}

# Local package fallback: no GitHub account, token, API quota or network.
offer_local_deb_update() {
    local local_deb="${URAAM_LOCAL_DEB:-}" installer_cmd=()
    if [[ -z "$local_deb" ]]; then
        printf 'A local URAAM .deb can still be installed without network.\n'
        read -r -p "Path to a local .deb (empty to cancel): " local_deb || true
    fi
    [[ -n "$local_deb" ]] || return 1
    [[ -r "$local_deb" ]] || { err "Local package is not readable: $local_deb"; return 1; }
    if ! command -v dpkg-deb >/dev/null 2>&1 || ! dpkg-deb --info "$local_deb" >/dev/null 2>&1; then
        err "Not a valid Debian package: $local_deb"
        return 1
    fi
    if [[ "$(id -u)" -eq 0 ]]; then installer_cmd=(apt-get); else installer_cmd=(sudo apt-get); fi
    "${installer_cmd[@]}" install -y "$local_deb"
}

# ---------------------------------------------------------------------------
# Update provenance and atomic replacement
# ---------------------------------------------------------------------------
sha256_file() {
    local file="$1"
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum -- "$file" | awk '{print $1}'
    elif command -v shasum >/dev/null 2>&1; then
        shasum -a 256 -- "$file" | awk '{print $1}'
    else
        return 1
    fi
}

# The manifest is published in the same release as the assets. It proves
# integrity against corruption or a truncated download, not authenticity:
# whoever can replace the asset can replace the checksum too. A signature with
# an out-of-band key is a separate maintainer decision.
checksum_for_asset() {
    local manifest="$1" asset="$2"
    awk -v asset="$asset" '
        $2 == asset || $2 == "*" asset { print $1; found = 1; exit }
        END { exit !found }
    ' "$manifest"
}

verify_sha256() {
    local file="$1" expected="$2" actual
    actual="$(sha256_file "$file")" || return 1
    [[ -n "$expected" && "$actual" == "$expected" ]]
}

as_root() {
    if [[ "$(id -u)" -eq 0 ]]; then
        "$@"
    elif command -v sudo >/dev/null 2>&1; then
        sudo "$@"
    elif command -v doas >/dev/null 2>&1; then
        doas "$@"
    else
        return 1
    fi
}

# Single rename used by the transactional replacement below. Tests override
# this function to inject a failure between the two renames.
replace_file() {
    local source="$1" target="$2"
    if [[ -w "$(dirname "$target")" ]]; then
        mv -f -- "$source" "$target"
    else
        as_root mv -f -- "$source" "$target"
    fi
}

install_staged_file() {
    local source="$1" mode="$2" target="$3"
    if [[ -w "$(dirname "$target")" ]]; then
        install -m "$mode" -- "$source" "$target"
    else
        as_root install -m "$mode" -- "$source" "$target"
    fi
}

# Replace the UAD metadata and the engine together. Both files are staged next
# to their targets (so each rename is atomic) and the previous state is
# restored if the second replacement fails.
install_update_pair() {
    local script_source="$1" script_target="$2" metadata_source="$3" metadata_target="$4"
    local script_dir metadata_dir script_new metadata_new script_old metadata_old
    local had_metadata=0

    script_dir="$(dirname "$script_target")"
    metadata_dir="$(dirname "$metadata_target")"
    script_new="$script_dir/.uraam-new-script.$$"
    metadata_new="$metadata_dir/.uraam-new-metadata.$$"
    script_old="$script_dir/.uraam-old-script.$$"
    metadata_old="$metadata_dir/.uraam-old-metadata.$$"

    [[ -d "$metadata_dir" ]] || as_root mkdir -p "$metadata_dir" || return 1

    install_staged_file "$script_source" 0755 "$script_new" || return 1
    if ! install_staged_file "$metadata_source" 0644 "$metadata_new"; then
        as_root rm -f -- "$script_new"
        return 1
    fi
    if ! as_root cp -p -- "$script_target" "$script_old"; then
        as_root rm -f -- "$script_new" "$metadata_new"
        return 1
    fi
    if [[ -e "$metadata_target" ]]; then
        had_metadata=1
        if ! as_root cp -p -- "$metadata_target" "$metadata_old"; then
            as_root rm -f -- "$script_new" "$metadata_new" "$script_old"
            return 1
        fi
    fi

    if ! replace_file "$metadata_new" "$metadata_target"; then
        as_root rm -f -- "$script_new" "$script_old" "$metadata_old"
        return 1
    fi
    if ! replace_file "$script_new" "$script_target"; then
        if (( had_metadata )); then
            replace_file "$metadata_old" "$metadata_target" ||
                err "Rollback of the UAD metadata failed; restore it manually from $metadata_old."
        else
            as_root rm -f -- "$metadata_target"
        fi
        as_root rm -f -- "$script_new" "$script_old"
        err "Engine replacement failed; the previous script and metadata were restored."
        return 1
    fi
    as_root rm -f -- "$script_old" "$metadata_old"
}

update_uraam() {
    show_logo
    msg "${BLUE}========================================${NC}"
    msg "${CYAN}=== URAAM | SCRIPT UPDATER ===${NC}"
    read -r -p "Download and replace the current script and UAD metadata? [y/N]: " confirm
    [[ "$confirm" =~ ^[yY]$ ]] || { warn "Update cancelled."; return 0; }

    command -v curl >/dev/null 2>&1 || { err "curl is required."; return 1; }
    command -v jq >/dev/null 2>&1 || { err "jq is required."; return 1; }

    local target_bin="$SOURCE" latest_tag remote_ver release_base bundle_name
    local metadata_target="$URAAM_SHARE_DIR/Configs/uad/uad_lists.json"
    local manifest archive extract_dir tmp_file tmp_metadata expected

    latest_tag="$(resolve_latest_release_tag)" || {
        err "Unable to resolve the latest release tag (no GitHub API, account or token is used)."
        return 1
    }
    remote_ver="${latest_tag#v}"
    if ! version_compare "$remote_ver" gt "$URAAM_VERSION"; then
        if version_compare "$remote_ver" eq "$URAAM_VERSION"; then
            ok "URAAM is already up to date (${URAAM_VERSION})."
        else
            err "Downgrade to ${remote_ver} refused (installed: ${URAAM_VERSION})."
        fi
        return 0
    fi
    release_base="${REPO_URL}/releases/download/${latest_tag}"
    bundle_name="uraam-source_${remote_ver}.tar.gz"
    info "Updating from ${URAAM_VERSION} to ${remote_ver} (${latest_tag})."

    manifest="$(mktemp)" || return 1
    archive="$(mktemp "${TMPDIR:-/tmp}/uraam-source.XXXXXX.tar.gz")" || { rm -f "$manifest"; return 1; }
    if ! curl -fL --retry 2 --connect-timeout 15 --max-time 180 "$release_base/SHA256SUMS" -o "$manifest"; then
        rm -f "$manifest" "$archive"
        err "Cannot download the published SHA-256 manifest; current installation was not changed."
        return 1
    fi
    if ! curl -fL --retry 2 --connect-timeout 15 --max-time 180 "$release_base/$bundle_name" -o "$archive"; then
        rm -f "$manifest" "$archive"
        err "Source bundle download failed; current installation was not changed."
        return 1
    fi
    if ! expected="$(checksum_for_asset "$manifest" "$bundle_name")"; then
        rm -f "$manifest" "$archive"
        err "The release publishes no SHA-256 for ${bundle_name}; refusing to update."
        return 1
    fi
    rm -f "$manifest"
    if ! verify_sha256 "$archive" "$expected"; then
        rm -f "$archive"
        err "SHA-256 mismatch for ${bundle_name}; current installation was not changed."
        return 1
    fi

    extract_dir="$(mktemp -d)" || { rm -f "$archive"; return 1; }
    if ! tar -xzf "$archive" -C "$extract_dir" --strip-components=1; then
        rm -f "$archive"; rm -rf "$extract_dir"
        err "Downloaded source bundle is not a valid archive; current installation was not changed."
        return 1
    fi
    rm -f "$archive"
    tmp_file="$extract_dir/uraam.sh"
    tmp_metadata="$extract_dir/Configs/uad/uad_lists.json"
    if [[ ! -s "$tmp_file" || ! -r "$tmp_metadata" ]]; then
        rm -rf "$extract_dir"
        err "Source bundle is incomplete; current installation was not changed."
        return 1
    fi
    if ! bash -n "$tmp_file"; then
        rm -rf "$extract_dir"
        err "Downloaded script has a Bash syntax error; current installation was not changed."
        return 1
    fi
    if ! jq -e 'type == "object" and length > 0 and all(.[]; (.removal == "Recommended" or .removal == "Advanced" or .removal == "Expert" or .removal == "Unsafe") and (.description | type == "string") and (.list | type == "string"))' "$tmp_metadata" >/dev/null; then
        rm -rf "$extract_dir"
        err "Downloaded UAD-NG metadata failed validation; current installation was not changed."
        return 1
    fi

    if ! install_update_pair "$tmp_file" "$target_bin" "$tmp_metadata" "$metadata_target"; then
        rm -rf "$extract_dir"
        return 1
    fi
    rm -rf "$extract_dir"
    ok "URAAM script and UAD-NG metadata updated."
    read -r -p "Press Enter to restart..." || true
    exec "$target_bin" "${URAAM_ORIGINAL_ARGS[@]}"
}

# Download a release asset and verify it against the release SHA256SUMS.
verify_release_asset() {
    local tag="$1" asset="$2" file="$3" manifest expected
    manifest="$(mktemp)" || return 1
    if ! curl -fL --retry 2 --connect-timeout 15 --max-time 180 \
        "${REPO_URL}/releases/download/${tag}/SHA256SUMS" -o "$manifest"; then
        rm -f "$manifest"
        err "Cannot download the published SHA-256 manifest; refusing to install an unverified package."
        return 1
    fi
    if ! expected="$(checksum_for_asset "$manifest" "$asset")"; then
        rm -f "$manifest"
        err "The release publishes no SHA-256 for ${asset}; refusing to install it."
        return 1
    fi
    rm -f "$manifest"
    if ! verify_sha256 "$file" "$expected"; then
        err "SHA-256 mismatch for ${asset}; the package was not installed."
        return 1
    fi
}

check_and_update() {
    show_logo
    if ! is_installed_via_deb uraam && ! is_installed_via_deb uraam-debian; then
        update_uraam
        return $?
    fi

    ensure_jq || return 1
    command -v curl >/dev/null 2>&1 || { err "curl is required."; return 1; }

    local latest_tag remote_ver local_ver deb_name deb_url tmp_deb
    latest_tag="$(resolve_latest_release_tag)" || {
        err "Unable to resolve the latest URAAM release (no GitHub API is used)."
        info "The existing installation was not changed."
        if offer_local_deb_update; then pause; return 0; fi
        pause
        return 1
    }
    remote_ver="${latest_tag#v}"
    local_ver="$(installed_deb_version)"
    printf 'Installed: %s\nLatest:    %s\n' "${local_ver:-unknown}" "$remote_ver"

    if [[ -n "$local_ver" ]]; then
        if version_compare "$remote_ver" lt "$local_ver"; then
            err "Latest published release (${latest_tag}) is older than the installed ${local_ver}; downgrade refused."
            pause
            return 0
        fi
        if version_compare "$remote_ver" eq "$local_ver"; then
            ok "URAAM is up to date."
            pause
            return 0
        fi
    fi

    deb_name="$(release_asset_name "$remote_ver")"
    deb_url="${REPO_URL}/releases/download/${latest_tag}/${deb_name}"
    info "Selected package: ${deb_name}"

    read -r -p "Install version $latest_tag? [y/N]: " confirm
    [[ "$confirm" =~ ^[yY]$ ]] || { warn "Update cancelled."; return 0; }

    tmp_deb="$(mktemp --suffix=.deb)" || return 1
    if ! curl -fL --retry 2 --connect-timeout 15 "$deb_url" -o "$tmp_deb"; then
        rm -f "$tmp_deb"
        err "Package download failed; the installed version was not changed."
        if offer_local_deb_update; then pause; return 0; fi
        return 1
    fi
    if ! dpkg-deb --info "$tmp_deb" >/dev/null 2>&1; then
        rm -f "$tmp_deb"
        err "Downloaded file is not a valid Debian package."
        return 1
    fi
    if ! verify_release_asset "$latest_tag" "$deb_name" "$tmp_deb"; then
        rm -f "$tmp_deb"
        if offer_local_deb_update; then pause; return 0; fi
        return 1
    fi
    if sudo apt-get install -y "$tmp_deb"; then
        rm -f "$tmp_deb"
        ok "URAAM updated to $latest_tag. Restart the application."
        return 0
    fi
    rm -f "$tmp_deb"
    err "Package installation failed."
    return 1
}

# ---------------------------------------------------------------------------
# Main dashboard
# ---------------------------------------------------------------------------

show_main_menu() {
    show_logo
    msg "${BLUE}--------------------------------------------------------${NC}"
    msg ".      ${CYAN}=== URAAM v${URAAM_VERSION} Dashboard ===${NC}"
    msg "${BLUE}--------------------------------------------------------${NC}"
    detect_backend_status || true
    if [[ -e "$URAAM_OPERATION_JOURNAL" ]]; then
        warn "An unfinished package operation requires inspection before the next debloat apply."
    fi
    msg "${BLUE}--------------------------------------------------------${NC}"
    printf 'Debloat configurations: %s\n' "${USER_DEBLOAT_DIR/#$HOME/~}"
    printf 'APK directory:          %s\n' "${APP_DIR/#$HOME/~}"
    printf 'Backup / restore:       %s\n' "${BACKUPS_DIR/#$HOME/~}"
    msg "${BLUE}--------------------------------------------------------${NC}"
    printf ' [d] Debloat apps\n'
    printf ' [i] Install APK(s)\n'
    printf ' [b] Backup restoration list\n'
    printf ' [r] Restore packages\n'
    printf ' [w] Wireless menu\n'
    printf ' [l] View logs\n'
    printf ' [u] Update URAAM\n'
    printf ' [e] Exit\n'
}

handle_menu_choice() {
    case "$1" in
        d|D) uraam_debloat ;;
        i|I) uraam_installer ;;
        b|B) uraam_backup ;;
        r|R) uraam_restore ;;
        w|W) wireless_menu ;;
        l|L) vl_menu ;;
        u|U) check_and_update ;;
        e|E) msg "${GREEN}Goodbye!${NC}"; exit 0 ;;
        *) warn "Invalid option."; sleep 1 ;;
    esac
}

main() {
    init_directories || exit 1
    term_set_storage

    while true; do
        show_main_menu
        read -r -p "Enter choice: " user_choice || exit 0
        handle_menu_choice "$user_choice"
    done
}

if [[ "${URAAM_TESTING:-0}" != "1" ]]; then
    main "$@"
fi
