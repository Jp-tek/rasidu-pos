-- Rasidu local schema, version 6: default sell unit.
-- 1. product.default_unit: the unit of a new bill line. '' = follow the shop setting
--    OrgSettings.start_in_pack_unit. Else the base unit or a product_conversion unit (the Rust code checks this).
-- 2. sale_line.unit_qty: base quantity (milli) of one sale_line.unit at the time of the sale.
--    0 = the base unit, or a line from before version 6.
-- Prices, stock and lots stay in the base unit. db.rs makes the change_log triggers again, so the new
-- columns go in the sync payload.
ALTER TABLE product ADD COLUMN default_unit TEXT NOT NULL DEFAULT '';
ALTER TABLE sale_line ADD COLUMN unit_qty INTEGER NOT NULL DEFAULT 0;
