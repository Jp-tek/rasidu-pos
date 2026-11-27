#!/usr/bin/env bash
# Shared environment for the Windows cross-build on macOS.
# Other scripts source this file. Do not run it directly.
# It puts clang-cl, llvm-lib and lld-link from Homebrew on PATH.

if [ -f "$HOME/.cargo/env" ]; then
  # shellcheck disable=SC1091
  source "$HOME/.cargo/env"
fi

BREW_PREFIX="$(brew --prefix 2>/dev/null || echo /opt/homebrew)"
export PATH="$BREW_PREFIX/opt/llvm/bin:$BREW_PREFIX/opt/lld/bin:$PATH"

# cargo-xwin downloads the MSVC CRT and Windows SDK to this cache once.
export XWIN_CACHE_DIR="${XWIN_CACHE_DIR:-$HOME/Library/Caches/cargo-xwin}"

# Wine: use a separate prefix so tests do not change the default ~/.wine.
export WINEPREFIX="${WINEPREFIX:-$HOME/.wine-rasidu}"
export WINEDEBUG="${WINEDEBUG:--all}"
export WINEARCH="${WINEARCH:-win64}"
# Hide the MoltenVK (Vulkan on Metal) start-up log from Wine.
export MVK_CONFIG_LOG_LEVEL="${MVK_CONFIG_LOG_LEVEL:-0}"

WIN_TARGET="${WIN_TARGET:-x86_64-pc-windows-msvc}"
export WIN_TARGET

require_tool() {
  if ! command -v "$1" >/dev/null 2>&1; then
    echo "error: '$1' is not on PATH. $2" >&2
    exit 1
  fi
}

require_tool cargo "Install Rust with rustup."
require_tool cargo-xwin "Run: cargo install --locked cargo-xwin"
require_tool clang-cl "Run: brew install llvm"
require_tool lld-link "Run: brew install lld"

# Print the workspace version from the root Cargo.toml.
workspace_version() {
  cargo metadata --no-deps --format-version 1 --manifest-path "$1/Cargo.toml" \
    | python3 -c 'import json,sys; d=json.load(sys.stdin); print(next(p["version"] for p in d["packages"] if p["name"]=="rasidu-app"))'
}
