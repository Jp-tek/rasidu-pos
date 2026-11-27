#!/usr/bin/env bash
# Build the release exe for Windows with cargo-xwin.
# Usage: scripts/build-windows.sh [x86_64-pc-windows-msvc|aarch64-pc-windows-msvc] [extra cargo args]
# The exe goes to dist/rasidu-<target>.exe. Set DIST_DIR to use a different folder.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
WIN_TARGET="${1:-${WIN_TARGET:-x86_64-pc-windows-msvc}}"
[ $# -gt 0 ] && shift
# shellcheck source=scripts/win-env.sh
source "$ROOT/scripts/win-env.sh"

LOCKED=()
[ -f "$ROOT/Cargo.lock" ] && LOCKED=(--locked)

rustup target add "$WIN_TARGET" >/dev/null
cargo xwin build --release ${LOCKED[@]+"${LOCKED[@]}"} --target "$WIN_TARGET" -p rasidu-app \
  --manifest-path "$ROOT/Cargo.toml" ${@+"$@"}

TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
DIST_DIR="${DIST_DIR:-$ROOT/dist}"
mkdir -p "$DIST_DIR"
cp "$TARGET_DIR/$WIN_TARGET/release/rasidu.exe" "$DIST_DIR/rasidu-$WIN_TARGET.exe"
ls -lh "$DIST_DIR/rasidu-$WIN_TARGET.exe"
