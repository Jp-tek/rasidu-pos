# Rasidu local: handoff (2026-11-28)

## State

- Branch `main` at the merge of UI stage 2 and stage 3. The `wip/ui-stage-2` branch is merged.
- 293 tests pass on macOS and as Windows binaries under Wine. The lint check is clean.
- Second UI audit: 16 of 20 (first audit: 11 of 20). Report: `docs/UI_AUDIT_2026-11-second.md`.
- Windows installer: `dist/Rasidu-Setup-x64.exe` (13 MB). Mac release program: `target/release/rasidu`.
- Data folder on macOS: `~/Library/Application Support/in.Rasidu.Rasidu/`.

## A4 and A5 sheet printing (2026-11-28)

- Paper = A4 or A5 (half an A4 sheet) prints bills, credit notes, the Z report, khata receipts and the test print through the printer driver (Windows GDI). No browser and no print dialog open.
- This path is for laser and inkjet printers, for example the Canon LBP6030. These printers cannot read ESC/POS or TSPL bytes.
- The app sets the paper size in the driver settings (DEVMODE). When the driver uses other paper, the message tells the user.
- When the direct print fails, or the printer is not a printer name of the computer, the invoice opens in the print dialog. The "Show the print dialog" switch always uses the dialog.
- Code: `crates/rasidu-devices/src/page.rs` (layout), `gdi.rs` (Windows print), `examples/page_print.rs` (manual test), `crates/rasidu-app/src/print_wiring.rs`.
- Tested: unit tests, and a Wine print to a PostScript test printer (A5 = 148 x 210 mm, A4, and a 3-sheet bill). Not tested: a real Canon printer.

## Receipt formats (2026-11-28)

- Settings > Receipt format: templates of the printed bill for 58 mm, 80 mm, A5 and A4, with a live preview.
- "Standard" is built in and gives the old output byte for byte (golden tests in `crates/rasidu-devices/tests/golden`). Users duplicate it to make their own formats.
- The templates are in `<data dir>/receipt_templates.json` on each computer. They do not sync.
- Options: header parts, logo (PNG/JPG), bill details, item columns, sections, UPI QR, bill barcode (CODE128), text size and bold per part, line spacing, margins, characters per line, copies, feed and cut.
- Code: `crates/rasidu-devices/src/template.rs`, `templated.rs`, `code128.rs`, `crates/rasidu-app/src/receipt_format.rs`, `ui/screens/receipt_format.slint`.
- The HTML print-dialog fallback does not use the template.

## Open items from the second audit

- P2: at 1024x768 the pick panel covers the cart columns.
- P2: a table row gives a screen reader only its first cell.
- P2: unmapped products show no marker in checkout search.
- P2: the Labels screen has an unexplained grey block.
- P2: no touch-size setting.
- Not built: checkout templates and feature toggles. Customer detail page is partial.
- Focus returns to the screen after a dialog, not to the exact opener. Tab order is not checked on each screen.

## Not verified

- No person operated the screens with a mouse.
- No run on real Windows. Wine only.
- No real printer, drawer, scanner, or scale.
- The SQL Server, MySQL and MongoDB sync adapters did not run in this stage.
- The GitHub workflows did not run.
- The app window under Wine: see the W2 report for the last result.

## Known open items

- Sync is push only, from one device.
- Thermal print of non-Latin item names gives `?`.
- PRODUCT.md and DESIGN.md are not written.
- Money cells in report CSV files have the rupee sign. Excel can read them as text.
- The GSTR-1 period `fp` uses the month of the "from" date. A range over many months gives one period.
- The Tally Sales voucher debits the customer (or Cash) for all payment modes.
