# Rasidu local: UI conventions

This document is for each person or agent that builds a screen in `crates/rasidu-app`.
Read it fully before the first edit. The Home and Settings screens are the reference implementations.

Usage scene: a busy shop counter, a low-end PC, a 1024 × 768 or larger screen. Precision and fast scan are more important than decoration. The Astryx tokens are the visual base.

## 1. File layout

```
crates/rasidu-app/
  ui/
    main.slint            SHARED. Root file. Screen registration (2 lines for each screen).
    app.slint             App frame: sidebar, top bar, screen area, modal host, toast. Owner: shell.
    theme.slint           Tokens (global Theme). Owner: shell.
    icons.slint           GENERATED from tools/lucide. Do not edit by hand.
    state.slint           Shell, Auth, Form/Picker/Checkout/Pay globals. Owner: shell.
    shell/                sidebar.slint, topbar.slint, overlays.slint (command menu, shortcut help).
    components/           Shared components (section 7). Owner: shell.
    screens/<name>.slint  One file for each screen. It has the view and `global <Name>State`.
    screens/placeholder.slint
    checkout.slint, modals.slint, login.slint, onboarding.slint   Old files. Each has one owner.
  src/
    screens/mod.rs        SHARED. Screen registry (1 line for each screen).
    screens/<name>.rs     One controller for each screen. `pub fn init(ui: &AppWindow)`.
    shell.rs              Navigation catalogue, navigate, badges, appearance, table and chart helpers.
    shell_menu.rs         User menu, store switcher, command menu, record pickers, confirm dialog.
    app.rs                State, back-end calls, toast, forms, permissions.
    dates.rs, money.rs    Text formats.
    forms.rs              Form dialog wiring, open-shift form, sync badge, backup action, khata statement.
    admin.rs              The CSV import wizard and the time zone list.
    dev.rs                Debug-only steps for screenshots.
  tools/                  gen_icons.py and the Lucide SVG sources.
  NOTICE                  Third-party licences.
```

## 2. How to add or replace a screen

A screen id is a snake_case name. Example: `stock_take`. The id is the Rust module name, the id in the navigation catalogue (`NAV` in `src/shell.rs`), and the value of `Shell.page`.

All sidebar entries are in `NAV` already: `sell, bills, shift, products, inventory, locations, stock_take, labels, purchases, purchase_orders, reorder, suppliers, expiry_returns, customers, offers, home, reports, settings`. An entry that has no screen shows the "In progress" placeholder. When you register a screen, the shell uses your screen automatically. You do not edit `NAV`.

Steps:

1. Write `ui/screens/<name>.slint`. Export `<Name>Screen` (inherits `Rectangle`) and `global <Name>State`. Export the structs that the state uses.
2. Write `src/screens/<name>.rs` with `pub fn init(ui: &AppWindow)`.
3. Register. These are the only edits in shared files:

```slint
// ui/main.slint, block "screen imports" (one line; list the state global and its structs in both braces)
import { StockTakeScreen, StockTakeState, CountRow } from "screens/stock_take.slint"; export { StockTakeState, CountRow }
// ui/main.slint, block "screen branches" (one line)
        if Shell.page == "stock_take": StockTakeScreen { }
```
```rust
// src/screens/mod.rs, inside `screens! { ... }` (one line)
    stock_take,
```

Controller pattern:

```rust
pub fn init(ui: &AppWindow) {
    shell::on_show("stock_take", load);          // runs each time the screen opens, and after a shared dialog saves
    let st = ui.global::<StockTakeState>();
    let weak = ui.as_weak();
    st.on_refresh(move || { if let Some(ui) = weak.upgrade() { load(&ui); } });
}
```

Rules for a controller:
- Put the pure logic (parse, totals, model build) in functions with no `AppWindow` argument. Write unit tests for them, and one test against `SqliteBackend::open_in_memory()`.
- Drop a stale result: in the `done` closure, check that the user is still on the screen (`with(|s| s.page == "stock_take")`) and that the request is the newest.
- To open a screen: `shell::navigate(ui, "bills")`. With a parameter (search text or section): `shell::navigate_with(ui, "bills", "MAI/2627/000012")`; the target reads it with `shell::take_param()` in its show function.
- Sidebar count badge: `shell::set_badge(ui, "inventory", "3")`. An empty text removes it.

## 3. Shared files (the shared-file rule)

Three agents work in this crate at the same time. Only these files are shared:

| File | Allowed edit |
|---|---|
| `ui/main.slint` | Add one import line and one `if` line for your screen, in alphabetical order inside the marked blocks. |
| `src/screens/mod.rs` | Add one line with your module name inside `screens! { }`, in alphabetical order. |
| `src/dev.rs` | Add one `match` arm for a new debug step (section 11). |

Rules:
- Append-only: add your lines; do not change, move or format other lines.
- Read the file again immediately before each edit. A different agent can have changed it.
- If the build fails in a file that is not yours, wait one minute and build again. Do not edit it.
- All other files have one owner. `ui/components/`, `ui/theme.slint`, `ui/app.slint`, `ui/shell/`, `ui/state.slint`, `src/shell.rs`, `src/shell_menu.rs`, `src/app.rs`, `src/dates.rs`, `src/money.rs` belong to the shell owner. If you need a change there (a new component property, a new icon, a new `State` field), ask the coordinator. Do not make a private copy of a shared component in your screen: one look for one control.
- State that only your screen uses goes in a `thread_local!` in your controller, not in `app::State`.

## 4. Back-end calls

All `Backend` calls block. Never call the back end on the UI thread.

```rust
let cx = ctx();                                   // Ctx of the session: user, store, register
bg(move |b| b.search_products(&cx, &q, 50, 0),    // worker thread; calls stay in order
   move |ui, r| match r {                         // UI thread
       Ok(list) => { /* fill the state global */ }
       Err(e) => toast_err(ui, &e),               // NotImplemented shows "Not available yet"
   });
bg_slow(move || sync.sync_now(&id), |ui, r| { .. });   // own thread: sync, printer, file dialogs
```

- Never `unwrap` or `expect` a back-end result. `err_text(&e)` gives the text for the user.
- Lists: page the query (50 rows), show `Table.loading`, then the rows or the empty state.
- Money is `Micros` (i64), quantity is `Milli` (i64). No floats in money arithmetic. Use `rasidu_core::money` for the same arithmetic as the back end.

## 5. Toast, dialogs, confirm, pickers

```rust
toast(ui, "Saved.", 3);                           // tone: 0 neutral, 2 error, 3 success
toast_action(ui, "The print failed.", 2, "Retry"); // with one action button
shell_menu::confirm(ui, "Remove the connection", "The data in that database stays.", "Remove", |ui| { .. });
shell_menu::pick_product(ui, "Select a product", |ui, product| { .. });   // also pick_customer, pick_supplier
open_form(ui, "my-form", arg, "Title", "Note", "Save", vec![f_text(..), f_choice(..), f_bool(..)]);
close_modal(ui);
```

- Use a dialog only when the task needs protected focus (payment, a destructive confirm, a short edit of one record). Prefer in-place edit, a `Drawer`, or a section on the page.
- The form dialog (`open_form`) sends the submit to the handlers that screens register. In your `init`: `shell::on_form(|ui, id, arg, values| { if id != "my-form" { return false; } ...; true })`. Use a form id that starts with your screen id. Read the values with `values.get("key")` and `values.flag("key")`. Show a bad value with `form_error(ui, "text")`; after a save call `forms::saved_reload(ui, result)`.
- Escape closes each overlay and gives the focus back to the screen.
- An error text names the problem and the next step. Example: "Enter a percent from 0 to 100. Example: 5%". Never show a silent zero for a value that did not parse.

## 6. Formats and permissions

| Need | Rust | Slint |
|---|---|---|
| "1,23,456.00" | `money::fmt_money(micros)` | set the text from Rust |
| "1.5", "0.25" | `money::fmt_qty(milli)` | |
| "5%", "12.5%" | `money::fmt_bps(bps)` | |
| Parse money, quantity, percent, discount | `parse_money`, `parse_qty`, `parse_bps`, `parse_discount` (all give `Option`) | |
| "27 Nov 2026" | `dates::fmt_date(iso)` | `Fmt.date(iso)` |
| "Fri 27 Nov" | `dates::fmt_day(iso)` | `Fmt.day(iso)` |
| "3:46 pm" | `dates::fmt_time(instant)` | `Fmt.time(instant)` |
| "27 Nov 2026, 3:46 pm" | `dates::fmt_date_time(instant)` | `Fmt.date-time(instant)` |
| "27 Nov, 3:46 pm" (table cells) | `dates::fmt_short(instant)` | |
| Typed date to ISO | `dates::parse_user_date(text, today)` | `Fmt.parse-date(text)` |

Never show a raw ISO date or `2026-11-27T10:16:00Z` in the UI. Numbers are right-aligned in tables.

Permissions: the names are in `rasidu_core::perm`. `Session.permissions` has the same names.
- `can(perm::STOCK_ADJUST)` gives `bool`. Hide or disable the control, and check again in the handler.
- Cost price and profit show only with `perm::COST_VIEW`.
- The sidebar and the command menu hide a screen when the user does not have the permission in `NAV`.

## 7. Component catalogue

Import from `ui/components/`. All components use the tokens, have a visible focus, and set the accessible role and label.

`base.slint`
- `Label`, `Muted`, `Heading`: text styles.
- `Btn { text, icon, kind: "primary" | "secondary" | "ghost" | "danger" | "outline", key-hint, enabled, large, small; clicked() }`
- `IconBtn { icon, label (accessible name and tooltip), enabled, active, size, tip-side; clicked() }`
- `Tag { text, icon, tone: 0 neutral | 1 info | 2 error | 3 success | 4 warning }`
- `Badge { text, tone: 0 | 1 accent | 2 error }`: count pill; hides when the text is empty.
- `KeyChip { text }`, `Tooltip { text, shown }`, `FocusRing { shown }`, `Surface` (plain bordered surface), `StatTile { label, value }`.

`inputs.slint`
- `TextField { text, placeholder, label, icon, password, enabled, large, align-end, has-error; edited(string), accepted(string), blurred(); focus-input(), select-all() }`
- `Select { options, value, label; selected(string) }`: segmented choice for 2 to 5 short options.
- `Check { text, checked; toggled(bool) }`, `Switch { checked, label, enabled; toggled(bool) }`

`card.slint`
- `Card { title, subtitle, icon, footer, padded }` with children as the body. Do not put a card in a card.
- `KeyValueList { items: [KeyValueItem { label, value }], label-width }`

`form.slint`
- `FormSection { title, description }`, `FormRow { label, help, error, control-width }` (the child is the control).
- `DateField { value (ISO), label, enabled; changed(string) }`: typed date ("27/11/2026", "27 nov", "today") and a preset menu.
- `ComboBox { text, placeholder, label, items: [ComboItem { id, title, sub, trailing }], loading; search(string), selected(ComboItem) }`: the owner fills `items` after each `search`. A parent that clips (ListView, Card with `clip`) cuts the list; in that case use `shell_menu::pick_product`.
- `Stepper { steps: [string], current }`: step indicator for a short flow.
- `global Fmt`: date callbacks (section 6).

`nav.slint`
- `Tabs { tabs: [TabItem { id, label, count }], current; selected(string) }`
- `FilterChip { text, count, checked; toggled(bool) }`
- `Pagination { page (from 0), page-count; changed(int) }`
- `MenuList { items: [MenuItem { id, label, icon, key, danger, separator, checked }], heading; picked(string) }`: put it in a `PopupWindow`.
- `SplitButton { text, icon, kind, items; clicked(), picked(string) }`
- `Drawer { open, title, subtitle, panel-width; close() }`: side panel; children are the body. Place it as the last child of the screen root.

`feedback.slint`
- `EmptyState { icon, title, text, action, action-icon; action-clicked() }`: say what the area is for and give the next action.
- `Skeleton`: grey block in the shape of the content that loads.
- `Banner { tone: 1 info | 2 error | 3 success | 4 warning, text, action, dismissible; action-clicked(), dismissed() }`

`charts.slint`
- `BarChart { points: [BarPoint { label, value, text, highlight }], top, label }`
- `Sparkline { commands, vw, vh, colour, label }`; make `commands` with `shell::spark_path(&values, 100.0, 28.0)`.
- `SplitBar { segments: [Segment { label, text, share, colour: 1..6 }], empty-text }`

`data_table.slint`
- `Table { spec, rows: [TableRow { id, cells, tone }], totals, selected, sort-column, sort-ascending, loading, empty-icon, empty-title, empty-text, empty-action, count-text, page, page-count, row-actions: [RowAction { id, label, icon }], label, framed; sort(int), row-selected(int), row-activated(int), row-action(action-id, row-id), page-changed(int), empty-action-clicked(); focus-table() }`
- Make `spec` in Rust: `shell::table_spec(ui, &[Col::text("Product", 180.0, 2.0), Col::num("Stock", 90.0), Col::date("Expiry"), Col::date_time("Time"), Col::text("Status", 80.0, 0.0).sortable()])`. `Col::text(title, min width, stretch)`; `Col::num(title, width)` is right-aligned and has a fixed width: give a width that fits the largest value, so that no number is cut. Maximum 12 columns.
- Sort and page in the back end query. The table sends the callbacks; it does not sort the rows.
- The keyboard focus shows on the selected row. Do not focus a table on page load.

`icons.slint`: `Icon { name, size, colour }`. Names are Lucide names (88 icons; see the list in `ui/icons.slint`). To add one: put the SVG in `tools/lucide/`, run `python3 tools/gen_icons.py tools/lucide ui/icons.slint` (shell owner). Do not use emoji or Unicode symbols as icons.

`overlays.slint` has `Modal` and `Toast`.

## 8. Tokens (`global Theme`)

- Colour: `accent`, `accent-muted`, `on-accent`, `text-accent`, `body`, `surface`, `surface-2` (sidebar), `card`, `popover`, `muted`, `neutral`, `inverted`, `overlay`, `overlay-hover`, `overlay-pressed`, `text-primary`, `text-secondary`, `text-disabled`, `icon-secondary`, `border`, `border-emphasized`, `track`, `success`, `error`, `warning`, `*-muted`, `text-success`, `text-error`, `text-warning`, `text-info`, `chart-1` to `chart-6`, `shadow-color`.
- Never write a colour value in a screen. If a token is missing, ask for it.
- Spacing: `s0-5` 2, `s1` 4, `s1-5` 6, `s2` 8, `s3` 12, `s4` 16, `s5` 20, `s6` 24, `s8` 32 (px).
- Radius: `radius-inner` 4, `radius-element` 8, `radius-container` 12.
- Type: `font-xs` 10, `font-sm` 12, `font-base` 14, `font-lg` 17, `font-xl` 20, `font-2xl` 24 (multiplied by `font-scale`). Weights: `weight-normal`, `-medium`, `-semibold`, `-bold`. One page title in `font-xl`; section titles in `font-lg` or `font-base` semibold.
- Elevation: `shadow-low-*` (save bar), `shadow-med-*` (menus), `shadow-high-*` (dialogs, drawer), with `shadow-color`.
- Motion: `duration-fast` 130 ms (hover, selection), `duration-medium` 200 ms (dialog, drawer), `duration-slow` 300 ms (chart). All are 0 when `reduce-motion` is on. Motion shows a state change only.

## 9. Density and size rules

- `Theme.compact` (user setting) makes rows and controls smaller. Use the density tokens and not fixed numbers: `size-sm`, `size-md`, `size-lg` (control heights), `row-height`, `page-padding`, `gap`, `card-padding`, `topbar-height`.
- Each screen must work at 1024 × 768 in compact density with the sidebar open (content area 824 × 724), and at 1280 × 800 in comfortable density. Check both in light and dark with a snapshot.
- Page skeleton: `VerticalLayout { padding: Theme.page-padding; spacing: Theme.gap; ... }`, a header row (title, one-line description, primary action on the right), then the content.
- Give text that can be long `overflow: elide` or `wrap: word-wrap`, so that it cannot make the page wider than the window.
- No large empty area: use an `EmptyState` with a next action, or give the space to the main list.
- One primary button for each view. Destructive actions use `kind: "danger"` and a confirm.

## 10. Keyboard and accessibility rules

- Global keys: Ctrl+K command menu, F1 or ? shortcut help, F12 checkout, Esc closes the top overlay. Checkout keys: F2 payment, F3 search mode, F4 hold, F5 resume, F6 customer, F7 edit line, F8 bill discount, F9 complete and print. Do not use these keys for other functions.
- Each action must be possible with the keyboard: Tab order follows the reading order; Enter or Space activates; arrow keys move in tables, tabs and menus.
- A screen with a search field puts the focus there on open (`init => { search.focus-input(); }`). A screen without one does not move the focus.
- A custom interactive element needs: `accessible-role`, `accessible-label`, the state (`accessible-checked`, `accessible-item-selected`, `accessible-value`, `accessible-enabled`), `accessible-action-default`, a `FocusScope` with Enter/Space, and a `FocusRing`. Copy the pattern from `Btn`.
- An icon-only control must have a text label (`IconBtn.label`).
- Colour is never the only signal: add an icon or a text to a state.

## 11. Debug snapshot steps

Debug builds only. `RASIDU_DEV_ONBOARD=1` makes a demo shop and signs in as the owner. `RASIDU_DEV_PAGE=<id>` opens a screen. `RASIDU_DEV_STEPS` is a comma-separated list; one step runs each 900 ms.

Steps (an unknown name, for example `wait`, does nothing for one tick): `shift`, `cart`, `pay`, `complete`, `mode:UPI`, `cmd:NAME` (checkout command), `page:ID`, `param:SCREEN=VALUE`, `key:KEY` (for example `key:Down`, `key:Ctrl+k`, `key:Enter*3`), `type:TEXT`, `adduser` (a Cashier: `cashier` / `secret2`), `login:USER=PASSWORD`, `cmdk:TEXT` (command menu), `help`, `dark`, `compact`, `rail`, `size:1024x768`, `logout`, `snap:FILE.bmp`. Custom fields and bulk edit: `cf_demo` (three fields with values), `cf_add`, `cf_bad:I=TEXT`, `hist_open:I`, `hist_revert:I`, `bulk_key:Right+1+Enter`, `bulk_save`, `bulk_back`, `bulk_import:PATH`. Updates: `update_ready:VERSION` (shows the update bar with a fake ready update).

```sh
D=$(mktemp -d); echo '{"theme":"dark","compact":true}' > "$D/ui_prefs.json"
RASIDU_DEV_ONBOARD=1 RASIDU_DEV_PAGE=home RASIDU_DATA_DIR="$D" \
RASIDU_DEV_STEPS="size:1024x768,wait,snap:/tmp/home.bmp" target-ui/debug/rasidu &
sleep 9; kill $!; sips -s format png /tmp/home.bmp --out home.png
```

- `snap` saves only the window content. It does not capture the desktop.
- `ui_prefs.json` keys: `theme` ("light", "dark", "system"), `compact`, `font_scale`, `reduce_motion`, `rail`.
- To add a step: add one `match` arm in `run` in `src/dev.rs` (shared file, append-only). Example: `"st_count" => ui.global::<StockTakeState>().invoke_start(),`.
- Look at each snapshot. Fix clipped text, overlap, numbers that are not aligned, low contrast, and empty areas before you report.

## 12. Checks before you report

```sh
export CARGO_TARGET_DIR=$PWD/target-ui
cargo build -p rasidu-app                      # zero warnings
cargo clippy -p rasidu-app --all-targets -- -D warnings
cargo test -p rasidu-app
PATH="/opt/homebrew/opt/llvm/bin:/opt/homebrew/opt/lld/bin:$PATH" cargo xwin check -p rasidu-app --target x86_64-pc-windows-msvc
```

UI text is plain, short English. Code comments and documents use Simplified Technical English.

## 13. Navigation arguments

`shell::navigate_with(ui, screen, value)` gives one text value to the target screen. The target reads it with `shell::take_param()` in its show function. A target ignores a value that it does not know. A value that is not in this table is a search text.

| Screen | Value | Result |
|---|---|---|
| `bills` | `today` | The bills of today. |
| `bills` | `returns` | The Returns tab. |
| `bills` | `id:<sale id>` | Opens the detail of that bill. |
| `bills` | other text | Search text (bill number, customer name, or phone). |
| `customers` | `dues` | The Ageing tab (customers with a khata balance). |
| `customers` | `id:<customer id>` | Opens the detail page of that customer. |
| `customers` | other text | Search text. |
| `inventory` | `low` | Products at or below the reorder level. |
| `inventory` | `expiring` | Lots near the expiry date. |
| `reports` | a report key, for example `sales_by_day` | Opens that report. |
| `shift` | `close` | Starts the close flow. |
| `shift` | `history` | The list of past shifts. |
| `settings` | a section id, for example `printers`, `sync`, `users` | Opens that section. |

## 14. Accessibility check

`scripts/check-a11y.sh` runs `crates/rasidu-app/tests/a11y.rs`. The test also runs in `cargo test`. It reads each `.slint` file and finds each `FocusScope`, `TextInput`, and `TouchArea` that handles a pointer event. The element, or one parent, must set `accessible-role` and `accessible-label`. A role that has a state needs the state property. A scope that only handles keys sets `accessible-role: none`.
