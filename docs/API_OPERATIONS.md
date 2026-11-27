# Operations API (task B2)

New `Backend` methods and DTOs for stock take, purchase orders, expiry returns, bill edit, and small items. All are in `crates/rasidu-api/src/lib.rs`. The store code is in `crates/rasidu-store/src/{stocktake,purchase_order,expiry,bill_edit}.rs`. The tests are in `crates/rasidu-store/tests/s2_operations.rs`.

Money is micros. Quantity is milli. Every write is audit-logged.

## Stock take

Flow: `DRAFT` → `COUNTING` → `REVIEW` → `POSTED`. You can cancel from any open state.

| Method | Use |
|---|---|
| `create_stock_take(ctx, StockTakeInput)` | Makes a `DRAFT`. The scope is `ALL`, `CATEGORY` (`scope_value` = category id, with its child categories), or `LOCATION` (`scope_value` = prefix of `product.rack`). Needs `stock.adjust`. |
| `start_stock_take(ctx, id)` | `DRAFT` → `COUNTING`. Takes a snapshot: one line for each lot in the scope with qty ≠ 0, with `expected_qty` and cost. |
| `set_stock_count(ctx, take_id, StockCountInput)` | Gives `lot_id`, or `code` (barcode, SKU, or product id). Use `add = true` for scan mode (+qty) and `false` to set the count. A product with more than one batch needs `lot_id`. A store lot outside the snapshot is added. Needs `stock.view` only, so counting staff can count. |
| `request_recount(ctx, take_id, line_ids)` | Marks lines for a recount. A `REVIEW` session goes back to `COUNTING`. A new count clears the mark. |
| `review_stock_take(ctx, id, back)` | `COUNTING` → `REVIEW`, or back when `back = true`. |
| `post_stock_take(ctx, id)` | Allowed only from `REVIEW` with no open recount. Writes one `STOCK_TAKE` movement for each counted lot with a difference: delta = counted − expected. Sales after the start therefore stay in the stock. Uncounted lots do not change. |
| `cancel_stock_take(ctx, id, reason)` | Cancels an open session. |
| `stock_takes(ctx, status, limit)` / `stock_take(ctx, id, filter)` | Lists the sessions, and shows one session with its lines. `filter`: `all`, `variances`, `uncounted`, `recount`. |

DTOs: `StockTake` (counts and `variance_value` at cost), `StockTakeLine` (`expected_qty`, `counted_qty: Option`, `variance_qty`, `variance_value`, `needs_recount`), `StockTakeDetail`.

## Purchase orders and reorder

Status: `DRAFT` → `SENT` → `PARTIAL` → `RECEIVED`. `CANCELLED` and `CLOSED` are set by the user. The numbers come from the series `PO/2526/000001`.

| Method | Use |
|---|---|
| `save_purchase_order(ctx, PurchaseOrderInput)` | Creates or changes a `DRAFT`. Lines of the same product are merged. |
| `purchase_orders(ctx, status, limit)` / `purchase_order(ctx, id)` | Lists the orders, and shows one order. Each line has `received_qty`. |
| `set_purchase_order_status(ctx, id, status)` | Allowed changes: `SENT` from `DRAFT`; `CANCELLED` from `DRAFT` or `SENT` with no receipt; `CLOSED` from `SENT` or `PARTIAL`. |
| `purchase_order_receipt_input(ctx, id)` | Gives a `PurchaseInput` with the quantities not yet received, the rate, and the product MRP and price. The user adds the invoice number. |
| `receive_purchase_order(ctx, id, PurchaseInput)` | Saves the bill with `save_purchase`, then links it in `purchase_order_receipt`. Status becomes `PARTIAL` or `RECEIVED`. The supplier must be the supplier of the order. |
| `purchase_order_document(ctx, id, "text" \| "html")` | Text for WhatsApp or e-mail, or printable HTML. |
| `reorder_suggestions(ctx)` | Products with a reorder level > 0 and stock ≤ that level. Rule: **suggested = max(2 × reorder level, sales of the last 30 days) − stock − quantity on open orders (DRAFT, SENT, PARTIAL)**, rounded up to a whole unit. The supplier and rate come from the last purchase. Sorted by supplier. |
| `create_purchase_orders(ctx, Vec<ReorderPick>)` | Makes one `DRAFT` for each supplier, in one transaction. |

DTOs: `PurchaseOrderInput`, `PurchaseOrderLineInput`, `PurchaseOrder`, `PurchaseOrderLine`, `ReorderSuggestion`, `ReorderPick`.

## Expiry returns

| Method | Use |
|---|---|
| `expiry_lots(ctx, days, include_expired)` | Lots with stock that expire in `days` days or less. The supplier and invoice come from the first purchase of the lot. `days_left` is negative for expired lots. |
| `create_supplier_return(ctx, supplier_id, lines, reason)` | Lines are `(lot_id, qty)`. One debit note covers many lots and products. It uses `return_purchase`. |
| `supplier_returns(ctx, supplier_id, limit)` | Lists the returns with `credit_received` and status `OPEN` or `SETTLED`. |
| `record_supplier_credit(ctx, SupplierCreditInput)` | `mode` is `CREDIT_NOTE` or `REFUND`. `CREDIT_NOTE` writes no ledger row, because the debit note already lowered the dues. `REFUND` means money was received, so it writes an `ADJUST` credit row in the supplier ledger. The credit cannot be more than the open amount. |

DTOs: `ExpiryLot`, `SupplierReturn`, `SupplierReturnLine`, `SupplierCreditInput`.

## Bill edit in place

| Method | Use |
|---|---|
| `sale_edit_input(ctx, sale_id)` | Gives the bill as an edit input: one line for each bill line, with `origin_key` and `lot_id`, and `expected_version`. |
| `sale_edit_preview(ctx, &SaleEditInput)` | Makes no writes. Gives `blockers`, `warnings`, `requires_reason`, the priced `preview`, `delta`, `paid_by_tender` (net, with `max_refund`), and `suggested_settlement`. |
| `sale_edit_commit(ctx, SaleEditInput, idempotency_key)` | Saves the edit. A retry with the same key gives the same revision and writes nothing new. A stale `expected_version` gives `Conflict`. |
| `sale_revisions(ctx, sale_id)` | Lists the revisions with `changes` text, the settlement, and the before and after JSON. Costs are removed for users without `cost.view`. |
| `books_lock()` / `set_books_lock(ctx, Option<date>)` | Bills dated on or before the lock date cannot change. Only the owner can set the lock. |

Rules:

- **Who can edit:** A cashier can edit only own bills of an open shift. A user with `sale.void` (owner, manager) can edit any bill of the store, and must give a reason when the bill is not their own bill in their own open shift.
- **Blocked bills:** cancelled bills, bills with a return, locked books, and a bill from an earlier GST month unless `acknowledge_previous_period` is true.
- **Bill clock:** A retained line has the same `origin_key`, product, and lot. It keeps its price, MRP, tax rate, and cost. A new line, or a line with a changed lot, gets today's price, the same as a new bill. Offers and the coupon are checked on the bill date. The coupon capacity does not count this bill's own use. Expiry is checked only for new quantity.
- **Stock:** Only the net change for each lot moves, as `SALE_EDIT` movements.
- **Settlement:** Each line is `{mode, amount, reference}`. A positive amount is collected and a negative amount is refunded. The sum must equal the delta. Cash collected may be more than the delta; the extra is `change_due`.
  - Refunds are allowed in cash, khata, loyalty, gift voucher, and credit note, each up to the net paid on that tender. UPI and card cannot get a refund by edit.
  - The suggested refund order is khata, loyalty, credit note, voucher, then cash.
  - Payment rows go to the editor's open shift, so the shift totals stay correct.
- **Customer:** It cannot change from one customer to another when the bill has khata, loyalty, or a credit note. A walk-in bill can get a customer.
- **Other updates:** The edit adjusts loyalty earned on the new total, releases the coupon use and records it again, and keeps the bill number, date, shift, and invoice type.

DTOs: `SaleEditInput`, `SaleEditLineInput`, `SettlementLine`, `SaleEditPreview`, `SaleEditResult`, `SaleRevision`.

## Small items

| Method | Use |
|---|---|
| `export_gstr3b_csv(ctx, from, to, path)` | Writes these rows: 3.1(a), 3.1(c), 3.2 (by place of supply), 4(A)(5) ITC from purchases, and 4(B)(2) ITC reversed by debit notes. Sales are net of credit notes. |
| `khata_ageing(ctx)` | One `KhataAgeing` row for each customer with a positive balance: buckets 0–30, 31–60, 61–90, and 90+ days (first in, first out), with the credit limit and the last payment. |
| `customer_sales(ctx, customer_id, limit)` | The customer's bills in the store, newest first. |

Other changes:

- The `gst_by_rate` and `gst_by_hsn` reports are now net of credit notes, counted by return date.
- `integrity_check` does not report negative lots when `allow_negative_stock` is on.
