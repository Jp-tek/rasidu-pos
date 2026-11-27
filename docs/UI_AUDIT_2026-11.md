# Rasidu local: UI and UX audit, and fix plan (2026-11-27)

Target: `crates/rasidu-app` (Slint desktop application).

## How the evidence was collected

- 15 screenshots of the debug build with demo data, light and dark (`RASIDU_DEV_STEPS` snapshots).
- A source scan of `ui/*.slint` (1,900 lines) and `src/*.rs` (9,300 lines).
- A comparison with the original Rasidu screen inventory, the cabinet design, and the wireframes in `~/Source/rasidu-rebuild-spec/reference`.
- The Impeccable web detector does not apply to Slint. It did not run.
- Nobody operated the screens with a mouse. Flow findings come from the code and the screenshots.

## Audit Health Score

| # | Dimension | Score | Key finding |
|---|---|---|---|
| 1 | Accessibility | 2 | No `accessible-role` or `accessible-label` in the full UI; the keyboard flow is good |
| 2 | Performance | 3 | Software renderer, paged lists; the low-stock filter runs in the UI on 2,000 rows |
| 3 | Theming | 3 | Astryx tokens in light and dark; 5 hard-coded colours; no density or font-scale token |
| 4 | Responsive design | 2 | Minimum window 1024×640; fixed 420 px detail panel; no touch or tablet layout |
| 5 | Implementation integrity | 1 | One generic table page draws almost all screens; no icons; settings is a key/value table |
| **Total** | | **11/20** | **Acceptable (significant work necessary)** |

## Implementation Integrity Verdict

**Fail.** The token layer is coherent, but the screens do not express a POS product.

- `ui/data_page.slint` (116 lines) draws Products, Inventory, Purchases, Bills, Customers, Suppliers, Offers, Reports, Shift, Settings, and Home. Each screen is a title, tabs, a search field, and a table.
- The application has no icon. Navigation, actions, states, and payment modes are text only.
- Home shows the 7-day sales as table rows, not as a chart.
- Settings shows a "Setting / Value" table with one Edit button, not forms.
- The screens could belong to any database tool. Only the checkout shows product-specific design.

## Executive Summary

- Audit Health Score: **11/20** (Acceptable).
- Issues: **P0: 0, P1: 9, P2: 8, P3: 3**.
- Top issues:
  1. The generic page makes all back-office screens look the same and too simple.
  2. Product location (cabinets and bins), the pick panel, and location badges do not exist in the UI or the back end.
  3. Eight more feature areas of the original product are absent (list below).
  4. The checkout has a large empty area and no location, MRP, savings, or stock information.
  5. No screen-reader support.

## Missing features (compared with the original Rasidu)

| Area | Original | Rasidu local | Back end exists |
|---|---|---|---|
| Store locations: cabinet designer, bins, walking order | Yes | No (one free-text `rack` field, empty in the demo data) | No |
| Product to bin mapping, scan-assign mode, unmapped list, import | Yes | No | No |
| Pick panel in checkout (Alt+P) with walking route | Yes | No | No |
| Location badges in search results and cart lines | Yes | No | No |
| Bin labels | Yes | No | No |
| Stock take (count sessions, variances) | Yes | No | No |
| Purchase orders, reorder suggestions | Yes | No | No |
| Expiry returns page | Yes | Partial (supplier return, one product) | Partial |
| Labels page with preview | Yes | One button, no preview, no printer setting | Yes |
| Categories and brands page | Yes | No | Yes |
| Bill edit in place with revisions | Yes | No | No |
| Checkout templates and feature toggles | Yes | No | Not applicable |
| Customer display (second window) | Yes | No | Not applicable |
| Khata ageing tab, customer detail page with loyalty | Yes | Ledger only | Yes |
| Command menu (Ctrl+K), shortcut help | Yes | No | Not applicable |
| Dashboard chart, first-bill checklist | Yes | No | Yes |

## Detailed Findings by Severity

### P1 Major

1. **Generic page for all back-office screens.** `ui/data_page.slint`, `src/pages.rs` (2,935 lines). Impact: no hierarchy, no screen-specific layout; the user said "too simple". Recommendation: build real screen layouts on a larger component set. Command: `/impeccable shape`, then `/impeccable layout`.
2. **No store locations, mapping, or pick panel.** No tables, no API, no screens. Impact: a pharmacy cannot find stock in cabinets; the cashier walks without a route. Recommendation: port section 6 to 9 of `BILL_EDIT_AND_CABINETS.md`. Command: `/impeccable shape`.
3. **No icons.** All of `ui/`. Impact: slow scan of the sidebar and actions; states depend on text only. Recommendation: one icon set (for example Lucide SVG paths as Slint `Path` or `Image`), 16 and 20 px. Command: `/impeccable polish`.
4. **Checkout wastes the screen.** `ui/checkout.slint`. Impact: no search result panel with stock and location, no MRP or savings, no quick items, no customer khata or loyalty summary, no held-bill count. Command: `/impeccable layout`.
5. **Settings is a read-only table plus Edit.** Impact: the user cannot scan or change one setting in place; no sections, switches, or help text. Command: `/impeccable layout`.
6. **Home has no chart and no next action.** Impact: zero values and seven table rows on the first day; no "open shift" or "first bill" prompt. Command: `/impeccable onboard`.
7. **No screen-reader support.** 0 uses of `accessible-role`, `accessible-label`, `accessible-value`. Standard: WCAG 4.1.2. Command: `/impeccable harden`.
8. **Purchase entry is a two-step dialog, not a grid.** `src/purchases.rs`. Impact: a 30-line supplier bill needs 60 dialogs. Command: `/impeccable shape`.
9. **No product picker.** Product fields accept text and fail on several matches. Impact: errors in transfers, returns, and reports. Command: `/impeccable harden`.

### P2 Minor

10. **Raw ISO dates** ("2026-11-27", "Sales on 2026-11-21"). Use "27 Nov 2026" and weekday names. `/impeccable clarify`.
11. **Truncated cells** (expiry shows "2027-11-…" in the lot table). `/impeccable layout`.
12. **Tables have no sort, filter chips, row count, or pagination control.** `ui/components/table.slint`. `/impeccable layout`.
13. **Empty states are blank white areas** (shift table, empty rack and HSN fields). `/impeccable onboard`.
14. **The table has the focus ring on page load** (Home, Shift). It reads as an error state. `/impeccable polish`.
15. **Fixed sizes.** 420 px detail panel, 1024 px minimum width; no compact density for 1024×768 low-end screens and no touch size for tablets. `/impeccable adapt`.
16. **Top bar is weak.** Store name only; no global search, no user menu, no shift action; "Dark mode" and "Sign out" sit in the sidebar. `/impeccable layout`.
17. **Weak hierarchy in the detail panel.** Three full-width stacked buttons; labels and values have the same weight. `/impeccable typeset`.

### P3 Polish

18. Five hard-coded colours in `overlays.slint` and `base.slint`. `/impeccable polish`.
19. No motion: dialogs, toasts, and row selection change with no transition. `/impeccable animate`.
20. The low-stock tab filters 2,000 rows in the UI. Move the filter to SQL. `/impeccable optimize`.

## Patterns and Systemic Issues

- One page template replaces screen design. This is the cause of findings 1, 5, 6, 12, 13, and 17.
- The component set is too small (11 components). Missing: icon, chart, card with header, form section, switch, date field, combo box with search, pagination, filter chip, badge, empty state, split button, tooltip, tabs with counts.
- Features that need new tables were skipped in the first build, because the first API contract did not contain them.

## Positive Findings

- The Astryx token layer is clean, and dark mode is correct on all captured screens.
- The checkout is keyboard-first with visible key chips, and the payment dialog is clear.
- Numbers are right-aligned with Indian digit grouping.
- Focus rings are visible. Contrast of body text is good in both themes.
- Lists are paged, and search answers in milliseconds.

## Fix Plan

### Phase 0: Foundation (design system) — 1 session

1. `/impeccable init`: write PRODUCT.md (users, usage scene, tone). Then `/impeccable document` for DESIGN.md.
2. Icon set and `Icon` component. Add icons to the sidebar, buttons, tags, payment modes, and empty states.
3. New components: Card, FormSection, Switch, DateField, ComboBox (search), Pagination, FilterChip, Badge, EmptyState, Tooltip, Tabs with counts, BarChart and Sparkline (drawn with Slint `Path`).
4. Density token (comfortable, compact) and a font-scale token.
5. Top bar: global search and command menu (Ctrl+K), user menu (theme, switch user, sign out), shift chip with action.
6. Sidebar: groups (Sell, Stock, Buy, People, Insights, Admin), collapse to an icon rail, count badges.

### Phase 1: Locations and pick (the missing feature the user named) — 1 to 2 sessions

Back end (`rasidu-api`, `rasidu-core`, `rasidu-store`):
1. Tables `location_unit`, `location_bin`, `product_location` (store scope, primary flag), migration version 3.
2. Pure functions in `rasidu-core`: `plan_pick_route` (row-major, serpentine, column-major), bin grid validation, bin code derivation.
3. API: units and bins CRUD, reorder walking order, assign and remove a product, unmapped products, create units from the old `rack` text, CSV import. `Product` and `PricedLine` get a `locations` field.

UI:
4. Store locations page: Designer (unit list with walking order, cabinet grid, bin inspector), Scan assign, Import, Unmapped.
5. `CabinetView` component (front-on drawer grid, compact and regular sizes, numbered stops, locked cabinets).
6. Location badge in search results, cart lines, products, and inventory.
7. Pick panel in checkout (Alt+P): route by cabinet, tick list, print pick list.
8. Location section on the product detail, and bin labels.

### Phase 2: Checkout depth — 1 session

1. Three-zone layout: search results with stock, MRP, location, and expiry; cart; pay pane.
2. Cart lines show MRP, savings, offer tags, and the location badge. Inline quantity and discount edit.
3. Customer card with khata balance, credit limit, and loyalty points.
4. Quick items grid (frequent products), held-bill count, last-bill reprint.
5. Customer display in a second window.
6. Checkout templates as a later step (the engine first, one template).

### Phase 3: Real back-office screens (replace the generic page) — 2 sessions

1. Dashboard: bar chart for 7 days, payment split, low-stock and expiry cards that open the filtered list, first-bill checklist.
2. Products: filters (category, brand, low stock, inactive), full-page editor with sections, product picker dialog for all product fields.
3. Categories and brands page.
4. Inventory: views (in stock, low, out, expiring, expired), lot drawer, SQL-side filters.
5. Purchases: editable line grid with scan, totals bar, mismatch banner.
6. Customers: detail page with tabs (khata, loyalty, bills), ageing tab.
7. Settings: sectioned forms with switches, help text, and search.
8. Reports: grouped menu with icons, date presets (today, week, month, financial year), chart for sales reports.
9. Tables: sort, column widths without truncation, row count, pagination, empty states.

### Phase 4: Missing operations — 2 sessions

1. Stock take (sessions, count entry, variances, post adjustments).
2. Purchase orders and reorder suggestions.
3. Expiry returns page.
4. Labels page with preview and printer settings.
5. Bill edit in place with revisions.

### Phase 5: Quality — 1 session

1. `/impeccable harden`: accessibility roles and labels on all components, inline validation, error recovery.
2. `/impeccable adapt`: compact density for 1024×768, touch sizes for tablets.
3. `/impeccable clarify`: date formats, labels, empty-state text.
4. `/impeccable animate`: short transitions for dialogs, toasts, and selection.
5. `/impeccable polish`, then `/impeccable audit` again.

## Recommended Actions

1. **[P1] `/impeccable shape`**: locations, mapping, and pick panel (Phase 1), and the purchase grid.
2. **[P1] `/impeccable layout`**: checkout zones, settings forms, top bar, tables (Phases 0, 2, 3).
3. **[P1] `/impeccable onboard`**: dashboard, empty states, first-bill checklist.
4. **[P1] `/impeccable harden`**: screen-reader roles, product picker, validation.
5. **[P2] `/impeccable adapt`**: density and touch.
6. **[P2] `/impeccable clarify`** and **`/impeccable typeset`**: dates, labels, detail-panel hierarchy.
7. **[P3] `/impeccable animate`**, **`/impeccable optimize`**.
8. **`/impeccable polish`** as the last step.
