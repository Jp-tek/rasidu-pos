# Rasidu local: handoff (2026-11-28)

## State

- Branch `main` at the merge of UI stage 2 and stage 3. The `wip/ui-stage-2` branch is merged.
- Branch `feat/custom-fields-bulk-edit` (2026-12-24): 456 tests pass on Linux (`xvfb-run -a cargo test --workspace -j1`), 0 fail, 5 are ignored (1 app test, the 3 docker sync tests and the seed copy test). This includes task 2 (checkout search by code, label settings). fmt and clippy are clean. Before this branch: 293 tests on macOS and as Windows binaries under Wine.
- Second UI audit: 16 of 20 (first audit: 11 of 20). Report: `docs/UI_AUDIT_2026-11-second.md`.
- Windows installer: `dist/Rasidu-Setup-x64.exe` (13 MB). Mac release program: `target/release/rasidu`.
- Data folder on macOS: `~/Library/Application Support/in.Rasidu.Rasidu/`.

## Automatic updates (2026-12-27)

Branch `worktree-agent-afc850435a67004ab` (from `main` at `3e10091`). The app finds a new GitHub release, downloads and checks the installer, and installs it when no bill is open. The release guide is `docs/RELEASING.md`.

### Decisions of the owner

- One public GitHub repository `Jp-tek/rasidu-pos` for the code and the releases. It does not exist yet. Nothing was pushed.
- A release = a GitHub Release with a tag `vX.Y.Z`. The workflow builds the installer on Windows when the release is published.
- The bar "Update vX.Y.Z is ready" with "Install now" and "Later". Without a click, the update installs when the app closes. Never during a bill or a payment.
- The installer is signed with ed25519. The app has the public key and refuses a file with a wrong signature or SHA-256.

### What is built

- Version: `updater::APP_VERSION` = the compile-time `RASIDU_VERSION` (the workflow sets it from the tag without the "v"), else the Cargo version. The installer gets the same version (`VERSION` in `scripts/package-windows.sh`, `-DVERSION` in the workflow). Versions compare as semver. A pre-release tag is never an update.
- Check: 60 s after the start and then every 6 hours, on the thread `updater`. URL `https://api.github.com/repos/Jp-tek/rasidu-pos/releases/latest`, User-Agent `rasidu-pos-updater`, no token. Offline, timeout, 403/429 (rate limit) and 404 go to `<data dir>/updates/update.log` and to the result text in the settings. No toast, except for "Check now".
- Download: `Rasidu-Setup-x64.exe`, `.sha256` and `.sig` to `<data dir>/updates/`. The app checks the size (from the release), the SHA-256 and the ed25519 signature. A bad file is deleted. Only the newest download stays (`ready.json` has its data). At the next start the app checks the file again.
- Install (`Install now`, or the window close): the app checks the installer again, copies `rasidu.db` with the SQLite online backup to `<data dir>/backups/rasidu-before-update-<version>-<yyyymmdd-hhmmss>.db`, checks the copy (`PRAGMA quick_check`), runs `wal_checkpoint(TRUNCATE)`, and keeps the newest 5 of these backups. The backup runs on the database worker thread, so no other database call runs at the same time. Then the app writes `updates/attempt.json`, starts `Rasidu-Setup-x64.exe /S /RELAUNCH` (detached) and stops. A failed backup stops the install.
- Rule (`rasidu_update::install::install_block`): no install while the cart has lines, `cart.json` exists (a saved open bill), the payment dialog is open, or the product table (bulk edit) has unsaved changes.
- A failed install: at the next start, `attempt.json` has a higher version than the app. The automatic check then skips that version (no install loop). "Check now" tries again.
- Installer (`packaging/windows/rasidu.nsi`): `/RELAUNCH` (read with `GetParameters`/`GetOptions`) starts rasidu.exe after the install. Before the copy, the installer waits until rasidu.exe stops (an open for append fails while the exe runs; 240 x 0.5 s). After 2 minutes a silent install stops and starts the old exe again. The icons did not change.
- Other OS: the check runs and reports a new version, but the app does not download or install it ("The app installs updates only on Windows").
- UI: the bar `ui/shell/update_bar.slint` above the top bar (`UpdateState` global). "Install now" is disabled with the reason while a bill is open (the bar asks Rust for the reason each second). "Later" hides the bar until the next start. Settings > "About and updates" (all users): app version, last check and result, "Install now" when an update is ready, "Check now", the switch "Check for updates automatically" (`Prefs::auto_update`, on by default; an old `ui_prefs.json` gives on), and the releases page link (opens the browser). `Prefs` also keeps `update_checked_at` and `update_result`.
- Signing tool `tools/rasidu-sign` (workspace member): `keygen`, `pubkey`, `sign`, `verify` (`verify embedded <file>` uses the public key of the app). A private key can come from a file or `env:NAME`.
- Key pair: the private key is at `~/.config/rasidu-release/signing.key` on the Mac (mode 600, not in git). The public key `WRlcSytHqWMDmA5bGRuoAk0hTS0mfTXiIRXOnxpBYcQ=` is `RELEASE_PUBLIC_KEY` in `crates/rasidu-update/src/lib.rs`.
- Workflows: `.github/workflows/release.yml` (on `release: published`, and by hand with a tag; Windows runner; build, NSIS, sign, verify with the embedded key, `gh release upload --clobber`). `.github/workflows/ci.yml` (push and pull request to main; macOS; fmt, clippy `-D warnings`, tests). Both replace the old workflow files.

### Where the code is

- `crates/rasidu-update`: `version.rs`, `release.rs` (asset choice), `verify.rs`, `keys.rs` (key, signature and checksum formats), `check.rs` (the flow, `Fetch` trait, `ready.json`, log), `install.rs` (rule, attempt file, installer start), `backup.rs`, `http.rs` (ureq 3 with rustls/ring).
- App: `src/updater.rs`, `src/app.rs` (`bg_blocking`), `src/main.rs` (`updater::init`, `updater::on_exit` after the event loop), `src/prefs.rs`, `src/screens/settings.rs` (section `about`), `src/screens/bulk_edit.rs` (`has_unsaved_changes`), `src/dev.rs` (step `update_ready:VERSION`). Views: `ui/shell/update_bar.slint`, `ui/app.slint`, `ui/screens/settings.slint`.

### Tests

- `rasidu-update`: version compare and semver pre-release order, release JSON (the three assets, draft, pre-release, bad tag, missing asset, size), SHA-256 and signature (good, bad signature, wrong key, truncated file, changed file), the flow with a fake `Fetch` (download and ready, no second download, clean, up to date, bad signature, short and long download, network errors, skip and no-download modes, a changed file on disk), backup (WAL data in the copy, rotation keeps 5), the install rule, the attempt file, and the real ureq client against a local HTTP server (User-Agent, 403, 404, size limit, closed port).
- `rasidu-sign`: keygen (mode 600, no overwrite), sign, verify, key from an environment variable.
- App: `APP_VERSION` parses, failed-install detection, result texts, old `ui_prefs.json` gives `auto_update = true`.
- Count on macOS (`cargo test --workspace`): 537 pass, 0 fail, 7 ignored. fmt and clippy (`-D warnings`) are clean.
- Windows cross build (`scripts/package-windows.sh`): 0 warnings, installer 15 MB. `rasidu-sign sign` and `verify embedded` pass; a changed byte fails.
- Wine (new prefix): `Rasidu-Setup-x64.exe /S` installs; rasidu.exe starts and makes the database (no panic). With rasidu.exe running, `/S /RELAUNCH` waits (the lock check works under Wine). After the app stopped, the installer copied the files and started rasidu.exe again.
- macOS debug snapshots (step `update_ready:0.2.0`): the bar on Home and on Sell with a bill, light and dark, 1024 x 768 compact, and Settings > About and updates.

### Not verified

- No run on real Windows 10 or 11.
- The full chain in the app (check, download, backup, installer start, app stop) did not run on Windows: there is no GitHub release, and the task did not allow a call to GitHub. Each part has unit tests.
- No real GitHub release: the repository does not exist. The workflows did not run.
- The download from GitHub (redirect to the asset host) did not run. The ureq client ran only against a local HTTP server.
- "Install now" and the install on close were not clicked by a person. On macOS the button is disabled ("only on Windows").

## Z report on A4 and A5 sheets (2026-12-27)

Branch `worktree-agent-a41f15996e76c15e8` (from `feat/custom-fields-bulk-edit` at `f67f13a`). The shop prints on a Canon LBP6030 with A5 paper. Before this change, the Z report on a sheet was the 80 mm text in Courier, in the top-left corner.

### What is built

- Sheet layout (`crates/rasidu-devices/src/zreport_page.rs`, `layout_zreport`): shop header (name, address, phone, GSTIN, DL numbers), title box, shift details in two columns, bordered tables "Sales by payment mode" (mode, bills, amount, % of total, total row), "Summary" (gross sales, returns, discount, tax, net sales) and "Cash drawer" (opening cash, cash sales, cash refunds, cash in, cash out, expected, counted, and "Short", "Excess" or "Difference"), signature lines (Cashier, Manager), footer text, and "Printed <time>" and "Page n of m" on each sheet.
- The layout uses the same `Page` and `PageOp` model as the invoice. A4 and A5, portrait and landscape. Portrait: the payment mode table has the full width, and the summary and the cash drawer are side by side. Landscape: the three tables are side by side. A table that is too long (many payment modes) continues on the next sheet with a short header and the column titles again.
- HTML version for the print dialog fallback: `render_zreport_html_page` (A4 or A5, landscape, copies, page numbers with CSS `@page` boxes).
- `ZReport` has new fields with serde defaults: `store_address`, `store_phone`, `store_gstin`, `drug_licence_nos`, `printed_at`. `ZReportOptions` has the title, the seven section switches, the text size and the copies. `render_zreport_text_with` and `render_zreport_escpos_with` use the options on 58 mm and 80 mm (the title and the switches; the escpos output repeats for 2 copies).
- Settings > Printers > "Z report (shift close)": Paper (Same as bills, A4, A5, 80 mm, 58 mm), Orientation and Text size (for a sheet only), Title, Copies (1 or 2), and seven section check boxes. Same as bills = a sheet when the bill paper is A4 or A5, else the bill roll.
- The settings are in `<data dir>/ui_prefs.json` (`Prefs`, local to the computer, no sync): `z_paper` ("" = same as bills, "A4", "A5", "80", "58"), `z_landscape`, `z_font` ("small", "" = normal, "large"), `z_title` ("" = "Shift close report (Z report)"), `z_header`, `z_details`, `z_modes`, `z_summary`, `z_cash`, `z_signatures`, `z_footer` (true by default), `z_copies` (1). An old file loads with the defaults.
- Print route (`print_wiring::print_z`): a sheet with a printer setting goes through the driver (`print_pages_on`, with the orientation) or the print dialog (same rules as the bills). A roll sends ESC/POS. Without a printer, the text goes to `<data dir>/receipts/z-report-<shift id>.txt` (as before).
- Shift > Close shift > step 3: the preview shows the sheets (the bill preview widget of Settings > Receipt format, now the shared `SheetPreview` component) when the Z report paper is a sheet, else the text. Both follow the settings. A note under the print check box tells the paper.
- The header data comes from the store, as on the bills (`receipt_doc`). Without a store name the report has the organisation name. The times print in the local form ("27 Dec 2026, 9:10 pm"); before, the print had the raw instant.
- "Cash sales" now has the cash sales of the cash row. Before, it was always 0.00.

### Where the code is

- Devices: `zreport.rs` (data, options, thermal), `zreport_page.rs` (sheets and HTML), `examples/zreport_sheet.rs` (writes the sheet HTML and the dialog HTML of a sample, for a look in a browser).
- App: `prefs.rs` (`z_*` fields, `z_options`), `print_wiring.rs` (`z_doc`, `ZPaper`, `z_paper`, `z_text_of`, `z_pages`, `print_z`, `print_sheets_on`), `receipt_format.rs` (`sheet_ops`), `screens/shift.rs` (`show_z`), `screens/settings.rs` (`Z_PAPERS`, `Z_FONTS`, `read_z_form`). Views: `ui/screens/settings.slint`, `ui/screens/shift.slint`, `ui/screens/receipt_format.slint` (`SheetPreview`).

### Tests

- Count on macOS (`cargo test --workspace`, native): 502 pass, 0 fail, 7 ignored. fmt and clippy (`-D warnings`) are clean.
- A debug run on macOS (`RASIDU_DEV_STEPS`, `snap:`) showed the A5 sheet preview in Shift > Close shift > Z-report and the top of the new card in Settings > Printers. The lower rows of the card were not captured.
- Devices: `zreport_page.rs` (all sections on one sheet for A4, A5, portrait and landscape; every element inside the margins and above the page footer; each switch removes only its section; long store name, long address and long register name with three text sizes; 60 payment modes continue on more sheets with each row one time; percent and total row; Short, Excess and Difference; text size; HTML sections, escape, landscape and copies). `zreport.rs` (thermal text follows the switches and the title, escpos copies, old JSON).
- App: `prefs.rs` (old `ui_prefs.json` gives the defaults, round trip, limits), `print_wiring.rs` (store details, local times, paper choice, preview sheets, print with the title, switches and 2 copies to a file printer, the text file without a printer), `settings.rs` (choice texts and stored values).

### Limits and open items

- The `Shift` record has no separate cash refund amount. The cash row (and "Cash sales") is the cash payments of the shift. The "Cash refunds" row shows only when a caller gives a value (now never).
- Net sales = gross sales - returns. Discount and tax are for information.
- The text size has no effect on 58 mm and 80 mm.
- Large text on A5 can need two sheets.

### Not verified

- No real printer (not the Canon LBP6030). The landscape print through GDI uses the same `print_pages_on` call as the label sheets; it did not run on Windows here.
- The sheet PNGs come from the sheet HTML (`render_sheets_html`) in headless Chrome, not from the Slint preview and not from paper.
- The Windows exe was not built. No person used the new settings or the preview with a mouse or a screen reader.

## Default sell unit (2026-12-27)

Branch `worktree-agent-adcc5117f17e0db32` (from `feat/custom-fields-bulk-edit` at `717be5e`). The shop sells mostly by strip. Before this change, each new bill line started in the base unit, and the cashier pressed F7 for each line.

### What is built

- Product setting "Default sell unit": Products > edit > Units > "Default sell unit". The choices are "Shop setting", the base unit, and each pack unit. Empty = the shop setting. The choice follows a pack unit row: a rename keeps it, a removal sets "Shop setting".
- The save fails with a validation message when the value is not the base unit or a pack unit of the product. The stored value takes the spelling of the unit (case is ignored).
- Shop setting "Start bill lines in the pack unit": Settings > Billing rules (off by default). It is `OrgSettings::start_in_pack_unit` in the synced JSON row `org_setting` (id `org`). On: a product with an empty default unit starts in its pack unit. With more than one pack unit, the smallest pack above 1 base unit.
- Checkout: each add path (search pick, scan, quick item, `3*code`) adds 1 of the resolved unit (`checkout::add_to_cart`). The same product again adds 1 of the unit that the line shows now (also after F7). A weighed product stays in the base unit, because the quantity can be a weight from a scale barcode.
- Prices, stock and lots stay in the base unit. The cart sends base quantities and the unit, as before.
- Sale lines: the new column `sale_line.unit_qty` keeps the size of the unit at the time of the sale. `PricedLine` has `unit_qty`, `base_unit`, `shown_qty()`, `shown_unit()` and `shown_unit_price()`. An old line (unit_qty 0) gets the size from the current pack unit of the product.
- Receipt and bill detail: "1 strip" at the strip price (before: "10 strip" at the tablet price). A part of a pack (for example 3 tablets of a strip) shows in the base unit. A return stays in base units: the "sold" text is "10 tab (1 strip)".
- A held bill that resumes gets the pack units of each product, so a strip line shows "1 strip". Old `cart.json` files load.

### Where the code is

- Schema: `crates/rasidu-store/src/schema_v6.sql` (two ALTER TABLE statements), `db.rs` (`SCHEMA_VERSION = 6`).
- Rules: `crates/rasidu-core/src/units.rs` (`pack_unit`, `sell_unit`, `check_default_unit`).
- API: `Product::default_unit`, `OrgSettings::start_in_pack_unit`, `PricedLine` fields and methods.
- Store: `catalog.rs` (load, save, check), `checkout.rs` (`unit_qty_of`, `LINE_COLS`), `bill_edit.rs`.
- App: `cart.rs` (`add_in_unit`, `load_input`), `checkout.rs` (`add_to_cart`, held bill resume), `screens/products.rs` (`SellChoice`, `sell_items`), `screens/settings.rs`, `screens/bills.rs` (`sold_text`), `print_wiring.rs` (receipt lines).

### Tests

- Count on macOS (native, no xvfb): 473 tests pass, 0 fail, 6 are ignored. fmt and clippy (`-D warnings`) are clean.
- `crates/rasidu-store/tests/sell_unit.rs`: save and load, invalid unit, the shop setting and old JSON, a sale in strips (preview, stock check, saved line, return), a sale in the base unit. The ignored test `v5_copy_migrates_to_v6` runs on a copy of a real database (`RASIDU_V5_COPY=<path to a copy>`).
- `db.rs`: `version_5_database_upgrades_to_default_sell_unit`.
- `cart.rs`: product default, shop setting on and off, many pack units, add two times, F7 after the default, held bill, old cart file.
- `screens/products.rs`: the editor choice. `flows_test.rs`: `pack_unit_first_sells_one_strip_and_prints_it` (sale and receipt text).

### Limits and open items

- Product import, export and bulk edit do not have the default unit. They do not list rack or schedule either (fixed column lists).
- A bulk edit of the base unit or an import can leave a default unit that is not a unit of the product. The checkout then follows the shop setting, and the product form shows "Shop setting".
- The bill edit screen (Bills > Edit) adds new lines in the base unit, and its quantities are in base units.

### Not verified

- The migration ran on a copy of `rasidu4.db` (v5, 1,095 products, 447 with a strip): all products have an empty default unit and SKU 14932 starts in "strip" with the shop setting on. The copy has no sales, so old sale lines in a pack unit were not checked on real data.
- No person used the new select or the switch with a mouse or a screen reader. No screen capture.
- The Windows exe was not built.

## Product photos (2026-12-27)

Task 3, items 1 to 5 and 8 (`TASK3.md`). Built on macOS in a worktree from `717be5e`. Items 6 (screen captures) and 7 (Windows exe and installer) are not done here.

### What is built

- Schema v6 (`crates/rasidu-store/src/schema_v6.sql`): table `product_photo` (id, product_id, file, sort_order, is_main, source, created_at, updated_at). The record syncs through `change_log`. One main photo for each product (unique index). `source` = `stocktake:<photo id>` for an imported photo.
- Files: `<data dir>/photos/<id>.jpg` (at most 1280 px on the long side) and `<data dir>/photos/thumb/<id>.jpg` (at most 96 px). New files are JPEG quality 80. A JPEG that is 1280 px or less and needs no turn is copied as it is. The EXIF orientation turns the image.
- The photo files are local only. They are not sent to the hosted server in this version. Only the record syncs.
- Six photos for each product at most. Remove deletes the files. When the main photo is removed, the next photo becomes the main photo. "Set as main" also moves the photo to the first place.
- A deleted product: the photo records go with it (`ON DELETE CASCADE`). At each start the store deletes the photo files that no record uses and that are older than one hour.
- API (`Backend`): `product_photos`, `add_product_photo`, `remove_product_photo`, `set_main_product_photo`, `reorder_product_photos`, `main_photo_thumbs` (one query for a list page), `import_photos_from_stocktake`. Constants `MAX_PRODUCT_PHOTOS`, `PHOTO_MAX_SIDE`, `PHOTO_THUMB_SIDE`. Result type `PhotoImportResult`.
- Stock-take import: reads `items/*.json` (field `photos`) and `photos/<id>.jpg`. Match by product SKU. The order of the list stays. When the product has no photo, the first photo is the main photo. A second run skips the photos of the first run. Counts: items, added, skipped, unknown SKU (items), missing files, bad files, above the limit. A missing or bad file does not stop the import. The image work runs on all processor cores (8 at most), outside the database lock.
- Product form: a "Photos" card with the thumbnails, "Add photo" (native file dialog, JPG or PNG), "Set as main", "View at full size" and "Remove" (with a confirm). Click a photo to open the photo dialog (Previous, Next, Esc). A photo change saves at once. A new product gets photos after the first save.
- Products list: a thumbnail column at the left of the name (a package icon when there is no photo).
- Checkout: the main photo beside each search result, and on each line of the current bill.
- Settings > Import: "Stock-take photos" card with a folder field, "Choose" (native folder dialog), "Import stock-take photos" and the result with the first 5 problems. The import runs on its own thread.
- Bulk edit table: no photos.
- Command line: `rasidu --import-photos <stock-take data folder>` (also `--import-photos=<folder>`). It opens the database of the normal data folder (`RASIDU_DATA_DIR` or the OS app-data folder), imports as the first active owner, prints the counts, and stops. Exit code 0 = good, 1 = error. It also adds the counts to `<data dir>/photo-import.log`. On the shop PC: `rasidu.exe --import-photos D:\stocktake\data`.

### Speed on the software renderer

- Lists, the checkout and the bill lines show only the 96 px thumbnails. A worker thread decodes them. A cache keeps the decoded pixels (3,000 thumbnails at most). Only the photo dialog decodes a full photo.
- The checkout reads a thumbnail one time for each product in the session. A photo change clears this cache.

### Where the code is

- Store: `crates/rasidu-store/src/photos.rs`, `schema_v6.sql`, `db.rs` (v6 migration), `lib.rs` (`photo_dir`, `with_photo_dir`).
- App: `crates/rasidu-app/src/photos.rs` (cache, decode, dialogs, command line), `screens/product_photos.rs` (Photos card and dialog), `screens/products.rs` (list column), `checkout.rs` (`load_thumbs`, `photos_changed`), `screens/settings.rs` (import card), `main.rs` (command line). Views: `ui/components/photo.slint` (`ProductThumb`), `ui/screens/products.slint`, `ui/checkout.slint`, `ui/sell/state.slint`, `ui/screens/settings.slint`.
- New dependency: `rfd` 0.18 (native dialogs; on Linux the XDG portal, no GTK). The store now uses `image` too.
- `Cargo.toml`: the dev profile optimises `image`, `zune-jpeg`, `zune-core`, `png` and `fdeflate`, because the tests decode images.
- Debug steps: `photo_edit:I`, `photo_add:PATH`, `photo_open:I`, `photo_import:DIR`.

### Tests

- Count on macOS (`cargo test --workspace`, no xvfb): 467 pass, 0 fail, 6 ignored (1 app test, the 3 docker sync tests, the two seed copy tests).
- `crates/rasidu-store/tests/s4_photos.rs`: add, remove, main, order, sizes of the photo and the thumbnail, PNG to JPEG, the limit of 6, bad and missing files, permission, the import (counts, order, second run, unknown SKU, bad file, missing file, above the limit), the orphan files after a product delete, and a 50k speed test of the main photo lookup.
- `db.rs`: `version_5_database_upgrades_to_product_photos`. `s3_custom_bulk.rs`: the v4 upgrade test now expects version 6.
- Ignored test `seed_copy_migrates_and_imports_the_stocktake_photos`: `RASIDU_SEED_COPY=<copy of rasidu.db> RASIDU_STOCKTAKE_DIR=<folder with items and photos> cargo test -p rasidu-store --test s4_photos -- --ignored --nocapture`. On a copy of the live database (1,095 products, v5): the migration is good, the first run adds 570 photos to 216 products (303 item files, 178 missing files, 0 bad files, 0 unknown SKU) in 1.8 s, and the second run skips 570.
- App: `photos.rs` (argument forms, cache, transparent PNG, main thumbnails, the command line import), `screens/product_photos.rs` (card notes).
- The 50k checkout and products list speed tests still pass.

### Not verified

- The Windows build, the installer, and `rasidu.exe --import-photos` on Windows. The release exe has no console window: the program connects to the console of the parent with `AttachConsole`. If the counts do not show in the command prompt, read `<data dir>\photo-import.log`.
- The native file and folder dialogs on Windows and Linux. On macOS the code compiles, but no person clicked the dialogs (the debug steps add photos by path).
- A photo with an EXIF turn from a real phone (the real data has no EXIF orientation).
- No person used the Photos card or the photo dialog with a mouse, a keyboard or a screen reader. The checks were debug steps and screen captures on macOS.

## Checkout search by code and label settings (2026-12-24)

Branch `feat/custom-fields-bulk-edit`, task 2 (`~/handoff/TASK2.md`). Screen captures: `docs/ui-screens/task2/`.

### What is built

- Exact match first. In the checkout, a text of digits only puts the exact matches at the top: the code field value, then the barcode, then the SKU. Then the normal results come, with no duplicates. An exact match shows a chip in the pick list, for example "Drug code 145".
- Search modes: All (default), Drug code, Name, Salt, Barcode/SKU. A pill at the left of the search box shows the mode. The placeholder tells what the mode searches. Drug code mode starts at 1 character. The other modes start at 2.
- Code field setting: Settings > Billing rules > "Checkout search" > "Code field". Automatic = the active field with the key `custom.drug_code`. None = no Drug code mode, and "#" is normal text. Or one active text or number field. The setting is `OrgSettings::search_code_field` (synced).
- Salt field: the active field with the key `custom.salt_name`, else the field with the label "Salt name".
- Scanner safety: when a code is the code field value of one product and the barcode or SKU of a different product (in the real data 14 products, for example SKU 266 of AMLIP 2.5MG and drug code 266 of Atorvastatin 10mg), a scan with Enter does not add a product. The checkout shows the list with both chips and a message, and the cashier selects. The Locations bin assign and the product lookup of Purchases, Purchase orders, Stock take and Labels take the barcode or SKU product (`ScanResult::scanned`).
- Labels screen: Output "Label printer (TSPL)", "Label printer (ZPL)" or "Normal printer (sheet)". Label size presets 38x25, 50x25, 50x30, 75x50, 100x50, or Custom (20 to 200 mm wide, 10 to 300 mm high). Portrait or landscape. For the sheet: paper A4, A5 or custom, sheet orientation, margins, gap, the "N labels per sheet" text and "Start at label N" (for a part-used sheet). A preview of one label (TSPL and ZPL) or of one sheet.
- TSPL and ZPL landscape: the media size swaps and each element turns 90 degrees. On a small label the layout drops parts so that no part goes off the label or on top of another part: first the second name line, then the bars (the code prints as text when there is space), then "Rs." and the MRP.
- Sheet output: on Windows with a printer name in the label printer setting, the sheets print through the driver with the paper size and the orientation (GDI, `print_pages_on`). In other cases an HTML page opens in the system print dialog. A copy is in `<data dir>/receipts/labels-sheet.html`.
- Bin labels (Locations) print as one list, so the sheet output puts all the bins on the same sheets.

### Where the code is

- API: `crates/rasidu-api/src/lib.rs`: `SearchMode`, `ExactHit`, `ExactKind`, `SearchFields`, `ScanResult::exact`, `ScanResult::scanned`, `ScanResult::is_ambiguous`, `Backend::scan_mode`, `Backend::search_fields`, `OrgSettings::search_code_field`.
- Store: `crates/rasidu-store/src/search_modes.rs` (modes, exact hits, field choice), `checkout.rs` (`scan_mode`).
- App: `crates/rasidu-app/src/checkout/search_mode.rs` (pill state, "#" parse, F3 cycle, placeholders, chips), `checkout/view.rs` (`direct_add`), `checkout.rs`, `screens/settings.rs` (Code field), `screens/labels.rs`, `prefs.rs` (label and sheet settings), `print_wiring.rs` (`print_labels`, `label_sheet_pages`, `print_label_sheets`).
- Devices: `crates/rasidu-devices/src/label.rs` (TSPL, ZPL, landscape, the fit plan), `label_sheet.rs` (sheet grid, layout, HTML), `gdi.rs` (custom paper and orientation).

### Tests

- Count: 456 tests pass in the workspace, 0 fail, 5 are ignored (1 app test, the 3 docker sync tests and the seed copy test). App 224 and a11y 2, core 39, devices 66, store lib 16, s1_flow 6, s1_gaps 15, s1_locations 6, s2_operate 9, s2_operations 8, s3_custom_bulk 18, search_modes 12, sync 35.
- `crates/rasidu-store/tests/search_modes.rs`: the "145" case, the order code/barcode/SKU, the scanner flow, each mode, the setting, SKU 266 against drug code 266, and a 50k speed test with a code field. The ignored test `seed_copy_145_gives_drug_code_145_first` runs on a copy of the real data (`RASIDU_SEED_COPY=<path to a copy>`).
- App: `checkout.rs` (`hash_code_and_exact_code_through_the_back_end`, `scanned_sku_that_is_another_drug_code_shows_the_list`), `checkout/search_mode.rs`, `screens/locations.rs` (bin assign by SKU 266, bin labels on one sheet), `screens/labels.rs`, `prefs.rs`, `print_wiring.rs`.
- Devices: `label.rs` (landscape, portrait output not changed, every element inside the media and no overlap for the smallest sizes), `label_sheet.rs` (labels per sheet, start at, HTML page breaks).

### How to use

1. Checkout: type "#145" for the Drug code mode, or press F3 (or click the pill) to change the mode. After an item goes into the bill, the mode goes back to All.
2. Settings > Billing rules > Code field: choose the field for "#" and the Drug code mode.
3. Labels: add products, choose the output and the size in "Label settings", then Print. For the Canon LBP6030, use "Normal printer (sheet)" and put the printer name in Settings > Printers > Label printer.

### Limits and open items

- The landscape label preview cannot turn the text (the Slint software renderer does not rotate text). It shows a feed-direction marker.
- `app::today()` and `dates::today_local()` use the time zone of the computer, not of the shop.
- The "Ready for the next bill" hint in the empty checkout is cut at 1280x800 (this was so before this task).
- The 50k speed test uses the debug time limit of the other 50k tests. It can fail on a slow machine.

### Not verified

- No real printer was used (not the Canon LBP6030, not a TSC or a Zebra printer). The TSPL and ZPL rotation, the text widths of ZPL font 0 and the custom paper on Windows follow the documentation only.
- The HTML sheet page was not looked at in a browser or on paper.
- The Windows exe is built on Linux from `ca110c5` (`cargo xwin build --release ... --target-dir target-win -j1`, no warnings; `-j2` stopped because the VM had too little memory). The installer is `~/share-rasidu/Rasidu-Setup-x64.exe` (makensis with `-DSRC_EXE`). The exe and the installer did not run (no Windows and no Wine on the VM).
- No person used the pill, F3, the Code field choice or the labels panel with a mouse, a keyboard or a screen reader.

## Custom fields and bulk edit (2026-12-24)

Branch `feat/custom-fields-bulk-edit`. Prototype: `docs/design/custom-fields-bulk-edit.png` and `bulk-edit-table.png`. Screen captures: `docs/ui-screens/cf/`. This is level A of the spec.

### What is built

- Schema v5 (`crates/rasidu-store/src/schema_v5.sql`): `custom_field_def`, `product_custom_value`, `bulk_edit_batch`, `bulk_edit_change`. All four sync through `change_log`. `product_fts` has a 4th column `custom` (rank weights 10, 3, 5, 2), so a name match ranks first.
- Custom fields: Settings > Custom fields (needs `catalog.edit`). Types: text, number (unit, 0 to 3 decimals), date, yes/no. A new field gets its key from the label, and the user can change the key before the save (`custom.<a-z 0-9 _>`). A key that is in use gets `_2`. The key does not change after the save. The type locks when a product has a value.
- The products list shows 3 custom columns at most. The field dialog tells the user when 3 fields before this field show as columns already.
- Product form: a "Custom fields" card. A date that is not a date shows an error, and the save waits.
- Checkout: a value that matched the search shows as a yellow chip ("Colour: Ruby Red"). All the fields with "show in billing" show under the name. A chip folds accents (search "creme" finds "Crème"). No chip shows when a query word is in the name, generic name or SKU.
- Products list: check boxes, Shift+click, "N selected" bar, "Select all N matching" (maximum 1,000), custom field columns and a custom field filter. The search box finds all the values of active custom fields, not only the searchable ones. "Clear the filters" clears the custom field filter too.
- Bulk edit table: full screen, plain-text cells with one live input, keyboard model, Columns menu, yellow changed cells, red error cells with a tip, leave guard. A date cell has a calendar button that opens a date picker. Permission `catalog.bulk_edit` (Owner and Manager). On hand cells also need `stock.adjust`.
- On hand = SUM(lot.qty) in the chosen store. A saved change is an ADJUST movement with note "Bulk edit" (ref_no "BULK"). A positive change goes to the newest lot, a negative change comes off lots in FEFO order. The decimals of On hand follow the Weighed cell of the table.
- History and revert: one transaction. "Revert only the unchanged products" or "Revert all". When all the products changed after the batch, the dialog starts on "Revert all". A revert stops with a Conflict when it would give a SKU to two products, put a price above the MRP, put a value back that the field type does not accept now, or take back more stock than the store has (when negative stock is off). Fields that an import made stay.
- Stock revert: a negative batch movement goes back to the same lot. A positive movement comes off the same lot first, and the rest comes off the other lots in FEFO order (for example after a sale from that lot).
- Product CSV import (`import_products_run`): a header equal to a label or `cf:<slug>` maps to the field. An exact header match comes first, so a "Price tier" custom field is not taken as "Price". An unknown header can become a new field. A new number field gets the decimals of its values. Match by SKU, then barcode. Empty cell keeps the value, "-" clears it. One import = one revertible batch. An import again after a revert makes the products active again (only the products that the revert made inactive). Export and the template have the `cf:` columns.

### Where the code is

- Store: `crates/rasidu-store/src/custom_fields.rs`, `bulk.rs` (save, history, revert, product import), `catalog.rs` (list search and filter), `import_export.rs` (preview and header map), `inventory.rs` (lots).
- Core rules: `crates/rasidu-core/src/custom.rs` (keys, value check), `bulk.rs`.
- UI: `crates/rasidu-app/src/screens/custom_fields.rs`, `bulk_grid.rs` (table model, no Slint), `bulk_edit.rs` (controller), `bulk_history.rs`, `products_bulk.rs`, `checkout.rs` (`chip_texts`). Views: `ui/screens/custom_fields.slint`, `bulk_edit.slint`, `bulk_history.slint`, `products.slint`, `ui/checkout.slint`.

### Tests

- Count: 405 tests pass in the workspace, 4 are ignored. App 203 and a11y 2, core 39, devices 49, store lib 15, s1_flow 6, s1_gaps 15, s1_locations 6, s2_operate 9, s2_operations 8, s3_custom_bulk 18, sync 35.
- `crates/rasidu-store/tests/s3_custom_bulk.rs` (18 tests): import, export, save, history, revert, the 50k search speed test with custom values, and the review fixes (FEFO stock revert after a sale, revert value check, import after a revert, header map, decimals of a new number field, chips with accents, products list search).
- `crates/rasidu-app/src/flows_test.rs`: `custom_fields_import_bulk_edit_and_revert_end_to_end` runs import, bulk edit and revert through the real Api and SQLite.
- Unit tests in `bulk_grid.rs` (keyboard model, picks from an empty input, double click, Tab at the edges, Weighed and On hand, save while the user types, column order, date picker), `bulk_history.rs` (revert texts and mode), `custom_fields.rs` (key input, column limit note), `checkout.rs` (chips).

### How to use

1. Settings > Custom fields > Add field. Type the label, check the key, pick the type.
2. Products: open a product to set its values, or tick products and click Bulk edit.
3. In the table: type or press Enter to edit, Tab or arrows to move, Space for a tick, Ctrl+S to save. Esc (with no open edit) moves the focus to the Products button. Then Tab reaches Columns, Discard and Save. Tab at the last cell also leaves the table.
4. Products > More > Bulk edit history: open a batch, then Revert.
5. Products > Import: a CSV file with `cf:<key>` columns or the field labels as headers.

- Debug steps: `cf_demo`, `cf_add`, `cf_bad:I=TEXT`, `hist_open:I`, `hist_revert:I`, `bulk_key:KEYS`, `bulk_save`, `bulk_back`, `bulk_import:PATH`, `u2:prod-select`, `u2:prod-bulk`, `u2:prod-history`.
- Build memory: one `rasidu-app` compile uses about 7 GB. On a machine with 8 to 10 GB use `-j1`, also for clippy and tests.

### Windows build on Linux

- `CARGO_TARGET_DIR=target-win cargo xwin build --release --target x86_64-pc-windows-msvc -p rasidu-app -j2` passes with no warnings (cargo-xwin 0.25.0, system clang and lld-link). The first build took 17 min 37 s. A build again after a change takes about 10 min.
- Result: `target-win/x86_64-pc-windows-msvc/release/rasidu.exe`, 58,066,432 bytes, PE32+ x86-64 GUI. This build has the review fixes (commit a8a0ed1).
- Not done: `scripts/build-windows.sh` (it needs Homebrew paths), the installer, and a run of the exe (no Wine on the Linux VM).

### Limits and open items

- An import does not change the name or the barcodes of a matched product (the batch has no Name or Barcode column, so a revert could not put them back).
- Export has the 8 standard import columns plus `cf:` columns (no category, brand, tax rate, rack or PLU).
- The old `import_run(kind = "products")` stays for old callers; the UI uses `import_products_run`.
- A revert where all the values are back already still records an empty Revert batch.
- The error tip shows only for the current cell. Chips load for the first 12 results.
- Esc does not close the history drawer (the shared Drawer component has no key handler).
- The two 50k speed tests use a 500 ms debug limit. They can fail on a slow machine.

### Not verified

- No person used the new screens with a mouse or a screen reader. The captures came from debug steps under xvfb.
- The Windows exe did not run (no Wine and no Windows computer).
- The screen reader text of the table (the current cell and each cell) was not checked with NVDA.
- No run on macOS after the review fixes.

### Level B (for later)

- Multi-cell select.
- Fill down.
- Paste from Excel.
- Undo.
- The column menu with +/-% for prices.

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
- The GitHub workflows did not run (also the new release.yml and ci.yml).
- The app window under Wine: see the W2 report for the last result.

## Known open items

- Sync is push only, from one device.
- Thermal print of non-Latin item names gives `?`.
- PRODUCT.md and DESIGN.md are not written.
- Money cells in report CSV files have the rupee sign. Excel can read them as text.
- The GSTR-1 period `fp` uses the month of the "from" date. A range over many months gives one period.
- The Tally Sales voucher debits the customer (or Cash) for all payment modes.
