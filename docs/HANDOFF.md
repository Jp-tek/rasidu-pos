# Rasidu local: handoff (2026-11-27)

## State
- 146 automated tests pass on macOS.
- The same 146 tests pass as Windows binaries under Wine.
- The lint check (`clippy -D warnings`) is clean.
- `dist/Rasidu-Setup-x64.exe` is the Windows installer (8.6 MB).

## Commands
- Run on the Mac: `cargo run -p rasidu-app`
- Test: `cargo test --workspace`
- Test the Windows binaries under Wine: `scripts/test-windows.sh`
- Run the Windows application under Wine: `scripts/run-windows.sh`
- Build the installer: `scripts/package-windows.sh`

## Not verified
- No person operated the screens. Automated tests cover the controllers and the back end, not clicks.
- No test ran on real Windows. Follow `docs/WINDOWS_TESTING.md` to make the VM.
- No test used a real printer, cash drawer, scanner, or scale.
- The SQL Server sync adapter compiled but did not connect to a real server.
- The GitHub workflows did not run. They start after the first push.

## Not built
- Sync pull and multi-device merge. Sync is push only.
- GSTR-3B summary. GSTR-1 sections `cdnur`, `exp`, `doc_issue`.
- Category and brand editors. Tax rate edit (add only).
- A product picker list. Product fields take a barcode, SKU, or name.
- A file dialog for the CSV import (path field only).
- Purchase entry as an editable grid (it is a two-step dialog).
- More than one product on a transfer or a supplier return.
- Thermal print of non-Latin item names (they print as `?`).

## Known defects
- `integrity_check` reports a negative lot as a problem when negative stock is permitted.
- An exchange credit note that the cashier abandons stays as a tender for the next bill until sign-out.
- The low-stock tab examines only the first 2000 products.
- The label printer has no settings field. Edit `ui_prefs.json`.

## Excluded as online-only
Online store, Razorpay webhooks, WhatsApp and SMS, e-invoice IRN, public API, webhooks.
