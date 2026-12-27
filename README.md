# Rasidu POS (local)

Rasidu is a local-first retail point-of-sale (POS) app for shops and pharmacies in India.
The app keeps all shop data in a SQLite database on the shop PC. It works without an internet connection.
When a connection is available, the app can push data to a hosted database (PostgreSQL, MySQL, SQL Server or MongoDB).

Main functions: billing with GST, thermal and A4/A5 printing, stock with lots and expiry dates, purchases, customers with credit (khata), shift close with a Z report, reports, labels and barcodes.

The app is written in Rust. The UI uses [Slint](https://slint.dev) with the software renderer, so it runs on low-end PCs without a GPU driver.
Windows is the first platform. macOS and Linux follow.

## Crates and folders

| Crate or folder | Purpose |
| --- | --- |
| `crates/rasidu-api` | The contract: shared types and traits that the other crates use. |
| `crates/rasidu-core` | Pure business logic: sales, stock, prices, tax. No I/O. |
| `crates/rasidu-store` | Local storage in SQLite (`rusqlite`, bundled SQLite). |
| `crates/rasidu-sync` | Push of local data to hosted databases. |
| `crates/rasidu-devices` | Receipt, label and report rendering, and printing. |
| `crates/rasidu-update` | Automatic updates: release check, download, signature check, backup before the install. |
| `crates/rasidu-app` | The Slint desktop UI. The binary name is `rasidu`. |
| `tools/rasidu-sign` | The release signing tool (ed25519). |
| `packaging/windows` | The NSIS installer script. |

## Quick start

```sh
cargo run -p rasidu-app       # start the app on this computer
cargo test --workspace        # run all tests
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo build --release -p rasidu-app   # target/release/rasidu
```

Windows installer, cross-built on macOS with cargo-xwin and NSIS:

```sh
scripts/package-windows.sh x86_64-pc-windows-msvc    # dist/Rasidu-Setup-x64.exe
```

## Releases and updates

A release is a GitHub Release with a tag `vX.Y.Z`. A GitHub Actions workflow builds the Windows installer, signs it, and attaches it to the release. The installed app finds the new release, checks the signature, and installs it when no bill is open. See [docs/RELEASING.md](docs/RELEASING.md).

## More documents

- [docs/BUILD.md](docs/BUILD.md): prerequisites and build commands for each platform.
- [docs/WINDOWS_TESTING.md](docs/WINDOWS_TESTING.md): Windows tests with Wine, a UTM VM, and GitHub Actions.
- [docs/RELEASING.md](docs/RELEASING.md): how to publish a release, roll back, and change the signing key.

## Licence

MIT License. Copyright (c) 2026 Jp-tek. See the `LICENSE` file.

Third-party licences of the app dependencies are in `crates/rasidu-app/NOTICE`.
