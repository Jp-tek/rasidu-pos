# Rasidu local: handoff (2026-11-28)

## State

- Branch `main` at the merge of UI stage 2 and stage 3. The `wip/ui-stage-2` branch is merged.
- 293 tests pass on macOS and as Windows binaries under Wine. The lint check is clean.
- Second UI audit: 16 of 20 (first audit: 11 of 20). Report: `docs/UI_AUDIT_2026-11-second.md`.
- Windows installer: `dist/Rasidu-Setup-x64.exe` (13 MB). Mac release program: `target/release/rasidu`.
- Data folder on macOS: `~/Library/Application Support/in.Rasidu.Rasidu/`.

## Custom fields and bulk edit (2026-12-24)

- Branch `feat/custom-fields-bulk-edit`. Prototype: `docs/design/custom-fields-bulk-edit.png` and `bulk-edit-table.png`. Screen captures: `docs/ui-screens/cf/`.
- Schema v5 (`crates/rasidu-store/src/schema_v5.sql`): `custom_field_def`, `product_custom_value`, `bulk_edit_batch`, `bulk_edit_change`. All four sync through `change_log`. `product_fts` has a 4th column `custom` (rank weights 10, 3, 5, 2), so a name match ranks first.
- Custom fields: Settings > Custom fields (needs `catalog.edit`). Types: text, number (unit, 0 to 3 decimals), date, yes/no. The type locks when a product has a value. The search index holds the values of active searchable fields. It does not hold labels, so a label change needs no index work.
- Checkout: a value that matched the search shows as a yellow chip ("Colour: Ruby Red"). Fields with "show in billing" show under the name. The chip is not shown when a query word is in the name, generic name or SKU.
- Products list: check boxes, Shift+click, "N selected" bar, "Select all N matching" (maximum 1,000), custom field columns and a custom field filter. On a narrow window the Location column gives its place to the custom field columns.
- Bulk edit table: full screen, plain-text cells with one live input, keyboard model, Columns menu, yellow changed cells, red error cells with a tip, leave guard. Permission `catalog.bulk_edit` (Owner and Manager). On hand cells also need `stock.adjust`.
- On hand = SUM(lot.qty) in the chosen store. A saved change is an ADJUST movement with note "Bulk edit" (ref_no "BULK"). A positive change goes to the newest lot, a negative change comes off lots in FEFO order.
- History and revert: one transaction. "Revert only the unchanged products" or "Revert all". Stock goes back with reverse movements on the same lots. A revert stops with a Conflict when it would give a SKU to two products or put a price above the MRP. Fields that an import made stay.
- Product CSV import (`import_products_run`): a header equal to a label or `cf:<slug>` maps to the field. An unknown header can become a new field. Match by SKU, then barcode. Empty cell keeps the value, "-" clears it. One import = one revertible batch. Export and the template have the `cf:` columns.
- Limits: an import does not change the name or the barcodes of a matched product (the batch has no Name or Barcode column, so a revert could not put them back). Export has the 8 standard import columns plus `cf:` columns. The old `import_run(kind = "products")` stays for old callers; the UI uses `import_products_run`.
- Debug steps: `cf_demo`, `cf_add`, `cf_bad:I=TEXT`, `hist_open:I`, `hist_revert:I`, `bulk_key:KEYS`, `bulk_save`, `bulk_back`, `bulk_import:PATH`, `u2:prod-select`, `u2:prod-bulk`, `u2:prod-history`.
- Build memory: one `rasidu-app` compile uses about 7 GB. On a 10 GB machine use `-j1` for the app crate.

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
