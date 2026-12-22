#!/usr/bin/env bash
# Regression tests for every supported URAAM installation layout.
#
# The installer is sourced in testing mode, network access is replaced by a
# local payload archive, and all destinations live under a temporary root.
# Nothing outside the sandbox is written.
set -euo pipefail

ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
TMP_DIR="$(mktemp -d)"
SANDBOX="$TMP_DIR/root"
HOME_DIR="$TMP_DIR/home"
mkdir -p "$SANDBOX" "$HOME_DIR"

fail() { printf 'FAIL: %s\n' "$*" >&2; exit 1; }
pass() { printf 'PASS: %s\n' "$*"; }

assert_file() { [[ -f "$1" ]] || fail "expected file: $1"; }
assert_dir() { [[ -d "$1" ]] || fail "expected directory: $1"; }
assert_absent() { [[ ! -e "$1" ]] || fail "expected path to be absent: $1"; }

# ---------------------------------------------------------------------------
# Local payload archive served to the installer by a mocked curl.
# ---------------------------------------------------------------------------
PAYLOAD_TREE="$TMP_DIR/payload"
mkdir -p "$PAYLOAD_TREE/Uraam-audit"
cp "$ROOT/uraam.sh" "$ROOT/uraam-api.sh" "$ROOT/uraam-gui" "$PAYLOAD_TREE/Uraam-audit/"
cp -r "$ROOT/GUI" "$ROOT/Configs" "$PAYLOAD_TREE/Uraam-audit/"
mkdir -p "$PAYLOAD_TREE/Uraam-audit/assets"
cp "$ROOT/assets/uraam_logo.svg" "$PAYLOAD_TREE/Uraam-audit/assets/"
PAYLOAD_ARCHIVE="$TMP_DIR/payload.tar.gz"
tar -czf "$PAYLOAD_ARCHIVE" -C "$PAYLOAD_TREE" Uraam-audit
PAYLOAD_SHA="$(sha256sum "$PAYLOAD_ARCHIVE" | awk '{print $1}')"
export PAYLOAD_ARCHIVE PAYLOAD_SHA

MOCKBIN="$TMP_DIR/mockbin"
mkdir -p "$MOCKBIN"
cat > "$MOCKBIN/curl" <<'MOCK'
#!/usr/bin/env bash
write_out="" out="" url=""
while (($#)); do
    case "$1" in
        -w|--write-out) write_out="$2"; shift 2 ;;
        --write-out=*) write_out="${1#*=}"; shift ;;
        -o|--output) out="$2"; shift 2 ;;
        --output=*) out="${1#*=}"; shift ;;
        --*) shift ;;
        -*) shift ;;
        *) url="$1"; shift ;;
    esac
done
case "$url" in
    */releases/latest)
        effective="https://github.com/Ruraam/Uraam/releases/tag/${MOCK_RELEASE_TAG:-v5.2.0}"
        if [[ "$write_out" == *url_effective* ]]; then printf '%s' "$effective"; else printf '%s\n' "$effective"; fi
        ;;
    */SHA256SUMS)
        [[ -n "$out" ]] || exit 2
        printf '%s  uraam-source_5.2.0.tar.gz\n' "$PAYLOAD_SHA" > "$out"
        ;;
    */uraam-source_*.tar.gz)
        [[ -n "$out" ]] || exit 2
        cp -- "$PAYLOAD_ARCHIVE" "$out"
        ;;
    *) printf 'mock curl: unexpected URL: %s\n' "$url" >&2; exit 2 ;;
esac
MOCK
cat > "$MOCKBIN/dpkg" <<'MOCK'
#!/usr/bin/env bash
printf '%s\n' "$*" >> "$DPKG_LOG"
MOCK
cat > "$MOCKBIN/dpkg-query" <<'MOCK'
#!/usr/bin/env bash
printf 'install ok installed'
MOCK
chmod +x "$MOCKBIN/curl" "$MOCKBIN/dpkg" "$MOCKBIN/dpkg-query"
export DPKG_LOG="$TMP_DIR/dpkg.log"
: > "$DPKG_LOG"

export HOME="$HOME_DIR"
export URAAM_INSTALL_ROOT="$SANDBOX"
export URAAM_INSTALLER_TESTING=1
export PATH="$MOCKBIN:$PATH"

# shellcheck source=../installer.sh
source "$ROOT/installer.sh"
trap 'rm -rf -- "$TMP_DIR"' EXIT

show_logo() { :; }
pause_menu() { :; }
gui_dependencies() { return 0; }
run_as_root() { "$@"; }
confirm_yes() {
    case "$1" in
        *"Execute URAAM immediately"*) return 1 ;;
        *) return 0 ;;
    esac
}

# Source an installed engine and print the paths it resolves.
engine_paths() {
    URAAM_TESTING=1 bash -c '
        source "$1"
        printf "%s\n%s\n" "$UAD_METADATA_FILE" "$SYSTEM_DEBLOAT_DIR"
    ' _ "$1"
}

assert_payload() {
    local share="$1" label="$2" metadata profile
    assert_file "$share/Configs/uad/uad_lists.json"
    jq -e 'type == "object" and length > 0' "$share/Configs/uad/uad_lists.json" >/dev/null ||
        fail "$label: bundled UAD-NG catalogue is not readable JSON"
    profile="$(find "$share/Configs/debloat" -maxdepth 1 -type f -name '*.json' | head -n 1)"
    [[ -n "$profile" ]] || fail "$label: no curated profile installed"
    jq empty "$profile" || fail "$label: installed profile is not valid JSON"
}

# ---------------------------------------------------------------------------
# 1. Standalone Linux layout (CLI + optional GTK4 desktop)
# ---------------------------------------------------------------------------
IS_TERMUX=false
unset PREFIX
standalone_uraam >/dev/null

LINUX_PREFIX="$SANDBOX/usr/local"
assert_file "$LINUX_PREFIX/bin/uraam"
assert_file "$LINUX_PREFIX/bin/uraam-gui"
assert_file "$LINUX_PREFIX/share/uraam/GUI/main.py"
assert_file "$LINUX_PREFIX/share/applications/uraam.desktop"
assert_file "$LINUX_PREFIX/share/icons/hicolor/scalable/apps/uraam.svg"
assert_payload "$LINUX_PREFIX/share/uraam" "standalone Linux"
pass "standalone Linux installs the engine, catalogue, profiles and desktop"

mapfile -t resolved < <(engine_paths "$LINUX_PREFIX/bin/uraam")
[[ "${resolved[0]}" == "$LINUX_PREFIX/share/uraam/Configs/uad/uad_lists.json" ]] ||
    fail "standalone Linux engine resolved catalogue '${resolved[0]}'"
[[ "${resolved[1]}" == "$LINUX_PREFIX/share/uraam/Configs/debloat" ]] ||
    fail "standalone Linux engine resolved profiles '${resolved[1]}'"
pass "standalone Linux engine resolves the installed catalogue and profiles"

LAUNCH_LOG="$TMP_DIR/launcher.log"
mkdir -p "$TMP_DIR/launcher-bin"
cat > "$TMP_DIR/launcher-bin/python3" <<'MOCK'
#!/usr/bin/env bash
printf '%s\n' "$@" > "$LAUNCH_LOG"
MOCK
chmod +x "$TMP_DIR/launcher-bin/python3"
PATH="$TMP_DIR/launcher-bin:$PATH" LAUNCH_LOG="$LAUNCH_LOG" "$LINUX_PREFIX/bin/uraam-gui"
grep -Fxq "$LINUX_PREFIX/share/uraam/GUI/main.py" "$LAUNCH_LOG" ||
    fail "standalone uraam-gui launcher did not target the installed GUI: $(cat "$LAUNCH_LOG")"
pass "standalone uraam-gui launcher finds the GUI under /usr/local"

# ---------------------------------------------------------------------------
# 2. Standalone Termux layout and uninstall
# ---------------------------------------------------------------------------
IS_TERMUX=true
PREFIX="/data/data/com.termux/files/usr"
export PREFIX
TERMUX_ROOT="$SANDBOX$PREFIX"
standalone_uraam >/dev/null

assert_file "$TERMUX_ROOT/bin/uraam"
assert_payload "$TERMUX_ROOT/share/uraam" "standalone Termux"
mapfile -t resolved < <(PREFIX="$PREFIX" engine_paths "$TERMUX_ROOT/bin/uraam")
[[ "${resolved[0]}" == "$TERMUX_ROOT/share/uraam/Configs/uad/uad_lists.json" ]] ||
    fail "standalone Termux engine resolved catalogue '${resolved[0]}'"
pass "standalone Termux installs and resolves the catalogue and profiles"

mkdir -p "$HOME_DIR/.config/uraam/debloat" "$HOME_DIR/.local/share/uraam/Logs"
printf 'keep\n' > "$HOME_DIR/.config/uraam/debloat/user-profile.json"
printf 'keep\n' > "$HOME_DIR/.local/share/uraam/Logs/user.log"
: > "$DPKG_LOG"
uninstall_uraam >/dev/null

grep -Fxq -- '-r uraam' "$DPKG_LOG" || fail "Termux uninstall did not remove the real 'uraam' package: $(cat "$DPKG_LOG")"
grep -q 'uraam-termux' "$DPKG_LOG" && fail "Termux uninstall still refers to the nonexistent 'uraam-termux' package"
assert_absent "$TERMUX_ROOT/bin/uraam"
assert_absent "$TERMUX_ROOT/share/uraam"
assert_file "$HOME_DIR/.config/uraam/debloat/user-profile.json"
assert_file "$HOME_DIR/.local/share/uraam/Logs/user.log"
pass "Termux uninstall uses the real package name and preserves user data"

# ---------------------------------------------------------------------------
# 3. Debian .deb layout
# ---------------------------------------------------------------------------
DEB_ROOT="$TMP_DIR/deb-debian"
mkdir -p "$DEB_ROOT/usr/bin" "$DEB_ROOT/usr/share/uraam"
cp "$ROOT/uraam.sh" "$ROOT/uraam-api.sh" "$DEB_ROOT/usr/share/uraam/"
cp -r "$ROOT/Configs" "$DEB_ROOT/usr/share/uraam/"
ln -s ../share/uraam/uraam.sh "$DEB_ROOT/usr/bin/uraam"
mapfile -t resolved < <(engine_paths "$DEB_ROOT/usr/bin/uraam")
[[ "${resolved[0]}" == "$DEB_ROOT/usr/share/uraam/Configs/uad/uad_lists.json" ]] ||
    fail "Debian package layout resolved catalogue '${resolved[0]}'"
assert_payload "$DEB_ROOT/usr/share/uraam" "Debian .deb"
pass "Debian .deb layout contains and resolves the catalogue and profiles"

# ---------------------------------------------------------------------------
# 4. Termux .deb layout
# ---------------------------------------------------------------------------
TERMUX_DEB_ROOT="$TMP_DIR/deb-termux"
mkdir -p "$TERMUX_DEB_ROOT$PREFIX/bin" "$TERMUX_DEB_ROOT$PREFIX/share/uraam"
cp "$ROOT/uraam.sh" "$TERMUX_DEB_ROOT$PREFIX/share/uraam/"
cp -r "$ROOT/Configs" "$TERMUX_DEB_ROOT$PREFIX/share/uraam/"
ln -s ../share/uraam/uraam.sh "$TERMUX_DEB_ROOT$PREFIX/bin/uraam"
mapfile -t resolved < <(PREFIX="$PREFIX" engine_paths "$TERMUX_DEB_ROOT$PREFIX/bin/uraam")
[[ "${resolved[0]}" == "$TERMUX_DEB_ROOT$PREFIX/share/uraam/Configs/uad/uad_lists.json" ]] ||
    fail "Termux package layout resolved catalogue '${resolved[0]}'"
assert_payload "$TERMUX_DEB_ROOT$PREFIX/share/uraam" "Termux .deb"
pass "Termux .deb layout contains and resolves the catalogue and profiles"

# The release workflow must keep shipping the catalogue in both packages,
# either inline or through the hybrid assembler it calls.
workflow_copies="$(grep -c 'cp -r Configs ' "$ROOT/.github/workflows/build-releases.yml" || true)"
assembler_copies="$(grep -c 'cp -r "\$REPO/Configs' "$ROOT/spike/rust-api/packaging/build-hybrid-deb.sh" 2>/dev/null || true)"
(( workflow_copies + assembler_copies >= 2 )) ||
    fail "the release path no longer copies Configs into both packages"
pass "release packaging ships Configs in the Debian and Termux packages"

# ---------------------------------------------------------------------------
# 5. Portable clone
# ---------------------------------------------------------------------------
mapfile -t resolved < <(engine_paths "$ROOT/uraam.sh")
[[ "${resolved[0]}" == "$ROOT/Configs/uad/uad_lists.json" ]] ||
    fail "portable checkout resolved catalogue '${resolved[0]}'"
[[ "${resolved[1]}" == "$ROOT/Configs/debloat" ]] ||
    fail "portable checkout resolved profiles '${resolved[1]}'"
assert_payload "$ROOT" "portable checkout"
pass "portable checkout resolves the bundled catalogue and profiles"
