-- Rasidu local schema, version 4. Owner: agent S2/B2.
-- Stock take, purchase orders, supplier credit for returns, and bill revisions.
-- This file only adds tables. It does not change the tables of version 1 to 3.

-- Stock take session. status: 'DRAFT','COUNTING','REVIEW','POSTED','CANCELLED'.
CREATE TABLE stock_take(
  id TEXT PRIMARY KEY, store_id TEXT NOT NULL REFERENCES store(id), take_no TEXT NOT NULL,
  status TEXT NOT NULL DEFAULT 'DRAFT',
  scope TEXT NOT NULL DEFAULT 'ALL',          -- 'ALL' | 'CATEGORY' | 'LOCATION'
  scope_value TEXT NOT NULL DEFAULT '',       -- category id or rack text prefix
  note TEXT NOT NULL DEFAULT '', user_id TEXT NOT NULL DEFAULT '',
  started_at TEXT, posted_at TEXT, posted_by TEXT, cancelled_at TEXT, cancel_reason TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
CREATE INDEX ix_stock_take_store ON stock_take(store_id, created_at);

-- One lot in a stock take. expected_qty = lot.qty at the start (milli). counted_qty NULL = not counted.
CREATE TABLE stock_take_line(
  id TEXT PRIMARY KEY, stock_take_id TEXT NOT NULL REFERENCES stock_take(id),
  lot_id TEXT NOT NULL REFERENCES lot(id), product_id TEXT NOT NULL REFERENCES product(id),
  expected_qty INTEGER NOT NULL DEFAULT 0, counted_qty INTEGER,
  cost INTEGER NOT NULL DEFAULT 0,            -- lot cost at the start, micros
  counted_by TEXT NOT NULL DEFAULT '', counted_at TEXT,
  needs_recount INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL, UNIQUE(stock_take_id, lot_id));
CREATE INDEX ix_stock_take_line_take ON stock_take_line(stock_take_id);

-- Purchase order. status: 'DRAFT','SENT','PARTIAL','RECEIVED','CANCELLED','CLOSED'.
CREATE TABLE purchase_order(
  id TEXT PRIMARY KEY, store_id TEXT NOT NULL REFERENCES store(id), po_no TEXT NOT NULL,
  supplier_id TEXT NOT NULL REFERENCES supplier(id),
  status TEXT NOT NULL DEFAULT 'DRAFT',
  order_date TEXT NOT NULL, expected_date TEXT NOT NULL DEFAULT '',
  note TEXT NOT NULL DEFAULT '', user_id TEXT NOT NULL DEFAULT '',
  sent_at TEXT, closed_at TEXT,
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL, UNIQUE(store_id, po_no));
CREATE INDEX ix_purchase_order_store ON purchase_order(store_id, status);

CREATE TABLE purchase_order_line(
  id TEXT PRIMARY KEY, purchase_order_id TEXT NOT NULL REFERENCES purchase_order(id),
  line_no INTEGER NOT NULL, product_id TEXT NOT NULL REFERENCES product(id),
  qty INTEGER NOT NULL,                       -- milli
  rate INTEGER NOT NULL DEFAULT 0,            -- micros, tax-exclusive, one base unit
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
CREATE INDEX ix_po_line_po ON purchase_order_line(purchase_order_id);

-- Link: a purchase bill that receives a purchase order. Received qty = the purchase lines of the product.
CREATE TABLE purchase_order_receipt(
  id TEXT PRIMARY KEY, purchase_order_id TEXT NOT NULL REFERENCES purchase_order(id),
  purchase_id TEXT NOT NULL REFERENCES purchase(id),
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL, UNIQUE(purchase_order_id, purchase_id));

-- Credit that a supplier gives for a purchase return. Credit received = SUM(amount).
CREATE TABLE supplier_credit(
  id TEXT PRIMARY KEY, purchase_return_id TEXT NOT NULL REFERENCES purchase_return(id),
  supplier_id TEXT NOT NULL REFERENCES supplier(id), at TEXT NOT NULL,
  mode TEXT NOT NULL,                         -- 'CREDIT_NOTE' | 'REFUND'
  amount INTEGER NOT NULL,                    -- micros, positive
  reference TEXT NOT NULL DEFAULT '', note TEXT NOT NULL DEFAULT '', user_id TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
CREATE INDEX ix_supplier_credit_return ON supplier_credit(purchase_return_id);

-- Bill revisions. Append-only. Version of a bill = 1 + COUNT(sale_revision).
-- Payment rows of a revision have kind 'SALE', sale_id = the bill, and ref_id = the revision id.
CREATE TABLE sale_revision(
  id TEXT PRIMARY KEY, sale_id TEXT NOT NULL REFERENCES sale(id), store_id TEXT NOT NULL,
  version INTEGER NOT NULL, previous_version INTEGER NOT NULL,
  before_json TEXT NOT NULL, after_json TEXT NOT NULL,
  changes_json TEXT NOT NULL DEFAULT '[]', settlement_json TEXT NOT NULL DEFAULT '[]',
  total_before INTEGER NOT NULL, total_after INTEGER NOT NULL, total_delta INTEGER NOT NULL,
  reason TEXT NOT NULL DEFAULT '', actor_id TEXT NOT NULL, actor_name TEXT NOT NULL DEFAULT '', actor_role TEXT NOT NULL DEFAULT '',
  acting_shift_id TEXT, idempotency_key TEXT NOT NULL DEFAULT '', change_due INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL, UNIQUE(sale_id, version));
CREATE INDEX ix_sale_revision_created ON sale_revision(store_id, created_at);
