//! rasidu-api: the contract between the UI (`rasidu-app`) and the back end
//! (`rasidu-store`, `rasidu-sync`).
//!
//! Rules:
//! - Money is `Micros` (i64). 1 INR = 1_000_000 micros.
//! - Quantity is `Milli` (i64) in the base unit of the product. 1 unit = 1000.
//! - IDs are UUIDv7 strings. The client can make them.
//! - Dates are ISO-8601 strings. `YYYY-MM-DD` for dates, RFC 3339 UTC for instants.
//! - All `Backend` calls are blocking. The UI calls them from a worker thread.
//! - Each trait method has a default body that returns `ApiError::NotImplemented`.
//!   Only `rasidu-store` adds or changes items in this file.

use serde::{Deserialize, Serialize};

pub type Id = String;
pub type Micros = i64;
pub type Milli = i64;
pub const MICROS_PER_RUPEE: i64 = 1_000_000;
pub const MILLI_PER_UNIT: i64 = 1_000;

#[derive(Debug, Clone, thiserror::Error, Serialize, Deserialize, PartialEq)]
pub enum ApiError {
    #[error("not implemented")]
    NotImplemented,
    #[error("not found: {0}")]
    NotFound(String),
    #[error("{0}")]
    Validation(String),
    #[error("permission denied: {0}")]
    PermissionDenied(String),
    #[error("out of stock: {0}")]
    OutOfStock(String),
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("internal error: {0}")]
    Internal(String),
}
pub type ApiResult<T> = Result<T, ApiError>;
fn ni<T>() -> ApiResult<T> {
    Err(ApiError::NotImplemented)
}

/// Who does the action, and where.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Ctx {
    pub user_id: Id,
    pub store_id: Id,
    pub register_id: Option<Id>,
}

// ---------- Foundation ----------

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum BusinessProfile {
    #[default]
    General,
    Grocery,
    Pharmacy,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum RoleKind {
    Owner,
    Manager,
    #[default]
    Cashier,
    Accountant,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct FeatureFlags {
    pub batch_tracking: bool,
    pub expiry_tracking: bool,
    pub weighed_items: bool,
    pub pack_unit_conversion: bool,
    pub prescription_control: bool,
    pub mrp_enforced: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct OrgSettings {
    pub org_name: String,
    pub profile: BusinessProfile,
    pub flags: FeatureFlags,
    pub currency_code: String,
    pub timezone: String,
    /// Month in which the financial year starts. India: 4.
    pub fy_start_month: u8,
    /// Bill total rounding step in micros. 1_000_000 = nearest rupee. 0 = no rounding.
    pub rounding_step_micros: Micros,
    pub is_composition: bool,
    pub hsn_digits: u8,
    pub near_expiry_days: u32,
    /// Maximum manual discount for a cashier, in basis points (100 = 1%).
    pub cashier_discount_limit_bps: u32,
    pub allow_negative_stock: bool,
    pub shift_variance_threshold_micros: Micros,
    pub receipt_header: String,
    pub receipt_footer: String,
    /// UPI VPA for the dynamic QR (SELL-08).
    pub upi_vpa: String,
    pub color_scheme: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Store {
    pub id: Id,
    pub name: String,
    pub address: String,
    /// GST state code, two digits. Example: "36".
    pub state_code: String,
    pub gstin: String,
    pub drug_licence_nos: String,
    pub phone: String,
    pub bill_prefix: String,
    pub is_active: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Register {
    pub id: Id,
    pub store_id: Id,
    pub name: String,
    pub is_active: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct User {
    pub id: Id,
    pub name: String,
    pub username: String,
    pub role: RoleKind,
    pub store_ids: Vec<Id>,
    pub has_pin: bool,
    pub is_active: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct UserInput {
    pub id: Option<Id>,
    pub name: String,
    pub username: String,
    pub role: RoleKind,
    pub store_ids: Vec<Id>,
    /// `None` keeps the current value.
    pub password: Option<String>,
    pub pin: Option<String>,
    pub is_active: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct OnboardingInput {
    pub org_name: String,
    pub profile: BusinessProfile,
    pub store: Store,
    pub owner_name: String,
    pub owner_username: String,
    pub owner_password: String,
    pub owner_pin: String,
    pub load_demo_data: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Session {
    pub user: User,
    pub permissions: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct AuditEntry {
    pub id: Id,
    pub at: String,
    pub actor_name: String,
    pub entity: String,
    pub entity_id: Id,
    pub action: String,
    pub before_json: String,
    pub after_json: String,
}

// ---------- Catalog ----------

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Category {
    pub id: Id,
    pub name: String,
    pub parent_id: Option<Id>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Brand {
    pub id: Id,
    pub name: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct TaxRate {
    pub id: Id,
    pub name: String,
    /// Total GST rate in basis points. 18% = 1800.
    pub rate_bps: u32,
    /// Cess in basis points.
    pub cess_bps: u32,
    pub is_active: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct UnitConversion {
    /// Pack unit name. Example: "strip".
    pub unit: String,
    /// Quantity of base units in one pack unit, in milli. 1 strip = 10 tab = 10_000.
    pub base_qty: Milli,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Product {
    pub id: Id,
    pub name: String,
    pub sku: String,
    pub barcodes: Vec<String>,
    pub category_id: Option<Id>,
    pub brand_id: Option<Id>,
    pub hsn: String,
    pub tax_rate_id: Option<Id>,
    pub base_unit: String,
    pub conversions: Vec<UnitConversion>,
    pub mrp: Micros,
    /// Tax-inclusive selling price for one base unit.
    pub price: Micros,
    pub is_weighed: bool,
    /// PLU for scale barcodes (SELL-02).
    pub plu: String,
    pub reorder_level: Milli,
    /// Parent product when this row is a variant (CAT-02).
    pub variant_of: Option<Id>,
    // Pharmacy (CAT-05)
    pub schedule: String,
    pub generic_name: String,
    pub manufacturer: String,
    pub rack: String,
    pub is_active: bool,
    /// Read-only: stock on hand in the store of the `Ctx`.
    pub stock: Milli,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Lot {
    pub id: Id,
    pub store_id: Id,
    pub product_id: Id,
    pub batch_no: String,
    /// `YYYY-MM-DD` or empty.
    pub expiry: String,
    pub cost: Micros,
    pub mrp: Micros,
    pub price: Micros,
    pub qty: Milli,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct StockMovement {
    pub id: Id,
    pub at: String,
    pub lot_id: Id,
    pub product_name: String,
    pub batch_no: String,
    pub reason: String,
    pub qty_delta: Milli,
    pub ref_no: String,
    pub actor_name: String,
}

// ---------- Parties ----------

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Customer {
    pub id: Id,
    pub name: String,
    pub phone: String,
    pub gstin: String,
    pub state_code: String,
    pub address: String,
    pub credit_limit: Micros,
    pub price_list_id: Option<Id>,
    /// Read-only. Positive = the customer owes the shop.
    pub khata_balance: Micros,
    pub loyalty_points: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Supplier {
    pub id: Id,
    pub name: String,
    pub phone: String,
    pub gstin: String,
    pub state_code: String,
    pub address: String,
    /// Read-only. Positive = the shop owes the supplier.
    pub balance: Micros,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LedgerEntry {
    pub id: Id,
    pub at: String,
    pub kind: String,
    pub ref_no: String,
    pub debit: Micros,
    pub credit: Micros,
    pub balance: Micros,
    pub note: String,
}

// ---------- Purchases ----------

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PurchaseLineInput {
    pub product_id: Id,
    pub batch_no: String,
    pub expiry: String,
    pub qty: Milli,
    pub free_qty: Milli,
    /// Tax-exclusive cost for one base unit.
    pub rate: Micros,
    pub discount_bps: u32,
    pub mrp: Micros,
    pub price: Micros,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PurchaseInput {
    pub id: Option<Id>,
    /// `None` = opening stock (PUR-03).
    pub supplier_id: Option<Id>,
    pub invoice_no: String,
    pub invoice_date: String,
    pub lines: Vec<PurchaseLineInput>,
    /// Total on the supplier invoice, for the totals check (PUR-02).
    pub entered_total: Micros,
    pub paid: Micros,
    pub update_product_prices: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PurchaseSummary {
    pub id: Id,
    pub at: String,
    pub supplier_name: String,
    pub invoice_no: String,
    pub total: Micros,
    pub is_opening_stock: bool,
    pub line_count: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PurchaseLineDetail {
    pub product_id: Id,
    pub product_name: String,
    pub batch_no: String,
    pub expiry: String,
    pub qty: Milli,
    pub free_qty: Milli,
    /// Tax-exclusive cost for one base unit.
    pub rate: Micros,
    pub discount_bps: u32,
    /// GST plus cess in basis points.
    pub tax_rate_bps: u32,
    pub mrp: Micros,
    pub price: Micros,
    /// Tax-inclusive line total after discount.
    pub line_total: Micros,
}

/// One purchase bill with its lines.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PurchaseDetail {
    pub summary: PurchaseSummary,
    pub supplier_id: Option<Id>,
    pub invoice_date: String,
    pub lines: Vec<PurchaseLineDetail>,
    pub taxable_total: Micros,
    pub tax_total: Micros,
    pub paid: Micros,
}

// ---------- Checkout ----------

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum PaymentMode {
    #[default]
    Cash,
    Upi,
    Card,
    Khata,
    Voucher,
    Loyalty,
    CreditNote,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum Discount {
    #[default]
    None,
    /// Basis points. 500 = 5%.
    Percent(u32),
    Amount(Micros),
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct CartLineInput {
    /// Client line key. Stable across previews.
    pub key: String,
    pub product_id: Id,
    /// `None` = FEFO pick (INV-03).
    pub lot_id: Option<Id>,
    /// Quantity in base units.
    pub qty: Milli,
    /// Display unit. Empty = base unit.
    pub unit: String,
    pub discount: Discount,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Prescription {
    pub patient_name: String,
    pub doctor_name: String,
    pub doctor_reg_no: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct CartInput {
    pub lines: Vec<CartLineInput>,
    pub customer_id: Option<Id>,
    pub bill_discount: Discount,
    pub coupon_code: String,
    /// Buyer GSTIN makes a B2B tax invoice (SELL-11).
    pub buyer_gstin: String,
    /// Place of supply state code. Empty = store state.
    pub place_of_supply: String,
    pub prescription: Option<Prescription>,
    /// Manager who approved an over-limit discount, if any.
    pub approver_id: Option<Id>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PricedLine {
    pub key: String,
    pub product_id: Id,
    pub lot_id: Id,
    pub name: String,
    pub hsn: String,
    pub batch_no: String,
    pub expiry: String,
    pub qty: Milli,
    pub unit: String,
    pub mrp: Micros,
    /// Tax-inclusive unit price before discount.
    pub unit_price: Micros,
    pub discount: Micros,
    pub taxable: Micros,
    pub tax_rate_bps: u32,
    pub cgst: Micros,
    pub sgst: Micros,
    pub igst: Micros,
    pub cess: Micros,
    /// Tax-inclusive line total after discount.
    pub total: Micros,
    pub offers: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct CartPreview {
    pub lines: Vec<PricedLine>,
    pub subtotal: Micros,
    pub discount_total: Micros,
    pub taxable_total: Micros,
    pub tax_total: Micros,
    pub round_off: Micros,
    pub grand_total: Micros,
    pub item_count: u32,
    pub is_inter_state: bool,
    pub needs_prescription: bool,
    pub needs_customer: bool,
    pub applied_offers: Vec<String>,
    /// Errors that block completion. Empty = the sale can complete.
    pub blockers: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PaymentInput {
    pub mode: PaymentMode,
    pub amount: Micros,
    /// UPI/card reference, voucher code, or credit note number.
    pub reference: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Sale {
    pub id: Id,
    pub bill_no: String,
    pub at: String,
    pub store_id: Id,
    pub cashier_name: String,
    pub customer: Option<Customer>,
    /// "TAX_INVOICE" or "BILL_OF_SUPPLY".
    pub invoice_type: String,
    /// "POSTED" or "VOIDED".
    pub status: String,
    pub buyer_gstin: String,
    pub place_of_supply: String,
    pub prescription: Option<Prescription>,
    pub preview: CartPreview,
    pub payments: Vec<PaymentInput>,
    pub change_due: Micros,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SaleSummary {
    pub id: Id,
    pub bill_no: String,
    pub at: String,
    pub customer_name: String,
    pub cashier_name: String,
    pub total: Micros,
    pub status: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct HeldSale {
    pub id: Id,
    pub label: String,
    pub at: String,
    pub cart: CartInput,
    pub total: Micros,
}

/// Result of the universal input (SELL-01, SELL-02).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ScanResult {
    /// Matches, best first. An exact barcode match gives one item.
    pub products: Vec<Product>,
    /// Quantity from `qty*code` or a scale barcode. Default 1000.
    pub qty: Milli,
    pub is_exact: bool,
}

// ---------- Register ----------

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ModeTotal {
    pub mode: PaymentMode,
    pub expected: Micros,
    pub counted: Micros,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Shift {
    pub id: Id,
    pub register_id: Id,
    pub register_name: String,
    pub cashier_name: String,
    pub opened_at: String,
    pub closed_at: Option<String>,
    pub opening_cash: Micros,
    pub cash_in: Micros,
    pub cash_out: Micros,
    pub sales_total: Micros,
    pub returns_total: Micros,
    pub bill_count: u32,
    pub totals: Vec<ModeTotal>,
    pub variance: Micros,
    /// Number of returns (credit notes) in the shift.
    #[serde(default)]
    pub return_count: u32,
    /// Sum of the discounts of the posted bills of the shift.
    #[serde(default)]
    pub discount_total: Micros,
    /// Sum of the tax of the posted bills of the shift.
    #[serde(default)]
    pub tax_total: Micros,
    /// Number of posted bills for each payment mode. A bill with a split payment counts in each of its modes.
    #[serde(default)]
    pub mode_counts: Vec<ModeCount>,
    /// Set by `Backend::shift_close_preview`. True = the variance is above the limit and the user in the `Ctx`
    /// cannot approve it. Get a manager PIN (`verify_manager_pin`) and give the manager id to `close_shift`.
    #[serde(default)]
    pub needs_approval: bool,
}

/// Bills for one payment mode in a shift.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ModeCount {
    pub mode: PaymentMode,
    pub count: u32,
}

// ---------- Returns ----------

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ReturnLineInput {
    /// `PricedLine.key` of the original sale line.
    pub sale_line_key: String,
    pub qty: Milli,
    pub to_damage: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ReturnInput {
    pub sale_id: Id,
    pub lines: Vec<ReturnLineInput>,
    pub refund_mode: PaymentMode,
    pub reason: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SaleReturn {
    pub id: Id,
    pub credit_note_no: String,
    pub at: String,
    pub sale_bill_no: String,
    pub refund_mode: PaymentMode,
    pub total: Micros,
    pub lines: Vec<PricedLine>,
    /// How the refund was given. Value that the customer paid with khata, a voucher, or points
    /// goes back to that tender first. The remainder goes to `refund_mode`.
    #[serde(default)]
    pub refunds: Vec<PaymentInput>,
}

// ---------- Offers, price lists, loyalty, vouchers ----------

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Offer {
    pub id: Id,
    pub name: String,
    /// "PERCENT" | "AMOUNT" | "BUY_X_GET_Y" | "BILL_PERCENT" | "BILL_AMOUNT".
    pub kind: String,
    /// "PRODUCT" | "CATEGORY" | "BRAND" | "BILL".
    pub scope: String,
    pub scope_id: Option<Id>,
    pub value_bps: u32,
    pub value_amount: Micros,
    pub buy_qty: Milli,
    pub get_qty: Milli,
    pub min_bill: Micros,
    pub valid_from: String,
    pub valid_to: String,
    pub priority: i32,
    pub is_stackable: bool,
    pub is_active: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PriceList {
    pub id: Id,
    pub name: String,
    pub store_id: Option<Id>,
    pub is_active: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PriceListItem {
    pub product_id: Id,
    pub product_name: String,
    pub price: Micros,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Coupon {
    pub id: Id,
    pub code: String,
    pub discount: Discount,
    pub min_bill: Micros,
    pub valid_from: String,
    pub valid_to: String,
    pub max_uses: u32,
    pub used: u32,
    pub is_active: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct GiftVoucher {
    pub id: Id,
    pub code: String,
    pub initial: Micros,
    pub balance: Micros,
    pub issued_at: String,
    pub is_active: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LoyaltySettings {
    pub is_enabled: bool,
    /// Points for each 100 rupees of bill value.
    pub points_per_100: u32,
    /// Value of one point in micros.
    pub point_value: Micros,
    pub min_redeem_points: u32,
}

// ---------- Transfers ----------

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct TransferLine {
    pub lot_id: Id,
    pub product_name: String,
    pub batch_no: String,
    pub qty: Milli,
    pub received_qty: Milli,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct StockTransfer {
    pub id: Id,
    pub transfer_no: String,
    pub at: String,
    pub from_store_id: Id,
    pub to_store_id: Id,
    /// "IN_TRANSIT" | "RECEIVED".
    pub status: String,
    pub lines: Vec<TransferLine>,
    pub note: String,
}

// ---------- Reports ----------

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ReportColumn {
    pub title: String,
    /// "text" | "money" | "qty" | "number" | "date".
    pub kind: String,
}

/// A generic report. The UI draws all reports with one table view.
/// Cell values are display-ready strings.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ReportTable {
    pub title: String,
    pub columns: Vec<ReportColumn>,
    pub rows: Vec<Vec<String>>,
    pub totals: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ReportInfo {
    /// Example: "sales_by_day", "stock_on_hand", "gst_summary".
    pub key: String,
    pub title: String,
    pub group: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ReportQuery {
    pub key: String,
    pub from: String,
    pub to: String,
    /// `None` = all stores the user can see.
    pub store_id: Option<Id>,
    pub party_id: Option<Id>,
    pub product_id: Option<Id>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Dashboard {
    pub sales_total: Micros,
    pub bill_count: u32,
    pub average_bill: Micros,
    pub mode_split: Vec<ModeTotal>,
    pub low_stock_count: u32,
    pub expiring_count: u32,
    pub khata_outstanding: Micros,
    /// (label, total) for the last 7 days.
    pub week_sales: Vec<(String, Micros)>,
    pub top_products: Vec<(String, Micros)>,
}

// ---------- Import / export ----------

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ImportPreview {
    pub headers: Vec<String>,
    pub sample_rows: Vec<Vec<String>>,
    /// Target field -> column index guess.
    pub suggested_mapping: Vec<(String, Option<usize>)>,
    pub target_fields: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ImportResult {
    pub imported: u32,
    pub skipped: u32,
    /// (row number, message).
    pub errors: Vec<(u32, String)>,
}

/// The back end. `rasidu-store` implements it on SQLite.
#[allow(unused_variables)]
pub trait Backend: Send + Sync {
    // Foundation
    fn is_onboarded(&self) -> ApiResult<bool> {
        ni()
    }
    fn onboard(&self, input: OnboardingInput) -> ApiResult<Session> {
        ni()
    }
    fn login(&self, username: &str, password: &str) -> ApiResult<Session> {
        ni()
    }
    /// PIN quick-switch on a register (FND-04).
    fn login_pin(&self, user_id: &Id, pin: &str) -> ApiResult<Session> {
        ni()
    }
    /// Checks a manager PIN for an approval. Returns the approver.
    fn verify_manager_pin(&self, store_id: &Id, pin: &str) -> ApiResult<User> {
        ni()
    }
    fn settings(&self) -> ApiResult<OrgSettings> {
        ni()
    }
    fn save_settings(&self, ctx: &Ctx, settings: OrgSettings) -> ApiResult<()> {
        ni()
    }
    fn stores(&self) -> ApiResult<Vec<Store>> {
        ni()
    }
    fn save_store(&self, ctx: &Ctx, store: Store) -> ApiResult<Store> {
        ni()
    }
    fn registers(&self, store_id: &Id) -> ApiResult<Vec<Register>> {
        ni()
    }
    fn save_register(&self, ctx: &Ctx, register: Register) -> ApiResult<Register> {
        ni()
    }
    fn users(&self) -> ApiResult<Vec<User>> {
        ni()
    }
    fn save_user(&self, ctx: &Ctx, user: UserInput) -> ApiResult<User> {
        ni()
    }
    fn audit_log(
        &self,
        ctx: &Ctx,
        entity: &str,
        limit: u32,
        offset: u32,
    ) -> ApiResult<Vec<AuditEntry>> {
        ni()
    }
    /// Copies the database to `path` (safe online backup).
    fn backup_to(&self, ctx: &Ctx, path: &str) -> ApiResult<()> {
        ni()
    }
    /// Checks lot quantity = sum of movements and ledger balances (INV-02). Returns problems.
    fn integrity_check(&self) -> ApiResult<Vec<String>> {
        ni()
    }

    // Catalog
    fn categories(&self) -> ApiResult<Vec<Category>> {
        ni()
    }
    fn save_category(&self, ctx: &Ctx, category: Category) -> ApiResult<Category> {
        ni()
    }
    fn brands(&self) -> ApiResult<Vec<Brand>> {
        ni()
    }
    fn save_brand(&self, ctx: &Ctx, brand: Brand) -> ApiResult<Brand> {
        ni()
    }
    fn tax_rates(&self) -> ApiResult<Vec<TaxRate>> {
        ni()
    }
    fn save_tax_rate(&self, ctx: &Ctx, rate: TaxRate) -> ApiResult<TaxRate> {
        ni()
    }
    fn search_products(
        &self,
        ctx: &Ctx,
        query: &str,
        limit: u32,
        offset: u32,
    ) -> ApiResult<Vec<Product>> {
        ni()
    }
    fn product(&self, ctx: &Ctx, id: &Id) -> ApiResult<Product> {
        ni()
    }
    fn save_product(&self, ctx: &Ctx, product: Product) -> ApiResult<Product> {
        ni()
    }

    // Inventory
    fn lots(&self, ctx: &Ctx, product_id: &Id) -> ApiResult<Vec<Lot>> {
        ni()
    }
    fn adjust_stock(
        &self,
        ctx: &Ctx,
        lot_id: &Id,
        qty_delta: Milli,
        reason: &str,
    ) -> ApiResult<Lot> {
        ni()
    }
    fn stock_movements(
        &self,
        ctx: &Ctx,
        product_id: &Id,
        limit: u32,
    ) -> ApiResult<Vec<StockMovement>> {
        ni()
    }

    // Parties
    fn search_customers(&self, query: &str, limit: u32) -> ApiResult<Vec<Customer>> {
        ni()
    }
    fn save_customer(&self, ctx: &Ctx, customer: Customer) -> ApiResult<Customer> {
        ni()
    }
    fn customer_ledger(
        &self,
        customer_id: &Id,
        from: &str,
        to: &str,
    ) -> ApiResult<Vec<LedgerEntry>> {
        ni()
    }
    /// Records a khata collection (KHT-02).
    fn collect_khata(
        &self,
        ctx: &Ctx,
        customer_id: &Id,
        payment: PaymentInput,
        note: &str,
    ) -> ApiResult<LedgerEntry> {
        ni()
    }
    /// One customer with the khata balance and the loyalty points.
    fn customer(&self, id: &Id) -> ApiResult<Customer> {
        ni()
    }
    fn search_suppliers(&self, query: &str, limit: u32) -> ApiResult<Vec<Supplier>> {
        ni()
    }
    fn save_supplier(&self, ctx: &Ctx, supplier: Supplier) -> ApiResult<Supplier> {
        ni()
    }
    fn supplier_ledger(
        &self,
        supplier_id: &Id,
        from: &str,
        to: &str,
    ) -> ApiResult<Vec<LedgerEntry>> {
        ni()
    }
    fn pay_supplier(
        &self,
        ctx: &Ctx,
        supplier_id: &Id,
        payment: PaymentInput,
        note: &str,
    ) -> ApiResult<LedgerEntry> {
        ni()
    }

    // Purchases
    fn save_purchase(&self, ctx: &Ctx, purchase: PurchaseInput) -> ApiResult<PurchaseSummary> {
        ni()
    }
    fn purchases(
        &self,
        ctx: &Ctx,
        from: &str,
        to: &str,
        limit: u32,
    ) -> ApiResult<Vec<PurchaseSummary>> {
        ni()
    }
    /// One purchase bill of the store of the `Ctx`, with its lines.
    fn purchase(&self, ctx: &Ctx, id: &Id) -> ApiResult<PurchaseDetail> {
        ni()
    }
    /// Returns lots to the supplier and makes a debit note (SUP-02). Lines: (lot_id, qty).
    fn return_purchase(
        &self,
        ctx: &Ctx,
        supplier_id: &Id,
        lines: Vec<(Id, Milli)>,
        reason: &str,
    ) -> ApiResult<LedgerEntry> {
        ni()
    }

    // Checkout
    fn scan(&self, ctx: &Ctx, input: &str) -> ApiResult<ScanResult> {
        ni()
    }
    fn preview_cart(&self, ctx: &Ctx, cart: &CartInput) -> ApiResult<CartPreview> {
        ni()
    }
    /// Posts the sale in one transaction. `idempotency_key` makes a retry safe.
    fn complete_sale(
        &self,
        ctx: &Ctx,
        cart: &CartInput,
        payments: Vec<PaymentInput>,
        idempotency_key: &str,
    ) -> ApiResult<Sale> {
        ni()
    }
    fn hold_sale(&self, ctx: &Ctx, label: &str, cart: &CartInput) -> ApiResult<HeldSale> {
        ni()
    }
    fn held_sales(&self, ctx: &Ctx) -> ApiResult<Vec<HeldSale>> {
        ni()
    }
    /// Removes the held sale and returns its cart.
    fn resume_sale(&self, ctx: &Ctx, held_id: &Id) -> ApiResult<CartInput> {
        ni()
    }
    fn sale(&self, id: &Id) -> ApiResult<Sale> {
        ni()
    }
    fn search_sales(
        &self,
        ctx: &Ctx,
        query: &str,
        from: &str,
        to: &str,
        limit: u32,
    ) -> ApiResult<Vec<SaleSummary>> {
        ni()
    }
    fn void_sale(&self, ctx: &Ctx, sale_id: &Id, reason: &str) -> ApiResult<Sale> {
        ni()
    }
    fn return_sale(&self, ctx: &Ctx, input: ReturnInput) -> ApiResult<SaleReturn> {
        ni()
    }
    /// `upi://pay?...` string for the QR (SELL-08).
    fn upi_uri(&self, ctx: &Ctx, amount: Micros, note: &str) -> ApiResult<String> {
        ni()
    }

    // Register
    fn open_shift(&self, ctx: &Ctx, opening_cash: Micros) -> ApiResult<Shift> {
        ni()
    }
    fn current_shift(&self, ctx: &Ctx) -> ApiResult<Option<Shift>> {
        ni()
    }
    fn cash_movement(
        &self,
        ctx: &Ctx,
        amount: Micros,
        is_in: bool,
        reason: &str,
    ) -> ApiResult<Shift> {
        ni()
    }
    fn close_shift(
        &self,
        ctx: &Ctx,
        counted: Vec<ModeTotal>,
        approver_id: Option<Id>,
    ) -> ApiResult<Shift> {
        ni()
    }
    /// Shows the result of a close without closing: expected, counted, and variance for the open shift.
    /// `Shift.needs_approval` = true means that `close_shift` fails without the id of a manager in `approver_id`.
    fn shift_close_preview(&self, ctx: &Ctx, counted: Vec<ModeTotal>) -> ApiResult<Shift> {
        ni()
    }
    fn shifts(&self, ctx: &Ctx, limit: u32) -> ApiResult<Vec<Shift>> {
        ni()
    }

    // Offers, price lists, loyalty, vouchers
    fn offers(&self) -> ApiResult<Vec<Offer>> {
        ni()
    }
    fn save_offer(&self, ctx: &Ctx, offer: Offer) -> ApiResult<Offer> {
        ni()
    }
    fn price_lists(&self) -> ApiResult<Vec<PriceList>> {
        ni()
    }
    fn save_price_list(&self, ctx: &Ctx, list: PriceList) -> ApiResult<PriceList> {
        ni()
    }
    fn price_list_items(&self, list_id: &Id) -> ApiResult<Vec<PriceListItem>> {
        ni()
    }
    fn set_price_list_item(
        &self,
        ctx: &Ctx,
        list_id: &Id,
        product_id: &Id,
        price: Option<Micros>,
    ) -> ApiResult<()> {
        ni()
    }
    fn coupons(&self) -> ApiResult<Vec<Coupon>> {
        ni()
    }
    fn save_coupon(&self, ctx: &Ctx, coupon: Coupon) -> ApiResult<Coupon> {
        ni()
    }
    fn gift_vouchers(&self) -> ApiResult<Vec<GiftVoucher>> {
        ni()
    }
    fn issue_gift_voucher(&self, ctx: &Ctx, code: &str, amount: Micros) -> ApiResult<GiftVoucher> {
        ni()
    }
    fn loyalty_settings(&self) -> ApiResult<LoyaltySettings> {
        ni()
    }
    fn save_loyalty_settings(&self, ctx: &Ctx, settings: LoyaltySettings) -> ApiResult<()> {
        ni()
    }

    // Transfers
    fn create_transfer(
        &self,
        ctx: &Ctx,
        to_store_id: &Id,
        lines: Vec<(Id, Milli)>,
        note: &str,
    ) -> ApiResult<StockTransfer> {
        ni()
    }
    fn transfers(&self, ctx: &Ctx, limit: u32) -> ApiResult<Vec<StockTransfer>> {
        ni()
    }
    /// Lines: (lot_id, received qty).
    fn receive_transfer(
        &self,
        ctx: &Ctx,
        transfer_id: &Id,
        received: Vec<(Id, Milli)>,
        note: &str,
    ) -> ApiResult<StockTransfer> {
        ni()
    }

    // Reports and dashboard
    fn dashboard(&self, ctx: &Ctx, store_id: Option<Id>) -> ApiResult<Dashboard> {
        ni()
    }
    fn report_list(&self) -> ApiResult<Vec<ReportInfo>> {
        ni()
    }
    fn run_report(&self, ctx: &Ctx, query: &ReportQuery) -> ApiResult<ReportTable> {
        ni()
    }
    /// Writes a report to a CSV file (RPT-05).
    fn export_report_csv(&self, ctx: &Ctx, query: &ReportQuery, path: &str) -> ApiResult<()> {
        ni()
    }

    // Import / export
    /// `kind`: "products" | "opening_stock" | "customers" | "suppliers".
    fn import_preview(&self, kind: &str, csv_path: &str) -> ApiResult<ImportPreview> {
        ni()
    }
    fn import_run(
        &self,
        ctx: &Ctx,
        kind: &str,
        csv_path: &str,
        mapping: Vec<(String, Option<usize>)>,
    ) -> ApiResult<ImportResult> {
        ni()
    }
    /// GSTR-1 JSON for a period (INT-03).
    fn export_gstr1_json(&self, ctx: &Ctx, from: &str, to: &str, path: &str) -> ApiResult<()> {
        ni()
    }
    /// Tally XML vouchers for a period (INT-04).
    fn export_tally_xml(&self, ctx: &Ctx, from: &str, to: &str, path: &str) -> ApiResult<()> {
        ni()
    }
}

// ---------- Sync ----------

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum SyncDbKind {
    #[default]
    Postgres,
    MySql,
    MongoDb,
    SqlServer,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub enum SyncSchedule {
    #[default]
    Manual,
    /// Minimum 5.
    EveryMinutes(u32),
    EveryHours(u32),
    /// Local time "HH:MM".
    Daily(String),
    /// Weekday 0 = Monday … 6 = Sunday, local time "HH:MM".
    Weekly(u8, String),
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SyncConnection {
    pub id: Id,
    pub name: String,
    pub kind: SyncDbKind,
    /// Connection URL. The sync crate keeps it in the OS keychain, not in a file.
    /// On read, the password part is masked.
    pub url: String,
    pub schedule: SyncSchedule,
    /// The user gave consent to send data to this database. No consent = no sync.
    pub has_consent: bool,
    pub is_enabled: bool,
    pub last_sync_at: Option<String>,
    pub last_status: String,
    pub pending_changes: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SyncReport {
    pub connection_id: Id,
    pub started_at: String,
    pub finished_at: String,
    pub pushed: u64,
    pub is_ok: bool,
    pub message: String,
}

/// Sync control surface. `rasidu-sync` implements it.
#[allow(unused_variables)]
pub trait SyncControl: Send + Sync {
    fn connections(&self) -> ApiResult<Vec<SyncConnection>> {
        ni()
    }
    fn save_connection(&self, connection: SyncConnection) -> ApiResult<SyncConnection> {
        ni()
    }
    fn remove_connection(&self, id: &Id) -> ApiResult<()> {
        ni()
    }
    fn test_connection(&self, kind: SyncDbKind, url: &str) -> ApiResult<String> {
        ni()
    }
    fn sync_now(&self, id: &Id) -> ApiResult<SyncReport> {
        ni()
    }
    fn history(&self, id: &Id, limit: u32) -> ApiResult<Vec<SyncReport>> {
        ni()
    }
}
