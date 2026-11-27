-- Rasidu local schema, version 1. Owner: agent S1.
-- Rules:
--   * Each table has id (UUIDv7 text), created_at, updated_at (RFC 3339 UTC).
--   * Money columns are INTEGER micros (1 INR = 1_000_000). Quantity columns are INTEGER milli (1 unit = 1000).
--   * Balances are sums of entries. No table keeps a stored balance, except lot.qty (cache of SUM(stock_movement.qty_delta)).
--   * Booleans are INTEGER 0/1. Dates are 'YYYY-MM-DD'. Instants are RFC 3339 UTC.
--   * Rust makes the change_log triggers at migration time. Do not write to change_log by hand.

-- Key/value settings. key 'org' = JSON of OrgSettings. key 'loyalty' = JSON of LoyaltySettings.
CREATE TABLE org_setting(
  id TEXT PRIMARY KEY,              -- the key, for example 'org', 'loyalty'
  value TEXT NOT NULL,              -- JSON text
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);

CREATE TABLE store(
  id TEXT PRIMARY KEY, name TEXT NOT NULL, address TEXT NOT NULL DEFAULT '',
  state_code TEXT NOT NULL DEFAULT '',        -- GST state code, 2 digits
  gstin TEXT NOT NULL DEFAULT '', drug_licence_nos TEXT NOT NULL DEFAULT '', phone TEXT NOT NULL DEFAULT '',
  bill_prefix TEXT NOT NULL DEFAULT '',       -- prefix of the bill number
  is_active INTEGER NOT NULL DEFAULT 1,
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);

CREATE TABLE register(
  id TEXT PRIMARY KEY, store_id TEXT NOT NULL REFERENCES store(id), name TEXT NOT NULL,
  is_active INTEGER NOT NULL DEFAULT 1,
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);

CREATE TABLE user(
  id TEXT PRIMARY KEY, name TEXT NOT NULL, username TEXT NOT NULL UNIQUE COLLATE NOCASE,
  password_hash TEXT NOT NULL DEFAULT '',     -- argon2 PHC string. Never in change_log.
  pin_hash TEXT NOT NULL DEFAULT '',          -- argon2 PHC string, '' = no PIN. Never in change_log.
  role TEXT NOT NULL,                         -- 'Owner' | 'Manager' | 'Cashier' | 'Accountant'
  is_active INTEGER NOT NULL DEFAULT 1,
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);

CREATE TABLE user_store(
  id TEXT PRIMARY KEY, user_id TEXT NOT NULL REFERENCES user(id), store_id TEXT NOT NULL REFERENCES store(id),
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL, UNIQUE(user_id, store_id));

CREATE TABLE category(
  id TEXT PRIMARY KEY, name TEXT NOT NULL, parent_id TEXT REFERENCES category(id),
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);

CREATE TABLE brand(
  id TEXT PRIMARY KEY, name TEXT NOT NULL,
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);

-- Base units (pcs, kg, tab ...). product.base_unit holds the name.
CREATE TABLE unit(
  id TEXT PRIMARY KEY, name TEXT NOT NULL UNIQUE,
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);

CREATE TABLE tax_rate(
  id TEXT PRIMARY KEY, name TEXT NOT NULL,
  rate_bps INTEGER NOT NULL DEFAULT 0,        -- total GST in basis points, 18% = 1800
  cess_bps INTEGER NOT NULL DEFAULT 0,
  is_active INTEGER NOT NULL DEFAULT 1,
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);

CREATE TABLE product(
  id TEXT PRIMARY KEY, name TEXT NOT NULL, sku TEXT NOT NULL DEFAULT '',
  category_id TEXT REFERENCES category(id), brand_id TEXT REFERENCES brand(id),
  hsn TEXT NOT NULL DEFAULT '', tax_rate_id TEXT REFERENCES tax_rate(id),
  base_unit TEXT NOT NULL DEFAULT 'pcs',
  mrp INTEGER NOT NULL DEFAULT 0,             -- micros, tax-inclusive, one base unit
  price INTEGER NOT NULL DEFAULT 0,           -- micros, tax-inclusive selling price, one base unit
  is_weighed INTEGER NOT NULL DEFAULT 0,
  plu TEXT NOT NULL DEFAULT '',               -- PLU for scale barcodes
  reorder_level INTEGER NOT NULL DEFAULT 0,   -- milli
  variant_of TEXT REFERENCES product(id),
  schedule TEXT NOT NULL DEFAULT '',          -- '', 'H', 'H1', 'X'
  generic_name TEXT NOT NULL DEFAULT '', manufacturer TEXT NOT NULL DEFAULT '', rack TEXT NOT NULL DEFAULT '',
  is_active INTEGER NOT NULL DEFAULT 1,
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
CREATE INDEX ix_product_name ON product(name COLLATE NOCASE);
CREATE INDEX ix_product_generic ON product(generic_name COLLATE NOCASE);
CREATE INDEX ix_product_sku ON product(sku COLLATE NOCASE);
CREATE INDEX ix_product_plu ON product(plu);
CREATE INDEX ix_product_category ON product(category_id);

CREATE TABLE product_barcode(
  id TEXT PRIMARY KEY, product_id TEXT NOT NULL REFERENCES product(id), barcode TEXT NOT NULL UNIQUE,
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
CREATE INDEX ix_barcode_product ON product_barcode(product_id);

CREATE TABLE product_conversion(
  id TEXT PRIMARY KEY, product_id TEXT NOT NULL REFERENCES product(id),
  unit TEXT NOT NULL,                         -- pack unit name, for example 'strip'
  base_qty INTEGER NOT NULL,                  -- milli of base units in one pack unit
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
CREATE INDEX ix_conversion_product ON product_conversion(product_id);

-- Store overrides. NULL = use the product value.
CREATE TABLE product_store_setting(
  id TEXT PRIMARY KEY, product_id TEXT NOT NULL REFERENCES product(id), store_id TEXT NOT NULL REFERENCES store(id),
  reorder_level INTEGER, price INTEGER,
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL, UNIQUE(product_id, store_id));

CREATE TABLE lot(
  id TEXT PRIMARY KEY, store_id TEXT NOT NULL REFERENCES store(id), product_id TEXT NOT NULL REFERENCES product(id),
  batch_no TEXT NOT NULL DEFAULT '',
  expiry TEXT NOT NULL DEFAULT '',            -- 'YYYY-MM-DD' or ''
  cost INTEGER NOT NULL DEFAULT 0,            -- micros, tax-exclusive cost of one base unit
  mrp INTEGER NOT NULL DEFAULT 0, price INTEGER NOT NULL DEFAULT 0,   -- micros; 0 = use the product value
  qty INTEGER NOT NULL DEFAULT 0,             -- milli. MUST equal SUM(stock_movement.qty_delta) of the lot.
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
CREATE INDEX ix_lot_fefo ON lot(product_id, store_id, expiry);
CREATE INDEX ix_lot_store ON lot(store_id);

-- Append-only. Change lot.qty in the same transaction (use db::move_stock).
CREATE TABLE stock_movement(
  id TEXT PRIMARY KEY, at TEXT NOT NULL,
  store_id TEXT NOT NULL REFERENCES store(id), lot_id TEXT NOT NULL REFERENCES lot(id), product_id TEXT NOT NULL REFERENCES product(id),
  reason TEXT NOT NULL,                       -- 'PURCHASE','OPENING','SALE','SALE_VOID','SALE_RETURN','PURCHASE_RETURN','ADJUST','DAMAGE','TRANSFER_OUT','TRANSFER_IN'
  qty_delta INTEGER NOT NULL,                 -- milli, signed
  ref_id TEXT NOT NULL DEFAULT '',            -- id of the source document
  ref_no TEXT NOT NULL DEFAULT '',            -- number of the source document, for display
  note TEXT NOT NULL DEFAULT '',
  user_id TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
CREATE INDEX ix_movement_lot ON stock_movement(lot_id);
CREATE INDEX ix_movement_product ON stock_movement(product_id, at);

-- Gap-free counters. One row for each store, kind, and financial year. Use db::next_number.
CREATE TABLE bill_series(
  id TEXT PRIMARY KEY, store_id TEXT NOT NULL REFERENCES store(id),
  kind TEXT NOT NULL,                         -- 'SALE','CREDIT_NOTE','DEBIT_NOTE','TRANSFER'
  fy TEXT NOT NULL,                           -- financial-year label, for example '2526'
  next_no INTEGER NOT NULL DEFAULT 1,
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL, UNIQUE(store_id, kind, fy));

CREATE TABLE customer(
  id TEXT PRIMARY KEY, name TEXT NOT NULL, phone TEXT NOT NULL DEFAULT '', gstin TEXT NOT NULL DEFAULT '',
  state_code TEXT NOT NULL DEFAULT '', address TEXT NOT NULL DEFAULT '',
  credit_limit INTEGER NOT NULL DEFAULT 0,    -- micros; 0 = no khata credit
  price_list_id TEXT,
  is_active INTEGER NOT NULL DEFAULT 1,
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
CREATE INDEX ix_customer_phone ON customer(phone);
CREATE INDEX ix_customer_name ON customer(name COLLATE NOCASE);

-- Khata balance = SUM(debit - credit). Positive = the customer owes the shop.
CREATE TABLE khata_entry(
  id TEXT PRIMARY KEY, customer_id TEXT NOT NULL REFERENCES customer(id), store_id TEXT NOT NULL DEFAULT '',
  at TEXT NOT NULL,
  kind TEXT NOT NULL,                         -- 'SALE','SALE_VOID','RETURN','COLLECTION','ADJUST'
  ref_id TEXT NOT NULL DEFAULT '', ref_no TEXT NOT NULL DEFAULT '',
  debit INTEGER NOT NULL DEFAULT 0, credit INTEGER NOT NULL DEFAULT 0,
  note TEXT NOT NULL DEFAULT '', user_id TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
CREATE INDEX ix_khata_customer ON khata_entry(customer_id, at);

-- Loyalty points = SUM(points). Earn is positive, redeem is negative.
CREATE TABLE loyalty_entry(
  id TEXT PRIMARY KEY, customer_id TEXT NOT NULL REFERENCES customer(id), at TEXT NOT NULL,
  kind TEXT NOT NULL,                         -- 'EARN','REDEEM','REVERSE','ADJUST'
  points INTEGER NOT NULL,                    -- whole points, signed
  ref_id TEXT NOT NULL DEFAULT '', ref_no TEXT NOT NULL DEFAULT '', note TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
CREATE INDEX ix_loyalty_customer ON loyalty_entry(customer_id);

CREATE TABLE supplier(
  id TEXT PRIMARY KEY, name TEXT NOT NULL, phone TEXT NOT NULL DEFAULT '', gstin TEXT NOT NULL DEFAULT '',
  state_code TEXT NOT NULL DEFAULT '', address TEXT NOT NULL DEFAULT '',
  is_active INTEGER NOT NULL DEFAULT 1,
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
CREATE INDEX ix_supplier_name ON supplier(name COLLATE NOCASE);

-- Supplier balance = SUM(credit - debit). Positive = the shop owes the supplier.
CREATE TABLE supplier_ledger_entry(
  id TEXT PRIMARY KEY, supplier_id TEXT NOT NULL REFERENCES supplier(id), store_id TEXT NOT NULL DEFAULT '',
  at TEXT NOT NULL,
  kind TEXT NOT NULL,                         -- 'PURCHASE' (credit), 'PAYMENT' (debit), 'DEBIT_NOTE' (debit), 'ADJUST'
  ref_id TEXT NOT NULL DEFAULT '', ref_no TEXT NOT NULL DEFAULT '',
  debit INTEGER NOT NULL DEFAULT 0, credit INTEGER NOT NULL DEFAULT 0,
  note TEXT NOT NULL DEFAULT '', user_id TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
CREATE INDEX ix_supledger_supplier ON supplier_ledger_entry(supplier_id, at);

CREATE TABLE purchase(
  id TEXT PRIMARY KEY, store_id TEXT NOT NULL REFERENCES store(id),
  supplier_id TEXT REFERENCES supplier(id),   -- NULL = opening stock
  invoice_no TEXT NOT NULL DEFAULT '', invoice_date TEXT NOT NULL DEFAULT '', at TEXT NOT NULL,
  taxable_total INTEGER NOT NULL DEFAULT 0, tax_total INTEGER NOT NULL DEFAULT 0,
  total INTEGER NOT NULL DEFAULT 0,           -- computed total, tax-inclusive
  entered_total INTEGER NOT NULL DEFAULT 0, paid INTEGER NOT NULL DEFAULT 0,
  is_opening_stock INTEGER NOT NULL DEFAULT 0, user_id TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
CREATE INDEX ix_purchase_store_at ON purchase(store_id, at);

CREATE TABLE purchase_line(
  id TEXT PRIMARY KEY, purchase_id TEXT NOT NULL REFERENCES purchase(id), product_id TEXT NOT NULL REFERENCES product(id),
  lot_id TEXT NOT NULL REFERENCES lot(id), batch_no TEXT NOT NULL DEFAULT '', expiry TEXT NOT NULL DEFAULT '',
  qty INTEGER NOT NULL, free_qty INTEGER NOT NULL DEFAULT 0,
  rate INTEGER NOT NULL DEFAULT 0,            -- micros, tax-exclusive cost of one base unit
  discount_bps INTEGER NOT NULL DEFAULT 0, tax_rate_bps INTEGER NOT NULL DEFAULT 0,
  taxable INTEGER NOT NULL DEFAULT 0, tax INTEGER NOT NULL DEFAULT 0, total INTEGER NOT NULL DEFAULT 0,
  mrp INTEGER NOT NULL DEFAULT 0, price INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
CREATE INDEX ix_purchase_line_purchase ON purchase_line(purchase_id);

CREATE TABLE purchase_return(
  id TEXT PRIMARY KEY, store_id TEXT NOT NULL REFERENCES store(id), supplier_id TEXT NOT NULL REFERENCES supplier(id),
  debit_note_no TEXT NOT NULL, at TEXT NOT NULL, total INTEGER NOT NULL DEFAULT 0,
  reason TEXT NOT NULL DEFAULT '', user_id TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);

CREATE TABLE purchase_return_line(
  id TEXT PRIMARY KEY, purchase_return_id TEXT NOT NULL REFERENCES purchase_return(id),
  lot_id TEXT NOT NULL REFERENCES lot(id), product_id TEXT NOT NULL REFERENCES product(id),
  qty INTEGER NOT NULL, rate INTEGER NOT NULL DEFAULT 0, tax INTEGER NOT NULL DEFAULT 0, total INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);

CREATE TABLE shift(
  id TEXT PRIMARY KEY, store_id TEXT NOT NULL REFERENCES store(id), register_id TEXT NOT NULL REFERENCES register(id),
  user_id TEXT NOT NULL REFERENCES user(id),
  opened_at TEXT NOT NULL, closed_at TEXT,    -- NULL = open
  opening_cash INTEGER NOT NULL DEFAULT 0,
  totals_json TEXT NOT NULL DEFAULT '[]',     -- at close: JSON array of ModeTotal (expected against counted)
  variance INTEGER NOT NULL DEFAULT 0,        -- counted - expected, all modes
  approver_id TEXT,
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
CREATE INDEX ix_shift_register ON shift(register_id, closed_at);

CREATE TABLE cash_movement(
  id TEXT PRIMARY KEY, shift_id TEXT NOT NULL REFERENCES shift(id), at TEXT NOT NULL,
  amount INTEGER NOT NULL,                    -- micros, always positive
  is_in INTEGER NOT NULL,                     -- 1 = cash in, 0 = cash out
  reason TEXT NOT NULL DEFAULT '', user_id TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
CREATE INDEX ix_cash_shift ON cash_movement(shift_id);

-- Posted bills are immutable. A void sets status, voided_at, void_reason only.
CREATE TABLE sale(
  id TEXT PRIMARY KEY, store_id TEXT NOT NULL REFERENCES store(id), register_id TEXT, shift_id TEXT REFERENCES shift(id),
  bill_no TEXT NOT NULL, fy TEXT NOT NULL, at TEXT NOT NULL,
  bill_date TEXT NOT NULL,                    -- local date 'YYYY-MM-DD'
  user_id TEXT NOT NULL, cashier_name TEXT NOT NULL DEFAULT '',
  customer_id TEXT REFERENCES customer(id), customer_name TEXT NOT NULL DEFAULT '',
  invoice_type TEXT NOT NULL,                 -- 'TAX_INVOICE' | 'BILL_OF_SUPPLY'
  status TEXT NOT NULL DEFAULT 'POSTED',      -- 'POSTED' | 'VOIDED'
  buyer_gstin TEXT NOT NULL DEFAULT '', place_of_supply TEXT NOT NULL DEFAULT '',
  is_inter_state INTEGER NOT NULL DEFAULT 0,
  prescription_json TEXT NOT NULL DEFAULT '', -- JSON of Prescription, or ''
  subtotal INTEGER NOT NULL DEFAULT 0, discount_total INTEGER NOT NULL DEFAULT 0,
  taxable_total INTEGER NOT NULL DEFAULT 0, tax_total INTEGER NOT NULL DEFAULT 0,
  round_off INTEGER NOT NULL DEFAULT 0, grand_total INTEGER NOT NULL DEFAULT 0,
  change_due INTEGER NOT NULL DEFAULT 0, item_count INTEGER NOT NULL DEFAULT 0,
  coupon_code TEXT NOT NULL DEFAULT '', applied_offers_json TEXT NOT NULL DEFAULT '[]',
  approver_id TEXT, void_reason TEXT NOT NULL DEFAULT '', voided_at TEXT, voided_by TEXT,
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL, UNIQUE(store_id, bill_no));
CREATE INDEX ix_sale_store_at ON sale(store_id, at);
CREATE INDEX ix_sale_date ON sale(bill_date);
CREATE INDEX ix_sale_customer ON sale(customer_id);
CREATE INDEX ix_sale_shift ON sale(shift_id);

-- Snapshots of the product, lot, price, and tax at the time of the sale.
CREATE TABLE sale_line(
  id TEXT PRIMARY KEY, sale_id TEXT NOT NULL REFERENCES sale(id), line_no INTEGER NOT NULL,
  line_key TEXT NOT NULL,                     -- client line key (PricedLine.key)
  product_id TEXT NOT NULL REFERENCES product(id), lot_id TEXT NOT NULL REFERENCES lot(id),
  name TEXT NOT NULL, hsn TEXT NOT NULL DEFAULT '', batch_no TEXT NOT NULL DEFAULT '', expiry TEXT NOT NULL DEFAULT '',
  schedule TEXT NOT NULL DEFAULT '',
  qty INTEGER NOT NULL, unit TEXT NOT NULL DEFAULT '',
  mrp INTEGER NOT NULL DEFAULT 0, unit_price INTEGER NOT NULL DEFAULT 0,
  cost INTEGER NOT NULL DEFAULT 0,            -- lot cost of one base unit, for profit reports
  discount INTEGER NOT NULL DEFAULT 0, taxable INTEGER NOT NULL DEFAULT 0,
  tax_rate_bps INTEGER NOT NULL DEFAULT 0, cess_bps INTEGER NOT NULL DEFAULT 0,
  cgst INTEGER NOT NULL DEFAULT 0, sgst INTEGER NOT NULL DEFAULT 0, igst INTEGER NOT NULL DEFAULT 0, cess INTEGER NOT NULL DEFAULT 0,
  total INTEGER NOT NULL DEFAULT 0,           -- tax-inclusive, after discount
  offers_json TEXT NOT NULL DEFAULT '[]',
  returned_qty INTEGER NOT NULL DEFAULT 0,    -- milli, sum of the returns of this line
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
CREATE INDEX ix_sale_line_sale ON sale_line(sale_id);
CREATE INDEX ix_sale_line_product ON sale_line(product_id);

-- All tender rows. Refunds have a negative amount. Shift expected total for a mode = SUM(amount) of the shift.
CREATE TABLE payment(
  id TEXT PRIMARY KEY, store_id TEXT NOT NULL DEFAULT '', shift_id TEXT, at TEXT NOT NULL,
  kind TEXT NOT NULL,                         -- 'SALE','SALE_VOID','REFUND','KHATA_COLLECTION','SUPPLIER_PAYMENT'
  sale_id TEXT REFERENCES sale(id),           -- set for 'SALE','SALE_VOID','REFUND'
  ref_id TEXT NOT NULL DEFAULT '',            -- sale_return id, khata_entry id, or supplier_ledger_entry id
  mode TEXT NOT NULL,                         -- 'Cash','Upi','Card','Khata','Voucher','Loyalty','CreditNote'
  amount INTEGER NOT NULL,                    -- micros, net of change. Negative = money out.
  reference TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
CREATE INDEX ix_payment_sale ON payment(sale_id);
CREATE INDEX ix_payment_shift ON payment(shift_id);

CREATE TABLE held_sale(
  id TEXT PRIMARY KEY, store_id TEXT NOT NULL, register_id TEXT, user_id TEXT NOT NULL DEFAULT '',
  label TEXT NOT NULL DEFAULT '', at TEXT NOT NULL,
  cart_json TEXT NOT NULL,                    -- JSON of CartInput
  total INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);

CREATE TABLE sale_return(
  id TEXT PRIMARY KEY, sale_id TEXT NOT NULL REFERENCES sale(id), store_id TEXT NOT NULL, shift_id TEXT,
  credit_note_no TEXT NOT NULL, at TEXT NOT NULL, return_date TEXT NOT NULL DEFAULT '',
  refund_mode TEXT NOT NULL,                  -- PaymentMode name
  total INTEGER NOT NULL DEFAULT 0, reason TEXT NOT NULL DEFAULT '', user_id TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL, UNIQUE(store_id, credit_note_no));
CREATE INDEX ix_sale_return_sale ON sale_return(sale_id);

CREATE TABLE sale_return_line(
  id TEXT PRIMARY KEY, sale_return_id TEXT NOT NULL REFERENCES sale_return(id), sale_line_id TEXT NOT NULL REFERENCES sale_line(id),
  product_id TEXT NOT NULL, lot_id TEXT NOT NULL, qty INTEGER NOT NULL,
  to_damage INTEGER NOT NULL DEFAULT 0,       -- 1 = stock does not go back to the lot
  discount INTEGER NOT NULL DEFAULT 0, taxable INTEGER NOT NULL DEFAULT 0,
  cgst INTEGER NOT NULL DEFAULT 0, sgst INTEGER NOT NULL DEFAULT 0, igst INTEGER NOT NULL DEFAULT 0, cess INTEGER NOT NULL DEFAULT 0,
  total INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
CREATE INDEX ix_return_line_return ON sale_return_line(sale_return_id);

CREATE TABLE stock_transfer(
  id TEXT PRIMARY KEY, transfer_no TEXT NOT NULL, at TEXT NOT NULL,
  from_store_id TEXT NOT NULL REFERENCES store(id), to_store_id TEXT NOT NULL REFERENCES store(id),
  status TEXT NOT NULL DEFAULT 'IN_TRANSIT',  -- 'IN_TRANSIT' | 'RECEIVED'
  note TEXT NOT NULL DEFAULT '', user_id TEXT NOT NULL DEFAULT '',
  received_at TEXT, received_by TEXT,
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);

CREATE TABLE stock_transfer_line(
  id TEXT PRIMARY KEY, transfer_id TEXT NOT NULL REFERENCES stock_transfer(id),
  lot_id TEXT NOT NULL REFERENCES lot(id),    -- source lot
  dest_lot_id TEXT,                           -- lot made in the destination store at receive
  product_id TEXT NOT NULL, qty INTEGER NOT NULL, received_qty INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
CREATE INDEX ix_transfer_line_transfer ON stock_transfer_line(transfer_id);

CREATE TABLE offer(
  id TEXT PRIMARY KEY, name TEXT NOT NULL,
  kind TEXT NOT NULL,                         -- 'PERCENT' | 'AMOUNT' | 'BUY_X_GET_Y' | 'BILL_PERCENT' | 'BILL_AMOUNT'
  scope TEXT NOT NULL,                        -- 'PRODUCT' | 'CATEGORY' | 'BRAND' | 'BILL'
  scope_id TEXT,
  value_bps INTEGER NOT NULL DEFAULT 0, value_amount INTEGER NOT NULL DEFAULT 0,
  buy_qty INTEGER NOT NULL DEFAULT 0, get_qty INTEGER NOT NULL DEFAULT 0,   -- milli
  min_bill INTEGER NOT NULL DEFAULT 0,
  valid_from TEXT NOT NULL DEFAULT '', valid_to TEXT NOT NULL DEFAULT '',   -- 'YYYY-MM-DD' or '' = open
  priority INTEGER NOT NULL DEFAULT 0, is_stackable INTEGER NOT NULL DEFAULT 0, is_active INTEGER NOT NULL DEFAULT 1,
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);

-- Resolution order: customer.price_list_id, then the list of the store, then the product price.
CREATE TABLE price_list(
  id TEXT PRIMARY KEY, name TEXT NOT NULL,
  store_id TEXT,                              -- set = the list applies to all sales of this store
  is_active INTEGER NOT NULL DEFAULT 1,
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);

CREATE TABLE price_list_item(
  id TEXT PRIMARY KEY, price_list_id TEXT NOT NULL REFERENCES price_list(id), product_id TEXT NOT NULL REFERENCES product(id),
  price INTEGER NOT NULL,                     -- micros, tax-inclusive, one base unit
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL, UNIQUE(price_list_id, product_id));

-- Coupon.used = COUNT(coupon_use).
CREATE TABLE coupon(
  id TEXT PRIMARY KEY, code TEXT NOT NULL UNIQUE COLLATE NOCASE,
  discount_kind TEXT NOT NULL DEFAULT 'NONE', -- 'NONE' | 'PERCENT' (value = bps) | 'AMOUNT' (value = micros)
  discount_value INTEGER NOT NULL DEFAULT 0,
  min_bill INTEGER NOT NULL DEFAULT 0, valid_from TEXT NOT NULL DEFAULT '', valid_to TEXT NOT NULL DEFAULT '',
  max_uses INTEGER NOT NULL DEFAULT 0,        -- 0 = no limit
  is_active INTEGER NOT NULL DEFAULT 1,
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);

CREATE TABLE coupon_use(
  id TEXT PRIMARY KEY, coupon_id TEXT NOT NULL REFERENCES coupon(id), sale_id TEXT NOT NULL,
  customer_id TEXT, at TEXT NOT NULL,
  is_reversed INTEGER NOT NULL DEFAULT 0,     -- 1 = the sale was voided; do not count
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
CREATE INDEX ix_coupon_use_coupon ON coupon_use(coupon_id);

-- Voucher balance = SUM(voucher_entry.amount). Issue is positive, redeem is negative.
CREATE TABLE gift_voucher(
  id TEXT PRIMARY KEY, code TEXT NOT NULL UNIQUE COLLATE NOCASE, initial INTEGER NOT NULL DEFAULT 0,
  issued_at TEXT NOT NULL, is_active INTEGER NOT NULL DEFAULT 1,
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);

CREATE TABLE voucher_entry(
  id TEXT PRIMARY KEY, voucher_id TEXT NOT NULL REFERENCES gift_voucher(id), at TEXT NOT NULL,
  kind TEXT NOT NULL,                         -- 'ISSUE','REDEEM','REVERSE'
  amount INTEGER NOT NULL,                    -- micros, signed
  ref_id TEXT NOT NULL DEFAULT '', ref_no TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
CREATE INDEX ix_voucher_entry_voucher ON voucher_entry(voucher_id);

-- Append-only. Use db::audit.
CREATE TABLE audit_log(
  id TEXT PRIMARY KEY, at TEXT NOT NULL, user_id TEXT NOT NULL DEFAULT '', actor_name TEXT NOT NULL DEFAULT '',
  store_id TEXT NOT NULL DEFAULT '', entity TEXT NOT NULL, entity_id TEXT NOT NULL, action TEXT NOT NULL,
  before_json TEXT NOT NULL DEFAULT '', after_json TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
CREATE INDEX ix_audit_entity ON audit_log(entity, at);

-- Local only (no change_log). id = the idempotency key of the client.
CREATE TABLE idempotency_key(
  id TEXT PRIMARY KEY, scope TEXT NOT NULL, result_id TEXT NOT NULL,
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);

-- SYNC CONTRACT. Triggers write one row for each insert, update, and delete of a business table.
CREATE TABLE change_log(
  seq INTEGER PRIMARY KEY AUTOINCREMENT, entity TEXT NOT NULL, row_id TEXT NOT NULL,
  op TEXT NOT NULL CHECK(op IN ('upsert','delete')), payload TEXT NOT NULL, at TEXT NOT NULL);

-- SCHEMA COMPLETE
