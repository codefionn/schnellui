#!/usr/bin/env bash
# Builds the android_native cdylib for x86_64-linux-android and fails if the
# library has an undefined android_main. Bionic resolves every symbol at load,
# so such a library cannot be loaded by the Java host.
# Skips when the NDK or the Rust target is missing.
set -euo pipefail
cd "$(dirname "$0")/.."

# On Windows (Git Bash, MSYS2) the environment holds C:\ paths, which globs cannot walk.
unix_path() {
    if [ -n "$1" ] && command -v cygpath >/dev/null 2>&1; then
        cygpath -u "$1"
    else
        printf '%s\n' "$1"
    fi
}

ndk_root="$(unix_path "${ANDROID_NDK_HOME:-}")"
# Android Studio puts the SDK in ~/Android/Sdk on Linux, ~/Library/Android/sdk on
# macOS and %LOCALAPPDATA%\Android\Sdk on Windows.
sdk_dirs=("$(unix_path "${ANDROID_HOME:-}")" "$HOME/Android/Sdk" "$HOME/Library/Android/sdk")
if [ -n "${LOCALAPPDATA:-}" ]; then
    sdk_dirs+=("$(unix_path "$LOCALAPPDATA")/Android/Sdk")
fi
for sdk in "${sdk_dirs[@]}"; do
    if [ -z "$ndk_root" ] && [ -n "$sdk" ] && [ -d "$sdk/ndk" ]; then
        ndk_root="$(ls -d "$sdk"/ndk/*/ 2>/dev/null | sort -V | tail -n 1)"
    fi
done
if [ -z "$ndk_root" ] || ! rustup target list --installed | grep -qx x86_64-linux-android; then
    echo "check-android-symbols: no NDK or x86_64-linux-android target, skipping"
    exit 0
fi
bin=""
for dir in "${ndk_root%/}"/toolchains/llvm/prebuilt/*/bin; do
    if [ -x "$dir/llvm-nm" ] || [ -x "$dir/llvm-nm.exe" ]; then
        bin="$dir"
        break
    fi
done
if [ -z "$bin" ]; then
    echo "check-android-symbols: no llvm-nm under $ndk_root, skipping"
    exit 0
fi

# The NDK's clang wrapper is a shell script on Linux and macOS and a .cmd on Windows.
linker="$bin/x86_64-linux-android24-clang"
if [ -f "$linker.cmd" ]; then
    linker="$linker.cmd"
fi
CARGO_TARGET_X86_64_LINUX_ANDROID_LINKER="$linker" \
    cargo build --locked -p android_native --target x86_64-linux-android

lib=target/x86_64-linux-android/debug/libandroid_native.so
if "$bin/llvm-nm" -D --undefined-only "$lib" | grep -qw android_main; then
    echo "check-android-symbols: $lib has an undefined android_main" >&2
    exit 1
fi
for f in Mount Render Dispatch Resize Unmount; do
    if ! "$bin/llvm-nm" -D --defined-only "$lib" | grep -q "Java_io_github_codefionn_schnellui_SchnellBridge_native$f$"; then
        echo "check-android-symbols: $lib does not export native$f" >&2
        exit 1
    fi
done
echo "check-android-symbols: ok"
