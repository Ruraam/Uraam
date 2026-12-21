#!/usr/bin/env bash
# Regression tests for release resolution and update decisions without the
# GitHub API. Network, dpkg and package installation are host-side mocks; no
# device and no real package is touched.
set -euo pipefail

ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
TMP_DIR="$(mktemp -d)"
trap 'rm -rf -- "$TMP_DIR"' EXIT

fail() { printf 'FAIL: %s\n' "$*" >&2; exit 1; }
pass() { printf 'PASS: %s\n' "$*"; }

# ---------------------------------------------------------------------------
# Fixtures
# ---------------------------------------------------------------------------
DEB_TREE="$TMP_DIR/deb/uraam_9.9.9_all"
mkdir -p "$DEB_TREE/DEBIAN"
chmod 0755 "$DEB_TREE" "$DEB_TREE/DEBIAN"
cat > "$DEB_TREE/DEBIAN/control" <<'EOF'
Package: uraam
Version: 9.9.9
Architecture: all
Maintainer: Test <test@example.com>
Description: URAAM updater test fixture
EOF
dpkg-deb --build "$DEB_TREE" "$TMP_DIR/mock.deb" >/dev/null
export MOCK_DEB="$TMP_DIR/mock.deb"
export MOCK_SCRIPT="$ROOT/uraam.sh"
export MOCK_CATALOG="$ROOT/Configs/uad/uad_lists.json"
export MOCK_URL_LOG="$TMP_DIR/url.log"
export MOCK_INSTALL_LOG="$TMP_DIR/install.log"

MOCKBIN="$TMP_DIR/mockbin"
mkdir -p "$MOCKBIN"
cat > "$MOCKBIN/curl" <<'MOCK'
#!/usr/bin/env bash
write_out="" output="" url=""
while (($#)); do
    case "$1" in
        -w|--write-out) write_out="$2"; shift 2 ;;
        --write-out=*) write_out="${1#*=}"; shift ;;
        -o|--output) output="$2"; shift 2 ;;
        --output=*) output="${1#*=}"; shift ;;
        --*) shift ;;
        -*) shift ;;
        *) url="$1"; shift ;;
    esac
done
case "$url" in
    */releases/latest)
        [[ -z "${MOCK_REDIRECT_FAIL:-}" ]] || exit 22
        effective="https://github.com/Ruraam/Uraam/releases/tag/${MOCK_RELEASE_TAG:-v5.2.0}"
        if [[ "$write_out" == *url_effective* ]]; then
            printf '%s' "$effective"
        else
            printf '%s\n' "$effective"
        fi
        ;;
    */releases/download/*)
        [[ -z "${MOCK_DOWNLOAD_FAIL:-}" ]] || exit 22
        printf '%s\n' "$url" >> "$MOCK_URL_LOG"
        if [[ -n "$output" && "$output" != /dev/null ]]; then
            cp -- "$MOCK_DEB" "$output"
        fi
        ;;
    https://raw.githubusercontent.com/*)
        printf '%s\n' "$url" >> "$MOCK_URL_LOG"
        [[ -n "$output" ]] || exit 2
        case "$url" in
            */uraam.sh) cp -- "$MOCK_SCRIPT" "$output" ;;
            */Configs/uad/uad_lists.json) cp -- "$MOCK_CATALOG" "$output" ;;
            *) exit 22 ;;
        esac
        ;;
    *)
        printf 'mock curl: unexpected URL: %s\n' "$url" >&2
        exit 22
        ;;
esac
MOCK
cat > "$MOCKBIN/dpkg-query" <<'MOCK'
#!/usr/bin/env bash
printf '%s' "${MOCK_LOCAL_VERSION:-}"
MOCK
cat > "$MOCKBIN/apt-get" <<'MOCK'
#!/usr/bin/env bash
printf '%s\n' "$*" >> "$MOCK_INSTALL_LOG"
MOCK
chmod +x "$MOCKBIN/curl" "$MOCKBIN/dpkg-query" "$MOCKBIN/apt-get"
export PATH="$MOCKBIN:$PATH"
reset_logs() { : > "$MOCK_URL_LOG"; : > "$MOCK_INSTALL_LOG"; }
reset_logs

# ---------------------------------------------------------------------------
# installer.sh
# ---------------------------------------------------------------------------
(
    export URAAM_INSTALLER_TESTING=1
    # shellcheck source=../installer.sh
    source "$ROOT/installer.sh"
    IS_TERMUX=false
    show_logo() { :; }
    pause_menu() { :; }
    gui_dependencies() { return 1; }
    confirm_yes() { case "$1" in *Desktop*) return 1 ;; *) return 0 ;; esac; }
    run_as_root() { "$@"; }

    [[ "$(resolve_latest_release_tag)" == "v5.2.0" ]] || fail "installer did not resolve the redirect tag"
    pass "installer resolves the latest tag from the release redirect"

    [[ "$(release_asset_name 5.2.0)" == "uraam-debian_5.2.0_all.deb" ]] ||
        fail "installer selected a non-Debian asset name"
    IS_TERMUX=true
    [[ "$(release_asset_name 5.2.0)" == "uraam-termux_5.2.0_all.deb" ]] ||
        fail "installer selected a non-Termux asset name"
    IS_TERMUX=false
    pass "installer selects the exact Debian or Termux asset name"

    # Higher remote version: the deterministic Debian asset is downloaded.
    reset_logs
    MOCK_LOCAL_VERSION=5.0.0 deb_uraam </dev/null >/dev/null
    grep -Fq "releases/download/v5.2.0/uraam-debian_5.2.0_all.deb" "$MOCK_URL_LOG" ||
        fail "installer did not download the Debian asset for a newer release"
    grep -Fq "install -y" "$MOCK_INSTALL_LOG" || fail "installer did not install the downloaded package"
    pass "installer updates from a newer release using the Debian asset"

    # Equal version: no download and no installation.
    reset_logs
    MOCK_LOCAL_VERSION=5.2.0 deb_uraam </dev/null >/dev/null
    [[ ! -s "$MOCK_URL_LOG" && ! -s "$MOCK_INSTALL_LOG" ]] ||
        fail "installer acted on an already up-to-date system"
    pass "installer reports an equal version as up to date"

    # Older remote version: downgrade refused, nothing downloaded.
    reset_logs
    MOCK_LOCAL_VERSION=5.3.0 deb_uraam </dev/null >/dev/null
    [[ ! -s "$MOCK_URL_LOG" && ! -s "$MOCK_INSTALL_LOG" ]] ||
        fail "installer accepted a downgrade"
    pass "installer refuses a downgrade using Debian version ordering"

    # Redirect blocked: existing installation untouched, local fallback offered.
    reset_logs
    if MOCK_REDIRECT_FAIL=1 MOCK_LOCAL_VERSION=5.0.0 deb_uraam </dev/null >/dev/null; then
        fail "installer reported success while the release redirect failed"
    fi
    [[ ! -s "$MOCK_INSTALL_LOG" ]] || fail "installer changed the system after a network failure"
    pass "installer leaves the installation intact when the redirect fails"

    # Redirect blocked but the user provides a local .deb: no network at all.
    reset_logs
    URAAM_LOCAL_DEB="$MOCK_DEB" MOCK_REDIRECT_FAIL=1 MOCK_LOCAL_VERSION=5.0.0 deb_uraam </dev/null >/dev/null
    grep -Fq "$MOCK_DEB" "$MOCK_INSTALL_LOG" || fail "installer did not install the local .deb fallback"
    [[ ! -s "$MOCK_URL_LOG" ]] || fail "local fallback unexpectedly used the network"
    pass "installer installs a user-provided local .deb without network"
)

# ---------------------------------------------------------------------------
# uraam.sh
# ---------------------------------------------------------------------------
(
    ENGINE_ROOT="$TMP_DIR/engine"
    ENGINE_BIN="$ENGINE_ROOT/usr/local/bin/uraam"
    mkdir -p "$(dirname "$ENGINE_BIN")" "$ENGINE_ROOT/usr/local/share/uraam/Configs/uad"
    cp "$ROOT/uraam.sh" "$ENGINE_BIN"
    export URAAM_TESTING=1
    # shellcheck source=../uraam.sh
    source "$ENGINE_BIN"
    show_logo() { :; }
    pause() { :; }
    ensure_jq() { return 0; }
    is_installed_via_deb() { return 0; }
    sudo() { "$@"; }

    [[ "$(resolve_latest_release_tag)" == "v5.2.0" ]] || fail "engine did not resolve the redirect tag"
    pass "engine resolves the latest tag from the release redirect"

    [[ "$(release_asset_name 5.2.0)" == "uraam-debian_5.2.0_all.deb" ]] ||
        fail "engine selected a non-Debian asset name"
    pass "engine selects the exact Debian asset name"

    reset_logs
    MOCK_LOCAL_VERSION=5.0.0 check_and_update <<< "y" >/dev/null
    grep -Fq "releases/download/v5.2.0/uraam-debian_5.2.0_all.deb" "$MOCK_URL_LOG" ||
        fail "engine did not download the Debian asset for a newer release"
    pass "engine updates from a newer release using the Debian asset"

    reset_logs
    MOCK_LOCAL_VERSION=5.2.0 check_and_update </dev/null >/dev/null
    [[ ! -s "$MOCK_URL_LOG" ]] || fail "engine acted on an already up-to-date system"
    pass "engine reports an equal version as up to date"

    reset_logs
    MOCK_LOCAL_VERSION=5.3.0 check_and_update </dev/null >/dev/null
    [[ ! -s "$MOCK_URL_LOG" ]] || fail "engine accepted a downgrade"
    pass "engine refuses a downgrade using Debian version ordering"

    # Script updater: pinned tag instead of the mutable main branch.
    reset_logs
    printf 'y\n\n' | MOCK_RELEASE_TAG=v5.3.0 update_uraam >/dev/null
    grep -Fq "raw.githubusercontent.com/Ruraam/Uraam/v5.3.0/uraam.sh" "$MOCK_URL_LOG" ||
        fail "script updater did not use the pinned release tag"
    grep -q "/main/" "$MOCK_URL_LOG" && fail "script updater still reads the mutable main branch"
    pass "script updater downloads from the pinned release tag"

    reset_logs
    URAAM_VERSION=5.3.0 MOCK_RELEASE_TAG=v5.2.0 update_uraam <<< "y" >/dev/null
    [[ ! -s "$MOCK_URL_LOG" ]] || fail "script updater accepted a downgrade"
    pass "script updater refuses a downgrade"
)
