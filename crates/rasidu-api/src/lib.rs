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
    /// The custom field (key) that the "#" prefix and the Drug code search mode use.
    /// `None` = automatic: the active field with the key `custom.drug_code`, if there is one.
    /// `Some("")` = no code field. `Some(key)` = that field; it must be an active text or number field,
    /// else there is no code field.
    #[serde(default)]
    pub search_code_field: Option<String>,
    /// "Start bill lines in the pack unit". On: a product with an empty `Product::default_unit` starts a new
    /// bill line in its pack unit (`rasidu_core::units::pack_unit`). Off (default): such a product starts in
    /// the base unit.
    #[serde(default)]
    pub start_in_pack_unit: bool,
    /// The checkout search modes that F3 and the pill click skip. `All` is never skipped.
    /// Empty (default) = all modes show. The "#" prefix works also when `DrugCode` is skipped.
    #[serde(default)]
    pub search_hidden_modes: Vec<SearchMode>,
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
    /// Unit of a new bill line. Empty = follow `OrgSettings::start_in_pack_unit`. Else the base unit or the
    /// unit of one of `conversions`. Prices, stock and lots stay in the base unit.
    #[serde(default)]
    pub default_unit: String,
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

/// One item of a supplier file that the purchase import looks for.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PurchaseProductQuery {
    /// Barcode or SKU. Can be empty.
    pub code: String,
    /// Product name. Can be empty.
    pub name: String,
}

/// The product that a `PurchaseProductQuery` found.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PurchaseProductMatch {
    pub product: Product,
    /// `true` = the code found the product. `false` = the name found it.
    pub by_code: bool,
}

/// The column mapping of the purchase import for one supplier.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PurchaseImportMap {
    /// (header text in the file, field key). The key "skip" = the column is not imported.
    pub columns: Vec<(String, String)>,
    /// `true` = the quantities in the file are packs. `false` = the smallest unit.
    pub qty_per_pack: bool,
    /// `true` = the rate, the MRP and the selling price in the file are for one pack.
    pub rate_per_pack: bool,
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
    /// Quantity in base units.
    pub qty: Milli,
    /// Unit that the cashier sold in. The base unit, or a pack unit.
    pub unit: String,
    /// Base quantity of one `unit`, in milli. 0 = `unit` is the base unit (or the value is not known).
    #[serde(default)]
    pub unit_qty: Milli,
    /// Base unit of the product. Empty in old data.
    #[serde(default)]
    pub base_unit: String,
    pub mrp: Micros,
    /// Tax-inclusive price of one base unit, before discount.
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

impl PricedLine {
    /// `true` when the line sold a whole or a decimal number of a pack unit with a known size.
    /// Example: 10 or 15 tablets in a strip of 10 (1 or 1.5 strip). Not 1 tablet in a strip of 15.
    pub fn is_pack(&self) -> bool {
        self.unit_qty > 0
            && self.unit_qty != 1000
            && ((self.qty as i128) * 1000) % (self.unit_qty as i128) == 0
    }

    /// Quantity in `shown_unit`, in milli. Example: 10_000 base milli in a strip of 10 = 1_000 (1 strip).
    pub fn shown_qty(&self) -> Milli {
        if self.is_pack() {
            ((self.qty as i128) * 1000 / (self.unit_qty as i128)) as Milli
        } else {
            self.qty
        }
    }

    /// Unit of `shown_qty`: `unit` for a pack line, else the base unit.
    pub fn shown_unit(&self) -> &str {
        if self.is_pack() || self.base_unit.is_empty() {
            &self.unit
        } else {
            &self.base_unit
        }
    }

    /// Price of one `shown_unit`. Example: 5.00 for one tablet = 50.00 for a strip of 10.
    pub fn shown_unit_price(&self) -> Micros {
        if self.is_pack() {
            ((self.unit_price as i128) * (self.unit_qty as i128) / 1000) as Micros
        } else {
            self.unit_price
        }
    }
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
    /// The products in `products` that are an exact match of the text: the code field value, a barcode, or
    /// the SKU is equal to the text. In the order of `products`. The pick list shows `ExactHit::chip`.
    #[serde(default)]
    pub exact: Vec<ExactHit>,
}

impl ScanResult {
    /// The product that a scanner label gives: the first product when `is_exact`, else the product of the
    /// first barcode or SKU exact hit. A code field hit alone is not a scan. `None` = no such product.
    pub fn scanned(&self) -> Option<&Product> {
        if self.is_exact {
            return self.products.first();
        }
        let hit = self
            .exact
            .iter()
            .find(|h| matches!(h.kind, ExactKind::Barcode | ExactKind::Sku))?;
        self.products.iter().find(|p| p.id == hit.product_id)
    }

    /// True when the text is a code field value of one product and the barcode or SKU of a different
    /// product. Then a scan must not add a product without a choice of the user.
    pub fn is_ambiguous(&self) -> bool {
        let code = self.exact.iter().any(|h| h.kind == ExactKind::CodeField);
        let scan = self
            .exact
            .iter()
            .any(|h| matches!(h.kind, ExactKind::Barcode | ExactKind::Sku));
        code && scan
    }
}

/// Search mode of the checkout input. `All` is the universal input (`Backend::scan`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash, Default)]
pub enum SearchMode {
    /// Barcode, SKU, name, generic name and searchable custom values. A text of digits only puts the
    /// exact matches of the code field, the barcode and the SKU first.
    #[default]
    All,
    /// The value of the code field (`SearchFields::code`): the exact value first, then the values that
    /// start with the text. No code field = no result.
    DrugCode,
    /// The product name only.
    Name,
    /// The generic name, and the value of the salt field (`SearchFields::salt`).
    Salt,
    /// The start of a barcode or of the SKU.
    BarcodeSku,
}

/// Why a product is an exact match of the search text.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum ExactKind {
    /// The value of the code field is equal to the text.
    #[default]
    CodeField,
    /// A barcode is equal to the text.
    Barcode,
    /// The SKU is equal to the text (no case).
    Sku,
}

/// One exact match of the search text.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ExactHit {
    pub product_id: Id,
    pub kind: ExactKind,
    /// The text for the pick list: "Drug code 145", "Barcode 145", "SKU 145".
    pub chip: String,
}

/// The custom fields that the checkout search modes use. Active fields only.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SearchFields {
    /// The code field of `OrgSettings::search_code_field` (text or number). `None` = no Drug code mode.
    pub code: Option<CustomFieldDef>,
    /// The field with the key `custom.salt_name`, else the field with the label "Salt name" (no case).
    pub salt: Option<CustomFieldDef>,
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
/// Sales totals of one store for a period of bill dates.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SalesSummary {
    /// Posted bills. A cancelled bill does not count.
    pub bill_count: u32,
    /// Bill totals before returns, tax included.
    pub sales_total: Micros,
    pub discount_total: Micros,
    pub tax_total: Micros,
    /// Credit notes with a return date in the period.
    pub returns_total: Micros,
    pub return_count: u32,
    /// Payments on the posted bills of the period, net of change, largest first.
    pub payments: Vec<(PaymentMode, Micros)>,
}

// ---------- Import / export ----------

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ImportPreview {
    pub headers: Vec<String>,
    pub sample_rows: Vec<Vec<String>>,
    /// Target field -> column index guess.
    pub suggested_mapping: Vec<(String, Option<usize>)>,
    pub target_fields: Vec<String>,
    /// Kind "products" only: the columns that are not standard fields (custom field columns).
    pub custom_columns: Vec<ImportCustomColumn>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ImportResult {
    pub imported: u32,
    pub skipped: u32,
    /// (row number, message).
    pub errors: Vec<(u32, String)>,
}

// ---------- Operations (agent S2/B2): stock take, purchase orders, expiry returns, bill edit ----------

/// Input for a new stock take. `scope`: "ALL" | "CATEGORY" (scope_value = category id) | "LOCATION" (scope_value = rack text prefix).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct StockTakeInput {
    pub scope: String,
    pub scope_value: String,
    pub note: String,
}

/// A stock take session. `status`: "DRAFT" | "COUNTING" | "REVIEW" | "POSTED" | "CANCELLED".
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct StockTake {
    pub id: Id,
    pub take_no: String,
    pub store_id: Id,
    pub status: String,
    pub scope: String,
    pub scope_value: String,
    pub note: String,
    pub created_at: String,
    pub created_by_name: String,
    pub started_at: Option<String>,
    pub posted_at: Option<String>,
    pub line_count: u32,
    pub counted_count: u32,
    pub recount_count: u32,
    /// Counted lines with a difference.
    pub variance_count: u32,
    /// Sum of (counted - expected) x cost of the counted lines. Negative = loss.
    pub variance_value: Micros,
}

/// One lot in a stock take. `expected_qty` is the snapshot at the start.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct StockTakeLine {
    pub id: Id,
    pub lot_id: Id,
    pub product_id: Id,
    pub product_name: String,
    pub sku: String,
    pub rack: String,
    pub batch_no: String,
    pub expiry: String,
    pub cost: Micros,
    pub expected_qty: Milli,
    pub counted_qty: Option<Milli>,
    /// counted - expected. 0 when not counted.
    pub variance_qty: Milli,
    pub variance_value: Micros,
    pub counted_by_name: String,
    pub counted_at: Option<String>,
    pub needs_recount: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct StockTakeDetail {
    pub take: StockTake,
    pub lines: Vec<StockTakeLine>,
}

/// One count entry. Give `lot_id`, or `code` (barcode, SKU, or product id) for a product with one lot in the take.
/// `add` = true adds `qty` to the current count (scan mode); false sets the count.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct StockCountInput {
    pub lot_id: Option<Id>,
    pub code: String,
    pub qty: Milli,
    pub add: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PurchaseOrderLineInput {
    pub product_id: Id,
    pub qty: Milli,
    /// Expected tax-exclusive rate for one base unit.
    pub rate: Micros,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PurchaseOrderInput {
    /// `None` = new order. Only a DRAFT order can change.
    pub id: Option<Id>,
    pub supplier_id: Id,
    pub expected_date: String,
    pub note: String,
    pub lines: Vec<PurchaseOrderLineInput>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PurchaseOrderLine {
    pub product_id: Id,
    pub product_name: String,
    pub sku: String,
    pub unit: String,
    pub qty: Milli,
    pub rate: Micros,
    /// Quantity on the linked purchase bills (paid plus free).
    pub received_qty: Milli,
    /// qty x rate, tax-exclusive.
    pub amount: Micros,
}

/// `status`: "DRAFT" | "SENT" | "PARTIAL" | "RECEIVED" | "CANCELLED" | "CLOSED".
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PurchaseOrder {
    pub id: Id,
    pub po_no: String,
    pub store_id: Id,
    pub supplier_id: Id,
    pub supplier_name: String,
    pub status: String,
    pub order_date: String,
    pub expected_date: String,
    pub note: String,
    pub lines: Vec<PurchaseOrderLine>,
    pub total: Micros,
    pub purchase_ids: Vec<Id>,
}

/// A product at or below its reorder level.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ReorderSuggestion {
    pub product_id: Id,
    pub product_name: String,
    pub sku: String,
    pub unit: String,
    pub stock: Milli,
    pub reorder_level: Milli,
    pub sold_30d: Milli,
    /// Quantity on open purchase orders that is not received yet.
    pub on_order: Milli,
    pub suggested_qty: Milli,
    /// Supplier of the last purchase of the product.
    pub supplier_id: Option<Id>,
    pub supplier_name: String,
    pub last_rate: Micros,
}

/// One chosen suggestion line for `create_purchase_orders`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ReorderPick {
    pub product_id: Id,
    pub supplier_id: Id,
    pub qty: Milli,
    pub rate: Micros,
}

/// A lot that expires soon or is expired, with the supplier of the purchase that made it.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ExpiryLot {
    pub lot_id: Id,
    pub product_id: Id,
    pub product_name: String,
    pub batch_no: String,
    pub expiry: String,
    /// Negative = expired that many days ago.
    pub days_left: i64,
    pub qty: Milli,
    pub cost: Micros,
    /// qty x cost.
    pub value: Micros,
    pub supplier_id: Option<Id>,
    pub supplier_name: String,
    pub purchase_invoice_no: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SupplierReturnLine {
    pub lot_id: Id,
    pub product_name: String,
    pub batch_no: String,
    pub expiry: String,
    pub qty: Milli,
    pub total: Micros,
}

/// A return to a supplier (debit note) with the credit that the supplier gave for it.
/// `status`: "OPEN" (credit_received < total) | "SETTLED".
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SupplierReturn {
    pub id: Id,
    pub debit_note_no: String,
    pub at: String,
    pub supplier_id: Id,
    pub supplier_name: String,
    pub reason: String,
    pub total: Micros,
    pub credit_received: Micros,
    pub status: String,
    pub lines: Vec<SupplierReturnLine>,
}

/// Credit from the supplier for a return. `mode`: "CREDIT_NOTE" (adjusted in the ledger) | "REFUND" (money received).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SupplierCreditInput {
    pub purchase_return_id: Id,
    pub amount: Micros,
    pub mode: String,
    pub reference: String,
    pub note: String,
}

/// One line of an edited bill. `origin_key` = `PricedLine.key` of the bill line it replaces; `None` = a new line.
/// A retained line (same origin key, product, and lot) keeps its price and tax rate (bill clock).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SaleEditLineInput {
    pub origin_key: Option<String>,
    pub product_id: Id,
    /// `None` = keep the lot of the origin line, or FEFO for a new line.
    pub lot_id: Option<Id>,
    pub qty: Milli,
    pub unit: String,
    pub discount: Discount,
}

/// A payment difference. `amount` > 0 = collect from the customer; < 0 = refund.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SettlementLine {
    pub mode: PaymentMode,
    pub amount: Micros,
    /// UPI/card ref, gift voucher code, or credit note number.
    pub reference: String,
    /// Largest refund on this tender. `None` = no limit (cash) or not refundable.
    pub max_refund: Option<Micros>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SaleEditInput {
    pub sale_id: Id,
    /// Version that the client loaded (`SaleEditPreview.version`).
    pub expected_version: u32,
    pub customer_id: Option<Id>,
    pub buyer_gstin: String,
    pub place_of_supply: String,
    pub prescription: Option<Prescription>,
    pub lines: Vec<SaleEditLineInput>,
    pub bill_discount: Discount,
    pub coupon_code: String,
    pub settlement: Vec<SettlementLine>,
    pub reason: String,
    pub approver_id: Option<Id>,
    /// Must be true to edit a bill of an earlier GST month.
    pub acknowledge_previous_period: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SaleEditPreview {
    pub sale_id: Id,
    pub version: u32,
    pub bill_no: String,
    pub can_edit: bool,
    pub requires_reason: bool,
    /// Errors that block the save. Empty = the save can go.
    pub blockers: Vec<String>,
    pub warnings: Vec<String>,
    pub preview: CartPreview,
    pub original_total: Micros,
    pub new_total: Micros,
    /// new_total - original_total.
    pub delta: Micros,
    /// Net paid on the bill for each tender, with the refund limits.
    pub paid_by_tender: Vec<SettlementLine>,
    pub suggested_settlement: Vec<SettlementLine>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SaleRevision {
    pub id: Id,
    pub sale_id: Id,
    pub version: u32,
    pub at: String,
    pub actor_name: String,
    pub reason: String,
    pub total_before: Micros,
    pub total_after: Micros,
    pub total_delta: Micros,
    /// Short lines for the history view. Example: "Added Tea 250g x 2".
    pub changes: Vec<String>,
    pub settlement: Vec<SettlementLine>,
    /// JSON of the bill (`Sale`) before and after the save.
    pub before_json: String,
    pub after_json: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SaleEditResult {
    pub sale: Sale,
    pub revision: SaleRevision,
    /// Cash to give back when the cash collected is more than the difference.
    pub change_due: Micros,
}

/// Khata ageing of one customer (first in, first out).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct KhataAgeing {
    pub customer_id: Id,
    pub name: String,
    pub phone: String,
    pub days_0_30: Micros,
    pub days_31_60: Micros,
    pub days_61_90: Micros,
    pub days_over_90: Micros,
    pub total: Micros,
    pub credit_limit: Micros,
    pub last_payment_at: Option<String>,
}

// ---------- Store locations (agent S1/B1). See docs/API_LOCATIONS.md. ----------

/// One cell or one merged block of cells in a unit.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LocationBin {
    pub id: Id,
    pub unit_id: Id,
    /// "B3" = row letter + column number. Unique in the unit.
    pub code: String,
    pub label: String,
    /// 0-based top-left cell.
    pub row: u32,
    pub col: u32,
    pub row_span: u32,
    pub col_span: u32,
    pub is_custom_code: bool,
    /// A blank cell. No product can go there.
    pub is_disabled: bool,
    /// Read-only: text for the bin label, `LOC:<unit short code>:<bin code>`.
    pub scan_code: String,
    /// Read-only: number of products in the bin.
    pub product_count: u32,
}

/// A cabinet, shelf, fridge, or drawer block of a store.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LocationUnit {
    pub id: Id,
    pub store_id: Id,
    pub name: String,
    /// Badge text, 6 characters maximum. Empty on create = made from the name.
    pub short_code: String,
    /// "CABINET" | "SHELF" | "FRIDGE" | "DRAWERS" | "COUNTER" | "OTHER".
    pub kind: String,
    /// 1 to 26.
    pub rows: u32,
    /// 1 to 30.
    pub columns: u32,
    /// 0-based. The picker goes to the lower number first.
    pub walk_order: u32,
    /// "ROW_MAJOR" | "SERPENTINE" | "COLUMN_MAJOR".
    pub pick_pattern: String,
    pub is_locked: bool,
    pub notes: String,
    /// Read-only: bins in row then column order.
    pub bins: Vec<LocationBin>,
}

/// Where a product is in the store of the `Ctx`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LocationRef {
    pub unit_id: Id,
    pub unit_short_code: String,
    pub unit_name: String,
    pub bin_id: Id,
    pub bin_code: String,
    pub is_primary: bool,
    /// The unit is a locked cabinet.
    pub is_locked: bool,
}

/// One bin with its unit and its products.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct BinDetail {
    pub bin: LocationBin,
    pub unit_name: String,
    pub unit_short_code: String,
    pub is_locked: bool,
    pub products: Vec<Product>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PickStopLine {
    /// `CartLineInput.key`.
    pub key: String,
    pub product_id: Id,
    pub product_name: String,
    pub qty: Milli,
    pub unit: String,
    /// Other bins that hold the product.
    pub overflow: Vec<LocationRef>,
    /// `Product.rack` text. Use it when the stop has no location.
    pub fallback_text: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PickStop {
    /// 1-based, in walking order.
    pub stop_number: u32,
    /// `None` = the last stop, for lines without a location.
    pub location: Option<LocationRef>,
    pub lines: Vec<PickStopLine>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PickRoute {
    /// Only the units that hold a stop, in walking order, with all their bins.
    pub units: Vec<LocationUnit>,
    pub stops: Vec<PickStop>,
}

/// One unit that `create_units_from_rack_text` makes or uses.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct RackUnitPlan {
    pub name: String,
    pub short_code: String,
    pub rows: u32,
    pub is_locked: bool,
    /// False = a unit with this short code exists and is used.
    pub is_new: bool,
    pub product_count: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct RackTextResult {
    pub units: Vec<RackUnitPlan>,
    /// Products that get a bin.
    pub assigned: u32,
    /// Products with rack text that does not parse. They stay unmapped.
    pub skipped: u32,
    /// (product name, rack text) of the skipped products, 50 maximum.
    pub skipped_samples: Vec<(String, String)>,
    /// False = dry run, no write.
    pub is_applied: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum StockState {
    #[default]
    All,
    /// Stock above zero.
    InStock,
    /// Stock above zero, and at or below the reorder level.
    Low,
    /// Stock zero or below.
    Out,
    /// A lot with stock expires in `OrgSettings.near_expiry_days` days or fewer.
    Expiring,
    /// A lot with stock is expired.
    Expired,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ProductFilter {
    pub category_id: Option<Id>,
    pub brand_id: Option<Id>,
    pub stock_state: StockState,
    pub include_inactive: bool,
    /// Filter on one custom field. `None` = no filter.
    pub custom: Option<CustomFieldFilter>,
}

// ---------- Custom fields and bulk edit (feature branch feat/custom-fields-bulk-edit) ----------

/// Maximum number of products in one bulk edit session. Above this, the UI suggests a CSV import.
pub const BULK_EDIT_MAX_PRODUCTS: usize = 1000;
/// Prefix of a custom field key. Example key: "custom.colour".
pub const CUSTOM_KEY_PREFIX: &str = "custom.";
/// Prefix of a custom field column in a product CSV file. Example header: "cf:colour".
pub const CSV_CUSTOM_PREFIX: &str = "cf:";

/// Type of a custom field. Stored as "text", "number", "date", "yes_no".
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum CustomFieldType {
    #[default]
    Text,
    /// Decimal number with 0 to 3 decimal places and an optional unit.
    Number,
    /// `YYYY-MM-DD`.
    Date,
    /// Tick box. Stored as "1" or "0".
    YesNo,
}

impl CustomFieldType {
    /// Stored text of the type.
    pub fn as_str(self) -> &'static str {
        match self {
            CustomFieldType::Text => "text",
            CustomFieldType::Number => "number",
            CustomFieldType::Date => "date",
            CustomFieldType::YesNo => "yes_no",
        }
    }
    /// Parses the stored text. An unknown text gives `None`.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "text" => Some(CustomFieldType::Text),
            "number" => Some(CustomFieldType::Number),
            "date" => Some(CustomFieldType::Date),
            "yes_no" => Some(CustomFieldType::YesNo),
            _ => None,
        }
    }
    /// True when billing search can use the field (text and number only).
    pub fn can_search(self) -> bool {
        matches!(self, CustomFieldType::Text | CustomFieldType::Number)
    }
}

/// Definition of one custom field on products.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct CustomFieldDef {
    /// Empty on create.
    pub id: Id,
    /// "custom.<slug>". Unique. Empty on create = made from the label. It cannot change after create.
    pub key: String,
    pub label: String,
    /// It cannot change after a product has a value for the field.
    pub field_type: CustomFieldType,
    /// Number only. Shows after the value: "24 months".
    pub unit: String,
    /// Number only. 0 to 3.
    pub decimals: u8,
    /// Billing search finds products by the value. Text and number only.
    pub searchable: bool,
    /// The value shows under the product name in the billing pick list.
    pub show_in_pick: bool,
    /// The field is a column in the products list.
    pub show_in_list: bool,
    /// 0-based. The product form and the lists use this order.
    pub sort_order: i32,
    pub is_active: bool,
    /// Read-only: number of products with a value.
    pub used_by: u32,
}

/// One stored value of a custom field on a product. No row = empty value.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct CustomValue {
    pub field_id: Id,
    pub key: String,
    pub label: String,
    pub field_type: CustomFieldType,
    /// Canonical text: text as typed (trimmed); number with exactly `decimals` decimal places ("24", "12.50");
    /// date `YYYY-MM-DD`; yes/no "1" or "0".
    pub value: String,
    /// Text for a cell or a chip: number + unit ("24 months"), "Yes" / "No", the date as stored, or the text.
    pub display: String,
}

/// Input for one custom value. `value` is the text that the user typed. Empty text removes the value.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct CustomValueInput {
    pub field_id: Id,
    pub value: String,
}

/// Filter of the products list on one custom field.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum CustomFilterOp {
    /// The value contains the text (no case). Text and number fields.
    Contains(String),
    /// Yes/no field is "1".
    IsYes,
    /// Yes/no field is "0" or has no value.
    IsNo,
    /// The product has a value.
    HasValue,
    /// The product has no value.
    IsEmpty,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CustomFieldFilter {
    pub field_id: Id,
    pub op: CustomFilterOp,
}

/// One chip under a product in the billing pick list.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PickChip {
    pub field_id: Id,
    pub label: String,
    /// `CustomValue.display`.
    pub value: String,
    /// True = the search text matched this value (the reason the product is in the results).
    /// False = the field has `show_in_pick`.
    pub is_match: bool,
}

/// Pick list chips of one product.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ProductPickInfo {
    pub product_id: Id,
    /// Matched chips first, then the `show_in_pick` fields in field order. No duplicates.
    pub chips: Vec<PickChip>,
}

/// A column of the bulk edit grid. The stored id is `id()`: "sku", "price", ..., or the custom field key.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum BulkEditColumn {
    Sku,
    /// Value = category id or "" (none).
    Category,
    /// Value = brand id or "".
    Brand,
    /// Value = tax rate id or "".
    TaxRate,
    /// Value = micros as integer text.
    Mrp,
    /// Value = micros as integer text.
    Price,
    /// Base unit name.
    Unit,
    Hsn,
    /// Value = milli as integer text.
    ReorderLevel,
    Rack,
    Plu,
    /// "1" or "0".
    Weighed,
    /// "1" or "0".
    Active,
    /// Stock on hand in the stock store (`stock_store_id`, empty = store of the `Ctx`): SUM(lot.qty) of all lots
    /// of the product in that store, milli as integer text. Needs `stock.adjust`.
    OnHand,
    /// Custom field, by key ("custom.colour"). Value = canonical custom value, "" = no value.
    Custom(String),
    /// Only in batch records of an import: the import made the product. old "" new "1".
    /// A revert sets the product inactive.
    Created,
}

impl BulkEditColumn {
    /// The standard columns in grid order (without custom fields and `Created`).
    pub const STANDARD: [BulkEditColumn; 14] = [
        BulkEditColumn::Sku,
        BulkEditColumn::Category,
        BulkEditColumn::Brand,
        BulkEditColumn::TaxRate,
        BulkEditColumn::Mrp,
        BulkEditColumn::Price,
        BulkEditColumn::Unit,
        BulkEditColumn::Hsn,
        BulkEditColumn::ReorderLevel,
        BulkEditColumn::Rack,
        BulkEditColumn::Plu,
        BulkEditColumn::Weighed,
        BulkEditColumn::Active,
        BulkEditColumn::OnHand,
    ];
    /// Stored id (`bulk_edit_change.column_id`).
    pub fn id(&self) -> String {
        match self {
            BulkEditColumn::Sku => "sku".into(),
            BulkEditColumn::Category => "category_id".into(),
            BulkEditColumn::Brand => "brand_id".into(),
            BulkEditColumn::TaxRate => "tax_rate_id".into(),
            BulkEditColumn::Mrp => "mrp".into(),
            BulkEditColumn::Price => "price".into(),
            BulkEditColumn::Unit => "base_unit".into(),
            BulkEditColumn::Hsn => "hsn".into(),
            BulkEditColumn::ReorderLevel => "reorder_level".into(),
            BulkEditColumn::Rack => "rack".into(),
            BulkEditColumn::Plu => "plu".into(),
            BulkEditColumn::Weighed => "is_weighed".into(),
            BulkEditColumn::Active => "is_active".into(),
            BulkEditColumn::OnHand => "on_hand".into(),
            BulkEditColumn::Custom(key) => key.clone(),
            BulkEditColumn::Created => "created".into(),
        }
    }
    /// Parses a stored id. A text that starts with "custom." gives `Custom`.
    pub fn parse(id: &str) -> Option<Self> {
        if id.starts_with(CUSTOM_KEY_PREFIX) && id.len() > CUSTOM_KEY_PREFIX.len() {
            return Some(BulkEditColumn::Custom(id.to_string()));
        }
        if id == "created" {
            return Some(BulkEditColumn::Created);
        }
        BulkEditColumn::STANDARD.into_iter().find(|c| c.id() == id)
    }
    /// Header text of a standard column. A custom column gives "" (use the field label).
    pub fn title(&self) -> &'static str {
        match self {
            BulkEditColumn::Sku => "SKU",
            BulkEditColumn::Category => "Category",
            BulkEditColumn::Brand => "Brand",
            BulkEditColumn::TaxRate => "Tax rate",
            BulkEditColumn::Mrp => "MRP",
            BulkEditColumn::Price => "Price",
            BulkEditColumn::Unit => "Unit",
            BulkEditColumn::Hsn => "HSN",
            BulkEditColumn::ReorderLevel => "Reorder level",
            BulkEditColumn::Rack => "Rack",
            BulkEditColumn::Plu => "PLU",
            BulkEditColumn::Weighed => "Weighed",
            BulkEditColumn::Active => "Active",
            BulkEditColumn::OnHand => "On hand",
            BulkEditColumn::Custom(_) => "",
            BulkEditColumn::Created => "Created",
        }
    }
}

/// One product row of the bulk edit grid.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct BulkEditRow {
    pub product_id: Id,
    pub name: String,
    /// The SKU, for the small line under the name.
    pub sku: String,
    /// Weighed products allow 3 decimals in the On hand column.
    pub is_weighed: bool,
    /// One canonical value for each requested column, in the same order.
    pub values: Vec<String>,
}

/// One changed cell. The values are canonical (see `BulkEditColumn`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BulkCellChange {
    pub product_id: Id,
    pub column: BulkEditColumn,
    /// The value that the grid loaded. Save gives `Conflict` when the stored value is now different.
    pub old_value: String,
    pub new_value: String,
}

/// A bulk edit save.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct BulkEditRequest {
    pub changes: Vec<BulkCellChange>,
    /// Store of the On hand cells. Empty = the store of the `Ctx`. See `Backend::bulk_stock_stores`.
    pub stock_store_id: Id,
    /// Client key against a double save. Empty = no check. A second save with the same key returns the first batch.
    pub idempotency_key: String,
}

/// "Set category", "Set brand", "Set tax rate", "Active / Inactive" on the selected products.
/// The store reads the old values, so the client sends only the new value.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BulkSetRequest {
    /// At most `BULK_EDIT_MAX_PRODUCTS`.
    pub product_ids: Vec<Id>,
    /// Any column except `OnHand` and `Created`.
    pub column: BulkEditColumn,
    /// Canonical value (see `BulkEditColumn`).
    pub value: String,
    pub idempotency_key: String,
}

/// A problem with one cell. The grid shows a red border and this message.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BulkValidationError {
    pub product_id: Id,
    pub column: BulkEditColumn,
    pub message: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum BulkBatchKind {
    /// Stored "BULK_EDIT".
    #[default]
    BulkEdit,
    /// Stored "IMPORT". A product CSV import.
    Import,
    /// Stored "REVERT". The revert of a different batch.
    Revert,
}

impl BulkBatchKind {
    pub fn as_str(self) -> &'static str {
        match self {
            BulkBatchKind::BulkEdit => "BULK_EDIT",
            BulkBatchKind::Import => "IMPORT",
            BulkBatchKind::Revert => "REVERT",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "BULK_EDIT" => Some(BulkBatchKind::BulkEdit),
            "IMPORT" => Some(BulkBatchKind::Import),
            "REVERT" => Some(BulkBatchKind::Revert),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum BulkBatchStatus {
    /// Stored "APPLIED".
    #[default]
    Applied,
    /// Stored "REVERTED". A reverted batch cannot be reverted again.
    Reverted,
}

impl BulkBatchStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            BulkBatchStatus::Applied => "APPLIED",
            BulkBatchStatus::Reverted => "REVERTED",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "APPLIED" => Some(BulkBatchStatus::Applied),
            "REVERTED" => Some(BulkBatchStatus::Reverted),
            _ => None,
        }
    }
}

/// One bulk edit, import, or revert.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct BulkEditBatch {
    pub id: Id,
    /// RFC 3339 UTC.
    pub at: String,
    pub kind: BulkBatchKind,
    pub status: BulkBatchStatus,
    /// Short text of what changed. Example: "Price, On hand (4 cells)", "Import · products_dec.csv".
    pub summary: String,
    /// File name of an import. Empty for other kinds.
    pub source: String,
    /// Store of the On hand changes (`BulkEditRequest.stock_store_id` at save).
    pub store_id: Id,
    pub user_id: Id,
    pub user_name: String,
    pub product_count: u32,
    pub cell_count: u32,
    /// For a `Revert` batch: the batch that it reverts.
    pub revert_of: Option<Id>,
    /// For a reverted batch: the `Revert` batch and its time.
    pub reverted_by: Option<Id>,
    pub reverted_at: Option<String>,
}

/// The changes of one product in a batch.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct BulkBatchProduct {
    pub product_id: Id,
    pub product_name: String,
    pub sku: String,
    pub changes: Vec<BulkCellChange>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct BulkEditBatchDetail {
    pub batch: BulkEditBatch,
    /// Products in name order.
    pub products: Vec<BulkBatchProduct>,
    /// (key, label) of the custom fields in the batch, so that the UI can name the custom columns.
    pub custom_labels: Vec<(String, String)>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum RevertMode {
    /// Revert only the products that did not change after the batch.
    #[default]
    OnlyUnchanged,
    /// Revert all products. Newer changes on those cells are lost.
    All,
}

/// A product that changed after the batch: a cell value is now different from the new value of the batch.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct RevertConflict {
    pub product_id: Id,
    pub product_name: String,
    /// The columns with a different value now.
    pub columns: Vec<BulkEditColumn>,
}

/// Result of the check before a revert.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct RevertPlan {
    pub batch_id: Id,
    pub product_count: u32,
    /// Products that changed after the batch.
    pub changed_after: Vec<RevertConflict>,
    /// product_count - changed_after.len().
    pub unchanged_count: u32,
    /// True when the batch has On hand cells. The revert then needs `stock.adjust`.
    pub has_stock: bool,
    /// Labels of the custom fields that the import made. They stay after the revert.
    pub kept_fields: Vec<String>,
    /// False when the batch is reverted or is a revert batch.
    pub can_revert: bool,
}

// ----- Product CSV import with custom fields -----

/// What happens to one CSV column that is not a standard product field.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum ImportColumnAction {
    /// Write the column into this custom field (field id).
    Field(Id),
    /// Make a new custom field, then write the column into it.
    NewField {
        label: String,
        field_type: CustomFieldType,
        unit: String,
        decimals: u8,
    },
    /// Do not import the column.
    Skip,
}

/// Preview of one CSV column that maps (or can map) to a custom field.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ImportCustomColumn {
    /// 0-based column index in the CSV.
    pub column_index: usize,
    pub header: String,
    /// Value of the first data row.
    pub sample: String,
    /// Suggested action: `Field` when the header is a field label or "cf:<key without custom.>",
    /// else `NewField` (type Text, label = header) for the user to confirm or change to `Skip`.
    pub suggested: ImportColumnAction,
    /// Rows with a good value for the suggested field.
    pub valid_rows: u32,
    /// Rows with an empty cell (the current value stays).
    pub empty_rows: u32,
    /// (row number, message) of rows with a bad value. 1-based, the header is row 1.
    pub error_rows: Vec<(u32, String)>,
}

/// What to do with rows that have errors.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum ImportErrorMode {
    /// Import the good rows. Skip the rows with errors.
    #[default]
    SkipRows,
    /// Import nothing when any row has an error.
    Stop,
}

/// The user's choices for a product import.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ProductImportPlan {
    /// Standard fields, as in `import_run`: (target field, column index).
    pub mapping: Vec<(String, Option<usize>)>,
    /// (column index, action) for the custom columns.
    pub custom_columns: Vec<(usize, ImportColumnAction)>,
    pub on_error: ImportErrorMode,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ProductImportResult {
    /// imported = created + updated. `errors` has the skipped rows.
    pub result: ImportResult,
    pub created: u32,
    pub updated: u32,
    /// The bulk edit batch of the import. `None` when nothing changed.
    pub batch_id: Option<Id>,
    /// Ids of the custom fields that the import made.
    pub new_field_ids: Vec<Id>,
    /// True when `ImportErrorMode::Stop` stopped the import. Nothing was written.
    pub stopped: bool,
}

/// Dry run of a product import with a plan (step 2 of the import screen). Nothing is written.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ProductImportCheck {
    /// Data rows in the file (without the header).
    pub total_rows: u32,
    /// Good rows that match no product by SKU or barcode (they make a new product).
    pub will_create: u32,
    /// Good rows that match a product by SKU, then by barcode (they update it).
    pub will_update: u32,
    /// (row number, message) of each row with an error, standard or custom column. 1-based, the header is row 1.
    /// One entry for each bad cell; the message names the column: "Warranty: Must be a number."
    pub error_rows: Vec<(u32, String)>,
    /// The check of each custom column with the action of the plan (same fields as in the preview).
    pub custom_columns: Vec<ImportCustomColumn>,
}

// ---------- Product photos ----------

/// Maximum number of photos of one product.
pub const MAX_PRODUCT_PHOTOS: usize = 6;
/// Long side of a stored photo, in pixels. A larger image is made smaller. A smaller image keeps its size.
pub const PHOTO_MAX_SIDE: u32 = 1280;
/// Long side of a thumbnail, in pixels. Lists and the checkout show the thumbnail, not the photo.
pub const PHOTO_THUMB_SIDE: u32 = 96;

/// One photo of a product. The record syncs. The image files are local only (not sent to a hosted server).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ProductPhoto {
    pub id: Id,
    pub product_id: Id,
    /// File name in the photo folder: "<id>.jpg".
    pub file: String,
    /// 0-based position in the product form.
    pub sort_order: i32,
    /// The main photo shows in the products list, the checkout search and the bill lines.
    pub is_main: bool,
    /// "stocktake:<photo id>" for a photo from the stock-take import, empty for a photo added by hand.
    pub source: String,
    /// Read-only: full path of the photo file on this computer.
    pub path: String,
    /// Read-only: full path of the thumbnail file on this computer.
    pub thumb_path: String,
}

/// Result of the stock-take photo import. Each count is a number of photos, except `items` and `unknown_sku`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PhotoImportResult {
    /// Item files (`items/*.json`) that the import read.
    pub items: u32,
    /// New photos on products.
    pub added: u32,
    /// Photos that the product has from an earlier import.
    pub skipped: u32,
    /// Item files with photos whose SKU matches no product.
    pub unknown_sku: u32,
    /// Photo ids with no file in `photos/`.
    pub missing: u32,
    /// Photo files that are not a JPG or PNG image, and item files that are not valid JSON.
    pub bad_file: u32,
    /// Photos above the limit of `MAX_PRODUCT_PHOTOS` for each product.
    pub over_limit: u32,
    /// Products that got one or more photos.
    pub products: u32,
    /// The first problems, one line each. Example: "items/123.json: no product has the SKU 123".
    pub problems: Vec<String>,
}

impl PhotoImportResult {
    /// One line with all the counts, for the screen and the command line.
    pub fn summary(&self) -> String {
        format!(
            "{} item files read. {} photos added to {} products. {} skipped (imported before). {} unknown SKU. {} missing files. {} bad files. {} above the limit of {} photos.",
            self.items,
            self.added,
            self.products,
            self.skipped,
            self.unknown_sku,
            self.missing,
            self.bad_file,
            self.over_limit,
            MAX_PRODUCT_PHOTOS
        )
    }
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
    // Purchase import from a supplier file
    /// Finds the products of a supplier file: first by barcode or SKU, then by the exact name (no difference
    /// between upper and lower case). A name that two products have finds nothing. One result for each query.
    fn match_purchase_products(
        &self,
        ctx: &Ctx,
        queries: &[PurchaseProductQuery],
    ) -> ApiResult<Vec<Option<PurchaseProductMatch>>> {
        ni()
    }
    /// The column mapping that the last import of this supplier used.
    fn purchase_import_map(
        &self,
        ctx: &Ctx,
        supplier_id: &Id,
    ) -> ApiResult<Option<PurchaseImportMap>> {
        ni()
    }
    fn save_purchase_import_map(
        &self,
        ctx: &Ctx,
        supplier_id: &Id,
        map: PurchaseImportMap,
    ) -> ApiResult<()> {
        ni()
    }
    /// The date of a saved purchase with the same supplier, invoice number and financial year. `None` = not saved.
    fn saved_purchase_invoice(
        &self,
        ctx: &Ctx,
        supplier_id: &Id,
        invoice_no: &str,
        invoice_date: &str,
    ) -> ApiResult<Option<String>> {
        ni()
    }
    /// Saves a purchase from a supplier file and makes its new products, all in ONE transaction: all or nothing.
    /// Each new product has a temporary id. The lines refer to that id. The back end gives the final id.
    /// An invoice that is saved already gives `ApiError::Conflict`.
    fn import_purchase(
        &self,
        ctx: &Ctx,
        purchase: PurchaseInput,
        new_products: Vec<Product>,
    ) -> ApiResult<PurchaseSummary> {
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
    /// The checkout input in a search mode. `scan_mode(ctx, input, SearchMode::All)` is the same as `scan`.
    /// The other modes never give `is_exact` = true. The default body calls `scan` for `All`.
    fn scan_mode(&self, ctx: &Ctx, input: &str, mode: SearchMode) -> ApiResult<ScanResult> {
        match mode {
            SearchMode::All => self.scan(ctx, input),
            _ => ni(),
        }
    }
    /// The custom fields that the search modes use (code field and salt field).
    fn search_fields(&self) -> ApiResult<SearchFields> {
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
    /// Totals of the store of the `Ctx` for the bill dates `from` to `to` (inclusive, `YYYY-MM-DD`).
    fn sales_summary(&self, ctx: &Ctx, from: &str, to: &str) -> ApiResult<SalesSummary> {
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

    // Operations (agent S2/B2). See docs/API_OPERATIONS.md.
    fn create_stock_take(&self, ctx: &Ctx, input: StockTakeInput) -> ApiResult<StockTake> {
        ni()
    }
    fn stock_takes(&self, ctx: &Ctx, status: &str, limit: u32) -> ApiResult<Vec<StockTake>> {
        ni()
    }
    /// `filter`: "all" | "variances" | "uncounted" | "recount".
    fn stock_take(&self, ctx: &Ctx, id: &Id, filter: &str) -> ApiResult<StockTakeDetail> {
        ni()
    }
    /// DRAFT -> COUNTING. Takes the snapshot of the expected quantities.
    fn start_stock_take(&self, ctx: &Ctx, id: &Id) -> ApiResult<StockTake> {
        ni()
    }
    /// COUNTING -> REVIEW, or REVIEW -> COUNTING when `back` is true.
    fn review_stock_take(&self, ctx: &Ctx, id: &Id, back: bool) -> ApiResult<StockTake> {
        ni()
    }
    fn set_stock_count(
        &self,
        ctx: &Ctx,
        take_id: &Id,
        input: StockCountInput,
    ) -> ApiResult<StockTakeLine> {
        ni()
    }
    fn request_recount(&self, ctx: &Ctx, take_id: &Id, line_ids: Vec<Id>) -> ApiResult<StockTake> {
        ni()
    }
    /// REVIEW -> POSTED. Writes one STOCK_TAKE movement for each counted lot with a difference.
    fn post_stock_take(&self, ctx: &Ctx, id: &Id) -> ApiResult<StockTake> {
        ni()
    }
    fn cancel_stock_take(&self, ctx: &Ctx, id: &Id, reason: &str) -> ApiResult<StockTake> {
        ni()
    }

    fn save_purchase_order(
        &self,
        ctx: &Ctx,
        input: PurchaseOrderInput,
    ) -> ApiResult<PurchaseOrder> {
        ni()
    }
    fn purchase_orders(
        &self,
        ctx: &Ctx,
        status: &str,
        limit: u32,
    ) -> ApiResult<Vec<PurchaseOrder>> {
        ni()
    }
    fn purchase_order(&self, ctx: &Ctx, id: &Id) -> ApiResult<PurchaseOrder> {
        ni()
    }
    /// `status`: "SENT" | "CANCELLED" | "CLOSED".
    fn set_purchase_order_status(
        &self,
        ctx: &Ctx,
        id: &Id,
        status: &str,
    ) -> ApiResult<PurchaseOrder> {
        ni()
    }
    /// A purchase bill input with the quantities that are not received yet. The user completes it.
    fn purchase_order_receipt_input(&self, ctx: &Ctx, id: &Id) -> ApiResult<PurchaseInput> {
        ni()
    }
    /// Saves the purchase bill (`save_purchase`) and links it to the order.
    fn receive_purchase_order(
        &self,
        ctx: &Ctx,
        id: &Id,
        purchase: PurchaseInput,
    ) -> ApiResult<PurchaseOrder> {
        ni()
    }
    /// `format`: "text" (for WhatsApp or e-mail) | "html" (for print).
    fn purchase_order_document(&self, ctx: &Ctx, id: &Id, format: &str) -> ApiResult<String> {
        ni()
    }
    fn reorder_suggestions(&self, ctx: &Ctx) -> ApiResult<Vec<ReorderSuggestion>> {
        ni()
    }
    /// Makes one DRAFT order for each supplier in `picks`.
    fn create_purchase_orders(
        &self,
        ctx: &Ctx,
        picks: Vec<ReorderPick>,
    ) -> ApiResult<Vec<PurchaseOrder>> {
        ni()
    }

    /// Lots that expire in `days` days or less (and expired lots when `include_expired`).
    fn expiry_lots(
        &self,
        ctx: &Ctx,
        days: u32,
        include_expired: bool,
    ) -> ApiResult<Vec<ExpiryLot>> {
        ni()
    }
    /// Returns several lots to one supplier with one debit note. Lines: (lot_id, qty).
    fn create_supplier_return(
        &self,
        ctx: &Ctx,
        supplier_id: &Id,
        lines: Vec<(Id, Milli)>,
        reason: &str,
    ) -> ApiResult<SupplierReturn> {
        ni()
    }
    fn supplier_returns(
        &self,
        ctx: &Ctx,
        supplier_id: Option<Id>,
        limit: u32,
    ) -> ApiResult<Vec<SupplierReturn>> {
        ni()
    }
    fn record_supplier_credit(
        &self,
        ctx: &Ctx,
        input: SupplierCreditInput,
    ) -> ApiResult<SupplierReturn> {
        ni()
    }

    /// An edit input with the current lines of the bill.
    fn sale_edit_input(&self, ctx: &Ctx, sale_id: &Id) -> ApiResult<SaleEditInput> {
        ni()
    }
    fn sale_edit_preview(&self, ctx: &Ctx, input: &SaleEditInput) -> ApiResult<SaleEditPreview> {
        ni()
    }
    fn sale_edit_commit(
        &self,
        ctx: &Ctx,
        input: SaleEditInput,
        idempotency_key: &str,
    ) -> ApiResult<SaleEditResult> {
        ni()
    }
    fn sale_revisions(&self, ctx: &Ctx, sale_id: &Id) -> ApiResult<Vec<SaleRevision>> {
        ni()
    }
    /// Bills on or before this date cannot change. `None` = no lock.
    fn books_lock(&self) -> ApiResult<Option<String>> {
        ni()
    }
    /// Owner only.
    fn set_books_lock(&self, ctx: &Ctx, locked_until: Option<String>) -> ApiResult<()> {
        ni()
    }

    /// GSTR-3B summary for a period as CSV (INT-03).
    fn export_gstr3b_csv(&self, ctx: &Ctx, from: &str, to: &str, path: &str) -> ApiResult<()> {
        ni()
    }
    fn khata_ageing(&self, ctx: &Ctx) -> ApiResult<Vec<KhataAgeing>> {
        ni()
    }
    /// Bills of one customer, newest first.
    fn customer_sales(
        &self,
        ctx: &Ctx,
        customer_id: &Id,
        limit: u32,
    ) -> ApiResult<Vec<SaleSummary>> {
        ni()
    }

    // Store locations (agent S1/B1). See docs/API_LOCATIONS.md. Reads: all roles. Writes: `location.manage`.
    /// Units of the store of the `Ctx` in walking order, each with its bins and the product count of each bin.
    fn location_units(&self, ctx: &Ctx) -> ApiResult<Vec<LocationUnit>> {
        ni()
    }
    /// Create (empty or unknown `id`): makes the unit and a full grid of 1×1 bins.
    /// Update: name, short code, kind, pick pattern, lock, notes. Use `resize_location_unit` for the size.
    fn save_location_unit(&self, ctx: &Ctx, unit: LocationUnit) -> ApiResult<LocationUnit> {
        ni()
    }
    /// Changes the rows and columns. A removed bin with products gives `Conflict`, unless `move_to_bin_id` is set.
    fn resize_location_unit(
        &self,
        ctx: &Ctx,
        unit_id: &Id,
        rows: u32,
        columns: u32,
        move_to_bin_id: Option<Id>,
    ) -> ApiResult<LocationUnit> {
        ni()
    }
    /// Soft delete. The products of the unit lose this location.
    fn delete_location_unit(&self, ctx: &Ctx, unit_id: &Id) -> ApiResult<()> {
        ni()
    }
    /// Sets the walking order. `unit_ids` = all units of the store, first to last.
    fn reorder_location_units(&self, ctx: &Ctx, unit_ids: Vec<Id>) -> ApiResult<Vec<LocationUnit>> {
        ni()
    }
    /// Changes the code, the label, and `is_disabled` of a bin. Returns the full unit.
    fn save_location_bin(&self, ctx: &Ctx, bin: LocationBin) -> ApiResult<LocationUnit> {
        ni()
    }
    /// Merges bins that make one full rectangle. The top-left bin stays and gets the products of the others.
    fn merge_location_bins(
        &self,
        ctx: &Ctx,
        unit_id: &Id,
        bin_ids: Vec<Id>,
    ) -> ApiResult<LocationUnit> {
        ni()
    }
    /// Splits a merged bin into 1×1 bins. The products stay in the top-left bin.
    fn split_location_bin(&self, ctx: &Ctx, bin_id: &Id) -> ApiResult<LocationUnit> {
        ni()
    }
    fn location_bin(&self, ctx: &Ctx, bin_id: &Id) -> ApiResult<BinDetail> {
        ni()
    }
    /// Puts a product in a bin. The first bin of a product is its primary bin. Returns all locations of the product.
    fn assign_product_location(
        &self,
        ctx: &Ctx,
        product_id: &Id,
        bin_id: &Id,
        make_primary: bool,
    ) -> ApiResult<Vec<LocationRef>> {
        ni()
    }
    fn set_primary_product_location(
        &self,
        ctx: &Ctx,
        product_id: &Id,
        bin_id: &Id,
    ) -> ApiResult<Vec<LocationRef>> {
        ni()
    }
    /// Removes a product from a bin. If it was the primary bin, the next bin in walking order becomes primary.
    fn remove_product_location(
        &self,
        ctx: &Ctx,
        product_id: &Id,
        bin_id: &Id,
    ) -> ApiResult<Vec<LocationRef>> {
        ni()
    }
    /// Batch lookup for search results and cart lines (one query). One entry for each id, in the same order.
    /// The primary location is first.
    fn product_locations(
        &self,
        ctx: &Ctx,
        product_ids: Vec<Id>,
    ) -> ApiResult<Vec<(Id, Vec<LocationRef>)>> {
        ni()
    }
    /// Active products without a location in the store, and the total count.
    fn unmapped_products(
        &self,
        ctx: &Ctx,
        query: &str,
        limit: u32,
        offset: u32,
    ) -> ApiResult<(Vec<Product>, u32)> {
        ni()
    }
    /// Makes units "Rack A", "Rack B" from `Product.rack` text such as "A1" or "Rack B 12", and maps the products.
    /// `dry_run` = true gives the same result with no write.
    fn create_units_from_rack_text(&self, ctx: &Ctx, dry_run: bool) -> ApiResult<RackTextResult> {
        ni()
    }
    /// Finds a bin from a scanned bin label (`LOC:<unit short code>:<bin code>`). `None` = not a bin code.
    fn find_bin_by_scan(&self, ctx: &Ctx, code: &str) -> ApiResult<Option<BinDetail>> {
        ni()
    }
    /// CSV with a header row and the columns `sku` (or `barcode`), `unit`, `bin`, `primary` (optional).
    /// `dry_run` = true checks the rows with no write.
    fn import_product_locations(
        &self,
        ctx: &Ctx,
        csv_path: &str,
        dry_run: bool,
    ) -> ApiResult<ImportResult> {
        ni()
    }
    /// Walking route for the lines of a cart.
    fn pick_route(&self, ctx: &Ctx, cart: &CartInput) -> ApiResult<PickRoute> {
        ni()
    }
    /// Product search with filters in SQL. Returns one page and the total count.
    fn search_products_filtered(
        &self,
        ctx: &Ctx,
        query: &str,
        filter: &ProductFilter,
        limit: u32,
        offset: u32,
    ) -> ApiResult<(Vec<Product>, u32)> {
        ni()
    }
    /// `Conflict` when a product or a child category uses the category.
    fn delete_category(&self, ctx: &Ctx, id: &Id) -> ApiResult<()> {
        ni()
    }
    /// Version of a bill: 1 = no edit, 2 = one edit. Print "Revised (vN)" under the bill number when N is above 1.
    fn sale_version(&self, sale_id: &Id) -> ApiResult<u32> {
        ni()
    }
    /// `Conflict` when a product uses the brand.
    fn delete_brand(&self, ctx: &Ctx, id: &Id) -> ApiResult<()> {
        ni()
    }

    // ----- Custom fields (definitions need `catalog.edit`; reads need no permission) -----

    /// Field definitions in `sort_order`, then label order. `include_inactive` = false gives active fields only.
    fn custom_fields(&self, include_inactive: bool) -> ApiResult<Vec<CustomFieldDef>> {
        ni()
    }
    /// Makes a field. An empty key is made from the label ("Launch date" -> "custom.launch_date").
    /// `Validation` for an empty label (or above 60 characters), a given key that is in use or not valid,
    /// decimals above 3, or `searchable` on a date or yes/no field. A key made from the label gets "_2", "_3"
    /// when it is in use. Unit and decimals are cleared for a type that is not a number.
    /// The new field is active and goes last in the order.
    fn create_custom_field(&self, ctx: &Ctx, def: CustomFieldDef) -> ApiResult<CustomFieldDef> {
        ni()
    }
    /// Changes a field (by `def.id`). The key never changes (the given key is ignored).
    /// `Validation` when the type changes and a product has a value. A new number of decimal places writes the
    /// stored numbers again ("24" -> "24.00"); `Validation` when a stored number has more places.
    /// `sort_order` and `is_active` are ignored: use `reorder_custom_fields` and `set_custom_field_active`.
    fn update_custom_field(&self, ctx: &Ctx, def: CustomFieldDef) -> ApiResult<CustomFieldDef> {
        ni()
    }
    /// Sets `sort_order` = position in `field_ids`. Fields not in the list keep their order after the listed ones.
    fn reorder_custom_fields(
        &self,
        ctx: &Ctx,
        field_ids: Vec<Id>,
    ) -> ApiResult<Vec<CustomFieldDef>> {
        ni()
    }
    /// Deactivates (or activates again) a field. An inactive field keeps its values but hides,
    /// and billing search stops using it.
    fn set_custom_field_active(
        &self,
        ctx: &Ctx,
        field_id: &Id,
        active: bool,
    ) -> ApiResult<CustomFieldDef> {
        ni()
    }
    /// The stored values of one product, in field order. Active fields only.
    fn product_custom_values(&self, product_id: &Id) -> ApiResult<Vec<CustomValue>> {
        ni()
    }
    /// Sets values of one product (`catalog.edit`). Only the listed fields change. Empty text removes the value.
    /// `Validation` with "<Label>: <message>" for the first bad value; nothing is written then.
    /// Returns all values of the product.
    fn set_product_custom_values(
        &self,
        ctx: &Ctx,
        product_id: &Id,
        values: Vec<CustomValueInput>,
    ) -> ApiResult<Vec<CustomValue>> {
        ni()
    }
    /// Saves the product and its custom values in ONE transaction (the product form with the Custom fields card).
    /// Same rules as `save_product` and `set_product_custom_values`. A new product gets its id first.
    /// Returns the saved product and all its custom values.
    fn save_product_with_custom(
        &self,
        ctx: &Ctx,
        product: Product,
        values: Vec<CustomValueInput>,
    ) -> ApiResult<(Product, Vec<CustomValue>)> {
        ni()
    }
    /// Values for many products in one query (products list columns, pick list).
    /// Empty `field_ids` = all active fields. One entry for each product id, in the same order.
    fn custom_values_for_products(
        &self,
        product_ids: Vec<Id>,
        field_ids: Vec<Id>,
    ) -> ApiResult<Vec<(Id, Vec<CustomValue>)>> {
        ni()
    }
    /// Chips for the billing pick list: the searchable custom values that match `query`,
    /// and the `show_in_pick` values. One entry for each product id, in the same order.
    fn product_pick_chips(
        &self,
        ctx: &Ctx,
        query: &str,
        product_ids: Vec<Id>,
    ) -> ApiResult<Vec<ProductPickInfo>> {
        ni()
    }

    // ----- Bulk edit (needs `catalog.bulk_edit`; On hand cells also need `stock.adjust`) -----

    /// All product ids that match the products list search and filter, in list order, and the total count.
    /// At most `max` ids (0 = `BULK_EDIT_MAX_PRODUCTS`). Used by "Select all N matching".
    fn product_ids_matching(
        &self,
        ctx: &Ctx,
        query: &str,
        filter: &ProductFilter,
        max: u32,
    ) -> ApiResult<(Vec<Id>, u32)> {
        ni()
    }
    /// The stores that the On hand column can show: all stores for the owner, else the stores of the user
    /// (`user_store`). The store of the `Ctx` comes first. Needs `stock.adjust`.
    fn bulk_stock_stores(&self, ctx: &Ctx) -> ApiResult<Vec<Store>> {
        ni()
    }
    /// Grid rows for the products (in the given order) and the columns. `Validation` above
    /// `BULK_EDIT_MAX_PRODUCTS` ids. `OnHand` without `stock.adjust` gives `PermissionDenied`.
    /// `stock_store_id` = store of the On hand column (empty = the store of the `Ctx`); it must be in
    /// `bulk_stock_stores`. On hand = SUM(lot.qty) of the product in that store (all lots, all bins).
    fn bulk_edit_rows(
        &self,
        ctx: &Ctx,
        product_ids: Vec<Id>,
        columns: Vec<BulkEditColumn>,
        stock_store_id: &Id,
    ) -> ApiResult<Vec<BulkEditRow>> {
        ni()
    }
    /// Checks the changes with no write. Rules: value matches the column type (see `rasidu_core::bulk`);
    /// money and quantity not negative; price <= MRP when MRP > 0 (with the new or the stored MRP);
    /// SKU unique (in the database and in the changes); HSN format (`rasidu_core::bulk::hsn_error`);
    /// On hand with at most 3 decimals for weighed products and whole units for others; custom values
    /// match their field type. Empty list = no problem. Permission problems give `PermissionDenied`.
    fn validate_bulk_changes(
        &self,
        ctx: &Ctx,
        request: &BulkEditRequest,
    ) -> ApiResult<Vec<BulkValidationError>> {
        ni()
    }
    /// Saves all changes in ONE transaction and records one `BulkEdit` batch with each cell (old and new value).
    /// Product columns write `product` rows, custom columns write `product_custom_value` rows ("" deletes the row);
    /// the change_log triggers record them for sync. One audit row for each changed product.
    /// On hand: delta = new - stored. A positive delta goes to the newest lot of the product in the stock store
    /// (a new lot with batch_no "" and cost 0 when there is none). A negative delta takes from the lots in FEFO
    /// order. Each movement: reason "ADJUST", note "Bulk edit", ref_id = batch id, ref_no = "BULK", made with the
    /// same tx helper as `adjust_stock`. Negative stock follows `OrgSettings.allow_negative_stock`.
    /// `Validation` when `validate_bulk_changes` finds a problem (the message has the count). `Conflict` when a
    /// stored value is no longer `old_value`. Nothing is written on an error. An empty change list is `Validation`.
    fn save_bulk_changes(&self, ctx: &Ctx, request: BulkEditRequest) -> ApiResult<BulkEditBatch> {
        ni()
    }
    /// "Set category" and the other actions of the "N selected" bar: one column, one value, many products.
    /// Reads the old values, then saves like `save_bulk_changes` (one transaction, one `BulkEdit` batch).
    /// Products that have the value already are not in the batch. `Validation` for `OnHand` or `Created`.
    fn bulk_set_value(&self, ctx: &Ctx, request: BulkSetRequest) -> ApiResult<BulkEditBatch> {
        ni()
    }
    /// Batches, newest first (bulk edits, imports, and reverts).
    fn bulk_edit_batches(
        &self,
        ctx: &Ctx,
        limit: u32,
        offset: u32,
    ) -> ApiResult<Vec<BulkEditBatch>> {
        ni()
    }
    /// One batch with each product and its old and new values.
    fn bulk_edit_batch(&self, ctx: &Ctx, batch_id: &Id) -> ApiResult<BulkEditBatchDetail> {
        ni()
    }
    /// Finds the products that changed after the batch (a cell value is now different from the batch's new value).
    fn plan_bulk_revert(&self, ctx: &Ctx, batch_id: &Id) -> ApiResult<RevertPlan> {
        ni()
    }
    /// Puts back the old values in ONE transaction and records a `Revert` batch (its cells: old = the value before
    /// the revert, new = the value put back). The batch becomes `Reverted` (reverted_by, reverted_at).
    /// `OnlyUnchanged` skips the products in `RevertPlan.changed_after`.
    /// Stock: one reverse movement for each movement of the batch (ref_id = batch id) of the reverted products:
    /// same lot, qty_delta negated, reason "ADJUST", note "Revert bulk edit", ref_id = revert batch id.
    /// Needs `catalog.bulk_edit`, and `stock.adjust` when the batch has On hand cells.
    /// `Created` cells set the product inactive. Custom fields made by an import stay.
    /// `Conflict` when the batch is reverted already or is a revert batch.
    fn revert_bulk_batch(
        &self,
        ctx: &Ctx,
        batch_id: &Id,
        mode: RevertMode,
    ) -> ApiResult<BulkEditBatch> {
        ni()
    }

    // ----- Product CSV import and export with custom fields (`catalog.edit`) -----

    /// Imports products. Matches each row by SKU, then by barcode: a match updates the product, else a new
    /// product. Custom cells: empty = keep the current value, "-" = clear the value. Records one `Import`
    /// batch (revertible). New fields from `ImportColumnAction::NewField` are made first.
    fn import_products_run(
        &self,
        ctx: &Ctx,
        csv_path: &str,
        plan: ProductImportPlan,
    ) -> ApiResult<ProductImportResult> {
        ni()
    }
    /// Dry run of `import_products_run` with the same plan: row counts and each error. Nothing is written.
    fn check_product_import(
        &self,
        ctx: &Ctx,
        csv_path: &str,
        plan: &ProductImportPlan,
    ) -> ApiResult<ProductImportCheck> {
        ni()
    }
    /// Writes a product CSV with the standard import columns and one "cf:<key without custom.>" column for
    /// each active custom field. Empty `product_ids` = all products. `template_only` = header row only.
    /// Returns the number of product rows.
    fn export_products_csv(
        &self,
        ctx: &Ctx,
        path: &str,
        product_ids: Vec<Id>,
        template_only: bool,
    ) -> ApiResult<u32> {
        ni()
    }

    // ----- Product photos (changes need `catalog.edit`; reads need no permission) -----

    /// The photos of one product in `sort_order`.
    fn product_photos(&self, product_id: &Id) -> ApiResult<Vec<ProductPhoto>> {
        ni()
    }
    /// Adds a photo from a JPG or PNG file. The store writes the photo (at most `PHOTO_MAX_SIDE` px, JPEG)
    /// and the thumbnail (at most `PHOTO_THUMB_SIDE` px) to its photo folder. The EXIF orientation turns the image.
    /// The first photo of a product is the main photo. `Validation` when the product has `MAX_PRODUCT_PHOTOS`
    /// photos or the file is not an image. `NotFound` for an unknown product.
    fn add_product_photo(
        &self,
        ctx: &Ctx,
        product_id: &Id,
        source_path: &str,
    ) -> ApiResult<ProductPhoto> {
        ni()
    }
    /// Removes a photo and deletes its files. When it was the main photo, the next photo becomes the main photo.
    /// Returns the photos of the product.
    fn remove_product_photo(&self, ctx: &Ctx, photo_id: &Id) -> ApiResult<Vec<ProductPhoto>> {
        ni()
    }
    /// Makes the photo the main photo and moves it to the first position. Returns the photos of the product.
    fn set_main_product_photo(&self, ctx: &Ctx, photo_id: &Id) -> ApiResult<Vec<ProductPhoto>> {
        ni()
    }
    /// Sets `sort_order` = position in `photo_ids`. Photos not in the list keep their order after the listed ones.
    /// The main photo does not change. Returns the photos of the product.
    fn reorder_product_photos(
        &self,
        ctx: &Ctx,
        product_id: &Id,
        photo_ids: Vec<Id>,
    ) -> ApiResult<Vec<ProductPhoto>> {
        ni()
    }
    /// Thumbnail paths of the main photos for many products in one query (lists, checkout, bill lines).
    /// One entry for each product id, in the same order. An empty path = the product has no photo.
    fn main_photo_thumbs(&self, product_ids: Vec<Id>) -> ApiResult<Vec<(Id, String)>> {
        ni()
    }
    /// Imports the photos of a stock-take data folder `dir` that has `items/<SKU>.json` (field "photos": a list of
    /// photo ids) and `photos/<id>.jpg`. Matches the items by product SKU. Keeps the order of the list; when the
    /// product has no photo, the first photo becomes the main photo. A second run skips the photos that it added
    /// before. A missing or bad file does not stop the import. `Validation` when `dir` has no `items` folder.
    fn import_photos_from_stocktake(&self, ctx: &Ctx, dir: &str) -> ApiResult<PhotoImportResult> {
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
