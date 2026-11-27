-- Rasidu local schema, version 3. Owner: agent S1 (task B1).
-- Store locations: units (cabinets, shelves), bins (drawers, boxes), and the product-to-bin map.
-- Products are org level. Locations are store level, so each table has store_id.

-- A cabinet, shelf, fridge, or drawer block. Soft delete: deleted_at is set.
CREATE TABLE location_unit(
  id TEXT PRIMARY KEY, store_id TEXT NOT NULL REFERENCES store(id),
  name TEXT NOT NULL,                         -- 'Cabinet 2', 'Fridge'
  short_code TEXT NOT NULL,                   -- badge text, 6 characters maximum: 'Cab 2', 'F'. Unique in the store.
  kind TEXT NOT NULL DEFAULT 'CABINET',       -- 'CABINET' | 'SHELF' | 'FRIDGE' | 'DRAWERS' | 'COUNTER' | 'OTHER'
  row_count INTEGER NOT NULL,                 -- 1 to 26 (row letters A to Z)
  col_count INTEGER NOT NULL,                 -- 1 to 30
  walk_order INTEGER NOT NULL DEFAULT 0,      -- 0-based. The picker goes to the lower number first.
  pick_pattern TEXT NOT NULL DEFAULT 'ROW_MAJOR',   -- 'ROW_MAJOR' | 'SERPENTINE' | 'COLUMN_MAJOR'
  is_locked INTEGER NOT NULL DEFAULT 0,       -- 1 = locked cabinet (Schedule H1 or X)
  notes TEXT NOT NULL DEFAULT '',
  deleted_at TEXT,                            -- NULL = active
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
CREATE UNIQUE INDEX ux_location_unit_code ON location_unit(store_id, lower(short_code)) WHERE deleted_at IS NULL;
CREATE INDEX ix_location_unit_walk ON location_unit(store_id, walk_order);

-- One cell or one merged block of cells in a unit. Spans cannot overlap (the Rust code checks this).
CREATE TABLE location_bin(
  id TEXT PRIMARY KEY, store_id TEXT NOT NULL REFERENCES store(id), unit_id TEXT NOT NULL REFERENCES location_unit(id),
  code TEXT NOT NULL,                         -- 'B3' = row letter + column number. Unique in the unit. 8 characters maximum.
  label TEXT NOT NULL DEFAULT '',             -- optional long name, for example 'Antibiotics'
  row_no INTEGER NOT NULL, col_no INTEGER NOT NULL,   -- 0-based top-left cell
  row_span INTEGER NOT NULL DEFAULT 1, col_span INTEGER NOT NULL DEFAULT 1,
  is_custom_code INTEGER NOT NULL DEFAULT 0,  -- 1 = the user set the code
  is_disabled INTEGER NOT NULL DEFAULT 0,     -- 1 = blank cell, no product can go there
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
CREATE UNIQUE INDEX ux_location_bin_code ON location_bin(unit_id, lower(code));
CREATE UNIQUE INDEX ux_location_bin_cell ON location_bin(unit_id, row_no, col_no);

-- A product can be in many bins of a store. One bin is the primary bin.
CREATE TABLE product_location(
  id TEXT PRIMARY KEY, store_id TEXT NOT NULL REFERENCES store(id),
  product_id TEXT NOT NULL REFERENCES product(id), bin_id TEXT NOT NULL REFERENCES location_bin(id),
  is_primary INTEGER NOT NULL DEFAULT 0,      -- one primary for each product in a store
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
CREATE UNIQUE INDEX ux_product_location_bin ON product_location(product_id, bin_id);
CREATE UNIQUE INDEX ux_product_location_primary ON product_location(store_id, product_id) WHERE is_primary = 1;
CREATE INDEX ix_product_location_store ON product_location(store_id, product_id);
CREATE INDEX ix_product_location_bin ON product_location(bin_id);
