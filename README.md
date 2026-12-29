<div align="center">

# Rasidu POS

**Fast billing for Indian shops and pharmacies. No internet necessary.**

[![Release](https://img.shields.io/github/v/release/Jp-tek/rasidu-pos)](https://github.com/Jp-tek/rasidu-pos/releases/latest)
[![CI](https://github.com/Jp-tek/rasidu-pos/actions/workflows/ci.yml/badge.svg)](https://github.com/Jp-tek/rasidu-pos/actions/workflows/ci.yml)
[![Licence: MIT](https://img.shields.io/badge/licence-MIT-blue.svg)](LICENSE)

[**Download for Windows**](https://github.com/Jp-tek/rasidu-pos/releases/latest) · [Features](#features) · [Build from source](#build-from-source)

<img src="docs/readme/checkout.png" alt="The checkout with four items, the GST split, the total and the customer savings" width="900">

</div>

## Why Rasidu?

The internet stops. The queue does not.

Rasidu keeps all shop data in one SQLite file on your own PC. You can bill, print and close the day with no connection and no monthly fee. The app is native Rust. It draws its own screen without a graphics card, so an ordinary shop PC is sufficient.

## Features

| | |
| --- | --- |
| **Quick checkout** | Scan a barcode, or type a name, a salt or a code. Hold a bill, serve the next customer, then resume it. |
| **GST bills** | CGST, SGST and IGST, HSN codes, round-off, and the composition scheme. |
| **All payment modes** | Cash, UPI with a QR code for the exact amount, card, khata (credit), vouchers and loyalty points. You can split one bill. |
| **Made for pharmacies** | Batches, expiry dates, near-expiry warnings, drug licence numbers, and sale by the tablet or by the strip. |
| **Find it on the shelf** | Draw your cabinets and bins. The bill shows where each item is, and the pick list follows your walking order. |
| **Stock and purchases** | Import of supplier bills from CSV and Excel files, purchase orders, reorder lists, stock takes, transfers, and expiry returns to suppliers. |
| **Edit in bulk** | Change prices and stock for many products in one table. You can revert a change later. |
| **Print on what you have** | 58 mm and 80 mm thermal, A4 and A5 bills, barcode labels (TSPL and ZPL), and a Z report at shift close. |
| **Optional sync** | Push your data to your own PostgreSQL, MySQL, SQL Server or MongoDB. |

## A look inside

| Take a payment | See the day |
| --- | --- |
| <img src="docs/readme/payment.png" alt="The payment window with cash, UPI, card, khata, voucher and loyalty"> | <img src="docs/readme/home.png" alt="The home screen in dark mode with the sales of today"> |

**Know where each product is**

<img src="docs/readme/locations.png" alt="The location designer with a cabinet of four rows and five columns" width="900">

## Keep your hands on the keyboard

| Key | Action | Key | Action |
| --- | --- | --- | --- |
| `F12` | Go to the checkout | `F6` | Select a customer |
| `F2` | Take the payment | `F7` | Edit the line |
| `F3` | Change the search mode | `F8` | Give a bill discount |
| `F4` | Hold the bill | `F9` | Complete and print |
| `F5` | Resume a held bill | `Ctrl+K` | Find anything |
| `←` `→` | Change the payment method | `Esc` | Go back |

Press `F1` in the app to see all keys.

## Install

1. Download `Rasidu-Setup-x64.exe` from the [latest release](https://github.com/Jp-tek/rasidu-pos/releases/latest).
2. Run it. It installs for your user only, so Windows does not ask for an administrator.
3. Follow the first-run steps to add your shop.

> [!NOTE]
> The installer has no Microsoft code-signing certificate yet, so Windows SmartScreen can show a warning. Select **More info**, then **Run anyway**.

**Updates install themselves.** Rasidu finds a new release, checks its ed25519 signature, and makes a backup of your data. It then installs the update when you agree or when you close the app. It never installs while a bill is open.

## Build from source

You need a stable [Rust](https://rustup.rs) toolchain. See [docs/BUILD.md](docs/BUILD.md) for the needs of each platform.

```sh
git clone https://github.com/Jp-tek/rasidu-pos.git
cd rasidu-pos
cargo run -p rasidu-app
```

Do these checks before you send a change:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

To build the Windows installer on macOS (with cargo-xwin and NSIS):

```sh
scripts/package-windows.sh x86_64-pc-windows-msvc    # dist/Rasidu-Setup-x64.exe
```

Windows is the first platform. The app also runs on macOS for development.

<details>
<summary><b>How the code is organised</b></summary>

| Crate or folder | Purpose |
| --- | --- |
| `crates/rasidu-api` | The contract: shared types and traits that the other crates use. |
| `crates/rasidu-core` | Pure business logic: sales, stock, prices, tax. No I/O. |
| `crates/rasidu-store` | Local storage in SQLite (`rusqlite`, bundled SQLite). |
| `crates/rasidu-sync` | Push of local data to hosted databases. |
| `crates/rasidu-devices` | Receipt, label and report rendering, and printing. |
| `crates/rasidu-update` | Automatic updates: release check, download, signature check, backup before the install. |
| `crates/rasidu-mcp` | Local MCP server for AI apps (Claude, ChatGPT). The binary name is `rasidu-mcp`. See [`docs/MCP.md`](docs/MCP.md). |
| `crates/rasidu-app` | The Slint desktop UI. The binary name is `rasidu`. |
| `tools/rasidu-sign` | The release signing tool (ed25519). |
| `packaging/windows` | The NSIS installer script. |

The UI uses [Slint](https://slint.dev) with the software renderer.

</details>

## More documents

- [docs/BUILD.md](docs/BUILD.md): prerequisites and build commands for each platform.
- [docs/WINDOWS_TESTING.md](docs/WINDOWS_TESTING.md): Windows tests with Wine, a UTM VM, and GitHub Actions.
- [docs/RELEASING.md](docs/RELEASING.md): how to publish a release, roll back, and change the signing key.

## Licence

[MIT](LICENSE). Copyright (c) 2026 Jp-tek.

Third-party licences of the app dependencies are in [`crates/rasidu-app/NOTICE`](crates/rasidu-app/NOTICE).

Found a bug or have an idea? [Open an issue](https://github.com/Jp-tek/rasidu-pos/issues).
