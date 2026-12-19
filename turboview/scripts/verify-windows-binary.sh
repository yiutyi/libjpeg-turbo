#!/usr/bin/env bash
# Guard against instruction-set regressions in the Windows cross build.
#
# 1. libunrar.a must contain no AVX/VEX instructions at all. Its global C++
#    constructors run before main(); any AVX instruction there crashes with
#    STATUS_ILLEGAL_INSTRUCTION on CPUs without AVX support.
# 2. Non-SIMD libjpeg-turbo C objects must contain no AVX/VEX instructions.
#    NASM SIMD objects (path contains "simd/") are allowed: they are selected
#    only after libjpeg-turbo's runtime CPU detection.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
TURBO_DIR="${TV_TURBO_DIR:-$REPO_ROOT/turboview}"
TARGET_DIR="${CARGO_TARGET_DIR:-$TURBO_DIR/target}"
BUILD_DIR="${TV_TURBO_BUILD_DIR:-$REPO_ROOT/build-turbo}"
EXE="$TARGET_DIR/x86_64-pc-windows-msvc/release/turboview.exe"

die() {
    echo "[verify-windows-binary] ERROR: $*" >&2
    exit 1
}

command -v objdump >/dev/null 2>&1 || die "objdump not found"
[ -f "$EXE" ] || die "release exe not found: $EXE"

UNRAR_LIB="$(find "$TARGET_DIR/x86_64-pc-windows-msvc/release/build" \
    -path '*unrar_sys*/out/libunrar.a' -print -quit 2>/dev/null || true)"
[ -f "$UNRAR_LIB" ] || die "libunrar.a not found under $TARGET_DIR"

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT
(
    cd "$TMP_DIR"
    ar x "$UNRAR_LIB"
)

checked=0
for obj in "$TMP_DIR"/*.o; do
    [ -e "$obj" ] || continue
    checked=$((checked + 1))
    if objdump -d "$obj" 2>/dev/null | grep -Eq '\bv[a-z0-9]+\b.*%[xy]mm\b|\bvzeroupper\b'; then
        die "unrar object $(basename "$obj") contains AVX/VEX instructions"
    fi
done
[ "$checked" -gt 0 ] || die "no object files extracted from $UNRAR_LIB"
echo "[verify-windows-binary] OK: $checked unrar objects contain no AVX/VEX instructions"

JPEG_LIB="$BUILD_DIR/turbojpeg-static.lib"
[ -f "$JPEG_LIB" ] || die "turbojpeg-static.lib not found: $JPEG_LIB"
BAD_JPEG="$(objdump -d "$JPEG_LIB" 2>/dev/null | awk '
    / file format pe-x86-64/ { file = $1; next }
    /%ymm/ || /\bv[a-z0-9]+\b.*%[xy]mm\b/ || /\bvzeroupper\b/ {
        if (file !~ /simd\//) count[file]++
    }
    END { for (file in count) printf "%d %s\n", count[file], file }
')"
if [ -n "$BAD_JPEG" ]; then
    echo "$BAD_JPEG" >&2
    die "non-SIMD libjpeg-turbo objects contain AVX/VEX instructions"
fi
echo "[verify-windows-binary] OK: non-SIMD libjpeg-turbo objects use baseline instruction sets"

echo "[verify-windows-binary] exe: $EXE ($(stat -c '%s' "$EXE") bytes)"
sha256sum "$EXE"