# Store locations API (task B1)

This document lists the store location items in `crates/rasidu-api/src/lib.rs` for the UI agents.
All methods are on the `Backend` trait. All calls use the store of the `Ctx`.

## Rules

- **Reads:** all active users.
- **Writes:** the permission `location.manage` (`rasidu_core::perm::LOCATION_MANAGE`). Owner and manager have it. `Session.permissions` holds the name.
- **Errors:** `Validation` = bad input or bad grid. `Conflict` = a code is in use, or a bin holds products. `NotFound` = unknown id. `PermissionDenied` = no permission.
- **Limits:** 60 units and 2,000 bins for each store. A unit has 1 to 26 rows and 1 to 30 columns.
- **Rows and columns** in `LocationBin` are 0-based. The default bin code is the row letter plus the 1-based column number: row 1, column 2 = "B3".
- **Audit:** each write adds a row to the audit log (`location_unit`, `location_bin`, `product_location`).
- `Product` and `PricedLine` have no location field. Use `product_locations` with the ids of the page or the cart.

## DTOs

| DTO | Meaning |
|---|---|
| `LocationUnit` | A cabinet, shelf, fridge, or drawer block: name, short code, kind, rows, columns, walk order, pick pattern, lock, notes, and `bins`. |
| `LocationBin` | One cell or one merged block: code, label, row, col, spans, `is_custom_code`, `is_disabled`, `scan_code`, `product_count`. |
| `LocationRef` | Where a product is: unit id, unit short code, unit name, bin id, bin code, `is_primary`, `is_locked`. Badge text = `unit_short_code` + " · " + `bin_code`. |
| `BinDetail` | One bin with its unit name, unit short code, lock, and its products. |
| `PickRoute` | `units` (only units with a stop, in walking order, with all bins) and `stops`. |
| `PickStop` | `stop_number` (1-based), `location` (`None` = last stop, no location), `lines`. |
| `PickStopLine` | Cart line key, product id and name, quantity, unit, `overflow` (other bins), `fallback_text` (old rack text). |
| `RackTextResult` | Result of `create_units_from_rack_text`: units, assigned count, skipped count, samples, `is_applied`. |
| `RackUnitPlan` | One unit in that result: name, short code, rows, lock, `is_new`, product count. |
| `ProductFilter` | `category_id`, `brand_id`, `stock_state`, `include_inactive`. |
| `StockState` | `All`, `InStock`, `Low`, `Out`, `Expiring`, `Expired`. |

Values: `kind` = `CABINET`, `SHELF`, `FRIDGE`, `DRAWERS`, `COUNTER`, `OTHER`. `pick_pattern` = `ROW_MAJOR`, `SERPENTINE`, `COLUMN_MAJOR`.

## Units

| Method | Use |
|---|---|
| `location_units(ctx) -> Vec<LocationUnit>` | All units in walking order, with bins and the product count of each bin. |
| `save_location_unit(ctx, unit) -> LocationUnit` | Empty `id` = create with a full grid of 1×1 bins. Empty `short_code` = made from the name ("Cabinet 3" gives "Cab 3"). With `id` = update name, short code, kind, pattern, lock, notes (not the size). |
| `resize_location_unit(ctx, unit_id, rows, columns, move_to_bin_id) -> LocationUnit` | Changes the size. Bins keep their id. A removed bin with products gives `Conflict` with the bin codes, unless `move_to_bin_id` is set. |
| `delete_location_unit(ctx, unit_id)` | Soft delete. The products lose this location. |
| `reorder_location_units(ctx, unit_ids) -> Vec<LocationUnit>` | Sets the walking order. Give all unit ids of the store, first to last. |

## Bins

| Method | Use |
|---|---|
| `save_location_bin(ctx, bin) -> LocationUnit` | Changes code, label, and `is_disabled`. A bin with products cannot become disabled. |
| `merge_location_bins(ctx, unit_id, bin_ids) -> LocationUnit` | The bins must make one full rectangle. The top-left bin stays and gets the products. |
| `split_location_bin(ctx, bin_id) -> LocationUnit` | A merged bin becomes 1×1 bins. The products stay in the top-left bin. |
| `location_bin(ctx, bin_id) -> BinDetail` | One bin with its products. |
| `find_bin_by_scan(ctx, code) -> Option<BinDetail>` | For scan-assign mode. The code on a bin label is `LocationBin.scan_code` = `LOC:<unit short code>:<bin code>`. `None` = not a bin code. |

## Product to bin

| Method | Use |
|---|---|
| `assign_product_location(ctx, product_id, bin_id, make_primary) -> Vec<LocationRef>` | Puts a product in a bin. The first bin of a product is the primary bin. |
| `set_primary_product_location(ctx, product_id, bin_id) -> Vec<LocationRef>` | Makes an assigned bin the primary bin. |
| `remove_product_location(ctx, product_id, bin_id) -> Vec<LocationRef>` | Removes the product from the bin. The next bin in walking order becomes primary. |
| `product_locations(ctx, product_ids) -> Vec<(Id, Vec<LocationRef>)>` | Batch lookup in one query. One entry for each id, in the same order. The primary location is first. |
| `unmapped_products(ctx, query, limit, offset) -> (Vec<Product>, u32)` | Active products without a location, and the total count. |

## Import

| Method | Use |
|---|---|
| `create_units_from_rack_text(ctx, dry_run) -> RackTextResult` | Reads `Product.rack` ("A1", "a-3", "Rack B 12", "D1 (locked)"). Makes units "Rack A", "Rack B" with one column, and maps the products. `dry_run = true` gives the same result with no write. |
| `import_product_locations(ctx, csv_path, dry_run) -> ImportResult` | CSV with a header row: `sku` (or `barcode`), `unit`, `bin`, `primary` (optional). `unit` matches the short code or the name. An unknown unit gives the row error "Create unit 'X' first". |

## Pick route

| Method | Use |
|---|---|
| `pick_route(ctx, cart: &CartInput) -> PickRoute` | Orders the cart lines by unit walking order, then by the pick pattern of the unit. Lines in one bin make one stop. Lines without a location make the last stop and keep `Product.rack` in `fallback_text`. |

The pure function is `rasidu_core::locations::plan_pick_route`. The UI can call it for a local plan without a database call.

## Products, categories, brands

| Method | Use |
|---|---|
| `search_products_filtered(ctx, query, filter, limit, offset) -> (Vec<Product>, u32)` | Product list with filters in SQL, in name order, with the total count. |
| `delete_category(ctx, id)` | `Conflict` when a product, a child category, or an offer uses the category. |
| `delete_brand(ctx, id)` | `Conflict` when a product or an offer uses the brand. |

`StockState::Low` = stock above zero, and at or below the reorder level. `Expiring` uses `OrgSettings.near_expiry_days`.
A product barcode cannot start with `LOC:`.

## Demo data

Onboarding with demo data makes units and maps most products. Each fifth product stays unmapped.

| Profile | Units |
|---|---|
| Pharmacy | "Cabinet 1" 4×5, "Cabinet 2" 4×5 (serpentine), "Fridge" 2×3 |
| Grocery | "Shelf 1" 4×5, "Shelf 2" 4×5 (serpentine), "Fridge" 2×3 |
| General | "Shelf 1" 3×4, "Counter" 1×4 |

Demo products now have an HSN code, a category, a brand, and an MRP above the price (loose weighed goods: MRP = price).
