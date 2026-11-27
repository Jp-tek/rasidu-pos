#!/usr/bin/env bash
# Build the Windows exe and start it under Wine on macOS.
# Wine is a smoke test only. Use the Windows VM for real tests (docs/WINDOWS_TESTING.md).
# Usage: scripts/run-windows.sh [extra args for rasidu.exe]
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# shellcheck source=scripts/win-env.sh
source "$ROOT/scripts/win-env.sh"
require_tool wine "Run: brew install --cask gcenx/wine/wine@staging"

WIN_TARGET=x86_64-pc-windows-msvc "$ROOT/scripts/build-windows.sh" x86_64-pc-windows-msvc

# Slint: use the software renderer. Wine has no good OpenGL path on Apple Silicon.
export SLINT_BACKEND="${SLINT_BACKEND:-winit-software}"
EXE="${DIST_DIR:-$ROOT/dist}/rasidu-x86_64-pc-windows-msvc.exe"
echo "Starting $EXE under Wine (prefix: $WINEPREFIX)."
exec wine "$EXE" ${@+"$@"}
