#!/usr/bin/env bash
# ==============================================================================
# Installer & Lifecycle Manager for URAAM
# Project : URAAM (Universal Ruvomain Android App-Manager)
# Author  : Ruvyrom & Community
# License : GPL-3.0
# ==============================================================================

set -uo pipefail

# ------------------------------------------------------------------------------
# Configuration & Endpoints
# ------------------------------------------------------------------------------
CURRENT_VERSION="5.3.0"
REPO_OWNER="Ruraam"
REPO_NAME="Uraam"
BRANCH="main"
REPO_URL="https://github.com/${REPO_OWNER}/${REPO_NAME}"
RELEASE_PAGE_URL="${REPO_URL}/releases/latest"
SOURCE_ARCHIVE_URL="https://codeload.github.com/${REPO_OWNER}/${REPO_NAME}/tar.gz/refs/heads/${BRANCH}"
TERMUX_DEFAULT_PREFIX="/data/data/com.termux/files/usr"
# Sandbox override used by the layout tests; empty in normal installations.
INSTALL_ROOT="${URAAM_INSTALL_ROOT:-}"

# ------------------------------------------------------------------------------
# UIStyles & TrueColor Palette
# ------------------------------------------------------------------------------
if [[ -t 1 ]]; then
    BOLD='\033[1m'
    DIM='\033[2m'
    RED='\033[38;5;196m'
    GREEN='\033[38;5;46m'
    YELLOW='\033[38;5;220m'
    BLUE='\033[38;5;39m'
    PURPLE='\033[38;5;135m'
    CYAN='\033[38;5;51m'
    GRAY='\033[38;5;242m'
    WHITE='\033[38;5;231m'
    NC='\033[0m'
else
    BOLD='' DIM='' RED='' GREEN='' YELLOW='' BLUE='' PURPLE='' CYAN='' GRAY='' WHITE='' NC=''
fi

IS_TERMUX=false
CURRENT_MODEL=""
SCRIPT_TMP=""

# ------------------------------------------------------------------------------
# Trap & Cleanups
# ------------------------------------------------------------------------------
cleanup() {
    local exit_code=$?
    # Stop cursor hiding if interrupted
    printf '\033[?25h' 2>/dev/null || true
    if [[ -n "${SCRIPT_TMP:-}" && -e "$SCRIPT_TMP" ]]; then
        rm -f -- "$SCRIPT_TMP"
    fi
    exit "$exit_code"
}
trap cleanup EXIT INT TERM

# ------------------------------------------------------------------------------
# UI Primitives & Animations
# ------------------------------------------------------------------------------
msg() {
    printf '%b\n' "$*"
}

log_info() {
    printf "  ${BLUE}●${NC} %b\n" "$*"
}

log_success() {
    printf "  ${GREEN}✔${NC} %b\n" "$*"
}

log_warn() {
    printf "  ${YELLOW}▲${NC} %b\n" "$*"
}

log_error() {
    printf "  ${RED}✖${NC} %b\n" "$*"
}

log_step() {
    printf "  ${PURPLE}➜${NC} %b\n" "$*"
}

pause_menu() {
    local prompt="${1:-  ${GRAY}Press [ENTER] to return to menu...${NC}}"
    printf '\n'
    read -r -p "$(printf '%b' "$prompt")" _ || true
}

confirm_yes() {
    local prompt="$1"
    local answer=""
    printf "  ${YELLOW}?${NC} %b ${DIM}[y/N]${NC}: " "$prompt"
    read -r answer || true
    [[ "$answer" =~ ^[yY]([eE][sS])?$ ]]
}

run_with_spinner() {
    local msg="$1"
    shift
    local pid spinner i
    spinner=("⠋" "⠙" "⠹" "⠸" "⠼" "⠴" "⠦" "⠧" "⠇" "⠏")

    printf '\033[?25l' # Hide cursor
    "$@" >/dev/null 2>&1 &
    pid=$!

    i=0
    while kill -0 "$pid" 2>/dev/null; do
        printf "\r${CYAN}%s${NC} %b..." "${spinner[i]}" "$msg"
        i=$(( (i + 1) % 10 ))
        sleep 0.08
    done

    wait "$pid"
    local res=$?
    printf '\033[?25h' # Show cursor

    if [[ $res -eq 0 ]]; then
        printf "\r  ${GREEN}✔${NC} %b... ${GREEN}Done${NC}\n" "$msg"
        return 0
    else
        printf "\r  ${RED}✖${NC} %b... ${RED}Failed${NC}\n" "$msg"
        return $res
    fi
}

have_command() {
    command -v "$1" >/dev/null 2>&1
}

# ------------------------------------------------------------------------------
# Release resolution without the GitHub API
# ------------------------------------------------------------------------------
# The stable /releases/latest redirect names the current tag. It needs no
# account, token or API quota, unlike api.github.com.
resolve_latest_release_tag() {
    local effective
    effective="$(curl --fail --location --silent --show-error --retry 2 \
        --connect-timeout 15 --max-time 45 \
        --output /dev/null --write-out '%{url_effective}' "$RELEASE_PAGE_URL")" || return 1
    case "$effective" in
        */releases/tag/*) printf '%s\n' "${effective##*/}" ;;
        *) return 1 ;;
    esac
}

# Deterministic asset names replace GitHub asset listing, which could select
# the Termux package on a Debian host depending on asset order.
release_asset_name() {
    local version="$1"
    if [[ "$IS_TERMUX" == true ]]; then
        printf 'uraam-termux_%s_all.deb\n' "$version"
    else
        printf 'uraam-debian_%s_all.deb\n' "$version"
    fi
}

# Debian version ordering when dpkg is available; numeric-suffix fallback.
version_compare() {
    local remote="$1" op="$2" local_ver="$3" sorted
    if have_command dpkg; then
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
    have_command dpkg-query || return 0
    for package_name in uraam uraam-debian; do
        version="$(dpkg-query -W -f='${Version}' "$package_name" 2>/dev/null || true)"
        [[ -n "$version" ]] && { printf '%s\n' "${version#v}"; return 0; }
    done
}

sha256_file() {
    local file="$1"
    if have_command sha256sum; then
        sha256sum -- "$file" | awk '{print $1}'
    elif have_command shasum; then
        shasum -a 256 -- "$file" | awk '{print $1}'
    else
        return 1
    fi
}

# A checksum published beside the asset proves integrity, not authenticity:
# whoever can replace the asset can replace the manifest too. A signature with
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
    if [[ "${EUID:-$(id -u)}" -eq 0 ]]; then
        "$@"
    elif have_command sudo; then
        sudo "$@"
    elif have_command doas; then
        doas "$@"
    else
        return 1
    fi
}

run_as_root() {
    if [[ "${EUID:-$(id -u)}" -eq 0 ]]; then
        "$@"
    elif have_command sudo; then
        sudo "$@"
    elif have_command su; then
        su -c "$(printf '%q ' "$@")"
    else
        log_error "Root privileges required (${DIM}sudo${NC} or ${DIM}su${NC} missing)."
        return 1
    fi
}

# ------------------------------------------------------------------------------
# System & Hardware Detection
# ------------------------------------------------------------------------------
is_termux() {
    [[ -d /data/data/com.termux ]] || [[ "${PREFIX:-}" == *"/com.termux"* ]]
}

# Absolute destinations honour URAAM_INSTALL_ROOT so layout tests can install
# into a throwaway directory without touching the host system.
linux_prefix() {
    printf '%s\n' "${INSTALL_ROOT}/usr/local"
}

termux_prefix() {
    printf '%s\n' "${INSTALL_ROOT}${PREFIX:-$TERMUX_DEFAULT_PREFIX}"
}

install_prefix() {
    if [[ "$IS_TERMUX" == true ]]; then
        termux_prefix
    else
        linux_prefix
    fi
}

is_debian_like() {
    [[ -r /etc/os-release ]] || return 1
    local id="" id_like=""
    # shellcheck disable=SC1091
    . /etc/os-release
    id="${ID:-}"
    id_like="${ID_LIKE:-}"

    case "$id" in
        debian|ubuntu|linuxmint|pop|elementary|zorin) return 0 ;;
    esac
    [[ " ${id_like,,} " == *" debian "* || " ${id_like,,} " == *" ubuntu "* ]]
}

is_installed_via_deb() {
    local package_name
    [[ "$IS_TERMUX" == true ]] && return 1
    have_command dpkg-query || return 1

    for package_name in "${@:-uraam-debian}" uraam-debian uraam; do
        [[ -n "$package_name" ]] || continue
        if dpkg-query -W -f='${Status}' "$package_name" 2>/dev/null | grep -q 'install ok installed'; then
            return 0
        fi
    done
    return 1
}

device_brand() {
    local brand="" model="" android_version="" vendor="" product=""

    if have_command getprop; then
        brand="$(getprop ro.product.manufacturer 2>/dev/null || true)"
        model="$(getprop ro.product.model 2>/dev/null || true)"
        android_version="$(getprop ro.build.version.release 2>/dev/null || true)"
    fi

    if [[ -n "$brand" || -n "$model" ]]; then
        [[ -n "$android_version" ]] && android_version=" (Android ${android_version})"
        CURRENT_MODEL="${brand:+${brand^} }${model}${android_version}"
        return
    fi

    if [[ -r /sys/devices/virtual/dmi/id/sys_vendor ]]; then
        vendor="$(cat /sys/devices/virtual/dmi/id/sys_vendor 2>/dev/null || true)"
    fi
    if [[ -r /sys/devices/virtual/dmi/id/product_name ]]; then
        product="$(cat /sys/devices/virtual/dmi/id/product_name 2>/dev/null || true)"
    fi

    CURRENT_MODEL="$(printf '%s ' "$vendor" "$product" "$(uname -s)" "$(uname -m)" | sed 's/[[:space:]]*$//')"
}

# ------------------------------------------------------------------------------
# Visual Banner
# ------------------------------------------------------------------------------
show_logo() {
    device_brand
    [[ -t 1 ]] && clear 2>/dev/null || true

    printf '%b' "$PURPLE"
    cat <<'EOF'
            _    _  _____   ___    ___   _   _
           |:|  |:||:::::\ /:::\  /:::\ |:\ /:|
           |:|\_|:||:|,|:||:|,|:||:|,|:||:|"|:|
            \:::::||:| |:\|:| |:||:| |:||:| |:|
EOF
    printf '%b' "$NC"
    msg "          ${BOLD}${WHITE}Universal Ruvomain Android App Manager${NC}"
    msg "          ${DIM}Installer & Maintenance Engine v${CURRENT_VERSION}${NC}"
    printf '\n'
    msg "  ╭─────────────────────────────────────────────────────╮"
    printf "  │  ${BLUE}%-11s${NC} : %-37s│\n" "Platform" "${CURRENT_MODEL:-Linux / Generic}"
    printf "  │  ${BLUE}%-11s${NC} : %-37s│\n" "Repository" "${REPO_OWNER}/${REPO_NAME}"
    printf "  │  ${BLUE}%-11s${NC} : %-37s              │\n" "Runtime" "$(have_command uraam && printf "${GREEN}Detected${NC}" || printf "${GRAY}Not detected${NC}")"
    msg "  ╰─────────────────────────────────────────────────────╯"
    printf '\n'
}

# ------------------------------------------------------------------------------
# Dependency Resolution
# ------------------------------------------------------------------------------
term_set_storage() {
    if is_termux; then
        IS_TERMUX=true
        PREFIX="${PREFIX:-/data/data/com.termux/files/usr}"

        if [[ ! -d "$HOME/storage" ]] && have_command termux-setup-storage; then
            log_warn "Android storage permission might be required for operations."
            termux-setup-storage || true
        fi
    else
        IS_TERMUX=false
    fi
}

install_dependencies() {
    local missing=("$@")
    ((${#missing[@]} == 0)) && return 0

    log_step "Installing core dependencies: ${BOLD}${missing[*]}${NC}"

    if [[ "$IS_TERMUX" == true ]]; then
        have_command pkg || {
            log_error "Termux package manager (${DIM}pkg${NC}) not reachable."
            return 1
        }
        pkg update -y && pkg install -y "${missing[@]}"
    elif have_command apt-get; then
        run_as_root apt-get update && run_as_root apt-get install -y "${missing[@]}"
    elif have_command pacman; then
        run_as_root pacman -Sy --needed --noconfirm "${missing[@]}"
    elif have_command dnf; then
        run_as_root dnf install -y "${missing[@]}"
    elif have_command zypper; then
        run_as_root zypper --non-interactive install "${missing[@]}"
    elif have_command apk; then
        run_as_root apk add "${missing[@]}"
    else
        log_error "No recognized package manager. Install manually: ${BOLD}${missing[*]}${NC}"
        return 1
    fi
}

check_dependencies() {
    term_set_storage
    local required=(curl jq)
    local missing=()
    local dep

    for dep in "${required[@]}"; do
        have_command "$dep" || missing+=("$dep")
    done

    if ((${#missing[@]} > 0)); then
        install_dependencies "${missing[@]}" || {
            log_error "Dependency resolution failed."
            return 1
        }
    fi
}

# ------------------------------------------------------------------------------
# Source payload (engine, UAD-NG catalogue, curated profiles, GUI)
# ------------------------------------------------------------------------------
install_local_payload() {
    local source="$1" dest="$2"
    if [[ -d "$source" ]]; then
        cp -a -- "$source/." "$dest/"
    elif [[ -f "$source" ]]; then
        tar -xzf "$source" -C "$dest" --strip-components=1 2>/dev/null || {
            log_error "Local payload is not a valid archive: $source"
            return 1
        }
    else
        log_error "Local payload not found: $source"
        return 1
    fi
}

# Fetch the pinned release source bundle and verify its published SHA-256
# before using it. URAAM_LOCAL_PAYLOAD=<dir|tar.gz> is the offline path; its
# provenance is the user's responsibility.
download_source_payload() {
    local dest="$1" latest_tag remote_ver release_base bundle_name
    local manifest archive expected
    [[ -n "$dest" && -d "$dest" ]] || return 1

    if [[ -n "${URAAM_LOCAL_PAYLOAD:-}" ]]; then
        log_info "Using local URAAM payload: ${URAAM_LOCAL_PAYLOAD}"
        install_local_payload "$URAAM_LOCAL_PAYLOAD" "$dest" || return 1
    else
        latest_tag="$(resolve_latest_release_tag)" || {
            log_error "Unable to resolve the latest URAAM release (no GitHub API is used)."
            log_info "Use URAAM_LOCAL_PAYLOAD=<dir|tar.gz> or a local .deb instead."
            return 1
        }
        remote_ver="${latest_tag#v}"
        release_base="${REPO_URL}/releases/download/${latest_tag}"
        bundle_name="uraam-source_${remote_ver}.tar.gz"

        manifest="$(mktemp "${TMPDIR:-/tmp}/uraam-sums.XXXXXX")" || return 1
        archive="$(mktemp "${TMPDIR:-/tmp}/uraam-source.XXXXXX.tar.gz")" || {
            rm -f -- "$manifest"
            return 1
        }
        log_info "Downloading URAAM payload (${latest_tag})..."
        if ! curl --fail --location --silent --show-error --retry 2 --connect-timeout 15 \
            --max-time 180 "${release_base}/SHA256SUMS" -o "$manifest"; then
            rm -f -- "$manifest" "$archive"
            log_error "Cannot download the published SHA-256 manifest; no installation was performed."
            return 1
        fi
        if ! curl --fail --location --silent --show-error --retry 2 --connect-timeout 15 \
            --max-time 180 "${release_base}/${bundle_name}" -o "$archive"; then
            rm -f -- "$manifest" "$archive"
            log_error "URAAM payload download failed; no installation was performed."
            return 1
        fi
        if ! expected="$(checksum_for_asset "$manifest" "$bundle_name")"; then
            rm -f -- "$manifest" "$archive"
            log_error "The release publishes no SHA-256 for ${bundle_name}; refusing to install."
            return 1
        fi
        rm -f -- "$manifest"
        if ! verify_sha256 "$archive" "$expected"; then
            rm -f -- "$archive"
            log_error "SHA-256 mismatch for ${bundle_name}; no installation was performed."
            return 1
        fi
        if ! tar -xzf "$archive" -C "$dest" --strip-components=1 2>/dev/null; then
            rm -f -- "$archive"
            log_error "Downloaded URAAM payload is not a valid archive."
            return 1
        fi
        rm -f -- "$archive"
    fi

    if [[ ! -s "$dest/uraam.sh" || ! -r "$dest/Configs/uad/uad_lists.json" ]]; then
        log_error "URAAM payload is incomplete (engine or UAD-NG catalogue missing)."
        return 1
    fi
}

validate_source_payload() {
    local payload="$1"
    [[ -s "$payload/uraam.sh" ]] || {
        log_error "URAAM engine is missing from the payload."
        return 1
    }
    head -n 1 "$payload/uraam.sh" | grep -q '^#!/.*bash' || {
        log_error "URAAM engine has no Bash shebang."
        return 1
    }
    bash -n "$payload/uraam.sh" || {
        log_error "URAAM engine has a Bash syntax error."
        return 1
    }
    have_command jq || {
        log_error "jq is required to validate the UAD-NG catalogue."
        return 1
    }
    jq -e 'type == "object" and length > 0' "$payload/Configs/uad/uad_lists.json" >/dev/null 2>&1 || {
        log_error "Bundled UAD-NG catalogue is missing or invalid."
        return 1
    }
    compgen -G "$payload/Configs/debloat/*.json" >/dev/null || {
        log_error "No curated debloat profile is present in the payload."
        return 1
    }
}

install_share_payload() {
    local payload="$1" share_dir="$2" file
    run_as_root install -d "$share_dir/Configs/uad" "$share_dir/Configs/debloat" || return 1
    run_as_root install -m 0644 "$payload/Configs/uad/uad_lists.json" \
        "$share_dir/Configs/uad/uad_lists.json" || return 1
    if [[ -r "$payload/Configs/uad/source.json" ]]; then
        run_as_root install -m 0644 "$payload/Configs/uad/source.json" \
            "$share_dir/Configs/uad/source.json" || return 1
    fi
    for file in "$payload"/Configs/debloat/*.json; do
        [[ -f "$file" ]] || continue
        run_as_root install -m 0644 "$file" "$share_dir/Configs/debloat/$(basename "$file")" || return 1
    done
}

# ------------------------------------------------------------------------------
# Optional Linux desktop integration
# ------------------------------------------------------------------------------
gui_dependencies() {
    local packages=()
    [[ "$IS_TERMUX" == true ]] && { log_warn "URAAM Desktop is not available inside Termux."; return 1; }
    if have_command apt-get; then packages=(python3 python3-gi gir1.2-gtk-4.0)
    elif have_command pacman; then packages=(python python-gobject gtk4)
    elif have_command dnf; then packages=(python3 python3-gobject gtk4)
    elif have_command zypper; then packages=(python3 python3-gobject gtk4)
    elif have_command apk; then packages=(python3 py3-gobject3 gtk4)
    else log_error "Install Python 3, PyGObject and GTK4 manually."; return 1
    fi
    install_dependencies "${packages[@]}"
}

register_deb_gui() {
    [[ -r /usr/share/uraam/uraam.desktop ]] || {
        log_error "The packaged desktop entry is missing."
        return 1
    }
    run_as_root install -D -m 0644 /usr/share/uraam/uraam.desktop /usr/share/applications/uraam.desktop || return 1
    have_command update-desktop-database && run_as_root update-desktop-database /usr/share/applications >/dev/null 2>&1 || true
    have_command gtk-update-icon-cache && run_as_root gtk-update-icon-cache -q -t -f /usr/share/icons/hicolor >/dev/null 2>&1 || true
    log_success "URAAM Desktop is registered in the applications menu."
}

install_standalone_gui() {
    local payload_dir="${1:-}" tmp_dir="" prefix share_dir launcher
    [[ "$IS_TERMUX" == true ]] && { log_warn "URAAM Desktop is not available inside Termux."; return 1; }
    gui_dependencies || return 1
    prefix="$(linux_prefix)"
    share_dir="$prefix/share/uraam"

    if [[ -z "$payload_dir" ]]; then
        tmp_dir="$(mktemp -d "${TMPDIR:-/tmp}/uraam-gui.XXXXXX")" || return 1
        payload_dir="$tmp_dir"
        if ! download_source_payload "$payload_dir" || ! validate_source_payload "$payload_dir"; then
            rm -rf -- "$tmp_dir"
            return 1
        fi
    fi

    log_info "Installing URAAM Desktop components..."
    if ! bash -n "$payload_dir/uraam-api.sh" ||
        ! python3 -m py_compile "$payload_dir/GUI/main.py" "$payload_dir/GUI/api_protocol.py" "$payload_dir/GUI/bridge_process.py" ||
        ! grep -q '<svg' "$payload_dir/assets/uraam_logo.svg" 2>/dev/null; then
        [[ -n "$tmp_dir" ]] && rm -rf -- "$tmp_dir"
        log_error "Desktop component validation failed."
        return 1
    fi

    cat > "${payload_dir}/uraam.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=URAAM Desktop
GenericName=Android App Manager
Comment=Manage Android applications with URAAM
Exec=uraam-gui
TryExec=uraam-gui
Icon=uraam
Terminal=false
Categories=Utility;System;
StartupWMClass=org.ruraam.uraam
EOF

    launcher="$(mktemp "${TMPDIR:-/tmp}/uraam-gui-launcher.XXXXXX")" || {
        [[ -n "$tmp_dir" ]] && rm -rf -- "$tmp_dir"
        return 1
    }
    cat > "$launcher" <<EOF
#!/usr/bin/env bash
set -euo pipefail
exec python3 "$share_dir/GUI/main.py" "\$@"
EOF

    if ! run_as_root install -d "$share_dir/GUI" "$prefix/bin" \
        "$prefix/share/applications" "$prefix/share/icons/hicolor/scalable/apps"; then
        rm -f -- "$launcher"; [[ -n "$tmp_dir" ]] && rm -rf -- "$tmp_dir"
        return 1
    fi
    if ! run_as_root install -m 0755 "$payload_dir/uraam.sh" "$share_dir/uraam.sh" ||
        ! run_as_root install -m 0644 "$payload_dir/uraam-api.sh" "$share_dir/uraam-api.sh" ||
        ! run_as_root install -m 0644 "$payload_dir/GUI/main.py" "$share_dir/GUI/main.py" ||
        ! run_as_root install -m 0644 "$payload_dir/GUI/api_protocol.py" "$share_dir/GUI/api_protocol.py" ||
        ! run_as_root install -m 0644 "$payload_dir/GUI/bridge_process.py" "$share_dir/GUI/bridge_process.py" ||
        ! run_as_root install -m 0644 "$payload_dir/GUI/theme.css" "$share_dir/GUI/theme.css" ||
        ! run_as_root install -m 0644 "$payload_dir/assets/uraam_logo.svg" "$prefix/share/icons/hicolor/scalable/apps/uraam.svg" ||
        ! run_as_root install -m 0644 "$payload_dir/uraam.desktop" "$prefix/share/applications/uraam.desktop" ||
        ! run_as_root install -m 0755 "$launcher" "$prefix/bin/uraam-gui" ||
        ! install_share_payload "$payload_dir" "$share_dir"; then
        rm -f -- "$launcher"; [[ -n "$tmp_dir" ]] && rm -rf -- "$tmp_dir"
        log_error "URAAM Desktop installation failed."
        return 1
    fi
    rm -f -- "$launcher"
    run_as_root chmod 0755 "$share_dir/uraam-api.sh" || true
    have_command update-desktop-database && run_as_root update-desktop-database "$prefix/share/applications" >/dev/null 2>&1 || true
    have_command gtk-update-icon-cache && run_as_root gtk-update-icon-cache -q -t -f "$prefix/share/icons/hicolor" >/dev/null 2>&1 || true
    [[ -n "$tmp_dir" ]] && rm -rf -- "$tmp_dir"
    log_success "URAAM Desktop installed. Find it in the applications menu or run uraam-gui."
}

# ------------------------------------------------------------------------------
# Standalone Mode
# ------------------------------------------------------------------------------
standalone_uraam() {
    show_logo
    log_step "${BOLD}URAAM Standalone Engine Installation${NC}"
    printf '\n'

    if ! confirm_yes "Download and deploy latest URAAM engine?"; then
        log_warn "Installation cancelled by user."
        pause_menu
        return 0
    fi

    local target_bin prefix share_dir payload_dir
    prefix="$(install_prefix)"
    target_bin="$prefix/bin/uraam"
    share_dir="$prefix/share/uraam"

    payload_dir="$(mktemp -d "${TMPDIR:-/tmp}/uraam-payload.XXXXXX")" || {
        log_error "Failed to allocate temporary memory pointer."
        return 1
    }
    if ! download_source_payload "$payload_dir" || ! validate_source_payload "$payload_dir"; then
        rm -rf -- "$payload_dir"
        pause_menu
        return 1
    fi

    if ! run_as_root install -d "$(dirname "$target_bin")" ||
        ! install_share_payload "$payload_dir" "$share_dir" ||
        ! run_as_root install -m 0755 "$payload_dir/uraam.sh" "$target_bin"; then
        rm -rf -- "$payload_dir"
        log_error "Installation failed; no working URAAM executable was deployed."
        pause_menu
        return 1
    fi

    log_success "URAAM successfully installed to ${BOLD}${target_bin}${NC}"
    if [[ "$IS_TERMUX" != true ]] && confirm_yes "Install optional URAAM Desktop (GTK4 GUI)?"; then
        install_standalone_gui "$payload_dir" ||
            log_warn "URAAM CLI remains installed; desktop integration was not completed."
    fi
    rm -rf -- "$payload_dir"

    if [[ "$IS_TERMUX" == true && ! -f "$HOME/.shortcuts/URAAM" ]]; then
        printf '\n'
        if confirm_yes "Create Home-Screen Quick-Launch (Termux:Widget)?"; then
            mkdir -p "$HOME/.shortcuts"
            cat > "$HOME/.shortcuts/URAAM" <<'EOF'
#!/data/data/com.termux/files/usr/bin/bash
exec uraam "$@"
EOF
            chmod 0755 "$HOME/.shortcuts/URAAM"
            log_success "Shortcut linked: ~/.shortcuts/URAAM"
        fi
    fi

    printf '\n'
    if confirm_yes "Execute URAAM immediately?"; then
        exec "$target_bin"
    fi
}

# ------------------------------------------------------------------------------
# Debian Package Mode
# ------------------------------------------------------------------------------
install_deb_package() {
    local deb="$1"
    if have_command apt-get; then
        run_as_root apt-get install -y "$deb"
    elif have_command dpkg; then
        run_as_root dpkg -i "$deb"
    else
        log_error "Neither apt-get nor dpkg is available to install the package."
        return 1
    fi
}

# Local package fallback: no GitHub account, token or network is required.
offer_local_deb_install() {
    local local_deb="${URAAM_LOCAL_DEB:-}"
    if [[ -z "$local_deb" ]]; then
        printf '  A local URAAM .deb can still be installed without network.\n'
        read -r -p "  Path to a local .deb (empty to cancel): " local_deb || true
    fi
    [[ -n "$local_deb" ]] || return 1
    [[ -r "$local_deb" ]] || { log_error "Local package is not readable: $local_deb"; return 1; }
    if ! have_command dpkg-deb || ! dpkg-deb --info "$local_deb" >/dev/null 2>&1; then
        log_error "Not a valid Debian package: $local_deb"
        return 1
    fi
    log_step "Installing local package: ${local_deb}"
    install_deb_package "$local_deb"
}

# Download a release asset and verify it against the release SHA256SUMS.
verify_release_asset() {
    local tag="$1" asset="$2" file="$3" manifest expected
    manifest="$(mktemp "${TMPDIR:-/tmp}/uraam-sums.XXXXXX")" || return 1
    if ! curl --fail --location --silent --show-error --retry 2 --connect-timeout 15 \
        --max-time 180 "${REPO_URL}/releases/download/${tag}/SHA256SUMS" -o "$manifest"; then
        rm -f -- "$manifest"
        log_error "Cannot download the published SHA-256 manifest; refusing to install an unverified package."
        return 1
    fi
    if ! expected="$(checksum_for_asset "$manifest" "$asset")"; then
        rm -f -- "$manifest"
        log_error "The release publishes no SHA-256 for ${asset}; refusing to install it."
        return 1
    fi
    rm -f -- "$manifest"
    if ! verify_sha256 "$file" "$expected"; then
        log_error "SHA-256 mismatch for ${asset}; the package was not installed."
        return 1
    fi
}

deb_uraam() {
    show_logo

    if ! is_debian_like; then
        log_warn "Target system is non-Debian based. Routing to standalone installer..."
        sleep 1.2
        standalone_uraam
        return $?
    fi

    log_step "${BOLD}URAAM Debian Architecture Maintenance${NC}"
    printf '\n'

    local latest_tag remote_ver local_ver deb_name deb_url tmp_deb

    log_info "Resolving the latest release from the stable release redirect..."
    if ! latest_tag="$(resolve_latest_release_tag)"; then
        log_error "Unable to resolve the latest URAAM release (no GitHub API is used)."
        log_info "The existing installation was not changed."
        if offer_local_deb_install; then
            pause_menu
            return 0
        fi
        pause_menu
        return 1
    fi
    remote_ver="${latest_tag#v}"
    local_ver="$(installed_deb_version)"

    msg "  ╭────────────────────────────────────────╮"
    printf "  │  Installed version : %-18s│\n" "${local_ver:-None}"
    printf "  │  Latest version    : %-18s│\n" "${remote_ver}"
    msg "  ╰────────────────────────────────────────╯"
    printf '\n'

    if [[ -n "$local_ver" ]]; then
        if version_compare "$remote_ver" lt "$local_ver"; then
            log_warn "Latest published release (${latest_tag}) is older than the installed ${local_ver}; downgrade refused."
            pause_menu
            return 0
        fi
        if version_compare "$remote_ver" eq "$local_ver"; then
            log_success "Current system runtime is strictly up-to-date."
            if confirm_yes "Install dependencies for optional URAAM Desktop (GTK4 GUI)?"; then
                if [[ -x /usr/bin/uraam-gui && -r /usr/share/uraam/GUI/main.py ]]; then
                    gui_dependencies && register_deb_gui && log_success "URAAM Desktop dependencies are ready."
                else
                    log_warn "This package does not include URAAM Desktop. Update to a release with GUI integration first."
                fi
            fi
            pause_menu
            return 0
        fi
    fi

    deb_name="$(release_asset_name "$remote_ver")"
    deb_url="${REPO_URL}/releases/download/${latest_tag}/${deb_name}"
    log_info "Selected package: ${BOLD}${deb_name}${NC}"

    if ! confirm_yes "Download and apply update package (${BOLD}${latest_tag}${NC})?"; then
        log_warn "Operation interrupted."
        pause_menu
        return 0
    fi

    tmp_deb="$(mktemp "${TMPDIR:-/tmp}/uraam-${remote_ver}.XXXXXX.deb")" || return 1
    printf '\n'
    log_info "Downloading package payload..."

    if ! curl --fail --location --show-error --retry 2 --connect-timeout 15 --progress-bar -o "$tmp_deb" "$deb_url"; then
        rm -f -- "$tmp_deb"
        log_error "Download failed; the installed version was not changed."
        if offer_local_deb_install; then
            pause_menu
            return 0
        fi
        pause_menu
        return 1
    fi

    if ! have_command dpkg-deb || ! dpkg-deb --info "$tmp_deb" >/dev/null 2>&1; then
        rm -f -- "$tmp_deb"
        log_error "Corrupted package control headers; the installed version was not changed."
        pause_menu
        return 1
    fi

    if ! verify_release_asset "$latest_tag" "$deb_name" "$tmp_deb"; then
        rm -f -- "$tmp_deb"
        if offer_local_deb_install; then
            pause_menu
            return 0
        fi
        pause_menu
        return 1
    fi

    log_step "Injecting into APT package database..."
    if install_deb_package "$tmp_deb"; then
        rm -f -- "$tmp_deb"
        log_success "URAAM successfully updated to ${BOLD}${latest_tag}${NC}."
        if confirm_yes "Install optional URAAM Desktop (GTK4 GUI)?"; then
            if gui_dependencies; then register_deb_gui || log_warn "GUI dependencies are installed, but desktop registration failed."; else log_warn "The Bash version is installed, but GUI dependencies could not be installed."; fi
        fi
        pause_menu
        return 0
    fi

    rm -f -- "$tmp_deb"
    log_error "dpkg engine installation failure."
    pause_menu
    return 1
}

# ------------------------------------------------------------------------------
# Uninstallation
# ------------------------------------------------------------------------------
uninstall_uraam() {
    show_logo
    log_step "${BOLD}${RED}Dangerous Action: Complete Uninstall${NC}"
    printf '\n'

    if ! confirm_yes "${RED}Do you strictly confirm removing URAAM binaries?${NC}"; then
        log_info "Operation aborted."
        pause_menu
        return 0
    fi

    printf '\n'
    if [[ "$IS_TERMUX" == true ]]; then
        local prefix
        prefix="$(termux_prefix)"
        # The Termux package is named uraam, not uraam-termux.
        if have_command dpkg &&
            dpkg-query -W -f='${Status}' uraam 2>/dev/null | grep -q 'install ok installed'; then
            dpkg -r uraam 2>/dev/null || true
        fi
        rm -f -- "$prefix/bin/uraam"
        rm -rf -- "$prefix/share/uraam"
        rm -f -- "$HOME/.shortcuts/URAAM"
    else
        local package_name prefix
        local -a installed_packages=()
        prefix="$(linux_prefix)"
        if is_debian_like && have_command dpkg-query; then
            for package_name in uraam uraam-debian; do
                if dpkg-query -W -f='${Status}' "$package_name" 2>/dev/null | grep -q 'install ok installed'; then
                    installed_packages+=("$package_name")
                fi
            done
        fi
        if ((${#installed_packages[@]} > 0)); then
            run_as_root apt-get remove -y "${installed_packages[@]}" 2>/dev/null || true
        fi
        if [[ -e "$prefix/bin/uraam" ]]; then
            run_as_root rm -f -- "$prefix/bin/uraam" || return 1
        fi
        run_as_root rm -f -- "$prefix/bin/uraam-gui" "$prefix/share/applications/uraam.desktop" "$prefix/share/icons/hicolor/scalable/apps/uraam.svg" || return 1
        run_as_root rm -rf -- "$prefix/share/uraam" || return 1
        have_command update-desktop-database && run_as_root update-desktop-database "$prefix/share/applications" >/dev/null 2>&1 || true
        have_command gtk-update-icon-cache && run_as_root gtk-update-icon-cache -q -t -f "$prefix/share/icons/hicolor" >/dev/null 2>&1 || true
    fi

    log_success "URAAM executable system hooks successfully removed."
    log_info "Local configurations and backup archives have been intentionally preserved."
    pause_menu
}

# ------------------------------------------------------------------------------
# Core Menu Loop
# ------------------------------------------------------------------------------
show_menu() {
    local choice install_label

    while true; do
        show_logo

        install_label="Install / Update Engine"
        if is_installed_via_deb; then
            install_label="Update / Reinstall System Package (.deb)"
        elif have_command uraam; then
            install_label="Synchronize / Update Executable"
        fi

        msg "  ${BOLD}Select an action:${NC}"
        printf '\n'
        printf "    ${CYAN}[1]${NC} %b\n" "$install_label"
        printf "    ${CYAN}[2]${NC} %b\n" "Uninstall URAAM"
        printf "    ${GRAY}[0] Exit Session${NC}\n"
        printf '\n'

        read -r -p "  Enter index [0-2]: " choice || choice="0"

        case "$choice" in
            1) deb_uraam ;;
            2) uninstall_uraam ;;
            0)
                [[ -t 1 ]] && clear 2>/dev/null || true
                msg "${GREEN}Process closed. Have a nice debloating!${NC}"
                return 0
                ;;
            *)
                log_error "Invalid selection index."
                sleep 0.8
                ;;
        esac
    done
}

main() {
    term_set_storage
    check_dependencies
    show_menu
}

if [[ "${URAAM_INSTALLER_TESTING:-0}" != "1" ]]; then
    main "$@"
fi
