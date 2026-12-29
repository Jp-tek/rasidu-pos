#!/usr/bin/env bash
# Build the release exe and the NSIS installer for Windows.
# Usage: scripts/package-windows.sh [x86_64-pc-windows-msvc|aarch64-pc-windows-msvc]
# Output: dist/Rasidu-Setup-x64.exe (or dist/Rasidu-Setup-arm64.exe).
# Set SRC_EXE and SRC_MCP to package programs that you built before. The script then skips the build.
# Set DIST_DIR to write the installer to a different folder (default: dist/).
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
WIN_TARGET="${1:-x86_64-pc-windows-msvc}"
# shellcheck source=scripts/win-env.sh
source "$ROOT/scripts/win-env.sh"
require_tool makensis "Run: brew install makensis"

case "$WIN_TARGET" in
  x86_64-*) ARCH_LABEL=x64 ;;
  aarch64-*) ARCH_LABEL=arm64 ;;
  *) echo "error: unknown target $WIN_TARGET" >&2; exit 1 ;;
esac

if [ -z "${SRC_EXE:-}" ]; then
  "$ROOT/scripts/build-windows.sh" "$WIN_TARGET"
  SRC_EXE="${DIST_DIR:-$ROOT/dist}/rasidu-$WIN_TARGET.exe"
  SRC_MCP="${DIST_DIR:-$ROOT/dist}/rasidu-mcp-$WIN_TARGET.exe"
fi
: "${SRC_MCP:?Set SRC_MCP, the path to rasidu-mcp.exe}"

VERSION="${VERSION:-$(workspace_version "$ROOT")}"
NUMVER="${VERSION%%[-+]*}"
DIST_DIR="${DIST_DIR:-$ROOT/dist}"
OUT_FILE="$DIST_DIR/Rasidu-Setup-$ARCH_LABEL.exe"
mkdir -p "$DIST_DIR"

makensis -V2 -INPUTCHARSET UTF8 \
  "-DVERSION=$VERSION" "-DNUMVER=$NUMVER" "-DARCH_LABEL=$ARCH_LABEL" \
  "-DSRC_EXE=$SRC_EXE" "-DSRC_MCP=$SRC_MCP" "-DOUT_FILE=$OUT_FILE" \
  "$ROOT/packaging/windows/rasidu.nsi"
ls -lh "$OUT_FILE"
