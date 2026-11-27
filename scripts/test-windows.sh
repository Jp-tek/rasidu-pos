#!/usr/bin/env bash
# Cross-compile the workspace tests for Windows and run them under Wine.
# Usage: scripts/test-windows.sh [--no-run] [extra cargo test args]
#   --no-run  Only build the Windows test binaries. Do not start Wine.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# shellcheck source=scripts/win-env.sh
source "$ROOT/scripts/win-env.sh"

if [ "${1:-}" = "--no-run" ]; then
  shift
  exec cargo xwin test --workspace --no-run --target "$WIN_TARGET" \
    --manifest-path "$ROOT/Cargo.toml" ${@+"$@"}
fi

require_tool wine "Run: brew install --cask gcenx/wine/wine@staging"
# Cargo starts each Windows test exe with this runner.
export CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUNNER=wine
export SLINT_BACKEND="${SLINT_BACKEND:-winit-software}"
# Start the Wine server once, so the first test does not time out.
wineboot -i >/dev/null 2>&1 || true
exec cargo xwin test --workspace --target "$WIN_TARGET" \
  --manifest-path "$ROOT/Cargo.toml" ${@+"$@"}
