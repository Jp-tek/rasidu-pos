-- Rasidu local schema, version 6: default sell unit.
-- 1. product.default_unit: the unit of a new bill line. '' = follow the shop setting
--    OrgSettings.start_in_pack_unit. Else the base unit or a product_conversion unit (the Rust code checks this).
-- 2. sale_line.unit_qty: base quantity (milli) of one sale_line.unit at the time of the sale.
--    0 = the base unit, or a line from before version 6.
-- Prices, stock and lots stay in the base unit. db.rs makes the change_log triggers again, so the new
-- columns go in the sync payload.
ALTER TABLE product ADD COLUMN default_unit TEXT NOT NULL DEFAULT '';
ALTER TABLE sale_line ADD COLUMN unit_qty INTEGER NOT NULL DEFAULT 0;

-- Rasidu local schema, version 6, part "product photos". Owner: the product photos feature.
-- One row for each photo of a product. The image files are local only:
--   <data dir>/photos/<file>        (at most 1280 px on the long side, JPEG)
--   <data dir>/photos/thumb/<file>  (at most 96 px on the long side, JPEG)
-- The table has an "id" column, so db.rs makes its change_log triggers. The record syncs. The files do not.
-- A product has at most 6 photos (the Rust code checks this). One photo of a product is the main photo.
CREATE TABLE product_photo(
  id TEXT PRIMARY KEY,
  product_id TEXT NOT NULL REFERENCES product(id) ON DELETE CASCADE,
  file TEXT NOT NULL,                         -- file name in the photo folder: '<id>.jpg'
  sort_order INTEGER NOT NULL DEFAULT 0,      -- 0-based position in the product form
  is_main INTEGER NOT NULL DEFAULT 0 CHECK (is_main IN (0,1)),
  source TEXT NOT NULL DEFAULT '',            -- 'stocktake:<photo id>' for an imported photo, '' for a photo added by hand
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
CREATE INDEX ix_product_photo_product ON product_photo(product_id, sort_order);
-- Only one main photo for each product.
CREATE UNIQUE INDEX ux_product_photo_main ON product_photo(product_id) WHERE is_main = 1;
-- An import adds a source photo only one time to a product.
CREATE UNIQUE INDEX ux_product_photo_source ON product_photo(product_id, source) WHERE source <> '';
