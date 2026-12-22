#!/usr/bin/env bash
# Build the Rust URAAM engine for distribution: glibc (x86_64, aarch64) and
# Bionic (aarch64, when an NDK is available), stripped and hashed.
#
# No network, no GitHub account, no token: a local checkout and a Rust
# toolchain are enough. `--verify` checks an existing SHA256SUMS instead.
set -euo pipefail

HERE="$(cd -P "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
CRATE="$(cd -P "$HERE/.." && pwd)"
REPO="$(cd -P "$CRATE/../.." && pwd)"
OUT="${OUT:-$CRATE/target/engine-dist}"
export PATH="$HOME/.cargo/bin:$PATH"

verify() {
    ( cd "$OUT" && sha256sum --check SHA256SUMS )
}

if [[ "${1:-}" == "--verify" ]]; then
    verify
    exit 0
fi

# The engine version must match the production engine's version.
shell_version="$(sed -n 's/^URAAM_VERSION="\([^"]*\)".*/\1/p' "$REPO/uraam.sh" | head -1)"
[[ -n "$shell_version" ]] || { echo "cannot read URAAM_VERSION" >&2; exit 1; }
# The compiled fallback must still name the production version.
grep -Fq "None => \"$shell_version\"" "$CRATE/src/contract.rs" || {
    echo "the ENGINE_VERSION fallback does not match URAAM_VERSION $shell_version" >&2
    exit 1
}
# Inject the production version instead of the compiled fallback.
export URAAM_ENGINE_VERSION="$shell_version"
engine_version="$shell_version"

rm -rf "$OUT"
mkdir -p "$OUT"

copy() { # target-triple suffix libc
    local triple="$1" suffix="$2" libc="$3" binary base="$CRATE/target"
    [[ -n "$triple" ]] && base="$base/$triple"
    for binary in uraam-api-rs uraam-plan uraam-backup uraam-apply; do
        local source="$base/dist/$binary"
        [[ -x "$source" ]] || { echo "missing $source" >&2; exit 1; }
        cp -- "$source" "$OUT/$binary-$suffix-$libc"
    done
}

cargo build --profile dist --locked --manifest-path "$CRATE/Cargo.toml"
copy "" "$(uname -m)" glibc

if rustup target list --installed 2>/dev/null | grep -qx aarch64-unknown-linux-gnu; then
    cargo build --profile dist --locked --target aarch64-unknown-linux-gnu \
        --manifest-path "$CRATE/Cargo.toml"
    copy "aarch64-unknown-linux-gnu" aarch64 glibc
fi

NDK="${ANDROID_NDK_HOME:-${ANDROID_NDK_ROOT:-}}"
if [[ -n "$NDK" ]] && rustup target list --installed 2>/dev/null | grep -qx aarch64-linux-android; then
    LLVM="$NDK/toolchains/llvm/prebuilt/linux-x86_64"
    API="${ANDROID_API:-29}"
    LIB="$LLVM/sysroot/usr/lib/aarch64-linux-android/$API"
    CLANG_LIB="$(find "$LLVM/lib/clang" -maxdepth 4 -type d -path '*/lib/linux/aarch64' | head -1)"
    CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER=rust-lld \
    RUSTFLAGS="-L $LIB -L $CLANG_LIB -C link-arg=$LIB/crtbegin_dynamic.o -C link-arg=$LIB/crtend_android.o -C link-arg=--dynamic-linker=/system/bin/linker64" \
        cargo build --profile dist --locked --target aarch64-linux-android \
        --manifest-path "$CRATE/Cargo.toml"
    copy "aarch64-linux-android" aarch64 bionic
fi

# The injected version must be what the binary reports, not the fallback.
native_api="$OUT/uraam-api-rs-$(uname -m)-glibc"
[[ -x "$native_api" ]] || native_api="$OUT/uraam-api-rs-aarch64-glibc"
reported="$("$native_api" device-info 2>/dev/null | sed -n 's/.*"version": "\([^"]*\)".*/\1/p' | head -1)"
[[ "$reported" == "$shell_version" ]] || {
    echo "packaged ENGINE_VERSION $reported != URAAM_VERSION $shell_version" >&2
    exit 1
}

( cd "$OUT" && sha256sum ./* > SHA256SUMS )
echo "engine $engine_version written to $OUT"
verify
