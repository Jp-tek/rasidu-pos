# Rasidu local: second UI audit (2026-11-28)

Target: `crates/rasidu-app` (Slint desktop application), branch `wip/ui-stage-2`.
Baseline: `docs/UI_AUDIT_2026-11.md` (score 11/20).

## How the evidence was collected

- Build: debug build of `rasidu-app` with `CARGO_TARGET_DIR=target-ui`.
- Screenshots: 43 PNG files in `docs/audit-screens-2/`. Each file was opened and looked at.
  - All 18 sidebar screens at 1280×800, light.
  - Checkout with a cart, the live search panel, the pick panel, and the payment dialog.
  - The locations designer, Scan assign, and Unmapped tabs; the bill detail drawer; the command menu; the shortcut help.
  - A dark sample (home, checkout, locations, settings, products).
  - A compact 1024×768 sample (checkout, home, locations, settings, products, pick panel in dark, payment dialog).
- Source scan: colour literals, font sizes, fixed widths, `accessible-*` use, date formats, animation use.
- Test: `cargo test -p rasidu-app --test a11y` passes (2 tests).
- Contrast: calculated from the token values in `ui/theme.slint`. Nobody measured pixels.
- The Impeccable web detector does not apply to Slint. It did not run.
- Not done: mouse or touch use, a screen reader, a Windows run, a speed measurement. The build is a debug build.
- Not seen in a screenshot: the purchase grid, the product editor, the customer detail page, stock take with data, the customer display window, the Import tab, and the settings sections other than Shop. The report marks each claim about these as "code only".
- Note: the key steps `key:Down,key:Enter` did not open the product detail on the Products screen. No product drawer was captured.

## Audit Health Score

| # | Dimension | Score | Key finding |
|---|---|---|---|
| 1 | Accessibility | 3 | 141 `accessible-role` and 123 `accessible-label` uses; the a11y test passes; placeholder and "Not mapped" text has 2.2:1 contrast |
| 2 | Performance | 3 | Back end calls run off the UI thread; lists are paged; stock filters run in the query; no speed measurement was made |
| 3 | Theming | 4 | 0 colour literals outside `ui/theme.slint`; dark mode correct on 5 captured screens; density, font scale, and reduce-motion tokens exist |
| 4 | Responsive design | 3 | Compact density and the icon rail work at 1024×768; the pick panel covers the cart there; 119 fixed widths; control height is 24 to 36 px |
| 5 | Implementation integrity | 3 | 17 screen files on a shared component set; a few isolated visual faults |
| **Total** | | **16/20** | **Good (address weak dimensions)** |

First audit: 2, 3, 3, 2, 1 = 11/20. Change: +5.

## Implementation Integrity Verdict

**Pass.** The screens now express a POS product.

- `ui/data_page.slint` no longer exists. Each screen has its own file in `ui/screens/` and its own controller in `src/screens/`.
- The component set grew from 11 components to 52 components in 13 files, and 88 Lucide icons (`ui/components/`, `ui/icons.slint`). The screens use Card, FormSection, Tabs, FilterChip, EmptyState, Drawer, BarChart, SplitBar, and a data table with sort and a count.
- The screens carry product facts. Examples: location badges (`Cab 1 · C2`) in products, inventory, search results, and cart lines; "Customer saves" in the cart; a bar chart and a first-bill checklist on Home; a cabinet grid in the pick panel and the designer.
- Back-office screens look like one family in light and dark.
- Faults that remain are isolated (see N5, N8, N9, N10).

## Executive Summary

- Audit Health Score: **16/20** (Good).
- New findings: **P0: 0, P1: 1, P2: 5, P3: 5** (11 in total).
- First-audit findings: **16 fixed, 4 partial, 0 open** (of 20).
- First-audit missing features: **14 fixed, 1 partial, 1 open** (of 16).
- Top issues:
  1. Placeholder text and the "Not mapped" label have a contrast of 2.2:1 in light mode (N1).
  2. At 1024×768 the pick panel covers the quantity, price, and total columns of the cart (N2).
  3. A table row gives a screen reader only its first cell (N3).
  4. No test has used a screen reader, a touch screen, or a Windows build (see "How the evidence was collected").
- Next steps: fix N1 first. Then fix N2 and N3. Then run the app with a screen reader and a touch screen.

## Comparison with the first audit

### Findings 1 to 20

| # | First-audit finding | Status | Evidence |
|---|---|---|---|
| 1 | One generic page for all back-office screens | **Fixed** | `ui/data_page.slint` is gone. 17 files in `ui/screens/`. Screens differ: `audit-screens-2/home.png`, `locations-designer.png`, `settings.png`, `reports.png`. |
| 2 | No locations, mapping, or pick panel | **Fixed** | Designer, Scan assign, Import, Unmapped tabs (`locations-designer.png`, `locations-scan.png`, `locations-unmapped.png`). Pick panel with route and tick list (`sell-pick.png`). |
| 3 | No icons | **Fixed** | 88 Lucide icons in `ui/icons.slint`. Icons on the sidebar, buttons, tags, empty states (all screenshots). |
| 4 | Checkout wastes the screen | **Partial** | Fixed: search panel with stock, MRP, price, and location badge (`sell-search.png`); MRP and "Save" on cart lines; "Customer saves" total; Pick button (`sell-cart.png`). Still open: the cart area below the lines is empty. The empty cart shows one hint and a blank area (`sell-empty.png`). Quick items and the customer khata fact exist in `checkout.slint` (lines 419, 514). They did not show in any screenshot. |
| 5 | Settings is a read-only table | **Fixed** | Section list, search field, rows with label, help text, and control (`settings.png`). Only the Shop section was captured. |
| 6 | Home has no chart or next action | **Fixed** | Bar chart, payment split, "Start here" checklist, "Needs attention" list (`home.png`, `home-data.png`). |
| 7 | No screen-reader support | **Fixed (static)** | 141 `accessible-role`, 123 `accessible-label`. The a11y test passes. No screen reader was run. See N3 and N1. |
| 8 | Purchase entry is a two-step dialog | **Fixed (code only)** | `EditGrid` in `ui/screens/purchases.slint` (lines 335, 502). The grid was not captured. |
| 9 | No product picker | **Fixed (code only)** | `ui/components/product_picker.slint`, `shell_menu::pick_product`. A product search combo box shows in the bin inspector (`locations-designer.png`). |
| 10 | Raw ISO dates | **Fixed** | "28 Nov 2026", "Sat 28 Nov", "28 Nov, 12:55 pm", "Exp. 28 Nov 2027" in the screenshots. `Fmt.date` and `dates.rs` do the format. The ISO strings that remain in Rust are parse and storage code. |
| 11 | Truncated cells | **Partial** | Number columns have a fixed width and show in full. Text is still cut in two places: "Cab 1 · 4 × 5 · 20 ..." in the unit list (`locations-designer.png`) and "Antiseptic Liquid 1..." with the pick panel docked (`sell-pick.png`). The expiry lot table was not captured. |
| 12 | Tables have no sort, filter chips, count, pagination | **Fixed** | Sort arrow on "Time", filter chips with counts, "1 to 30 of 30 products", `Pagination` component (`products.png`, `bills-data.png`). |
| 13 | Empty states are blank | **Fixed** | `EmptyState` with icon, text, and action on all empty screens (for example `stock_take.png`, `customers.png`). See N5 for one fault. |
| 14 | Table focus ring on page load | **Fixed** | No table shows a ring on load. Search fields show a focus ring on load. The conventions require this. |
| 15 | Fixed sizes; no compact or touch density | **Partial** | Fixed: compact token (row height 38 to 30 px in `theme.slint`); the sidebar becomes an icon rail at 1024 px; screens fit at 1024×768 (all `*-compact.png`). Open: minimum window is still 1024×640 (`main.slint:39`); 119 fixed-width declarations; no touch size. See N2 and N6. |
| 16 | Weak top bar | **Fixed** | Store switcher, global search with Ctrl K, shift chip, sync chip, shortcut button, user menu (`home.png`). The user menu code has theme choice and "Sign out" (`shell_menu.rs:49-70`). The menu was not opened. |
| 17 | Weak hierarchy in the detail panel | **Partial** | The bill drawer has a title, status tags, a button row with a split button, and headed sections (`bills-detail.png`). The bin inspector is clear (`locations-designer.png`). The product detail was not captured. |
| 18 | Five hard-coded colours | **Fixed** | 0 colour literals outside `ui/theme.slint` and `ui/icons.slint` (grep for `#hex`, `rgb(`, `Colors.`). |
| 19 | No motion | **Fixed** | 44 `animate` uses. `duration-fast`, `-medium`, `-slow` tokens. They go to 0 when `reduce-motion` is on. Motion was not seen in a still image. |
| 20 | Low-stock tab filters 2,000 rows in the UI | **Fixed** | `inventory.rs:201` sends `ProductFilter { stock_state }` to the back end query. |

Totals: **16 fixed, 4 partial (4, 11, 15, 17), 0 open.**

### Missing features table

| Area | Status | Evidence |
|---|---|---|
| Store locations: cabinet designer, bins, walking order | **Fixed** | `locations-designer.png`: walking order list with move buttons, rows and columns, bin grid, bin inspector. |
| Product to bin mapping, scan-assign, unmapped, import | **Fixed** | Scan assign has a 3-step flow (`locations-scan.png`). Unmapped list has 6 products (`locations-unmapped.png`). The Import tab exists; it was not captured. |
| Pick panel in checkout (Alt+P) with route | **Fixed** | `sell-pick.png`, `pick-compact-dark.png`: cabinet grid, numbered stops, tick boxes, "No location" row, Print button. |
| Location badges in search and cart lines | **Fixed** | `sell-search.png`, `sell-cart.png`. Gap: see N4. |
| Bin labels | **Fixed** | "Print bin labels" button and label code `LOC:Cab 1:A1` (`locations-designer.png`). Printing did not run. |
| Stock take | **Fixed (screen seen empty)** | `stock_take.png`: list with status chips and "New stock take". The count flow did not run. |
| Purchase orders, reorder suggestions | **Fixed (screens seen empty)** | `purchase_orders.png`, `reorder.png`. |
| Expiry returns page | **Fixed (screen seen empty)** | `expiry_returns.png`: Lots to return and Credits tabs, expiry window switch. |
| Labels page with preview | **Fixed** | `labels.png`: TSPL and ZPL switch, preview area, printer settings link. The preview was empty because no product was added. |
| Categories and brands page | **Fixed** | "Categories and brands" tab on Products (`products.png`). |
| Bill edit in place with revisions | **Fixed (button seen)** | `bills-detail.png`: Edit, Return, Exchange buttons, "Edited" filter chip, History section. The edit flow did not run. |
| Checkout templates and feature toggles | **Still open** | No "template" in `src/checkout.rs` or `ui/screens/settings.slint`. The "Billing rules" settings section was not opened. |
| Customer display (second window) | **Fixed (code and button)** | Monitor button in checkout (`sell-cart.png`); `ui/sell/customer_display.slint` (251 lines). The window was not captured. |
| Khata ageing tab, customer detail with loyalty | **Partial** | Ageing tab exists (`customers.png`). The detail page is in `customers.slint` (527 lines). It was not captured. |
| Command menu (Ctrl+K), shortcut help | **Fixed** | `cmdk.png` (screens and actions), `help.png` (two columns of keys). |
| Dashboard chart, first-bill checklist | **Fixed** | `home.png`, `home-data.png`. |

Totals: **14 fixed, 1 partial, 1 open.**

## New findings

### P1 Major

**N1. Placeholder and "Not mapped" text fail contrast**
- Location: `ui/theme.slint` (`text-disabled`), used by `ui/components/inputs.slint:54` (all placeholders), `products.slint:278`, `inventory.slint:285` ("Not mapped"), `card.slint:82`, `page.slint:130`. 10 uses in total.
- Category: Accessibility.
- Impact: `text-disabled` in light is `#A4B0BC` on white. The ratio is 2.21:1. In dark it is `#6F747C` on `#1F1F22`, 3.5:1. A cashier with weak sight cannot read the search hints and the "Not mapped" label. "Not mapped" carries information. It is not decoration.
- Standard: WCAG 1.4.3 (4.5:1).
- Recommendation: add a `text-placeholder` token with at least 4.5:1 in both themes. Use it for placeholders and information text. Keep `text-disabled` for disabled controls only.
- Suggested command: `/impeccable colorize`.

### P2 Minor

**N2. The pick panel covers the cart at 1024×768**
- Location: `ui/checkout.slint:88-93, 599-603`. The panel docks only when the checkout area is 1040 px or wider. At 1024 px the sidebar is a rail and the area is about 960 px, so the panel opens as an overlay.
- Category: Responsive.
- Impact: in `pick-compact-dark.png` the panel hides the Qty, Price, and Total of the cart. The "Bill discount" button is cut to "Bill c". The scan box is cut. The cashier must close the panel to read the bill.
- Recommendation: dock the panel at 960 px and shrink the cart columns, or replace the cart table by a short list while the panel is open.
- Suggested command: `/impeccable adapt`.

**N3. A table row has only its first cell as accessible label**
- Location: `ui/components/data_table.slint:139-142` (`accessible-label: r.cells[0]`).
- Category: Accessibility.
- Impact: a screen reader says "MAI/2627/000001" and nothing about time, customer, status, or total. The static a11y test does not find this, because the label exists.
- Standard: WCAG 1.3.1, 4.1.2.
- Recommendation: build the label from all cells and the column titles, for example "Bill MAI/2627/000001, Time 28 Nov 12:55 pm, Total 325.00". Then run the app with VoiceOver or Narrator.
- Suggested command: `/impeccable harden`.

**N4. Unmapped products show no marker in checkout search**
- Location: `src/checkout.rs` (search rows) and `ui/checkout.slint`.
- Category: Implementation integrity.
- Impact: in `sell-search.png`, "Bandage Roll" and "Dish Wash Bar" have an empty location area. Products and Inventory show "Not mapped". The pick panel shows "No location". The same fact has three looks. A cashier cannot tell "no bin" from "not loaded".
- Recommendation: show one "No bin" text in the search row and the cart line, with the same wording in all places.
- Suggested command: `/impeccable clarify`.

**N5. Labels screen shows an unexplained grey block**
- Location: `ui/screens/labels.slint`, right panel below "Preview of one label".
- Category: Implementation integrity.
- Impact: in `labels.png` a large grey rectangle has no title and no text. The first table row is an empty edit row with blank fields. The page does not say what to do first, except in a small footer line.
- Recommendation: remove the block or give it a title and content. Use an `EmptyState` in the list when it has no line.
- Suggested command: `/impeccable polish`.

**N6. Touch targets and tablet use are not handled**
- Location: `ui/theme.slint:75-79`. `size-scale` is `max(1.0, font-scale)`; no touch setting exists. Controls are 24 px (compact) to 36 px high. Tags and check marks are 18 to 20 px.
- Category: Responsive.
- Impact: the WCAG minimum of 24 px is met only at the exact limit in compact mode. The 44 px recommendation is not met. The first audit asked for a touch size. The counter use case may include a touch screen. No touch test was made.
- Standard: WCAG 2.5.8.
- Recommendation: add a `touch` density token (44 px controls, 48 px rows) and test the pick panel and the payment dialog with touch.
- Suggested command: `/impeccable adapt`.

### P3 Polish

**N7. Payment dialog leaves empty space on the Cash tab**
- Location: `ui/modals.slint`, `pay.png`, `pay-compact.png`.
- Impact: the left half is empty below one hint line. The right side shows a large grey box with "Select UPI to show the QR code" while the Cash tab is active.
- Recommendation: show the QR box only on the UPI tab. Use the free space for the change due and the quick cash amounts.
- Suggested command: `/impeccable distill`.

**N8. Text cut in the unit list and the docked cart**
- Location: `ui/screens/locations.slint` (unit row, fixed 132 px head), `ui/checkout.slint`.
- Impact: "Cab 1 · 4 × 5 · 20 ..." hides the product count. Item names are cut when the pick panel docks. The 119 fixed-width declarations in 40 files are the cause of this class of fault.
- Recommendation: wrap the unit detail to two lines. Check each fixed width against the longest real value.
- Suggested command: `/impeccable layout`.

**N9. Reorder empty state uses a "plus" icon for a navigation action**
- Location: `ui/screens/reorder.slint`, `reorder.png`. The button "Open the products" shows "+".
- Impact: "+" means "create" elsewhere (Add unit, New order). The user can expect a new record.
- Recommendation: use the `arrow-right` icon.
- Suggested command: `/impeccable polish`.

**N10. First-day Bills list says "No bill matches these filters"**
- Location: `ui/screens/bills.slint`, `bills.png`.
- Impact: on a shop with no bill, the message blames the filters and offers "Clear the filters". Purchases and Reports have the same pattern with a date range.
- Recommendation: if the shop has no bill at all, say "No bill yet" and offer "New bill".
- Suggested command: `/impeccable clarify`.

**N11. Customer display uses font sizes outside the tokens**
- Location: `ui/sell/customer_display.slint` (17 literals from 17 px to 68 px).
- Impact: the second window ignores the font-scale setting. The large sizes are on purpose for a customer-facing screen, but they are not tokens.
- Recommendation: add `display-*` tokens in `theme.slint`.
- Suggested command: `/impeccable typeset`.

## Patterns and systemic issues

- One token (`text-disabled`) serves two jobs: a disabled control and a quiet label. This causes N1 and the "Not mapped" look.
- The same fact has several looks when each screen writes its own empty text (N4, N10).
- Fixed widths remain the main method for columns and dialogs (119 sites). They cause N8 and part of N2.
- The static a11y test checks that a label exists, not that it is useful (N3). Add a runtime check with a real screen reader.

## Positive findings

- 0 colour literals outside the theme file. All 5 hard-coded colours of the first audit are gone.
- Dark mode is correct on all 5 captured dark screens (`home-dark.png`, `sell-cart-dark.png`, `locations-dark.png`, `settings-dark.png`, `products-dark.png`).
- Body text contrast: `text-secondary` is 6.97:1 (light, on body) and 7.96:1 (dark, on card). White on the accent colour is 5.39:1. White on the success colour is 4.71:1.
- The a11y test is part of `cargo test` and reads each `.slint` file. A control without a name or role fails the test.
- The checkout is a keyboard-first design with visible key chips, a live search panel, MRP and savings on lines, and a pick panel with a route.
- The icon rail appears at 1024 px without a setting. Compact density reduces the row height. All 7 compact screens fit without horizontal scroll.
- Dates, money, and quantities use one format function each. Numbers are right-aligned.
- Empty states say what the area is for and give a next action on every screen.
- Lists are paged, back-end calls run off the UI thread, and stock filters run in the query.
- Motion goes through three duration tokens and stops with `reduce-motion`.

## Prioritized fix list

1. **[P1] `/impeccable colorize`**: add a `text-placeholder` token of 4.5:1 or more; use it for placeholders and "Not mapped" (N1).
2. **[P2] `/impeccable adapt`**: dock the pick panel at 1024 px (N2). Add a touch density token (N6).
3. **[P2] `/impeccable harden`**: build full row labels in `data_table.slint` (N3). Then test with VoiceOver or Narrator, and test with a touch screen.
4. **[P2] `/impeccable clarify`**: one "No bin" text everywhere (N4); first-day empty messages (N10).
5. **[P2] `/impeccable polish`**: remove the grey block on Labels (N5); reorder icon (N9).
6. **[P3] `/impeccable layout`**: wrap or widen cut text (N8). **`/impeccable distill`**: payment dialog (N7). **`/impeccable typeset`**: display tokens (N11).
7. Open items from the first audit: checkout templates and feature toggles (not started), the customer detail page and the product detail panel (capture and review), and the empty area of the cart (finding 4).
8. **`/impeccable polish`** as the last step. Then run this audit again.
