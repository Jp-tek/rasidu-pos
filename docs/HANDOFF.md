# Rasidu local: handoff (2026-11-28)

## State

- Branch `main` at the merge of UI stage 2 and stage 3. The `wip/ui-stage-2` branch is merged.
- 293 tests pass on macOS and as Windows binaries under Wine. The lint check is clean.
- Second UI audit: 16 of 20 (first audit: 11 of 20). Report: `docs/UI_AUDIT_2026-11-second.md`.
- Windows installer: `dist/Rasidu-Setup-x64.exe` (13 MB). Mac release program: `target/release/rasidu`.
- Data folder on macOS: `~/Library/Application Support/in.Rasidu.Rasidu/`.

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
