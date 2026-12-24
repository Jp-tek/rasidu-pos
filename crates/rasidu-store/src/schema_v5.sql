-- Rasidu local schema, version 5. Owner: the contract phase of feat/custom-fields-bulk-edit.
-- 1. Custom fields on products: definitions and values.
-- 2. Bulk edit batches: one batch for each bulk edit, product import, or revert, with each changed cell.
-- 3. The product search index gets a 4th column "custom" with the values of the active searchable fields.
-- The new business tables have an "id" column, so db.rs makes their change_log triggers (they sync).
-- The search tables (product_fts*) stay local only.

-- Definition of one custom field. The key does not change after create.
-- The type cannot change after a product has a value (the Rust code checks this).
CREATE TABLE custom_field_def(
  id TEXT PRIMARY KEY,
  key TEXT NOT NULL UNIQUE,                   -- 'custom.<slug>', slug = a-z, 0-9, '_' (1 to 40 characters)
  label TEXT NOT NULL,                        -- 'Colour', 'Warranty'. The label can change.
  field_type TEXT NOT NULL DEFAULT 'text'
    CHECK (field_type IN ('text','number','date','yes_no')),
  unit TEXT NOT NULL DEFAULT '',              -- number only, for example 'months'
  decimals INTEGER NOT NULL DEFAULT 0
    CHECK (decimals BETWEEN 0 AND 3),         -- number only
  searchable INTEGER NOT NULL DEFAULT 0
    CHECK (searchable = 0 OR field_type IN ('text','number')),   -- 1 = billing search finds the value
  show_in_pick INTEGER NOT NULL DEFAULT 0,    -- 1 = the value shows under the product name in billing results
  show_in_list INTEGER NOT NULL DEFAULT 0,    -- 1 = a column in the products list
  sort_order INTEGER NOT NULL DEFAULT 0,      -- 0-based. The product form and the lists use this order.
  is_active INTEGER NOT NULL DEFAULT 1,       -- 0 = hidden. The values stay. Billing search does not use them.
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
CREATE INDEX ix_custom_field_def_order ON custom_field_def(sort_order, label);

-- One value of one field on one product. An empty value has no row.
CREATE TABLE product_custom_value(
  id TEXT PRIMARY KEY,
  product_id TEXT NOT NULL REFERENCES product(id),
  field_id TEXT NOT NULL REFERENCES custom_field_def(id),
  value TEXT NOT NULL CHECK (value <> ''),    -- canonical text: number with exactly 'decimals' places ('24', '12.50'),
                                              -- date 'YYYY-MM-DD', yes/no '1' or '0', text as typed (trimmed)
  num_value INTEGER,                          -- number fields: the value x 1000, for sort and range filters. NULL for other types.
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
  UNIQUE(product_id, field_id));
CREATE INDEX ix_product_custom_value_field ON product_custom_value(field_id, value);

-- One bulk edit, product import, or revert. A batch with status 'REVERTED' cannot be reverted again.
CREATE TABLE bulk_edit_batch(
  id TEXT PRIMARY KEY,
  store_id TEXT NOT NULL REFERENCES store(id),   -- store of the On hand changes
  kind TEXT NOT NULL CHECK (kind IN ('BULK_EDIT','IMPORT','REVERT')),
  status TEXT NOT NULL DEFAULT 'APPLIED' CHECK (status IN ('APPLIED','REVERTED')),
  summary TEXT NOT NULL DEFAULT '',           -- 'Price, On hand (4 cells)', 'Import · products_dec.csv'
  source TEXT NOT NULL DEFAULT '',            -- file name of an import
  user_id TEXT NOT NULL,
  actor_name TEXT NOT NULL DEFAULT '',        -- user name at the time of the batch
  at TEXT NOT NULL,                           -- RFC 3339 UTC
  product_count INTEGER NOT NULL DEFAULT 0,
  cell_count INTEGER NOT NULL DEFAULT 0,
  revert_of TEXT REFERENCES bulk_edit_batch(id),  -- kind 'REVERT': the batch that this batch reverts
  reverted_by TEXT,                           -- status 'REVERTED': the 'REVERT' batch
  reverted_at TEXT,
  new_field_ids TEXT NOT NULL DEFAULT '[]',   -- JSON array of custom_field_def ids that an import made. They stay after a revert.
  idempotency_key TEXT NOT NULL DEFAULT '',   -- client key against a double save. '' = no key.
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
CREATE INDEX ix_bulk_edit_batch_at ON bulk_edit_batch(at);
-- Only one revert for each batch.
CREATE UNIQUE INDEX ux_bulk_edit_batch_revert ON bulk_edit_batch(revert_of) WHERE revert_of IS NOT NULL;
CREATE UNIQUE INDEX ux_bulk_edit_batch_idem ON bulk_edit_batch(idempotency_key) WHERE idempotency_key <> '';

-- One changed cell of a batch.
-- column_id = rasidu_api::BulkEditColumn::id(): 'sku','category_id','brand_id','tax_rate_id','mrp','price','base_unit','hsn',
-- 'reorder_level','rack','plu','is_weighed','is_active','on_hand','created', or a custom field key 'custom.<slug>'.
-- Values are canonical text: money in micros, quantities in milli, flags '1'/'0', ids or '' (none), custom values as stored ('' = no value).
CREATE TABLE bulk_edit_change(
  id TEXT PRIMARY KEY,
  batch_id TEXT NOT NULL REFERENCES bulk_edit_batch(id),
  product_id TEXT NOT NULL REFERENCES product(id),
  column_id TEXT NOT NULL,
  old_value TEXT NOT NULL DEFAULT '',
  new_value TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
  UNIQUE(batch_id, product_id, column_id));
CREATE INDEX ix_bulk_edit_change_product ON bulk_edit_change(product_id, column_id);

-- ---------- Product search index with custom values ----------
-- Make the index again with 4 columns. product_fts_map stays, so each product keeps its rowid.
DROP TRIGGER IF EXISTS fts_product_ai;
DROP TRIGGER IF EXISTS fts_product_au;
DROP TRIGGER IF EXISTS fts_product_ad;
DROP TABLE IF EXISTS product_fts;

-- Local only (no change_log). rowid = product_fts_map.id.
-- custom = the values of the active searchable fields of the product, separated by spaces. The labels are not in the index.
CREATE VIRTUAL TABLE product_fts USING fts5(name, generic_name, sku, custom, prefix='1 2 3', tokenize='unicode61 remove_diacritics 2');
-- A match in the name has the most weight, then the SKU, then the generic name, then a custom value.
INSERT INTO product_fts(product_fts, rank) VALUES('rank', 'bm25(10.0, 3.0, 5.0, 2.0)');

INSERT OR IGNORE INTO product_fts_map(product_id) SELECT id FROM product ORDER BY rowid;
-- The custom tables are new and empty, so the custom column starts empty.
INSERT INTO product_fts(rowid, name, generic_name, sku, custom)
  SELECT m.id, p.name, p.generic_name, p.sku, '' FROM product p JOIN product_fts_map m ON m.product_id = p.id;

CREATE TRIGGER fts_product_ai AFTER INSERT ON product BEGIN
  INSERT INTO product_fts_map(product_id) VALUES(NEW.id);
  INSERT INTO product_fts(rowid, name, generic_name, sku, custom)
    VALUES((SELECT id FROM product_fts_map WHERE product_id = NEW.id), NEW.name, NEW.generic_name, NEW.sku,
      COALESCE((SELECT group_concat(v.value, ' ') FROM product_custom_value v JOIN custom_field_def f ON f.id = v.field_id
                WHERE v.product_id = NEW.id AND f.searchable = 1 AND f.is_active = 1), ''));
END;
CREATE TRIGGER fts_product_au AFTER UPDATE OF name, generic_name, sku ON product BEGIN
  DELETE FROM product_fts WHERE rowid = (SELECT id FROM product_fts_map WHERE product_id = OLD.id);
  INSERT INTO product_fts(rowid, name, generic_name, sku, custom)
    VALUES((SELECT id FROM product_fts_map WHERE product_id = NEW.id), NEW.name, NEW.generic_name, NEW.sku,
      COALESCE((SELECT group_concat(v.value, ' ') FROM product_custom_value v JOIN custom_field_def f ON f.id = v.field_id
                WHERE v.product_id = NEW.id AND f.searchable = 1 AND f.is_active = 1), ''));
END;
CREATE TRIGGER fts_product_ad AFTER DELETE ON product BEGIN
  DELETE FROM product_fts WHERE rowid = (SELECT id FROM product_fts_map WHERE product_id = OLD.id);
  DELETE FROM product_fts_map WHERE product_id = OLD.id;
END;

-- A value of an active searchable field changes: write the index row of the product again.
CREATE TRIGGER fts_custom_value_ai AFTER INSERT ON product_custom_value
WHEN (SELECT searchable = 1 AND is_active = 1 FROM custom_field_def WHERE id = NEW.field_id)
BEGIN
  DELETE FROM product_fts WHERE rowid = (SELECT id FROM product_fts_map WHERE product_id = NEW.product_id);
  INSERT INTO product_fts(rowid, name, generic_name, sku, custom)
    SELECT m.id, p.name, p.generic_name, p.sku,
      COALESCE((SELECT group_concat(v.value, ' ') FROM product_custom_value v JOIN custom_field_def f ON f.id = v.field_id
                WHERE v.product_id = p.id AND f.searchable = 1 AND f.is_active = 1), '')
    FROM product p JOIN product_fts_map m ON m.product_id = p.id WHERE p.id = NEW.product_id;
END;
CREATE TRIGGER fts_custom_value_au AFTER UPDATE OF value, product_id, field_id ON product_custom_value
WHEN (SELECT searchable = 1 AND is_active = 1 FROM custom_field_def WHERE id = NEW.field_id)
  OR (SELECT searchable = 1 AND is_active = 1 FROM custom_field_def WHERE id = OLD.field_id)
BEGIN
  DELETE FROM product_fts WHERE rowid IN (SELECT id FROM product_fts_map WHERE product_id IN (OLD.product_id, NEW.product_id));
  INSERT INTO product_fts(rowid, name, generic_name, sku, custom)
    SELECT m.id, p.name, p.generic_name, p.sku,
      COALESCE((SELECT group_concat(v.value, ' ') FROM product_custom_value v JOIN custom_field_def f ON f.id = v.field_id
                WHERE v.product_id = p.id AND f.searchable = 1 AND f.is_active = 1), '')
    FROM product p JOIN product_fts_map m ON m.product_id = p.id WHERE p.id IN (OLD.product_id, NEW.product_id);
END;
CREATE TRIGGER fts_custom_value_ad AFTER DELETE ON product_custom_value
WHEN (SELECT searchable = 1 AND is_active = 1 FROM custom_field_def WHERE id = OLD.field_id)
BEGIN
  DELETE FROM product_fts WHERE rowid = (SELECT id FROM product_fts_map WHERE product_id = OLD.product_id);
  INSERT INTO product_fts(rowid, name, generic_name, sku, custom)
    SELECT m.id, p.name, p.generic_name, p.sku,
      COALESCE((SELECT group_concat(v.value, ' ') FROM product_custom_value v JOIN custom_field_def f ON f.id = v.field_id
                WHERE v.product_id = p.id AND f.searchable = 1 AND f.is_active = 1), '')
    FROM product p JOIN product_fts_map m ON m.product_id = p.id WHERE p.id = OLD.product_id;
END;

-- A field becomes searchable or not, or active or not: write the index rows of its products again.
-- The labels are not in the index, so a label change needs no work here.
CREATE TRIGGER fts_custom_def_au AFTER UPDATE OF searchable, is_active ON custom_field_def
WHEN OLD.searchable IS NOT NEW.searchable OR OLD.is_active IS NOT NEW.is_active
BEGIN
  DELETE FROM product_fts WHERE rowid IN
    (SELECT m.id FROM product_fts_map m JOIN product_custom_value v ON v.product_id = m.product_id WHERE v.field_id = NEW.id);
  INSERT INTO product_fts(rowid, name, generic_name, sku, custom)
    SELECT m.id, p.name, p.generic_name, p.sku,
      COALESCE((SELECT group_concat(v.value, ' ') FROM product_custom_value v JOIN custom_field_def f ON f.id = v.field_id
                WHERE v.product_id = p.id AND f.searchable = 1 AND f.is_active = 1), '')
    FROM product p JOIN product_fts_map m ON m.product_id = p.id
    WHERE p.id IN (SELECT product_id FROM product_custom_value WHERE field_id = NEW.id);
END;
