#!/usr/bin/env bash
# Build the Windows 7 version of Rasidu and its installer.
# Output: dist/win7/rasidu.exe, dist/win7/rasidu-mcp.exe, the two compatibility DLLs, and
#         dist/Rasidu-Setup-x64-win7.exe.
#
# Why a separate build:
# - Stable Rust makes programs for Windows 10 and later.
#   The x86_64-win7-windows-msvc target (nightly, build-std) supports Windows 7.
# - The C runtime is linked statically, so Windows 7 needs no VC++ redistributable.
# - Two small DLLs replace Windows 8 system files that the Slint UI library imports.
#   Windows 8 and later ignore them.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# shellcheck source=scripts/win-env.sh
source "$ROOT/scripts/win-env.sh"
require_tool makensis "Run: brew install makensis"
require_tool clang-cl "Run: brew install llvm"
require_tool lld-link "Run: brew install lld"

TARGET=x86_64-win7-windows-msvc
OUT="$ROOT/dist/win7"
SHIMS="$ROOT/packaging/windows/win7-shims"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
mkdir -p "$OUT"

rustup toolchain install nightly --profile minimal --component rust-src >/dev/null

echo "Build rasidu.exe and rasidu-mcp.exe for $TARGET"
RUSTFLAGS="-C target-feature=+crt-static ${RUSTFLAGS:-}" \
  cargo +nightly xwin build --release -p rasidu-app -p rasidu-mcp --target "$TARGET" \
  -Zbuild-std=std,panic_abort --manifest-path "$ROOT/Cargo.toml"
cp "$CARGO_TARGET_DIR/$TARGET/release/rasidu.exe" "$OUT/rasidu.exe"
cp "$CARGO_TARGET_DIR/$TARGET/release/rasidu-mcp.exe" "$OUT/rasidu-mcp.exe"

# The xwin cache holds the Windows SDK import libraries (ole32.lib).
SDK_LIB="$(find "$XWIN_CACHE_DIR" -type d -path '*sdk/lib/um/x86_64' 2>/dev/null | head -1)"
if [ -z "$SDK_LIB" ]; then
  echo "error: Windows SDK libraries not found in $XWIN_CACHE_DIR. Run a cargo xwin build first." >&2
  exit 1
fi

echo "Build combase.dll (forwards to ole32.dll)"
lld-link /DLL /NOENTRY /NODEFAULTLIB /MACHINE:X64 \
  "/DEF:$SHIMS/combase.def" "/LIBPATH:$SDK_LIB" ole32.lib \
  "/OUT:$OUT/combase.dll" "/IMPLIB:$OUT/combase-shim.lib"

echo "Build api-ms-win-core-winrt-error-l1-1-0.dll (stub)"
clang-cl --target=x86_64-pc-windows-msvc /c /O2 /GS- \
  "/Fo$OUT/winrt_error.obj" -- "$SHIMS/winrt_error.c"
lld-link /DLL /NODEFAULTLIB /MACHINE:X64 /ENTRY:DllMain \
  "$OUT/winrt_error.obj" \
  "/OUT:$OUT/api-ms-win-core-winrt-error-l1-1-0.dll" "/IMPLIB:$OUT/winrt-shim.lib"
rm -f "$OUT"/*.obj "$OUT"/*.lib "$OUT"/*.exp

VERSION="${VERSION:-$(workspace_version "$ROOT")}"
NUMVER="${VERSION%%[-+]*}"
OUT_FILE="$ROOT/dist/Rasidu-Setup-x64-win7.exe"
makensis -V2 -INPUTCHARSET UTF8 \
  "-DVERSION=$VERSION" "-DNUMVER=$NUMVER" "-DARCH_LABEL=x64" \
  "-DSRC_EXE=$OUT/rasidu.exe" "-DSRC_MCP=$OUT/rasidu-mcp.exe" "-DOUT_FILE=$OUT_FILE" "-DEXTRA_DIR=$OUT" \
  "$ROOT/packaging/windows/rasidu.nsi"
ls -lh "$OUT" "$OUT_FILE"
