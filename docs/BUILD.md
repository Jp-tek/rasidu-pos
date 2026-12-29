# Build Rasidu POS

This document gives the prerequisites and the build commands for each platform.
Run all commands from the repository root.

## Prerequisites on this Mac (Apple Silicon)

These tools are installed on the development Mac:

| Tool | Version | Install command | Use |
| --- | --- | --- | --- |
| Rust (rustup) | 1.100 | <https://rustup.rs> | Compiler and Cargo |
| Rust targets | - | `rustup target add x86_64-pc-windows-msvc aarch64-pc-windows-msvc x86_64-apple-darwin x86_64-unknown-linux-gnu` | Cross targets |
| cargo-xwin | 0.24.2 | `cargo install --locked cargo-xwin` | Windows MSVC cross-build |
| Homebrew LLVM | (brew) | `brew install llvm` | `clang-cl`, `llvm-lib` |
| Homebrew LLD | 23.1.6 | `brew install lld` | `lld-link` |
| NSIS (makensis) | 3.13 | `brew install makensis` | Windows installer |
| Wine Staging (Gcenx) | 11.21 | `brew install --cask gcenx/wine/wine@staging` | Wine smoke tests |
| Rosetta 2 | - | `softwareupdate --install-rosetta` | Wine runs as x86_64 |
| UTM | 5.0.9 | `brew install --cask utm` | Windows 11 ARM VM |
| actionlint | 1.7.12 | `brew install actionlint` | Workflow check |

> **Note:** Homebrew LLVM 23 does not include `lld-link`. Install the separate `lld` formula.

> **Note:** The WineHQ casks in Homebrew core (`wine-stable`, `wine@staging`, `wine@devel`) are disabled. Use the Gcenx tap.

> **Caution:** The Gcenx Wine build is not notarized. macOS Gatekeeper stops `wine` without a message, and the command hangs. Remove the quarantine attribute one time after the install:
>
> ```sh
> xattr -dr com.apple.quarantine "/Applications/Wine Staging.app"
> wine --version    # expect: wine-11.21 (Staging)
> ```

## Dev run (this computer)

```sh
cargo run -p rasidu-app
```

## Tests

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

## Windows build (cross-compile from the Mac)

The scripts set the environment. The script `scripts/win-env.sh` holds the settings.

```sh
scripts/build-windows.sh x86_64-pc-windows-msvc    # dist/rasidu-x86_64-pc-windows-msvc.exe and dist/rasidu-mcp-x86_64-pc-windows-msvc.exe
scripts/build-windows.sh aarch64-pc-windows-msvc   # dist/rasidu-aarch64-pc-windows-msvc.exe
```

The cross-build needs this environment. The scripts set it for you:

```sh
export PATH="$(brew --prefix)/opt/llvm/bin:$(brew --prefix)/opt/lld/bin:$PATH"
cargo xwin build --release --target x86_64-pc-windows-msvc -p rasidu-app -p rasidu-mcp
```

- `clang-cl` compiles the bundled SQLite C code and `ring`.
- `lld-link` links the exe.
- cargo-xwin downloads the MSVC CRT and the Windows SDK one time to `~/Library/Caches/cargo-xwin`.
- The first download is approximately 300 MB to 700 MB. By using cargo-xwin you accept the Microsoft licence for these files.

## Wine smoke test

> **Caution:** Wine is a smoke test only. Use the Windows VM for real tests. See `docs/WINDOWS_TESTING.md`.

```sh
scripts/run-windows.sh              # build the x64 exe and start it under Wine
scripts/test-windows.sh             # run the workspace tests as Windows exes under Wine
scripts/test-windows.sh --no-run    # only cross-compile the Windows test exes
```

`scripts/test-windows.sh` sets `CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUNNER=wine`.
Cargo then starts each Windows test exe with Wine.

## Windows installer

```sh
scripts/package-windows.sh                           # dist/Rasidu-Setup-x64.exe
scripts/package-windows.sh aarch64-pc-windows-msvc   # dist/Rasidu-Setup-arm64.exe
```

The script reads the version from the `rasidu-app` package in Cargo.
The NSIS script is `packaging/windows/rasidu.nsi`. The installer does these things:

- It installs for the current user to `%LOCALAPPDATA%\Programs\Rasidu`. It does not need admin rights.
- It makes a Start menu shortcut and a desktop shortcut.
- It adds an uninstaller to "Settings > Apps".
- The uninstaller removes the program files. It keeps the app data.

To package an exe that you built before, set `SRC_EXE`:

```sh
SRC_EXE=path/to/rasidu.exe SRC_MCP=path/to/rasidu-mcp.exe scripts/package-windows.sh
```

## macOS build

```sh
cargo build --release -p rasidu-app                                  # Apple Silicon
cargo build --release -p rasidu-app --target x86_64-apple-darwin     # Intel Mac
```

The binary is `target/<target>/release/rasidu` (or `target/release/rasidu`).

## Linux build

Build on a Linux computer or in CI. On Debian or Ubuntu, install these packages first:

```sh
sudo apt-get install -y pkg-config libfontconfig1-dev libfreetype-dev \
  libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libx11-dev libx11-xcb-dev \
  libxcursor-dev libxrandr-dev libxi-dev libxcb1-dev libxcb-render0-dev \
  libxcb-shape0-dev libxcb-xfixes0-dev libgl1-mesa-dev libudev-dev libdbus-1-dev
cargo build --release -p rasidu-app
```

To build for Linux on this Mac, use Docker:

```sh
docker run --rm --platform linux/amd64 -v "$PWD":/src -w /src rust:latest \
  bash -c 'apt-get update && apt-get install -y libfontconfig1-dev libxkbcommon-dev libdbus-1-dev && cargo build --release -p rasidu-app'
```

## Hosted builds (GitHub Actions)

> **Note:** The workflows start to run only after you push the repository to GitHub. The repository is local only now.

- `.github/workflows/ci.yml` runs on each push and pull request. It runs on Windows, macOS and Linux. It runs the format check, clippy, tests and a release build. It uploads the `rasidu` binary as an artifact.
- `.github/workflows/release.yml` runs when you push a tag such as `v0.1.0`. It builds all platforms and the Windows installers. It makes a draft GitHub release.

To start CI:

1. Make a repository on GitHub.
2. Add it as the `origin` remote.
3. Push the branch.
4. Push a tag such as `v0.1.0` to start a release build.

## Windows 7 build

Stable Rust makes programs for Windows 10 and later. On Windows 7 such a program stops with
"GetSystemTimePreciseAsFileTime could not be located in kernel32.dll".

1. Run `scripts/package-windows7.sh`.
2. The script uses nightly Rust and the `x86_64-win7-windows-msvc` target with `-Zbuild-std`.
3. It links the C runtime statically, so Windows 7 needs no VC++ redistributable.
4. It adds `combase.dll` and `api-ms-win-core-winrt-error-l1-1-0.dll` next to `rasidu.exe`.
   Windows 7 does not have these files. Windows 8 and later ignore the copies.
5. The output is `dist/Rasidu-Setup-x64-win7.exe`.

This build ran under Wine only. It is not verified on a real Windows 7 PC.
