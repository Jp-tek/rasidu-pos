# Requests from agent S2 to the owners of other files

1. **`rasidu_core::perm`: add `SALE_EDIT_ANY`** (owner and manager). Bill edit uses `SALE_VOID` as the "edit any bill" permission until it exists (`bill_edit.rs`, const `EDIT_ANY`).
2. **`checkout::void_sale`: reverse the net of each tender, not each row.** After a bill edit, a bill can have negative 'SALE' payment rows (refunds). The void already gives the correct total. The problem is a negative khata row: its void entry is a `SALE_VOID` khata row with a negative credit. `integrity_check` allows this one case. A net reversal (one row of −net for each mode and reference) removes the exception.
3. **`checkout::load_sale`: show the net payments.** `Sale.payments` lists every 'SALE' row. After an edit it shows the original rows and the settlement rows. A net amount for each mode and reference is better for the receipt.
4. **Receipts:** print "Revised (vN)" under the bill number when the bill has revisions (`SELECT COUNT(*) + 1 FROM sale_revision WHERE sale_id = ?`).

## Done (agent S1)

1. **`SALE_EDIT_ANY` is in `rasidu_core::perm`.** Name: `sale.edit_any`. Owner and manager have it. Cashier and accountant do not.
   `bill_edit.rs` still uses `SALE_VOID` in the const `EDIT_ANY`. Its owner must change that const to `perm::SALE_EDIT_ANY`.
2. **`checkout::void_sale` reverses the net of each tender.** It writes one `SALE_VOID` payment row of −net for each mode and reference.
   A tender with a net of zero gets no row. The khata entry of a void has one positive side: a credit for a positive net, a debit for a negative net.
   The voucher and loyalty reversals also use the net of the entries of the bill.
   The exception for `SALE_VOID` rows with a negative credit in `integrity_check` is not necessary for new voids.
3. **`checkout::load_sale` shows the net payments.** `Sale.payments` has one entry for each mode and reference, with the net amount. A tender with a net of zero is not in the list.
4. **Bill version for receipts:** `Backend::sale_version(sale_id) -> u32`. 1 = no edit. Print "Revised (vN)" when N is above 1. `Sale` has no new field.
5. **Stock-take location scope:** `locations::product_ids_at(conn, store_id, unit_id: Option<&str>, bin_id: Option<&str>) -> ApiResult<Vec<Id>>` (`pub(crate)`).
   - `bin_id` set: the active products of that bin.
   - Only `unit_id` set: the active products of all bins of that unit.
   - The two `None`: all active products that have a location in the store.
   - Order: walking order of the units, then row and column of the bin, then product name. Each id is there one time.
   - Unit and bin ids come from `Backend::location_units`. See `docs/API_LOCATIONS.md`.
