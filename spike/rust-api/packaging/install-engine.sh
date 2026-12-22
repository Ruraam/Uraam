#!/usr/bin/env bash
# Install, verify or roll back the optional Rust engine payload.
#
# The Bash engine is never touched: the payload lives beside it and is only
# selected when the user opts in. Local and offline: no network, no GitHub
# account, no token.
#
#   install-engine.sh [--prefix DIR] [--dist DIR]
#   install-engine.sh --verify [--prefix DIR]
#   install-engine.sh --rollback [--prefix DIR]
set -euo pipefail

HERE="$(cd -P "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PREFIX=/usr
DIST="$HERE/../target/engine-dist"
MODE=install
while (($# > 0)); do
    case "$1" in
        --prefix) PREFIX="$2"; shift 2 ;;
        --dist) DIST="$2"; shift 2 ;;
        --verify) MODE=verify; shift ;;
        --rollback) MODE=rollback; shift ;;
        *) echo "unknown argument: $1" >&2; exit 2 ;;
    esac
done

ENGINE_DIR="$PREFIX/lib/uraam/engine"
LAUNCHER="$PREFIX/bin/uraam-engine"

case "$MODE" in
    install)
        [[ -f "$DIST/SHA256SUMS" ]] || {
            echo "missing $DIST/SHA256SUMS; run packaging/build-engine.sh first" >&2
            exit 1
        }
        mkdir -p "$ENGINE_DIR" "$(dirname "$LAUNCHER")"
        cp -- "$DIST"/SHA256SUMS "$DIST"/uraam-*-*-* "$ENGINE_DIR"/
        cp -- "$HERE/uraam-engine" "$LAUNCHER"
        chmod 0755 "$LAUNCHER" "$ENGINE_DIR"/uraam-*-*-*
        chmod 0644 "$ENGINE_DIR/SHA256SUMS"
        ( cd "$ENGINE_DIR" && sha256sum --check --quiet SHA256SUMS )
        echo "installed the Rust engine payload in $ENGINE_DIR (Bash untouched)"
        ;;
    verify)
        ( cd "$ENGINE_DIR" && sha256sum --check --quiet SHA256SUMS )
        echo "engine payload integrity: OK"
        ;;
    rollback)
        rm -rf -- "$ENGINE_DIR"
        rm -f -- "$LAUNCHER"
        echo "Rust engine payload removed; Bash remains the engine"
        ;;
esac
