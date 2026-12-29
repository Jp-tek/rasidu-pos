//! rasidu-store: SQLite implementation of `rasidu_api::Backend`.
//! This file only delegates. Do not put logic here.

mod admin;
mod bill_edit;
mod bulk;
mod catalog;
mod checkout;
mod custom_fields;
pub mod db;
mod expiry;
mod foundation;
mod import_export;
mod inventory;
mod locations;
mod parties;
mod photos;
mod promo;
mod purchase;
mod purchase_import;
mod purchase_order;
mod reports;
mod sales_summary;
mod search_modes;
pub mod sheet;
mod shift;
mod stocktake;
mod transfer;

use db::Db;
use rasidu_api::*;
use std::path::{Path, PathBuf};

pub struct SqliteBackend {
    db: Db,
    /// Folder of the product photo files. `None` = no photos (an in-memory database without a folder).
    photo_dir: Option<PathBuf>,
}

impl SqliteBackend {
    /// Opens (and creates or migrates) the database file.
    /// The photo folder is `photos` next to the database file.
    pub fn open(path: &Path) -> ApiResult<Self> {
        let db = Db::open(path)?;
        let photo_dir = path.parent().map(|d| d.join("photos"));
        if let Some(dir) = &photo_dir {
            // Photo files of deleted products. A problem here does not stop the start.
            let _ = photos::prune_orphan_files(&db, dir);
        }
        Ok(Self { db, photo_dir })
    }
    /// Opens an existing database read-only for a second program. It does no migration and no clean-up.
    pub fn open_read_only(path: &Path) -> ApiResult<Self> {
        Ok(Self {
            db: Db::open_guest(path, false)?,
            photo_dir: None,
        })
    }
    /// Gives a function that stops the current query from a different thread.
    pub fn interrupter(&self) -> ApiResult<impl Fn() + Send + 'static> {
        self.db.interrupter()
    }
    /// In-memory database for tests.
    pub fn open_in_memory() -> ApiResult<Self> {
        Ok(Self {
            db: Db::open_in_memory()?,
            photo_dir: None,
        })
    }
    /// Uses `dir` as the folder of the product photo files.
    pub fn with_photo_dir(mut self, dir: PathBuf) -> Self {
        self.photo_dir = Some(dir);
        self
    }
    /// The folder of the product photo files.
    pub fn photo_dir(&self) -> Option<&Path> {
        self.photo_dir.as_deref()
    }
}

/// Makes one new DRAFT purchase order in the database at `path`, for a second program (the MCP server).
/// This is the only write that such a program can do: the write connection does not leave this function,
/// and `input.id` is ignored, so an existing order cannot change.
pub fn create_draft_purchase_order(
    path: &Path,
    ctx: &Ctx,
    input: PurchaseOrderInput,
) -> ApiResult<PurchaseOrder> {
    let db = Db::open_guest(path, true)?;
    purchase_order::save_purchase_order(&db, ctx, PurchaseOrderInput { id: None, ..input })
}

#[rustfmt::skip]
impl Backend for SqliteBackend {
    fn is_onboarded(&self) -> ApiResult<bool> { foundation::is_onboarded(&self.db) }
    fn onboard(&self, input: OnboardingInput) -> ApiResult<Session> { foundation::onboard(&self.db, input) }
    fn login(&self, username: &str, password: &str) -> ApiResult<Session> { foundation::login(&self.db, username, password) }
    fn login_pin(&self, user_id: &Id, pin: &str) -> ApiResult<Session> { foundation::login_pin(&self.db, user_id, pin) }
    fn verify_manager_pin(&self, store_id: &Id, pin: &str) -> ApiResult<User> { foundation::verify_manager_pin(&self.db, store_id, pin) }
    fn settings(&self) -> ApiResult<OrgSettings> { foundation::settings(&self.db) }
    fn save_settings(&self, ctx: &Ctx, settings: OrgSettings) -> ApiResult<()> { foundation::save_settings(&self.db, ctx, settings) }
    fn stores(&self) -> ApiResult<Vec<Store>> { foundation::stores(&self.db) }
    fn save_store(&self, ctx: &Ctx, store: Store) -> ApiResult<Store> { foundation::save_store(&self.db, ctx, store) }
    fn registers(&self, store_id: &Id) -> ApiResult<Vec<Register>> { foundation::registers(&self.db, store_id) }
    fn save_register(&self, ctx: &Ctx, register: Register) -> ApiResult<Register> { foundation::save_register(&self.db, ctx, register) }
    fn users(&self) -> ApiResult<Vec<User>> { foundation::users(&self.db) }
    fn save_user(&self, ctx: &Ctx, user: UserInput) -> ApiResult<User> { foundation::save_user(&self.db, ctx, user) }
    fn audit_log(&self, ctx: &Ctx, entity: &str, limit: u32, offset: u32) -> ApiResult<Vec<AuditEntry>> { admin::audit_log(&self.db, ctx, entity, limit, offset) }
    fn backup_to(&self, ctx: &Ctx, path: &str) -> ApiResult<()> { admin::backup_to(&self.db, ctx, path) }
    fn integrity_check(&self) -> ApiResult<Vec<String>> { admin::integrity_check(&self.db) }
    fn categories(&self) -> ApiResult<Vec<Category>> { catalog::categories(&self.db) }
    fn save_category(&self, ctx: &Ctx, category: Category) -> ApiResult<Category> { catalog::save_category(&self.db, ctx, category) }
    fn brands(&self) -> ApiResult<Vec<Brand>> { catalog::brands(&self.db) }
    fn save_brand(&self, ctx: &Ctx, brand: Brand) -> ApiResult<Brand> { catalog::save_brand(&self.db, ctx, brand) }
    fn tax_rates(&self) -> ApiResult<Vec<TaxRate>> { catalog::tax_rates(&self.db) }
    fn save_tax_rate(&self, ctx: &Ctx, rate: TaxRate) -> ApiResult<TaxRate> { catalog::save_tax_rate(&self.db, ctx, rate) }
    fn search_products(&self, ctx: &Ctx, query: &str, limit: u32, offset: u32) -> ApiResult<Vec<Product>> { catalog::search_products(&self.db, ctx, query, limit, offset) }
    fn product(&self, ctx: &Ctx, id: &Id) -> ApiResult<Product> { catalog::product(&self.db, ctx, id) }
    fn save_product(&self, ctx: &Ctx, product: Product) -> ApiResult<Product> { catalog::save_product(&self.db, ctx, product) }
    fn lots(&self, ctx: &Ctx, product_id: &Id) -> ApiResult<Vec<Lot>> { inventory::lots(&self.db, ctx, product_id) }
    fn adjust_stock(&self, ctx: &Ctx, lot_id: &Id, qty_delta: Milli, reason: &str) -> ApiResult<Lot> { inventory::adjust_stock(&self.db, ctx, lot_id, qty_delta, reason) }
    fn stock_movements(&self, ctx: &Ctx, product_id: &Id, limit: u32) -> ApiResult<Vec<StockMovement>> { inventory::stock_movements(&self.db, ctx, product_id, limit) }
    fn search_customers(&self, query: &str, limit: u32) -> ApiResult<Vec<Customer>> { parties::search_customers(&self.db, query, limit) }
    fn save_customer(&self, ctx: &Ctx, customer: Customer) -> ApiResult<Customer> { parties::save_customer(&self.db, ctx, customer) }
    fn customer_ledger(&self, customer_id: &Id, from: &str, to: &str) -> ApiResult<Vec<LedgerEntry>> { parties::customer_ledger(&self.db, customer_id, from, to) }
    fn collect_khata(&self, ctx: &Ctx, customer_id: &Id, payment: PaymentInput, note: &str) -> ApiResult<LedgerEntry> { parties::collect_khata(&self.db, ctx, customer_id, payment, note) }
    fn customer(&self, id: &Id) -> ApiResult<Customer> { checkout::customer(&self.db, id) }
    fn search_suppliers(&self, query: &str, limit: u32) -> ApiResult<Vec<Supplier>> { parties::search_suppliers(&self.db, query, limit) }
    fn save_supplier(&self, ctx: &Ctx, supplier: Supplier) -> ApiResult<Supplier> { parties::save_supplier(&self.db, ctx, supplier) }
    fn supplier_ledger(&self, supplier_id: &Id, from: &str, to: &str) -> ApiResult<Vec<LedgerEntry>> { parties::supplier_ledger(&self.db, supplier_id, from, to) }
    fn pay_supplier(&self, ctx: &Ctx, supplier_id: &Id, payment: PaymentInput, note: &str) -> ApiResult<LedgerEntry> { parties::pay_supplier(&self.db, ctx, supplier_id, payment, note) }
    fn save_purchase(&self, ctx: &Ctx, purchase: PurchaseInput) -> ApiResult<PurchaseSummary> { purchase::save_purchase(&self.db, ctx, purchase) }
    fn purchases(&self, ctx: &Ctx, from: &str, to: &str, limit: u32) -> ApiResult<Vec<PurchaseSummary>> { purchase::purchases(&self.db, ctx, from, to, limit) }
    fn purchase(&self, ctx: &Ctx, id: &Id) -> ApiResult<PurchaseDetail> { purchase::purchase(&self.db, ctx, id) }
    fn match_purchase_products(&self, ctx: &Ctx, queries: &[PurchaseProductQuery]) -> ApiResult<Vec<Option<PurchaseProductMatch>>> { purchase_import::match_products(&self.db, ctx, queries) }
    fn purchase_import_map(&self, ctx: &Ctx, supplier_id: &Id) -> ApiResult<Option<PurchaseImportMap>> { purchase_import::load_map(&self.db, ctx, supplier_id) }
    fn save_purchase_import_map(&self, ctx: &Ctx, supplier_id: &Id, map: PurchaseImportMap) -> ApiResult<()> { purchase_import::save_map(&self.db, ctx, supplier_id, map) }
    fn saved_purchase_invoice(&self, ctx: &Ctx, supplier_id: &Id, invoice_no: &str, invoice_date: &str) -> ApiResult<Option<String>> { purchase_import::saved_invoice(&self.db, ctx, supplier_id, invoice_no, invoice_date) }
    fn import_purchase(&self, ctx: &Ctx, purchase: PurchaseInput, new_products: Vec<Product>) -> ApiResult<PurchaseSummary> { purchase_import::import_purchase(&self.db, ctx, purchase, new_products) }
    fn return_purchase(&self, ctx: &Ctx, supplier_id: &Id, lines: Vec<(Id, Milli)>, reason: &str) -> ApiResult<LedgerEntry> { purchase::return_purchase(&self.db, ctx, supplier_id, lines, reason) }
    fn scan(&self, ctx: &Ctx, input: &str) -> ApiResult<ScanResult> { checkout::scan(&self.db, ctx, input) }
    fn scan_mode(&self, ctx: &Ctx, input: &str, mode: SearchMode) -> ApiResult<ScanResult> { checkout::scan_mode(&self.db, ctx, input, mode) }
    fn search_fields(&self) -> ApiResult<SearchFields> { checkout::search_fields(&self.db) }
    fn preview_cart(&self, ctx: &Ctx, cart: &CartInput) -> ApiResult<CartPreview> { checkout::preview_cart(&self.db, ctx, cart) }
    fn complete_sale(&self, ctx: &Ctx, cart: &CartInput, payments: Vec<PaymentInput>, idempotency_key: &str) -> ApiResult<Sale> { checkout::complete_sale(&self.db, ctx, cart, payments, idempotency_key) }
    fn hold_sale(&self, ctx: &Ctx, label: &str, cart: &CartInput) -> ApiResult<HeldSale> { checkout::hold_sale(&self.db, ctx, label, cart) }
    fn held_sales(&self, ctx: &Ctx) -> ApiResult<Vec<HeldSale>> { checkout::held_sales(&self.db, ctx) }
    fn resume_sale(&self, ctx: &Ctx, held_id: &Id) -> ApiResult<CartInput> { checkout::resume_sale(&self.db, ctx, held_id) }
    fn sale(&self, id: &Id) -> ApiResult<Sale> { checkout::sale(&self.db, id) }
    fn search_sales(&self, ctx: &Ctx, query: &str, from: &str, to: &str, limit: u32) -> ApiResult<Vec<SaleSummary>> { checkout::search_sales(&self.db, ctx, query, from, to, limit) }
    fn void_sale(&self, ctx: &Ctx, sale_id: &Id, reason: &str) -> ApiResult<Sale> { checkout::void_sale(&self.db, ctx, sale_id, reason) }
    fn return_sale(&self, ctx: &Ctx, input: ReturnInput) -> ApiResult<SaleReturn> { checkout::return_sale(&self.db, ctx, input) }
    fn upi_uri(&self, ctx: &Ctx, amount: Micros, note: &str) -> ApiResult<String> { checkout::upi_uri(&self.db, ctx, amount, note) }
    fn open_shift(&self, ctx: &Ctx, opening_cash: Micros) -> ApiResult<Shift> { shift::open_shift(&self.db, ctx, opening_cash) }
    fn current_shift(&self, ctx: &Ctx) -> ApiResult<Option<Shift>> { shift::current_shift(&self.db, ctx) }
    fn cash_movement(&self, ctx: &Ctx, amount: Micros, is_in: bool, reason: &str) -> ApiResult<Shift> { shift::cash_movement(&self.db, ctx, amount, is_in, reason) }
    fn close_shift(&self, ctx: &Ctx, counted: Vec<ModeTotal>, approver_id: Option<Id>) -> ApiResult<Shift> { shift::close_shift(&self.db, ctx, counted, approver_id) }
    fn shift_close_preview(&self, ctx: &Ctx, counted: Vec<ModeTotal>) -> ApiResult<Shift> { shift::shift_close_preview(&self.db, ctx, counted) }
    fn shifts(&self, ctx: &Ctx, limit: u32) -> ApiResult<Vec<Shift>> { shift::shifts(&self.db, ctx, limit) }
    fn offers(&self) -> ApiResult<Vec<Offer>> { promo::offers(&self.db) }
    fn save_offer(&self, ctx: &Ctx, offer: Offer) -> ApiResult<Offer> { promo::save_offer(&self.db, ctx, offer) }
    fn price_lists(&self) -> ApiResult<Vec<PriceList>> { promo::price_lists(&self.db) }
    fn save_price_list(&self, ctx: &Ctx, list: PriceList) -> ApiResult<PriceList> { promo::save_price_list(&self.db, ctx, list) }
    fn price_list_items(&self, list_id: &Id) -> ApiResult<Vec<PriceListItem>> { promo::price_list_items(&self.db, list_id) }
    fn set_price_list_item(&self, ctx: &Ctx, list_id: &Id, product_id: &Id, price: Option<Micros>) -> ApiResult<()> { promo::set_price_list_item(&self.db, ctx, list_id, product_id, price) }
    fn coupons(&self) -> ApiResult<Vec<Coupon>> { promo::coupons(&self.db) }
    fn save_coupon(&self, ctx: &Ctx, coupon: Coupon) -> ApiResult<Coupon> { promo::save_coupon(&self.db, ctx, coupon) }
    fn gift_vouchers(&self) -> ApiResult<Vec<GiftVoucher>> { promo::gift_vouchers(&self.db) }
    fn issue_gift_voucher(&self, ctx: &Ctx, code: &str, amount: Micros) -> ApiResult<GiftVoucher> { promo::issue_gift_voucher(&self.db, ctx, code, amount) }
    fn loyalty_settings(&self) -> ApiResult<LoyaltySettings> { promo::loyalty_settings(&self.db) }
    fn save_loyalty_settings(&self, ctx: &Ctx, settings: LoyaltySettings) -> ApiResult<()> { promo::save_loyalty_settings(&self.db, ctx, settings) }
    fn create_transfer(&self, ctx: &Ctx, to_store_id: &Id, lines: Vec<(Id, Milli)>, note: &str) -> ApiResult<StockTransfer> { transfer::create_transfer(&self.db, ctx, to_store_id, lines, note) }
    fn transfers(&self, ctx: &Ctx, limit: u32) -> ApiResult<Vec<StockTransfer>> { transfer::transfers(&self.db, ctx, limit) }
    fn receive_transfer(&self, ctx: &Ctx, transfer_id: &Id, received: Vec<(Id, Milli)>, note: &str) -> ApiResult<StockTransfer> { transfer::receive_transfer(&self.db, ctx, transfer_id, received, note) }
    fn sales_summary(&self, ctx: &Ctx, from: &str, to: &str) -> ApiResult<SalesSummary> { sales_summary::sales_summary(&self.db, ctx, from, to) }
    fn dashboard(&self, ctx: &Ctx, store_id: Option<Id>) -> ApiResult<Dashboard> { reports::dashboard(&self.db, ctx, store_id) }
    fn report_list(&self) -> ApiResult<Vec<ReportInfo>> { reports::report_list(&self.db) }
    fn run_report(&self, ctx: &Ctx, query: &ReportQuery) -> ApiResult<ReportTable> { reports::run_report(&self.db, ctx, query) }
    fn export_report_csv(&self, ctx: &Ctx, query: &ReportQuery, path: &str) -> ApiResult<()> { reports::export_report_csv(&self.db, ctx, query, path) }
    fn import_preview(&self, kind: &str, csv_path: &str) -> ApiResult<ImportPreview> { import_export::import_preview(&self.db, kind, csv_path) }
    fn import_run(&self, ctx: &Ctx, kind: &str, csv_path: &str, mapping: Vec<(String, Option<usize>)>) -> ApiResult<ImportResult> { import_export::import_run(&self.db, ctx, kind, csv_path, mapping) }
    fn export_gstr1_json(&self, ctx: &Ctx, from: &str, to: &str, path: &str) -> ApiResult<()> { import_export::export_gstr1_json(&self.db, ctx, from, to, path) }
    fn export_tally_xml(&self, ctx: &Ctx, from: &str, to: &str, path: &str) -> ApiResult<()> { import_export::export_tally_xml(&self.db, ctx, from, to, path) }
    // Operations (agent S2/B2).
    fn create_stock_take(&self, ctx: &Ctx, input: StockTakeInput) -> ApiResult<StockTake> { stocktake::create_stock_take(&self.db, ctx, input) }
    fn stock_takes(&self, ctx: &Ctx, status: &str, limit: u32) -> ApiResult<Vec<StockTake>> { stocktake::stock_takes(&self.db, ctx, status, limit) }
    fn stock_take(&self, ctx: &Ctx, id: &Id, filter: &str) -> ApiResult<StockTakeDetail> { stocktake::stock_take(&self.db, ctx, id, filter) }
    fn start_stock_take(&self, ctx: &Ctx, id: &Id) -> ApiResult<StockTake> { stocktake::start_stock_take(&self.db, ctx, id) }
    fn review_stock_take(&self, ctx: &Ctx, id: &Id, back: bool) -> ApiResult<StockTake> { stocktake::review_stock_take(&self.db, ctx, id, back) }
    fn set_stock_count(&self, ctx: &Ctx, take_id: &Id, input: StockCountInput) -> ApiResult<StockTakeLine> { stocktake::set_stock_count(&self.db, ctx, take_id, input) }
    fn request_recount(&self, ctx: &Ctx, take_id: &Id, line_ids: Vec<Id>) -> ApiResult<StockTake> { stocktake::request_recount(&self.db, ctx, take_id, line_ids) }
    fn post_stock_take(&self, ctx: &Ctx, id: &Id) -> ApiResult<StockTake> { stocktake::post_stock_take(&self.db, ctx, id) }
    fn cancel_stock_take(&self, ctx: &Ctx, id: &Id, reason: &str) -> ApiResult<StockTake> { stocktake::cancel_stock_take(&self.db, ctx, id, reason) }
    fn save_purchase_order(&self, ctx: &Ctx, input: PurchaseOrderInput) -> ApiResult<PurchaseOrder> { purchase_order::save_purchase_order(&self.db, ctx, input) }
    fn purchase_orders(&self, ctx: &Ctx, status: &str, limit: u32) -> ApiResult<Vec<PurchaseOrder>> { purchase_order::purchase_orders(&self.db, ctx, status, limit) }
    fn purchase_order(&self, ctx: &Ctx, id: &Id) -> ApiResult<PurchaseOrder> { purchase_order::purchase_order(&self.db, ctx, id) }
    fn set_purchase_order_status(&self, ctx: &Ctx, id: &Id, status: &str) -> ApiResult<PurchaseOrder> { purchase_order::set_purchase_order_status(&self.db, ctx, id, status) }
    fn purchase_order_receipt_input(&self, ctx: &Ctx, id: &Id) -> ApiResult<PurchaseInput> { purchase_order::purchase_order_receipt_input(&self.db, ctx, id) }
    fn receive_purchase_order(&self, ctx: &Ctx, id: &Id, purchase: PurchaseInput) -> ApiResult<PurchaseOrder> { purchase_order::receive_purchase_order(&self.db, ctx, id, purchase) }
    fn purchase_order_document(&self, ctx: &Ctx, id: &Id, format: &str) -> ApiResult<String> { purchase_order::purchase_order_document(&self.db, ctx, id, format) }
    fn reorder_suggestions(&self, ctx: &Ctx) -> ApiResult<Vec<ReorderSuggestion>> { purchase_order::reorder_suggestions(&self.db, ctx) }
    fn create_purchase_orders(&self, ctx: &Ctx, picks: Vec<ReorderPick>) -> ApiResult<Vec<PurchaseOrder>> { purchase_order::create_purchase_orders(&self.db, ctx, picks) }
    fn expiry_lots(&self, ctx: &Ctx, days: u32, include_expired: bool) -> ApiResult<Vec<ExpiryLot>> { expiry::expiry_lots(&self.db, ctx, days, include_expired) }
    fn create_supplier_return(&self, ctx: &Ctx, supplier_id: &Id, lines: Vec<(Id, Milli)>, reason: &str) -> ApiResult<SupplierReturn> { expiry::create_supplier_return(&self.db, ctx, supplier_id, lines, reason) }
    fn supplier_returns(&self, ctx: &Ctx, supplier_id: Option<Id>, limit: u32) -> ApiResult<Vec<SupplierReturn>> { expiry::supplier_returns(&self.db, ctx, supplier_id, limit) }
    fn record_supplier_credit(&self, ctx: &Ctx, input: SupplierCreditInput) -> ApiResult<SupplierReturn> { expiry::record_supplier_credit(&self.db, ctx, input) }
    fn sale_edit_input(&self, ctx: &Ctx, sale_id: &Id) -> ApiResult<SaleEditInput> { bill_edit::sale_edit_input(&self.db, ctx, sale_id) }
    fn sale_edit_preview(&self, ctx: &Ctx, input: &SaleEditInput) -> ApiResult<SaleEditPreview> { bill_edit::sale_edit_preview(&self.db, ctx, input) }
    fn sale_edit_commit(&self, ctx: &Ctx, input: SaleEditInput, idempotency_key: &str) -> ApiResult<SaleEditResult> { bill_edit::sale_edit_commit(&self.db, ctx, input, idempotency_key) }
    fn sale_revisions(&self, ctx: &Ctx, sale_id: &Id) -> ApiResult<Vec<SaleRevision>> { bill_edit::sale_revisions(&self.db, ctx, sale_id) }
    fn books_lock(&self) -> ApiResult<Option<String>> { bill_edit::books_lock(&self.db) }
    fn set_books_lock(&self, ctx: &Ctx, locked_until: Option<String>) -> ApiResult<()> { bill_edit::set_books_lock(&self.db, ctx, locked_until) }
    fn export_gstr3b_csv(&self, ctx: &Ctx, from: &str, to: &str, path: &str) -> ApiResult<()> { import_export::export_gstr3b_csv(&self.db, ctx, from, to, path) }
    fn khata_ageing(&self, ctx: &Ctx) -> ApiResult<Vec<KhataAgeing>> { reports::khata_ageing(&self.db, ctx) }
    fn customer_sales(&self, ctx: &Ctx, customer_id: &Id, limit: u32) -> ApiResult<Vec<SaleSummary>> { parties::customer_sales(&self.db, ctx, customer_id, limit) }

    // Store locations (agent S1/B1).
    fn location_units(&self, ctx: &Ctx) -> ApiResult<Vec<LocationUnit>> { locations::location_units(&self.db, ctx) }
    fn save_location_unit(&self, ctx: &Ctx, unit: LocationUnit) -> ApiResult<LocationUnit> { locations::save_location_unit(&self.db, ctx, unit) }
    fn resize_location_unit(&self, ctx: &Ctx, unit_id: &Id, rows: u32, columns: u32, move_to_bin_id: Option<Id>) -> ApiResult<LocationUnit> { locations::resize_location_unit(&self.db, ctx, unit_id, rows, columns, move_to_bin_id) }
    fn delete_location_unit(&self, ctx: &Ctx, unit_id: &Id) -> ApiResult<()> { locations::delete_location_unit(&self.db, ctx, unit_id) }
    fn reorder_location_units(&self, ctx: &Ctx, unit_ids: Vec<Id>) -> ApiResult<Vec<LocationUnit>> { locations::reorder_location_units(&self.db, ctx, unit_ids) }
    fn save_location_bin(&self, ctx: &Ctx, bin: LocationBin) -> ApiResult<LocationUnit> { locations::save_location_bin(&self.db, ctx, bin) }
    fn merge_location_bins(&self, ctx: &Ctx, unit_id: &Id, bin_ids: Vec<Id>) -> ApiResult<LocationUnit> { locations::merge_location_bins(&self.db, ctx, unit_id, bin_ids) }
    fn split_location_bin(&self, ctx: &Ctx, bin_id: &Id) -> ApiResult<LocationUnit> { locations::split_location_bin(&self.db, ctx, bin_id) }
    fn location_bin(&self, ctx: &Ctx, bin_id: &Id) -> ApiResult<BinDetail> { locations::location_bin(&self.db, ctx, bin_id) }
    fn assign_product_location(&self, ctx: &Ctx, product_id: &Id, bin_id: &Id, make_primary: bool) -> ApiResult<Vec<LocationRef>> { locations::assign_product_location(&self.db, ctx, product_id, bin_id, make_primary) }
    fn set_primary_product_location(&self, ctx: &Ctx, product_id: &Id, bin_id: &Id) -> ApiResult<Vec<LocationRef>> { locations::set_primary_product_location(&self.db, ctx, product_id, bin_id) }
    fn remove_product_location(&self, ctx: &Ctx, product_id: &Id, bin_id: &Id) -> ApiResult<Vec<LocationRef>> { locations::remove_product_location(&self.db, ctx, product_id, bin_id) }
    fn product_locations(&self, ctx: &Ctx, product_ids: Vec<Id>) -> ApiResult<Vec<(Id, Vec<LocationRef>)>> { locations::product_locations(&self.db, ctx, product_ids) }
    fn unmapped_products(&self, ctx: &Ctx, query: &str, limit: u32, offset: u32) -> ApiResult<(Vec<Product>, u32)> { locations::unmapped_products(&self.db, ctx, query, limit, offset) }
    fn create_units_from_rack_text(&self, ctx: &Ctx, dry_run: bool) -> ApiResult<RackTextResult> { locations::create_units_from_rack_text(&self.db, ctx, dry_run) }
    fn find_bin_by_scan(&self, ctx: &Ctx, code: &str) -> ApiResult<Option<BinDetail>> { locations::find_bin_by_scan(&self.db, ctx, code) }
    fn import_product_locations(&self, ctx: &Ctx, csv_path: &str, dry_run: bool) -> ApiResult<ImportResult> { locations::import_product_locations(&self.db, ctx, csv_path, dry_run) }
    fn pick_route(&self, ctx: &Ctx, cart: &CartInput) -> ApiResult<PickRoute> { locations::pick_route(&self.db, ctx, cart) }
    fn search_products_filtered(&self, ctx: &Ctx, query: &str, filter: &ProductFilter, limit: u32, offset: u32) -> ApiResult<(Vec<Product>, u32)> { catalog::search_products_filtered(&self.db, ctx, query, filter, limit, offset) }
    fn sale_version(&self, sale_id: &Id) -> ApiResult<u32> { checkout::sale_version(&self.db, sale_id) }
    fn delete_category(&self, ctx: &Ctx, id: &Id) -> ApiResult<()> { catalog::delete_category(&self.db, ctx, id) }
    fn delete_brand(&self, ctx: &Ctx, id: &Id) -> ApiResult<()> { catalog::delete_brand(&self.db, ctx, id) }

    // Custom fields and bulk edit.
    fn custom_fields(&self, include_inactive: bool) -> ApiResult<Vec<CustomFieldDef>> { custom_fields::custom_fields(&self.db, include_inactive) }
    fn create_custom_field(&self, ctx: &Ctx, def: CustomFieldDef) -> ApiResult<CustomFieldDef> { custom_fields::create_custom_field(&self.db, ctx, def) }
    fn update_custom_field(&self, ctx: &Ctx, def: CustomFieldDef) -> ApiResult<CustomFieldDef> { custom_fields::update_custom_field(&self.db, ctx, def) }
    fn reorder_custom_fields(&self, ctx: &Ctx, field_ids: Vec<Id>) -> ApiResult<Vec<CustomFieldDef>> { custom_fields::reorder_custom_fields(&self.db, ctx, field_ids) }
    fn set_custom_field_active(&self, ctx: &Ctx, field_id: &Id, active: bool) -> ApiResult<CustomFieldDef> { custom_fields::set_custom_field_active(&self.db, ctx, field_id, active) }
    fn product_custom_values(&self, product_id: &Id) -> ApiResult<Vec<CustomValue>> { custom_fields::product_custom_values(&self.db, product_id) }
    fn set_product_custom_values(&self, ctx: &Ctx, product_id: &Id, values: Vec<CustomValueInput>) -> ApiResult<Vec<CustomValue>> { custom_fields::set_product_custom_values(&self.db, ctx, product_id, values) }
    fn save_product_with_custom(&self, ctx: &Ctx, product: Product, values: Vec<CustomValueInput>) -> ApiResult<(Product, Vec<CustomValue>)> { custom_fields::save_product_with_custom(&self.db, ctx, product, values) }
    fn custom_values_for_products(&self, product_ids: Vec<Id>, field_ids: Vec<Id>) -> ApiResult<Vec<(Id, Vec<CustomValue>)>> { custom_fields::custom_values_for_products(&self.db, product_ids, field_ids) }
    fn product_pick_chips(&self, ctx: &Ctx, query: &str, product_ids: Vec<Id>) -> ApiResult<Vec<ProductPickInfo>> { custom_fields::product_pick_chips(&self.db, ctx, query, product_ids) }
    fn product_ids_matching(&self, ctx: &Ctx, query: &str, filter: &ProductFilter, max: u32) -> ApiResult<(Vec<Id>, u32)> { bulk::product_ids_matching(&self.db, ctx, query, filter, max) }
    fn bulk_stock_stores(&self, ctx: &Ctx) -> ApiResult<Vec<Store>> { bulk::bulk_stock_stores(&self.db, ctx) }
    fn bulk_edit_rows(&self, ctx: &Ctx, product_ids: Vec<Id>, columns: Vec<BulkEditColumn>, stock_store_id: &Id) -> ApiResult<Vec<BulkEditRow>> { bulk::bulk_edit_rows(&self.db, ctx, product_ids, columns, stock_store_id) }
    fn validate_bulk_changes(&self, ctx: &Ctx, request: &BulkEditRequest) -> ApiResult<Vec<BulkValidationError>> { bulk::validate_bulk_changes(&self.db, ctx, request) }
    fn save_bulk_changes(&self, ctx: &Ctx, request: BulkEditRequest) -> ApiResult<BulkEditBatch> { bulk::save_bulk_changes(&self.db, ctx, request) }
    fn bulk_set_value(&self, ctx: &Ctx, request: BulkSetRequest) -> ApiResult<BulkEditBatch> { bulk::bulk_set_value(&self.db, ctx, request) }
    fn bulk_edit_batches(&self, ctx: &Ctx, limit: u32, offset: u32) -> ApiResult<Vec<BulkEditBatch>> { bulk::bulk_edit_batches(&self.db, ctx, limit, offset) }
    fn bulk_edit_batch(&self, ctx: &Ctx, batch_id: &Id) -> ApiResult<BulkEditBatchDetail> { bulk::bulk_edit_batch(&self.db, ctx, batch_id) }
    fn plan_bulk_revert(&self, ctx: &Ctx, batch_id: &Id) -> ApiResult<RevertPlan> { bulk::plan_bulk_revert(&self.db, ctx, batch_id) }
    fn revert_bulk_batch(&self, ctx: &Ctx, batch_id: &Id, mode: RevertMode) -> ApiResult<BulkEditBatch> { bulk::revert_bulk_batch(&self.db, ctx, batch_id, mode) }
    fn import_products_run(&self, ctx: &Ctx, csv_path: &str, plan: ProductImportPlan) -> ApiResult<ProductImportResult> { bulk::import_products_run(&self.db, ctx, csv_path, plan) }
    fn check_product_import(&self, ctx: &Ctx, csv_path: &str, plan: &ProductImportPlan) -> ApiResult<ProductImportCheck> { bulk::check_product_import(&self.db, ctx, csv_path, plan) }
    fn export_products_csv(&self, ctx: &Ctx, path: &str, product_ids: Vec<Id>, template_only: bool) -> ApiResult<u32> { bulk::export_products_csv(&self.db, ctx, path, product_ids, template_only) }

    // Product photos.
    fn product_photos(&self, product_id: &Id) -> ApiResult<Vec<ProductPhoto>> { photos::product_photos(&self.db, self.photo_dir(), product_id) }
    fn add_product_photo(&self, ctx: &Ctx, product_id: &Id, source_path: &str) -> ApiResult<ProductPhoto> { photos::add_product_photo(&self.db, self.photo_dir(), ctx, product_id, source_path) }
    fn remove_product_photo(&self, ctx: &Ctx, photo_id: &Id) -> ApiResult<Vec<ProductPhoto>> { photos::remove_product_photo(&self.db, self.photo_dir(), ctx, photo_id) }
    fn set_main_product_photo(&self, ctx: &Ctx, photo_id: &Id) -> ApiResult<Vec<ProductPhoto>> { photos::set_main_product_photo(&self.db, self.photo_dir(), ctx, photo_id) }
    fn reorder_product_photos(&self, ctx: &Ctx, product_id: &Id, photo_ids: Vec<Id>) -> ApiResult<Vec<ProductPhoto>> { photos::reorder_product_photos(&self.db, self.photo_dir(), ctx, product_id, photo_ids) }
    fn main_photo_thumbs(&self, product_ids: Vec<Id>) -> ApiResult<Vec<(Id, String)>> { photos::main_photo_thumbs(&self.db, self.photo_dir(), product_ids) }
    fn import_photos_from_stocktake(&self, ctx: &Ctx, dir: &str) -> ApiResult<PhotoImportResult> { photos::import_photos_from_stocktake(&self.db, self.photo_dir(), ctx, dir) }
}
