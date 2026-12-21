#!/usr/bin/env bash
# Regression tests for release resolution, update provenance and update
# decisions without the GitHub API. Network, dpkg and package installation are
# host-side mocks; no device and no real package is touched.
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

# Source bundle used by the updater. Its engine records the arguments it is
# restarted with, which exercises the "$@" preservation bug.
BUNDLE_TREE="$TMP_DIR/bundle/uraam-source_5.3.0"
mkdir -p "$BUNDLE_TREE/Configs/uad"
cp "$ROOT/Configs/uad/uad_lists.json" "$BUNDLE_TREE/Configs/uad/"
cat > "$BUNDLE_TREE/uraam.sh" <<'STUB'
#!/usr/bin/env bash
printf '%s\n' "$@" > "${ARGS_LOG:-/dev/null}"
STUB
chmod 0755 "$BUNDLE_TREE/uraam.sh"
BUNDLE="$TMP_DIR/uraam-source_5.3.0.tar.gz"
tar -czf "$BUNDLE" -C "$TMP_DIR/bundle" uraam-source_5.3.0
export MOCK_BUNDLE="$BUNDLE"

MOCK_MANIFEST="$TMP_DIR/SHA256SUMS"
export MOCK_MANIFEST
{
    printf '%s  uraam-debian_5.2.0_all.deb\n' "$(sha256sum "$MOCK_DEB" | awk '{print $1}')"
    printf '%s  uraam-termux_5.2.0_all.deb\n' "$(sha256sum "$MOCK_DEB" | awk '{print $1}')"
    printf '%s  uraam-source_5.3.0.tar.gz\n' "$(sha256sum "$BUNDLE" | awk '{print $1}')"
} > "$MOCK_MANIFEST"

CORRUPT_DEB_MANIFEST="$TMP_DIR/SHA256SUMS.corrupt-deb"
sed 's/^[0-9a-f]*  uraam-debian_5.2.0_all.deb$/0000000000000000000000000000000000000000000000000000000000000000  uraam-debian_5.2.0_all.deb/' \
    "$MOCK_MANIFEST" > "$CORRUPT_DEB_MANIFEST"
CORRUPT_BUNDLE_MANIFEST="$TMP_DIR/SHA256SUMS.corrupt-bundle"
sed 's/^[0-9a-f]*  uraam-source_5.3.0.tar.gz$/0000000000000000000000000000000000000000000000000000000000000000  uraam-source_5.3.0.tar.gz/' \
    "$MOCK_MANIFEST" > "$CORRUPT_BUNDLE_MANIFEST"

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
        [[ -n "$output" && "$output" != /dev/null ]] || exit 0
        case "$url" in
            */SHA256SUMS) cat -- "$MOCK_MANIFEST" > "$output" ;;
            */uraam-source_*.tar.gz) cp -- "$MOCK_BUNDLE" "$output" ;;
            *.deb) cp -- "$MOCK_DEB" "$output" ;;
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

    # Higher remote version: the deterministic Debian asset is downloaded and
    # its published SHA-256 is verified.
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

    # Redirect blocked: existing installation untouched.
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

    # Corrupted package: checksum mismatch must block the privileged install.
    reset_logs
    if MOCK_MANIFEST="$CORRUPT_DEB_MANIFEST" MOCK_LOCAL_VERSION=5.0.0 deb_uraam </dev/null >/dev/null; then
        fail "installer reported success for a package with a bad checksum"
    fi
    [[ ! -s "$MOCK_INSTALL_LOG" ]] || fail "installer installed a package with a bad checksum"
    pass "installer refuses a .deb whose SHA-256 does not match"
)

# ---------------------------------------------------------------------------
# uraam.sh
# ---------------------------------------------------------------------------
(
    ENGINE_ROOT="$TMP_DIR/engine"
    ENGINE_BIN="$ENGINE_ROOT/usr/local/bin/uraam"
    ENGINE_META="$ENGINE_ROOT/usr/local/share/uraam/Configs/uad/uad_lists.json"
    mkdir -p "$(dirname "$ENGINE_BIN")" "$(dirname "$ENGINE_META")"
    cp "$ROOT/uraam.sh" "$ENGINE_BIN"
    printf '%s\n' '{"sentinel":"installed metadata"}' > "$ENGINE_META"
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
    MOCK_LOCAL_VERSION=5.2.0 check_and_update <<< "y" >/dev/null
    [[ ! -s "$MOCK_URL_LOG" ]] || fail "engine acted on an already up-to-date system"
    pass "engine reports an equal version as up to date"

    reset_logs
    MOCK_LOCAL_VERSION=5.3.0 check_and_update <<< "y" >/dev/null
    [[ ! -s "$MOCK_URL_LOG" ]] || fail "engine accepted a downgrade"
    pass "engine refuses a downgrade using Debian version ordering"

    reset_logs
    if MOCK_MANIFEST="$CORRUPT_DEB_MANIFEST" MOCK_LOCAL_VERSION=5.0.0 check_and_update <<< "y" >/dev/null; then
        fail "engine reported success for a package with a bad checksum"
    fi
    [[ ! -s "$MOCK_INSTALL_LOG" ]] || fail "engine installed a package with a bad checksum"
    pass "engine refuses a .deb whose SHA-256 does not match"

    # Script updater: pinned tag, verified bundle, arguments preserved.
    reset_logs
    (
        set -- "arg-one" "arg-two"
        source "$ENGINE_BIN"
        show_logo() { :; }
        pause() { :; }
        sudo() { "$@"; }
        export ARGS_LOG="$TMP_DIR/args.log"
        printf 'y\n\n' | URAAM_VERSION=5.2.0 MOCK_RELEASE_TAG=v5.3.0 update_uraam >/dev/null
    )
    grep -Fq "releases/download/v5.3.0/uraam-source_5.3.0.tar.gz" "$MOCK_URL_LOG" ||
        fail "script updater did not use the pinned release bundle"
    grep -q "/main/" "$MOCK_URL_LOG" && fail "script updater still reads the mutable main branch"
    [[ "$(cat "$TMP_DIR/args.log")" == $'arg-one\narg-two' ]] ||
        fail "restarted engine did not receive the original arguments: $(cat "$TMP_DIR/args.log")"
    pass "script updater installs a pinned, verified bundle and preserves arguments"

    # Bad bundle checksum: neither the engine nor the metadata is written.
    script_before="$(sha256sum "$ENGINE_BIN" | awk '{print $1}')"
    metadata_before="$(cat "$ENGINE_META")"
    reset_logs
    (
        source "$ENGINE_BIN"
        show_logo() { :; }
        pause() { :; }
        if printf 'y\n\n' | URAAM_VERSION=5.2.0 MOCK_RELEASE_TAG=v5.3.0 MOCK_MANIFEST="$CORRUPT_BUNDLE_MANIFEST" update_uraam >/dev/null; then
            exit 9
        fi
        exit 0
    ) || fail "script updater reported success with a bad checksum"
    [[ "$(sha256sum "$ENGINE_BIN" | awk '{print $1}')" == "$script_before" ]] ||
        fail "engine was modified despite a bad checksum"
    [[ "$(cat "$ENGINE_META")" == "$metadata_before" ]] ||
        fail "metadata was modified despite a bad checksum"
    pass "script updater writes nothing when the SHA-256 does not match"

    reset_logs
    URAAM_VERSION=5.3.0 MOCK_RELEASE_TAG=v5.2.0 update_uraam <<< "y" >/dev/null
    [[ ! -s "$MOCK_URL_LOG" ]] || fail "script updater accepted a downgrade"
    pass "script updater refuses a downgrade"

    # Transactional pair: a failure on the second rename restores both files.
    PAIR="$TMP_DIR/pair"
    mkdir -p "$PAIR"
    printf 'old-script\n' > "$PAIR/script"
    printf 'old-metadata\n' > "$PAIR/metadata"
    printf 'new-script\n' > "$PAIR/script.new"
    printf 'new-metadata\n' > "$PAIR/metadata.new"
    (
        source "$ENGINE_BIN"
        calls=0
        replace_file() {
            calls=$((calls + 1))
            (( calls != 2 )) || return 1
            mv -f -- "$1" "$2"
        }
        as_root() { "$@"; }
        if install_update_pair "$PAIR/script.new" "$PAIR/script" "$PAIR/metadata.new" "$PAIR/metadata"; then
            exit 1
        fi
    ) || fail "install_update_pair reported success after a failed second rename"
    [[ "$(cat "$PAIR/script")" == "old-script" ]] || fail "script was not rolled back"
    [[ "$(cat "$PAIR/metadata")" == "old-metadata" ]] || fail "metadata was not rolled back"
    pass "a failed second replacement restores the previous script and metadata"
)
