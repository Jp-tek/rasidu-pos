# Rasidu local: handoff (paused 2026-11-27)

The user paused the work in the middle of UI stage 2. This file tells you how to continue.

## Branches

| Branch | Commit | State |
|---|---|---|
| `master` (or the default branch) | `9ad256f` | Stable. 193 tests pass. Back end complete. UI foundation, new Home and Settings. Other screens use the old generic page. |
| `wip/ui-stage-2` | newest | Paused work. It compiles. 2 UI tests fail. Screens are not complete and nobody examined them. |

## What is complete (on the stable commit)

- Back end: sell, stock, purchases, khata, offers, reports, exports, sync, printing.
- Back end added by the fix plan: locations and pick route, stock take, purchase orders, reorder, expiry returns, bill edit, GSTR-3B CSV.
- UI foundation: 88 icons, more than 30 components, grouped sidebar, top bar with Ctrl+K, Home dashboard, Settings forms.
- Windows chain: cross-build, Wine test runner, NSIS installer. The installer in `dist/` is from the FIRST build and is old.

## What is paused (branch `wip/ui-stage-2`)

Three UI agents worked in parallel. All of them stopped before their final checks and reports.

| Agent | Scope | Screen files that exist | Known state |
|---|---|---|---|
| U1 | Locations, cabinet view, pick panel, checkout depth, customer display | `locations`, `components/cabinet.slint` | It was in the middle of the checkout rewrite. Check `ui/checkout.slint` and `src/checkout.rs` first. |
| U2 | Products, categories, inventory, stock take, labels, purchases grid, purchase orders, reorder, suppliers, expiry returns | `products`, `inventory`, `stock_take`, `purchases`, `purchase_orders`, `reorder`, `product_picker`, `edit_grid` | Not built: categories, labels, suppliers, expiry returns. |
| U3 | Bills with edit, customers, offers, reports, shift, Home and Settings gaps | `bills`, `customers`, `offers`, `reports`, `shift` | Reports and offers were in their test and screenshot steps. Settings and Home gaps: state unknown. |

Failing tests on the branch:
- `screens::reports::tests::chart_uses_the_net_sales`
- `shell::tests::kinds_follow_the_registry`

The build has 2 warnings (an unused import and an unused variable).

## How to continue

1. Check out `wip/ui-stage-2`. Run `cargo test --workspace` and correct the 2 failing tests.
2. For each screen in the table: start the debug build with demo data, take screenshots, and examine them. `docs/UI_CONVENTIONS.md` describes the snapshot steps.
3. Complete the scope that is not built. The full briefs are in `docs/UI_AUDIT_2026-11.md` (Phases 1 to 4).
4. Do stage 3: screen-reader labels, 1024×768 compact layout, tablet sizes, motion, polish, then a second audit.
5. Remove the unreachable code in `src/pages.rs` when all screens use the new pattern.
6. Run `scripts/test-windows.sh` and `scripts/package-windows.sh`. Then merge the branch.

## Documents

- `docs/UI_AUDIT_2026-11.md`: audit and fix plan.
- `docs/UI_CONVENTIONS.md`: how to add a screen, components, helpers.
- `docs/API_LOCATIONS.md`, `docs/API_OPERATIONS.md`: new back-end methods.
- `docs/S2_REQUESTS.md`: back-end requests and their state.
- `docs/BUILD.md`, `docs/WINDOWS_TESTING.md`, `docs/SYNC.md`.

## Verified in the W2 stage (2026-11-28)

The flow tests are in `crates/rasidu-app/src/flows_test.rs`. They use a real SQLite file.

- Exports: GSTR-1 JSON, GSTR-3B CSV, Tally XML and report CSV. The XML passes `xmllint`. Each voucher balances.
- Offers: each kind (percent, amount, buy X get Y, bill percent, bill amount), edit and pause. Price list with the MRP cap, coupon, gift voucher payment, loyalty earn, redeem and return.
- Sync to PostgreSQL 16 in Docker: test, sync now, new sale, second sync, history. The container is removed.
- Printing without a printer: receipt, Z-report, TSPL and ZPL to a file, A4 invoice HTML (no browser).
- Crash restore: a killed process, then a restart. The open bill returned (screenshot of the app window).
- Backup: the backup file opens as a database. The integrity check is clean.
- Windows: `cargo xwin check` has no error. All tests pass under Wine.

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
