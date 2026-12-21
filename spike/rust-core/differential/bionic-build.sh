#!/usr/bin/env bash
# Build uraam-core for Android/Termux aarch64 (Bionic) on an aarch64 Linux
# host, without running the NDK's x86_64 clang: rust-lld does the linking and
# the NDK sysroot only supplies Bionic stubs, crt objects and libunwind.
#
# Requires:
#   - rust-std for aarch64-linux-android (rustup target add aarch64-linux-android)
#   - ANDROID_NDK_HOME pointing at an extracted NDK (r28c tested)
#
# The result is a normal dynamically linked Android executable
# (interpreter /system/bin/linker64). It needs a Bionic runtime to execute;
# see README.md for the qemu/emulator-image verification method.
set -euo pipefail

HERE="$(cd -P "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
CRATE="$(cd -P "$HERE/.." && pwd)"
NDK="${ANDROID_NDK_HOME:?set ANDROID_NDK_HOME to an extracted Android NDK}"
HOST_TAG="linux-x86_64"
LLVM="$NDK/toolchains/llvm/prebuilt/$HOST_TAG"
API="${ANDROID_API:-21}"
LIB="$LLVM/sysroot/usr/lib/aarch64-linux-android/$API"
CLANG_LIB="$(find "$LLVM/lib/clang" -maxdepth 4 -type d -path '*/lib/linux/aarch64' | head -1)"

[[ -f "$LIB/libc.so" ]] || { echo "missing Bionic sysroot: $LIB" >&2; exit 2; }
[[ -n "$CLANG_LIB" ]] || { echo "missing clang runtime for aarch64" >&2; exit 2; }

export PATH="$HOME/.cargo/bin:$PATH"
CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER=rust-lld \
RUSTFLAGS="-L $LIB -L $CLANG_LIB \
  -C link-arg=$LIB/crtbegin_dynamic.o \
  -C link-arg=$LIB/crtend_android.o \
  -C link-arg=--dynamic-linker=/system/bin/linker64" \
  cargo build --release --target aarch64-linux-android --manifest-path "$CRATE/Cargo.toml"

echo "built: $CRATE/target/aarch64-linux-android/release/uraam-core"
