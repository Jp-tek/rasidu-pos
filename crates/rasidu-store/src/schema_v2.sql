-- Rasidu local schema, version 2. Owner: agent S1.
-- 1. Product search index (FTS5 with prefix search on name, generic name, and SKU).
-- 2. product_store_setting is removed. A price list with store_id gives the store price. No code used the table.

DROP TABLE IF EXISTS product_store_setting;

-- Local only (no change_log). Gives each product a stable integer rowid for the FTS index.
CREATE TABLE product_fts_map(id INTEGER PRIMARY KEY AUTOINCREMENT, product_id TEXT NOT NULL UNIQUE);

-- Local only (no change_log). rowid = product_fts_map.id. Triggers on product keep it current.
CREATE VIRTUAL TABLE product_fts USING fts5(name, generic_name, sku, prefix='1 2 3', tokenize='unicode61 remove_diacritics 2');
-- A match in the name has the most weight, then the SKU, then the generic name.
INSERT INTO product_fts(product_fts, rank) VALUES('rank', 'bm25(10.0, 3.0, 5.0)');

INSERT INTO product_fts_map(product_id) SELECT id FROM product ORDER BY rowid;
INSERT INTO product_fts(rowid, name, generic_name, sku)
  SELECT m.id, p.name, p.generic_name, p.sku FROM product p JOIN product_fts_map m ON m.product_id = p.id;

CREATE TRIGGER fts_product_ai AFTER INSERT ON product BEGIN
  INSERT INTO product_fts_map(product_id) VALUES(NEW.id);
  INSERT INTO product_fts(rowid, name, generic_name, sku)
    VALUES((SELECT id FROM product_fts_map WHERE product_id = NEW.id), NEW.name, NEW.generic_name, NEW.sku);
END;
CREATE TRIGGER fts_product_au AFTER UPDATE OF name, generic_name, sku ON product BEGIN
  DELETE FROM product_fts WHERE rowid = (SELECT id FROM product_fts_map WHERE product_id = OLD.id);
  INSERT INTO product_fts(rowid, name, generic_name, sku)
    VALUES((SELECT id FROM product_fts_map WHERE product_id = NEW.id), NEW.name, NEW.generic_name, NEW.sku);
END;
CREATE TRIGGER fts_product_ad AFTER DELETE ON product BEGIN
  DELETE FROM product_fts WHERE rowid = (SELECT id FROM product_fts_map WHERE product_id = OLD.id);
  DELETE FROM product_fts_map WHERE product_id = OLD.id;
END;
