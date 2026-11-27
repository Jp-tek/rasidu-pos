//! rasidu-store: SQLite implementation of `rasidu_api::Backend`.
//! This file only delegates. Do not put logic here.

mod admin;
mod catalog;
mod checkout;
pub mod db;
mod foundation;
mod import_export;
mod inventory;
mod parties;
mod promo;
mod purchase;
mod reports;
mod shift;
mod transfer;

use db::Db;
use rasidu_api::*;
use std::path::Path;

pub struct SqliteBackend {
    db: Db,
}

impl SqliteBackend {
    /// Opens (and creates or migrates) the database file.
    pub fn open(path: &Path) -> ApiResult<Self> {
        Ok(Self {
            db: Db::open(path)?,
        })
    }
    /// In-memory database for tests.
    pub fn open_in_memory() -> ApiResult<Self> {
        Ok(Self {
            db: Db::open_in_memory()?,
        })
    }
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
    fn return_purchase(&self, ctx: &Ctx, supplier_id: &Id, lines: Vec<(Id, Milli)>, reason: &str) -> ApiResult<LedgerEntry> { purchase::return_purchase(&self.db, ctx, supplier_id, lines, reason) }
    fn scan(&self, ctx: &Ctx, input: &str) -> ApiResult<ScanResult> { checkout::scan(&self.db, ctx, input) }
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
    fn dashboard(&self, ctx: &Ctx, store_id: Option<Id>) -> ApiResult<Dashboard> { reports::dashboard(&self.db, ctx, store_id) }
    fn report_list(&self) -> ApiResult<Vec<ReportInfo>> { reports::report_list(&self.db) }
    fn run_report(&self, ctx: &Ctx, query: &ReportQuery) -> ApiResult<ReportTable> { reports::run_report(&self.db, ctx, query) }
    fn export_report_csv(&self, ctx: &Ctx, query: &ReportQuery, path: &str) -> ApiResult<()> { reports::export_report_csv(&self.db, ctx, query, path) }
    fn import_preview(&self, kind: &str, csv_path: &str) -> ApiResult<ImportPreview> { import_export::import_preview(&self.db, kind, csv_path) }
    fn import_run(&self, ctx: &Ctx, kind: &str, csv_path: &str, mapping: Vec<(String, Option<usize>)>) -> ApiResult<ImportResult> { import_export::import_run(&self.db, ctx, kind, csv_path, mapping) }
    fn export_gstr1_json(&self, ctx: &Ctx, from: &str, to: &str, path: &str) -> ApiResult<()> { import_export::export_gstr1_json(&self.db, ctx, from, to, path) }
    fn export_tally_xml(&self, ctx: &Ctx, from: &str, to: &str, path: &str) -> ApiResult<()> { import_export::export_tally_xml(&self.db, ctx, from, to, path) }
}
