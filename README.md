# Rasidu POS (local)

Rasidu is a local-first retail point-of-sale (POS) app.
The app keeps all shop data in a SQLite database on the shop PC. It works without an internet connection.
When a connection is available, the app can push data to a hosted database.

The app is written in Rust. The UI uses [Slint](https://slint.dev) with the software renderer, so it runs on low-end PCs without a GPU driver.
Windows is the first platform. macOS and Linux follow.

## Crates

| Crate | Purpose |
| --- | --- |
| `rasidu-api` | The contract: shared types and traits that the other crates use. |
| `rasidu-core` | Pure business logic: sales, stock, prices, tax. No I/O. |
| `rasidu-store` | Local storage in SQLite (`rusqlite`, bundled SQLite). |
| `rasidu-sync` | Push of local data to hosted databases (PostgreSQL, MySQL, MongoDB, SQL Server). |
| `rasidu-devices` | Receipt, label and report rendering, and printing. |
| `rasidu-app` | The Slint desktop UI. The binary name is `rasidu`. |

## Quick start

```sh
cargo run -p rasidu-app       # start the app on this computer
cargo test --workspace        # run all tests
```

## More documents

- [docs/BUILD.md](docs/BUILD.md): prerequisites and build commands for each platform.
- [docs/WINDOWS_TESTING.md](docs/WINDOWS_TESTING.md): Windows tests with Wine, a UTM VM, and GitHub Actions.

## Licence

AGPL-3.0-only.
