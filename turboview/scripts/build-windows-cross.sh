#!/usr/bin/env bash
# Reproducible Linux -> Windows x64 cross build for TurboView (cloud/CI use).
#
# Prerequisites: clang-14, lld-14, llvm-14 tools, nasm, cmake, ninja,
# cargo-xwin, and the x86_64-pc-windows-msvc Rust target.
# Extra arguments are forwarded to `cargo xwin build` (e.g. --offline).
set -euo pipefail

# Standard rustup/cargo installations live here even when a minimal cloud shell
# does not source the login profile.
if [ -d "$HOME/.cargo/bin" ]; then
    PATH="$HOME/.cargo/bin:$PATH"
    export PATH
fi

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
WRAPPER_SRC="$SCRIPT_DIR/xwin/clang-cl"
WRAPPER_DIR="${TV_XWIN_BIN_DIR:-${XDG_CACHE_HOME:-$HOME/.cache}/turboview-xwin-bin}"
BUILD_DIR="${TV_TURBO_BUILD_DIR:-$REPO_ROOT/build-turbo}"
JOBS="${JOBS:-$(nproc)}"

die() {
    echo "[build-windows-cross] ERROR: $*" >&2
    exit 1
}

find_tool() {
    local name="$1"
    if command -v "$name" >/dev/null 2>&1; then
        command -v "$name"
    elif [ -x "/usr/lib/llvm-14/bin/$name" ]; then
        printf '%s\n' "/usr/lib/llvm-14/bin/$name"
    else
        die "required tool not found: $name"
    fi
}

for tool in cargo cargo-xwin cmake ninja nasm objdump; do
    command -v "$tool" >/dev/null 2>&1 || die "required tool not found: $tool"
done

CLANG_REAL="${TV_CLANG_REAL:-$(find_tool clang-14)}"
LLD_LINK="$(find_tool lld-link)"
LLVM_LIB="$(find_tool llvm-lib)"
LLVM_AR="$(find_tool llvm-ar)"
LLVM_RC="$(find_tool llvm-rc)"
LLVM_MT="$(find_tool llvm-mt)"

[ -f "$WRAPPER_SRC" ] || die "missing committed clang-cl wrapper: $WRAPPER_SRC"
[ -x "$CLANG_REAL" ] || die "clang not executable: $CLANG_REAL"

# Build a private tool directory so the safe wrapper is what cargo-xwin, cc-rs
# and CMake pick up as `clang-cl`, `rc.exe` and `mt.exe`.
mkdir -p "$WRAPPER_DIR"
cp "$WRAPPER_SRC" "$WRAPPER_DIR/clang-cl"
chmod +x "$WRAPPER_DIR/clang-cl"
ln -sf "$CLANG_REAL" "$WRAPPER_DIR/clang"
ln -sf "$LLD_LINK" "$WRAPPER_DIR/lld-link"
ln -sf "$LLVM_LIB" "$WRAPPER_DIR/llvm-lib"
ln -sf "$LLVM_AR" "$WRAPPER_DIR/llvm-ar"
ln -sf "$LLVM_RC" "$WRAPPER_DIR/llvm-rc"
ln -sf "$LLVM_MT" "$WRAPPER_DIR/llvm-mt"
ln -sf "$LLVM_RC" "$WRAPPER_DIR/rc.exe"
ln -sf "$LLVM_MT" "$WRAPPER_DIR/mt.exe"
export TV_CLANG_REAL="$CLANG_REAL"
export PATH="$WRAPPER_DIR:$PATH"

# Locate (or fetch) the MSVC CRT / Windows SDK cache used by cargo-xwin. The
# cache is extracted from a case-sensitive archive, so add the few lowercase
# aliases the Windows SDK expects on Linux.
SDK="${TV_XWIN_SDK_DIR:-${XDG_CACHE_HOME:-$HOME/.cache}/cargo-xwin/xwin}"
if [ ! -d "$SDK/crt/include" ] || [ ! -d "$SDK/sdk/include/um" ]; then
    echo "[build-windows-cross] downloading cargo-xwin MSVC CRT / Windows SDK..."
    cargo xwin cache xwin
fi
[ -d "$SDK/crt/include" ] || die "xwin SDK cache not found at $SDK (set TV_XWIN_SDK_DIR)"

ensure_link() {
    local target="$1" link="$2"
    [ -e "$link" ] || ln -s "$target" "$link"
}
ensure_link powrprof.h "$SDK/sdk/include/um/PowrProf.h"
ensure_link wbemidl.h "$SDK/sdk/include/um/Wbemidl.h"
ensure_link shlwapi.lib "$SDK/sdk/lib/um/x86_64/Shlwapi.lib"
ensure_link powrprof.lib "$SDK/sdk/lib/um/x86_64/PowrProf.lib"
if [ ! -e "$SDK/sdk/lib/um/x86_64/pthread.lib" ]; then
    "$LLVM_AR" rcs "$SDK/sdk/lib/um/x86_64/pthread.lib"
fi

# Always rebuild libjpeg-turbo from scratch: a stale build-turbo directory may
# contain objects compiled with a different wrapper/instruction set.
echo "[build-windows-cross] building baseline libjpeg-turbo static library..."
rm -rf "$BUILD_DIR"
C_FLAGS="--target=x86_64-pc-windows-msvc -Wno-unused-command-line-argument -fuse-ld=lld-link /imsvc $SDK/crt/include /imsvc $SDK/sdk/include/ucrt /imsvc $SDK/sdk/include/um /imsvc $SDK/sdk/include/shared /imsvc $SDK/sdk/include/winrt"
L_FLAGS="/libpath:$SDK/crt/lib/x86_64 /libpath:$SDK/sdk/lib/um/x86_64 /libpath:$SDK/sdk/lib/ucrt/x86_64"
cmake -G Ninja -S "$REPO_ROOT" -B "$BUILD_DIR" \
    -DCMAKE_SYSTEM_NAME=Windows \
    -DCMAKE_SYSTEM_PROCESSOR=AMD64 \
    -DCMAKE_C_COMPILER="$WRAPPER_DIR/clang-cl" \
    -DCMAKE_CXX_COMPILER="$WRAPPER_DIR/clang-cl" \
    -DCMAKE_RC_COMPILER="$LLVM_RC" \
    -DCMAKE_MT="$LLVM_MT" \
    -DCMAKE_C_FLAGS="$C_FLAGS" \
    -DCMAKE_CXX_FLAGS="$C_FLAGS -EHsc" \
    -DCMAKE_EXE_LINKER_FLAGS="$L_FLAGS" \
    -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_INSTALL_PREFIX=/usr/local \
    -DCMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded \
    -DWITH_SIMD=ON \
    -DWITH_TURBOJPEG=ON \
    -DENABLE_SHARED=OFF \
    -DENABLE_STATIC=ON \
    -DWITH_CRT_DLL=OFF \
    -DWITH_JAVA=OFF \
    -DWITH_FUZZ=OFF \
    -DWITH_TOOLS=OFF \
    -DWITH_TESTS=OFF
cmake --build "$BUILD_DIR" --target turbojpeg-static -j"$JOBS"

echo "[build-windows-cross] building TurboView release..."
(
    cd "$REPO_ROOT/turboview"
    cargo xwin build --release --locked --target x86_64-pc-windows-msvc "$@"
)

if [ -x "$SCRIPT_DIR/verify-windows-binary.sh" ]; then
    bash "$SCRIPT_DIR/verify-windows-binary.sh"
fi
echo "[build-windows-cross] OK: $REPO_ROOT/turboview/target/x86_64-pc-windows-msvc/release/turboview.exe"