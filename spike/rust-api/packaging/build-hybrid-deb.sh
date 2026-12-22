#!/usr/bin/env bash
# Assemble a hybrid URAAM .deb (Bash engine + optional Rust payload) locally.
#
# Offline, no GitHub account or token. The user's data, profiles, backups and
# logs live outside the package tree and are never touched by install or
# removal.
#
#   build-hybrid-deb.sh [--out DIR] [--libc glibc|bionic|both]
set -euo pipefail

HERE="$(cd -P "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
CRATE="$(cd -P "$HERE/.." && pwd)"
REPO="$(cd -P "$CRATE/../.." && pwd)"
OUT="$CRATE/target/deb"
LIBC=both
while (($# > 0)); do
    case "$1" in
        --out) OUT="$2"; shift 2 ;;
        --libc) LIBC="$2"; shift 2 ;;
        *) echo "unknown argument: $1" >&2; exit 2 ;;
    esac
done

VERSION="$(sed -n 's/^URAAM_VERSION="\([^"]*\)".*/\1/p' "$REPO/uraam.sh" | head -1)"
ARCH="$(dpkg --print-architecture)"
NAME="uraam-hybrid_${VERSION}_${ARCH}"
ROOT="$OUT/$NAME"
rm -rf "$ROOT"
mkdir -p "$ROOT/DEBIAN" "$ROOT/usr/bin" "$ROOT/usr/share/uraam/GUI" \
    "$ROOT/usr/share/uraam/Configs" "$ROOT/usr/lib/uraam/engine" \
    "$ROOT/usr/share/applications" "$ROOT/usr/share/icons/hicolor/scalable/apps"

# Bash engine payload (unchanged) and the GTK4 frontend.
cp "$REPO/uraam.sh" "$REPO/uraam-api.sh" "$ROOT/usr/share/uraam/"
cp -r "$REPO/Configs/." "$ROOT/usr/share/uraam/Configs/"
cp "$REPO/GUI/main.py" "$REPO/GUI/api_protocol.py" "$REPO/GUI/bridge_process.py" \
    "$REPO/GUI/theme.css" "$ROOT/usr/share/uraam/GUI/"
cp "$REPO/uraam-gui" "$ROOT/usr/bin/uraam-gui"
ln -s ../share/uraam/uraam.sh "$ROOT/usr/bin/uraam"
cp "$REPO/assets/uraam_logo.svg" \
    "$ROOT/usr/share/icons/hicolor/scalable/apps/uraam.svg"
cp "$REPO/packaging/debian/uraam.desktop" "$ROOT/usr/share/applications/"

# Rust payload: the same verified dist set, selected by the launcher.
DIST="$CRATE/target/engine-dist"
[[ -f "$DIST/SHA256SUMS" ]] || {
    echo "missing $DIST/SHA256SUMS; run packaging/build-engine.sh first" >&2
    exit 1
}
case "$LIBC" in
    glibc) files=("$DIST"/*-glibc) ;;
    bionic) files=("$DIST"/*-bionic) ;;
    both) files=("$DIST"/uraam-*-*-*) ;;
esac
cp -- "${files[@]}" "$ROOT/usr/lib/uraam/engine/"
( cd "$ROOT/usr/lib/uraam/engine" && sha256sum ./* > SHA256SUMS && sha256sum --check --quiet SHA256SUMS )
cp "$HERE/uraam-engine" "$ROOT/usr/bin/uraam-engine"

sed "s/VERSION_PLACEHOLDER/$VERSION/" "$REPO/packaging/debian/DEBIAN/control" \
    > "$ROOT/DEBIAN/control"
cp "$REPO/packaging/debian/DEBIAN/postinst" "$REPO/packaging/debian/DEBIAN/postrm" \
    "$ROOT/DEBIAN/"

chmod 0755 "$ROOT/usr/share/uraam/uraam.sh" "$ROOT/usr/share/uraam/uraam-api.sh" \
    "$ROOT/usr/bin/uraam-gui" "$ROOT/usr/bin/uraam-engine" \
    "$ROOT/usr/lib/uraam/engine"/uraam-*-*-* \
    "$ROOT/DEBIAN/postinst" "$ROOT/DEBIAN/postrm"
chmod 0755 "$ROOT/DEBIAN"
chmod 0644 "$ROOT/usr/lib/uraam/engine/SHA256SUMS" "$ROOT/DEBIAN/control"

dpkg-deb --build --root-owner-group "$ROOT" "$OUT/$NAME.deb"
( cd "$OUT" && sha256sum "$NAME.deb" > "SHA256SUMS.$ARCH" )
echo "built $OUT/$NAME.deb"
