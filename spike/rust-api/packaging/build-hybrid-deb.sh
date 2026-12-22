#!/usr/bin/env bash
# Assemble the hybrid URAAM packages locally: the Bash engine, the GTK4
# frontend and the optional Rust engine payload.
#
# Offline, no GitHub account or token. User data, profiles, backups and logs
# live outside the package tree and are never touched by install or removal.
#
#   build-hybrid-deb.sh [--out DIR] [--version V] [--arch arm64|amd64]
#                       [--dist ENGINE_DIST] [--debian] [--termux]
#
# One package per architecture: a Debian package carries only that
# architecture's glibc payload, and the Termux package (aarch64 Bionic only)
# is built for arm64. No package is marked Architecture: all while embedding
# native binaries.
set -euo pipefail

HERE="$(cd -P "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
CRATE="$(cd -P "$HERE/.." && pwd)"
REPO="$(cd -P "$CRATE/../.." && pwd)"
OUT="$CRATE/target/deb"
VERSION=""
ARCH="$(dpkg --print-architecture)"
DIST="$CRATE/target/engine-dist"
BUILD_DEBIAN=1
BUILD_TERMUX=1
while (($# > 0)); do
    case "$1" in
        --out) OUT="$2"; shift 2 ;;
        --version) VERSION="$2"; shift 2 ;;
        --arch) ARCH="$2"; shift 2 ;;
        --dist) DIST="$2"; shift 2 ;;
        --debian) BUILD_TERMUX=0; shift ;;
        --termux) BUILD_DEBIAN=0; shift ;;
        *) echo "unknown argument: $1" >&2; exit 2 ;;
    esac
done
if [[ -z "$VERSION" ]]; then
    VERSION="$(sed -n 's/^URAAM_VERSION="\([^"]*\)".*/\1/p' "$REPO/uraam.sh" | head -1)"
fi
PREFIX_TERMUX="data/data/com.termux/files/usr"
case "$ARCH" in
    arm64) GLIBC_SUFFIX=aarch64 ;;
    amd64) GLIBC_SUFFIX=x86_64 ;;
    *) echo "unsupported architecture: $ARCH" >&2; exit 2 ;;
esac

engine_files() { # libc
    case "$1" in
        glibc) printf '%s\n' "$DIST"/*-"$GLIBC_SUFFIX"-glibc ;;
        bionic) printf '%s\n' "$DIST"/*-aarch64-bionic ;;
    esac
}

install_engine() { # package-root libc prefix
    local root="$1" libc="$2" prefix="$3" file
    local engine_dir="$root$prefix/lib/uraam/engine"
    mkdir -p "$engine_dir"
    mapfile -t files < <(engine_files "$libc")
    ((${#files[@]} > 0)) || { echo "no engine binaries for $libc" >&2; exit 1; }
    cp -- "${files[@]}" "$engine_dir/"
    ( cd "$engine_dir" && sha256sum ./* > SHA256SUMS && sha256sum --check --quiet SHA256SUMS )
    chmod 0755 "$engine_dir"/uraam-*-*-*
    chmod 0644 "$engine_dir/SHA256SUMS"
}

if [[ $BUILD_DEBIAN -eq 1 ]]; then
    NAME="uraam-debian_${VERSION}_${ARCH}"
    ROOT="$OUT/$NAME"
    rm -rf "$ROOT"
    mkdir -p "$ROOT/DEBIAN" "$ROOT/usr/bin" "$ROOT/usr/share/uraam/GUI" \
        "$ROOT/usr/share/uraam/Configs" "$ROOT/usr/share/applications" \
        "$ROOT/usr/share/icons/hicolor/scalable/apps"
    cp "$REPO/uraam.sh" "$REPO/uraam-api.sh" "$ROOT/usr/share/uraam/"
    cp -r "$REPO/Configs/." "$ROOT/usr/share/uraam/Configs/"
    cp "$REPO/GUI/main.py" "$REPO/GUI/api_protocol.py" "$REPO/GUI/bridge_process.py" \
        "$REPO/GUI/theme.css" "$ROOT/usr/share/uraam/GUI/"
    cp "$REPO/uraam-gui" "$ROOT/usr/bin/uraam-gui"
    ln -s ../share/uraam/uraam.sh "$ROOT/usr/bin/uraam"
    cp "$REPO/assets/uraam_logo.svg" \
        "$ROOT/usr/share/icons/hicolor/scalable/apps/uraam.svg"
    cp "$REPO/packaging/debian/uraam.desktop" "$ROOT/usr/share/applications/"
    cp "$HERE/uraam-engine" "$ROOT/usr/bin/uraam-engine"
    install_engine "$ROOT" glibc "/usr"
    sed -e "s/VERSION_PLACEHOLDER/$VERSION/" \
        -e "s/^Architecture: all/Architecture: $ARCH/" \
        "$REPO/packaging/debian/DEBIAN/control" > "$ROOT/DEBIAN/control"
    cp "$REPO/packaging/debian/DEBIAN/postinst" "$REPO/packaging/debian/DEBIAN/postrm" \
        "$ROOT/DEBIAN/"
    chmod 0755 "$ROOT/usr/share/uraam/uraam.sh" "$ROOT/usr/share/uraam/uraam-api.sh" \
        "$ROOT/usr/bin/uraam-gui" "$ROOT/usr/bin/uraam-engine" \
        "$ROOT/DEBIAN/postinst" "$ROOT/DEBIAN/postrm" "$ROOT/DEBIAN"
    chmod 0644 "$ROOT/DEBIAN/control"
    dpkg-deb --build --root-owner-group "$ROOT" "$OUT/$NAME.deb"
fi

if [[ $BUILD_TERMUX -eq 1 && $ARCH == arm64 ]]; then
    NAME="uraam-termux_${VERSION}_aarch64"
    ROOT="$OUT/$NAME"
    rm -rf "$ROOT"
    mkdir -p "$ROOT/DEBIAN" "$ROOT/$PREFIX_TERMUX/bin" "$ROOT/$PREFIX_TERMUX/share/uraam"
    cp "$REPO/uraam.sh" "$ROOT/$PREFIX_TERMUX/share/uraam/"
    cp -r "$REPO/Configs/." "$ROOT/$PREFIX_TERMUX/share/uraam/Configs/"
    install_engine "$ROOT" bionic "/$PREFIX_TERMUX"
    cp "$HERE/uraam-engine" "$ROOT/$PREFIX_TERMUX/bin/uraam-engine"
    sed -e "s/VERSION_PLACEHOLDER/$VERSION/" \
        -e "s/^Architecture: all/Architecture: aarch64/" \
        "$REPO/packaging/termux/DEBIAN/control" > "$ROOT/DEBIAN/control"
    cp "$REPO/packaging/termux/DEBIAN/postinst" "$REPO/packaging/termux/DEBIAN/postrm" \
        "$ROOT/DEBIAN/"
    chmod 0755 "$ROOT/$PREFIX_TERMUX/share/uraam/uraam.sh" \
        "$ROOT/$PREFIX_TERMUX/bin/uraam-engine" "$ROOT/DEBIAN/postinst" \
        "$ROOT/DEBIAN/postrm" "$ROOT/DEBIAN"
    chmod 0644 "$ROOT/DEBIAN/control"
    dpkg-deb --build --root-owner-group "$ROOT" "$OUT/$NAME.deb"
fi

( cd "$OUT" && sha256sum ./*.deb > SHA256SUMS )
echo "hybrid packages $VERSION written to $OUT"
cat "$OUT/SHA256SUMS"
