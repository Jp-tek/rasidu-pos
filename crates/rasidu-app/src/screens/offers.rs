//! Offers controller: offers, price lists, coupons, gift vouchers and the loyalty rules.
//! Each record has an editor in a side panel. The loyalty rules are a form that saves in place.

use std::cell::RefCell;

use rasidu_api::*;
use rasidu_core::perm;
use slint::ComponentHandle;

use crate::app::{bg, can, ctx, err_text, model, row, toast, toast_err, with};
use crate::dates;
use crate::money::{fmt_bps, fmt_discount, fmt_money, fmt_qty, parse_bps, parse_discount, parse_money, parse_qty};
use crate::screens::customers::sentence;
use crate::shell::{self, table_spec, Col};
use crate::{AppWindow, KeyValueItem, OffersState, TabItem, TableRow};

// ---------- Pure logic ----------

/// The state of an offer or a coupon on a given day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Active,
    Scheduled,
    Expired,
    Paused,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Status::Active => "Active",
            Status::Scheduled => "Scheduled",
            Status::Expired => "Expired",
            Status::Paused => "Paused",
        }
    }
    pub fn id(self) -> &'static str {
        match self {
            Status::Active => "active",
            Status::Scheduled => "scheduled",
            Status::Expired => "expired",
            Status::Paused => "paused",
        }
    }
    /// Tag tone: 3 success, 1 info, 0 neutral, 4 warning.
    pub fn tone(self) -> i32 {
        match self {
            Status::Active => 3,
            Status::Scheduled => 1,
            Status::Expired => 0,
            Status::Paused => 4,
        }
    }
}

/// Status from the validity dates (ISO, empty = no limit) and the active flag. `today` is an ISO date.
pub fn status_of(valid_from: &str, valid_to: &str, is_active: bool, today: &str) -> Status {
    if !valid_to.is_empty() && valid_to < today {
        Status::Expired
    } else if !is_active {
        Status::Paused
    } else if !valid_from.is_empty() && valid_from > today {
        Status::Scheduled
    } else {
        Status::Active
    }
}

/// "1 Nov 2026 to 30 Nov 2026", "From 1 Nov 2026", "Until 30 Nov 2026" or "Always".
pub fn validity_text(from: &str, to: &str) -> String {
    match (from.is_empty(), to.is_empty()) {
        (true, true) => "Always".into(),
        (false, true) => format!("From {}", dates::fmt_date(from)),
        (true, false) => format!("Until {}", dates::fmt_date(to)),
        (false, false) => format!("{} to {}", dates::fmt_date(from), dates::fmt_date(to)),
    }
}

/// An amount in rupees without ".00": "₹5", "₹2.50", "₹1,000".
pub fn rupees_short(m: Micros) -> String {
    let t = fmt_money(m);
    format!("₹{}", t.strip_suffix(".00").unwrap_or(&t))
}

pub const SCOPES: [(&str, &str); 4] = [("Product", "PRODUCT"), ("Category", "CATEGORY"), ("Brand", "BRAND"), ("Whole bill", "BILL")];

pub fn scope_label(code: &str) -> &'static str {
    SCOPES.iter().find(|s| s.1 == code).map(|s| s.0).unwrap_or("Product")
}

pub fn scope_code(label: &str) -> &'static str {
    SCOPES.iter().find(|s| s.0 == label).map(|s| s.1).unwrap_or("PRODUCT")
}

/// The type choice of the form for an offer kind.
pub fn type_label(kind: &str) -> &'static str {
    match kind {
        "AMOUNT" | "BILL_AMOUNT" => "Amount",
        "BUY_X_GET_Y" => "Buy X get Y",
        _ => "Percent",
    }
}

/// The value of an offer for the list: "10%", "₹50 off", "Buy 2 get 1".
pub fn offer_value_text(o: &Offer) -> String {
    match o.kind.as_str() {
        "PERCENT" | "BILL_PERCENT" => format!("{} off", fmt_bps(o.value_bps)),
        "AMOUNT" | "BILL_AMOUNT" => format!("{} off", rupees_short(o.value_amount)),
        "BUY_X_GET_Y" => format!("Buy {} get {}", fmt_qty(o.buy_qty), fmt_qty(o.get_qty)),
        _ => String::new(),
    }
}

/// The text of the offer form fields. `from` and `to` are ISO dates or empty.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OfferText {
    pub name: String,
    pub scope: String,
    pub kind: String,
    pub target_id: String,
    pub value: String,
    pub buy: String,
    pub get: String,
    pub min_bill: String,
    pub from: String,
    pub to: String,
    pub priority: String,
    pub stackable: bool,
    pub active: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct OfferErrors {
    pub name: String,
    pub target: String,
    pub value: String,
    pub buy: String,
    pub min_bill: String,
    pub dates: String,
    pub priority: String,
}

impl OfferErrors {
    pub fn is_empty(&self) -> bool {
        *self == OfferErrors::default()
    }
}

/// Checks the offer form. Gives the offer to save, or one error for each bad field.
// The error value holds one text for each field. It is large, but the call is rare.
#[allow(clippy::result_large_err)]
pub fn build_offer(t: &OfferText, base: &Offer) -> Result<Offer, OfferErrors> {
    let mut e = OfferErrors::default();
    let mut o = base.clone();
    o.name = t.name.trim().to_string();
    if o.name.is_empty() {
        e.name = "Enter the offer name. Example: Diwali 10% on tea".into();
    }
    o.scope = scope_code(&t.scope).to_string();
    let bill = o.scope == "BILL";
    o.kind = match (t.kind.as_str(), bill) {
        ("Amount", true) => "BILL_AMOUNT",
        ("Amount", false) => "AMOUNT",
        ("Buy X get Y", false) => "BUY_X_GET_Y",
        // A bill offer cannot be "buy X get Y". The form does not show that choice for a bill.
        (_, true) => "BILL_PERCENT",
        _ => "PERCENT",
    }
    .to_string();
    if bill {
        o.scope_id = None;
    } else if t.target_id.trim().is_empty() {
        e.target = format!("Select the {} of the offer.", t.scope.to_lowercase());
    } else {
        o.scope_id = Some(t.target_id.trim().to_string());
    }
    o.value_bps = 0;
    o.value_amount = 0;
    o.buy_qty = 0;
    o.get_qty = 0;
    match o.kind.as_str() {
        "PERCENT" | "BILL_PERCENT" => match parse_bps(&t.value).filter(|b| *b > 0 && *b <= 10_000) {
            Some(b) => o.value_bps = b,
            None => e.value = "Enter a percent from 0.01 to 100. Example: 10%".into(),
        },
        "AMOUNT" | "BILL_AMOUNT" => match parse_money(&t.value).filter(|m| *m > 0 && !t.value.contains('%')) {
            Some(m) => o.value_amount = m,
            None => e.value = "Enter an amount in rupees. Example: 50".into(),
        },
        _ => match (parse_qty(&t.buy).filter(|q| *q > 0), parse_qty(&t.get).filter(|q| *q > 0)) {
            (Some(b), Some(g)) => {
                o.buy_qty = b;
                o.get_qty = g;
            }
            _ => e.buy = "Enter the two quantities. Example: buy 2, get 1".into(),
        },
    }
    if t.min_bill.trim().is_empty() {
        o.min_bill = 0;
    } else {
        match parse_money(&t.min_bill).filter(|m| *m >= 0) {
            Some(m) => o.min_bill = m,
            None => e.min_bill = "Enter an amount in rupees, or leave it empty.".into(),
        }
    }
    o.valid_from = t.from.trim().to_string();
    o.valid_to = t.to.trim().to_string();
    if !o.valid_from.is_empty() && !o.valid_to.is_empty() && o.valid_from > o.valid_to {
        e.dates = "The start date is after the end date.".into();
    }
    if t.priority.trim().is_empty() {
        o.priority = 0;
    } else {
        match t.priority.trim().parse::<i32>() {
            Ok(p) => o.priority = p,
            Err(_) => e.priority = "Enter a whole number. Example: 0".into(),
        }
    }
    o.is_stackable = t.stackable;
    o.is_active = t.active;
    if e.is_empty() {
        Ok(o)
    } else {
        Err(e)
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct CouponText {
    pub code: String,
    pub discount: String,
    pub min_bill: String,
    pub from: String,
    pub to: String,
    pub max_uses: String,
    pub active: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct CouponErrors {
    pub code: String,
    pub discount: String,
    pub min_bill: String,
    pub dates: String,
    pub max_uses: String,
}

impl CouponErrors {
    pub fn is_empty(&self) -> bool {
        *self == CouponErrors::default()
    }
}

/// `true` if the text is a valid coupon or voucher code: 1 to 32 letters, digits, '-' or '_'.
pub fn code_ok(code: &str) -> bool {
    (1..=32).contains(&code.len()) && code.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Checks the coupon form. Gives the coupon to save, or one error for each bad field.
pub fn build_coupon(t: &CouponText, base: &Coupon) -> Result<Coupon, CouponErrors> {
    let mut e = CouponErrors::default();
    let mut c = base.clone();
    c.code = t.code.trim().to_uppercase();
    if !code_ok(&c.code) {
        e.code = "Enter a code of 1 to 32 letters and digits. Example: DIWALI10".into();
    }
    match parse_discount(&t.discount) {
        Some(Discount::Percent(b)) if b > 0 && b <= 10_000 => c.discount = Discount::Percent(b),
        Some(Discount::Amount(m)) if m > 0 => c.discount = Discount::Amount(m),
        _ => e.discount = "Enter a percent or an amount. Example: 10% or 50".into(),
    }
    if t.min_bill.trim().is_empty() {
        c.min_bill = 0;
    } else {
        match parse_money(&t.min_bill).filter(|m| *m >= 0) {
            Some(m) => c.min_bill = m,
            None => e.min_bill = "Enter an amount in rupees, or leave it empty.".into(),
        }
    }
    c.valid_from = t.from.trim().to_string();
    c.valid_to = t.to.trim().to_string();
    if !c.valid_from.is_empty() && !c.valid_to.is_empty() && c.valid_from > c.valid_to {
        e.dates = "The start date is after the end date.".into();
    }
    if t.max_uses.trim().is_empty() {
        c.max_uses = 0;
    } else {
        match t.max_uses.trim().parse::<u32>() {
            Ok(n) => c.max_uses = n,
            Err(_) => e.max_uses = "Enter a whole number, or leave it empty for no limit.".into(),
        }
    }
    c.is_active = t.active;
    if e.is_empty() {
        Ok(c)
    } else {
        Err(e)
    }
}

/// "3 of 100", or "3 (no limit)".
pub fn uses_text(c: &Coupon) -> String {
    if c.max_uses == 0 {
        format!("{} (no limit)", c.used)
    } else {
        format!("{} of {}", c.used, c.max_uses)
    }
}

/// Status of a coupon. A coupon with all uses taken is expired.
pub fn coupon_status(c: &Coupon, today: &str) -> Status {
    if c.max_uses > 0 && c.used >= c.max_uses {
        Status::Expired
    } else {
        status_of(&c.valid_from, &c.valid_to, c.is_active, today)
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct LoyaltyErrors {
    pub per_100: String,
    pub value: String,
    pub min: String,
}

impl LoyaltyErrors {
    pub fn is_empty(&self) -> bool {
        *self == LoyaltyErrors::default()
    }
}

/// Checks the loyalty form. Gives the settings to save, or one error for each bad field.
pub fn build_loyalty(enabled: bool, per_100: &str, value: &str, min: &str) -> Result<LoyaltySettings, LoyaltyErrors> {
    let mut e = LoyaltyErrors::default();
    let mut l = LoyaltySettings { is_enabled: enabled, ..LoyaltySettings::default() };
    match per_100.trim().parse::<u32>().ok().filter(|n| *n <= 10_000 && (*n > 0 || !enabled)) {
        Some(n) => l.points_per_100 = n,
        None => e.per_100 = "Enter a whole number of points. Example: 1".into(),
    }
    match parse_money(value).filter(|m| *m >= 0 && (*m > 0 || !enabled)) {
        Some(m) => l.point_value = m,
        None => e.value = "Enter the value of one point in rupees. Example: 0.50".into(),
    }
    if min.trim().is_empty() {
        l.min_redeem_points = 0;
    } else {
        match min.trim().parse::<u32>() {
            Ok(n) => l.min_redeem_points = n,
            Err(_) => e.min = "Enter a whole number of points. Example: 100".into(),
        }
    }
    if e.is_empty() {
        Ok(l)
    } else {
        Err(e)
    }
}

/// A worked example of the loyalty rules: "A ₹1,000 bill earns 10 points worth ₹5."
pub fn loyalty_example(l: &LoyaltySettings) -> String {
    if l.points_per_100 == 0 && l.point_value == 0 {
        return "Turn loyalty on and enter the two values. The example shows here. Example: 1 point for each ₹100, each point worth ₹0.50.".into();
    }
    let points = i64::from(l.points_per_100) * 10;
    let worth = points.saturating_mul(l.point_value);
    let mut text = format!("A ₹1,000 bill earns {} {} worth {}.", points, if points == 1 { "point" } else { "points" }, rupees_short(worth));
    if l.min_redeem_points > 0 {
        text.push_str(&format!(" The customer can pay with points from {} points ({}).", l.min_redeem_points, rupees_short(i64::from(l.min_redeem_points).saturating_mul(l.point_value))));
    }
    text
}

/// Checks a price of a price list item against the MRP. The back end makes the same check.
pub fn check_item_price(text: &str, mrp: Micros) -> Result<Micros, String> {
    let Some(price) = parse_money(text).filter(|m| *m > 0) else {
        return Err("Enter a price larger than 0. Example: 45.50".into());
    };
    if mrp > 0 && price > mrp {
        return Err(format!("The price cannot be more than the MRP of {}.", rupees_short(mrp)));
    }
    Ok(price)
}

// ---------- Screen state ----------

#[derive(Default)]
struct St {
    offers: Vec<Offer>,
    /// Names of the offer targets: (id, name).
    names: Vec<(Id, String)>,
    categories: Vec<Category>,
    brands: Vec<Brand>,
    lists: Vec<PriceList>,
    items: Vec<PriceListItem>,
    coupons: Vec<Coupon>,
    vouchers: Vec<GiftVoucher>,
    loyalty: LoyaltySettings,
    /// Records in the editors. An empty id = a new record.
    offer: Offer,
    coupon: Coupon,
    list: PriceList,
    /// Selected price list.
    list_id: Id,
    /// Product of the item editor: (id, MRP).
    item: (Id, Micros),
}

thread_local! {
    static ST: RefCell<St> = RefCell::new(St::default());
}

fn st<R>(f: impl FnOnce(&mut St) -> R) -> R {
    ST.with(|s| f(&mut s.borrow_mut()))
}

fn on_screen() -> bool {
    with(|s| s.page == "offers")
}

fn can_edit() -> bool {
    can(perm::CATALOG_EDIT)
}

fn deny(ui: &AppWindow) -> bool {
    if can_edit() {
        return false;
    }
    toast(ui, "You do not have the permission to change offers and prices.", 2);
    true
}

fn today() -> String {
    crate::app::today()
}

struct Loaded {
    offers: Vec<Offer>,
    names: Vec<(Id, String)>,
    categories: Vec<Category>,
    brands: Vec<Brand>,
    lists: Vec<PriceList>,
    coupons: Vec<Coupon>,
    vouchers: Vec<GiftVoucher>,
    loyalty: LoyaltySettings,
}

fn load(ui: &AppWindow) {
    let g = ui.global::<OffersState>();
    g.set_loading(true);
    let cx = ctx();
    bg(
        move |b| {
            let offers = b.offers()?;
            let categories = b.categories().unwrap_or_default();
            let brands = b.brands().unwrap_or_default();
            let mut names: Vec<(Id, String)> = Vec::new();
            for o in &offers {
                let Some(id) = o.scope_id.as_ref() else { continue };
                let name = match o.scope.as_str() {
                    "PRODUCT" => b.product(&cx, id).map(|p| p.name).ok(),
                    "CATEGORY" => categories.iter().find(|c| &c.id == id).map(|c| c.name.clone()),
                    "BRAND" => brands.iter().find(|c| &c.id == id).map(|c| c.name.clone()),
                    _ => None,
                };
                if let Some(n) = name {
                    names.push((id.clone(), n));
                }
            }
            Ok::<_, ApiError>(Loaded {
                offers,
                names,
                categories,
                brands,
                lists: b.price_lists()?,
                coupons: b.coupons()?,
                vouchers: b.gift_vouchers()?,
                loyalty: b.loyalty_settings()?,
            })
        },
        |ui, r| {
            if !on_screen() {
                return;
            }
            let g = ui.global::<OffersState>();
            g.set_loading(false);
            match r {
                Ok(l) => {
                    g.set_error("".into());
                    let loyalty = l.loyalty.clone();
                    st(|s| {
                        s.offers = l.offers;
                        s.names = l.names;
                        s.categories = l.categories;
                        s.brands = l.brands;
                        s.lists = l.lists;
                        s.coupons = l.coupons;
                        s.vouchers = l.vouchers;
                        s.loyalty = l.loyalty;
                        if !s.lists.iter().any(|x| x.id == s.list_id) {
                            s.list_id = s.lists.first().map(|x| x.id.clone()).unwrap_or_default();
                        }
                    });
                    render(ui);
                    if !g.get_l_dirty() {
                        fill_loyalty(ui, &loyalty);
                    }
                    load_items(ui);
                }
                Err(e) => g.set_error(err_text(&e).into()),
            }
        },
    );
}

fn target_name(s: &St, o: &Offer) -> String {
    if o.scope == "BILL" {
        return "Whole bill".into();
    }
    let name = o.scope_id.as_ref().and_then(|id| s.names.iter().find(|n| &n.0 == id)).map(|n| n.1.clone());
    match name {
        Some(n) => format!("{}: {}", scope_label(&o.scope), n),
        None => scope_label(&o.scope).to_string(),
    }
}

fn render(ui: &AppWindow) {
    let g = ui.global::<OffersState>();
    let day = today();
    let filter = g.get_filter().to_string();
    let count = |n: usize| if n == 0 { "".into() } else { slint::SharedString::from(n.to_string()) };
    st(|s| {
        // Offers.
        let mut counts = [0usize; 4];
        let mut rows: Vec<TableRow> = Vec::new();
        for o in &s.offers {
            let status = status_of(&o.valid_from, &o.valid_to, o.is_active, &day);
            counts[match status {
                Status::Active => 0,
                Status::Scheduled => 1,
                Status::Expired => 2,
                Status::Paused => 3,
            }] += 1;
            if filter != "all" && filter != status.id() {
                continue;
            }
            rows.push(row(
                &o.id,
                &[
                    o.name.clone(),
                    target_name(s, o),
                    offer_value_text(o),
                    if o.min_bill > 0 { rupees_short(o.min_bill) } else { String::new() },
                    validity_text(&o.valid_from, &o.valid_to),
                    o.priority.to_string(),
                    if o.is_stackable { "Yes".into() } else { "No".into() },
                    status.label().to_string(),
                ],
                match status {
                    Status::Active => 0,
                    _ => 1,
                },
            ));
        }
        g.set_offers(model(rows));
        g.set_n_all(count(s.offers.len()));
        g.set_n_active(count(counts[0]));
        g.set_n_scheduled(count(counts[1]));
        g.set_n_expired(count(counts[2]));
        g.set_n_paused(count(counts[3]));
        g.set_has_offers(!s.offers.is_empty());

        // Price lists.
        g.set_lists(model(s.lists.iter().map(|l| row(&l.id, &[l.name.clone(), if l.is_active { "Active".into() } else { "Paused".to_string() }], if l.is_active { 0 } else { 1 })).collect()));
        g.set_list_selected(s.lists.iter().position(|l| l.id == s.list_id).map(|i| i as i32).unwrap_or(-1));
        g.set_list_name(s.lists.iter().find(|l| l.id == s.list_id).map(|l| l.name.clone()).unwrap_or_default().into());

        // Coupons.
        g.set_coupons(model(
            s.coupons
                .iter()
                .map(|c| {
                    let status = coupon_status(c, &day);
                    row(
                        &c.id,
                        &[
                            c.code.clone(),
                            fmt_discount(c.discount),
                            if c.min_bill > 0 { fmt_money(c.min_bill) } else { String::new() },
                            uses_text(c),
                            validity_text(&c.valid_from, &c.valid_to),
                            status.label().to_string(),
                        ],
                        if status == Status::Active { 0 } else { 1 },
                    )
                })
                .collect(),
        ));

        // Gift vouchers.
        g.set_vouchers(model(
            s.vouchers
                .iter()
                .map(|v| {
                    let state = voucher_state(v);
                    row(&v.id, &[v.code.clone(), fmt_money(v.initial), fmt_money(v.initial - v.balance), fmt_money(v.balance), dates::fmt_date(&v.issued_at), state.to_string()], if state == "Active" { 0 } else { 1 })
                })
                .collect(),
        ));
        let open: Micros = s.vouchers.iter().filter(|v| v.is_active).map(|v| v.balance).sum();
        g.set_vouchers_totals(model(if s.vouchers.is_empty() {
            vec![]
        } else {
            vec![format!("{} vouchers", s.vouchers.len()).into(), fmt_money(s.vouchers.iter().map(|v| v.initial).sum()).into(), "".into(), fmt_money(open).into(), "".into(), "".into()]
        }));

        g.set_tabs(model(vec![
            TabItem { id: "offers".into(), label: "Offers".into(), count: count(s.offers.len()) },
            TabItem { id: "pricelists".into(), label: "Price lists".into(), count: count(s.lists.len()) },
            TabItem { id: "coupons".into(), label: "Coupons".into(), count: count(s.coupons.len()) },
            TabItem { id: "vouchers".into(), label: "Gift vouchers".into(), count: count(s.vouchers.len()) },
            TabItem { id: "loyalty".into(), label: "Loyalty".into(), count: if s.loyalty.is_enabled { "On".into() } else { "".into() } },
        ]));
    });
}

/// "Active", "Used" (no balance) or "Cancelled".
pub fn voucher_state(v: &GiftVoucher) -> &'static str {
    if !v.is_active {
        "Cancelled"
    } else if v.balance <= 0 {
        "Used"
    } else {
        "Active"
    }
}

fn set_specs(ui: &AppWindow) {
    let g = ui.global::<OffersState>();
    g.set_offers_spec(table_spec(
        ui,
        &[
            Col::text("Offer", 110.0, 1.4),
            Col::text("Applies to", 120.0, 1.2),
            Col::text("Value", 90.0, 0.4),
            Col::num("Min. bill", 70.0),
            Col::text("Valid", 196.0, 0.6),
            Col::num("Priority", 56.0),
            Col::text("Stacks", 48.0, 0.0),
            Col::text("Status", 74.0, 0.0),
        ],
    ));
    g.set_lists_spec(table_spec(ui, &[Col::text("Price list", 120.0, 1.0), Col::text("Status", 60.0, 0.0)]));
    g.set_items_spec(table_spec(ui, &[Col::text("Product", 180.0, 1.0), Col::num("Price (₹)", 110.0)]));
    g.set_coupons_spec(table_spec(
        ui,
        &[Col::text("Code", 120.0, 1.0), Col::num("Discount", 80.0), Col::num("Min. bill (₹)", 100.0), Col::text("Used", 100.0, 0.4), Col::text("Valid", 196.0, 0.6), Col::text("Status", 80.0, 0.0)],
    ));
    g.set_vouchers_spec(table_spec(
        ui,
        &[Col::text("Code", 130.0, 1.0), Col::num("Value (₹)", 100.0), Col::num("Used (₹)", 100.0), Col::num("Balance (₹)", 110.0), Col::date("Issued"), Col::text("Status", 84.0, 0.0)],
    ));
}

fn show(ui: &AppWindow) {
    let g = ui.global::<OffersState>();
    g.set_can_edit(can_edit());
    set_specs(ui);
    if let Some(p) = shell::take_param() {
        if ["offers", "pricelists", "coupons", "vouchers", "loyalty"].contains(&p.as_str()) {
            g.set_tab(p.into());
        }
    }
    load(ui);
}

// ---------- Offer editor ----------

fn set_offer_errors(ui: &AppWindow, e: &OfferErrors) {
    let g = ui.global::<OffersState>();
    g.set_oe_name(e.name.as_str().into());
    g.set_oe_target(e.target.as_str().into());
    g.set_oe_value(e.value.as_str().into());
    g.set_oe_buy(e.buy.as_str().into());
    g.set_oe_min(e.min_bill.as_str().into());
    g.set_oe_dates(e.dates.as_str().into());
    g.set_oe_priority(e.priority.as_str().into());
}

/// Fills the target choices of the offer form for the scope: categories or brands.
fn fill_targets(ui: &AppWindow) {
    let g = ui.global::<OffersState>();
    let scope = scope_code(g.get_o_scope().as_str());
    let rows: Vec<TableRow> = st(|s| match scope {
        "CATEGORY" => s.categories.iter().map(|c| row(&c.id, std::slice::from_ref(&c.name), 0)).collect(),
        "BRAND" => s.brands.iter().map(|c| row(&c.id, std::slice::from_ref(&c.name), 0)).collect(),
        _ => Vec::new(),
    });
    g.set_o_targets(model(rows));
}

fn fill_offer_status(ui: &AppWindow) {
    let g = ui.global::<OffersState>();
    let status = status_of(g.get_o_from().as_str(), g.get_o_to().as_str(), g.get_o_active(), &today());
    g.set_o_status(status.label().into());
    g.set_o_status_tone(status.tone());
}

fn open_offer(ui: &AppWindow, o: Offer) {
    let g = ui.global::<OffersState>();
    let is_new = o.id.is_empty();
    g.set_o_title(if is_new { "New offer".into() } else if can_edit() { "Edit offer".into() } else { "Offer".into() });
    g.set_o_name(o.name.as_str().into());
    g.set_o_scope(scope_label(if is_new { "PRODUCT" } else { &o.scope }).into());
    g.set_o_kind(type_label(&o.kind).into());
    g.set_o_target_id(o.scope_id.clone().unwrap_or_default().into());
    g.set_o_target_name(st(|s| o.scope_id.as_ref().and_then(|id| s.names.iter().find(|n| &n.0 == id)).map(|n| n.1.clone()).unwrap_or_default()).into());
    g.set_o_value(match o.kind.as_str() {
        "PERCENT" | "BILL_PERCENT" => fmt_bps(o.value_bps).into(),
        "AMOUNT" | "BILL_AMOUNT" => fmt_money(o.value_amount).replace(',', "").into(),
        _ => "".into(),
    });
    g.set_o_buy(if o.buy_qty > 0 { fmt_qty(o.buy_qty).into() } else { "".into() });
    g.set_o_get(if o.get_qty > 0 { fmt_qty(o.get_qty).into() } else { "".into() });
    g.set_o_min(if o.min_bill > 0 { fmt_money(o.min_bill).replace(',', "").into() } else { "".into() });
    g.set_o_from(o.valid_from.as_str().into());
    g.set_o_to(o.valid_to.as_str().into());
    g.set_o_priority(o.priority.to_string().into());
    g.set_o_stackable(o.is_stackable);
    g.set_o_active(is_new || o.is_active);
    set_offer_errors(ui, &OfferErrors::default());
    g.set_form_error("".into());
    g.set_busy(false);
    st(|s| s.offer = o);
    fill_targets(ui);
    fill_offer_status(ui);
    g.set_drawer("offer".into());
}

fn save_offer(ui: &AppWindow) {
    let g = ui.global::<OffersState>();
    if g.get_busy() || deny(ui) {
        return;
    }
    let text = OfferText {
        name: g.get_o_name().to_string(),
        scope: g.get_o_scope().to_string(),
        kind: g.get_o_kind().to_string(),
        target_id: g.get_o_target_id().to_string(),
        value: g.get_o_value().to_string(),
        buy: g.get_o_buy().to_string(),
        get: g.get_o_get().to_string(),
        min_bill: g.get_o_min().to_string(),
        from: g.get_o_from().to_string(),
        to: g.get_o_to().to_string(),
        priority: g.get_o_priority().to_string(),
        stackable: g.get_o_stackable(),
        active: g.get_o_active(),
    };
    let base = st(|s| s.offer.clone());
    let offer = match build_offer(&text, &base) {
        Ok(o) => o,
        Err(e) => {
            set_offer_errors(ui, &e);
            g.set_form_error("Correct the marked fields. Nothing is saved yet.".into());
            return;
        }
    };
    set_offer_errors(ui, &OfferErrors::default());
    g.set_form_error("".into());
    g.set_busy(true);
    let cx = ctx();
    bg(move |b| b.save_offer(&cx, offer).map(|o| o.name), |ui, r| saved(ui, r, "The offer is not saved."));
}

/// Handles the result of a save in a side panel: closes the panel and loads the lists, or shows the error.
fn saved(ui: &AppWindow, r: ApiResult<String>, fail: &str) {
    let g = ui.global::<OffersState>();
    g.set_busy(false);
    match r {
        Ok(name) => {
            g.set_drawer("".into());
            toast(ui, &format!("{name} is saved."), 3);
            if on_screen() {
                load(ui);
            }
        }
        Err(e) => g.set_form_error(format!("{fail} {}", sentence(&err_text(&e))).into()),
    }
}

// ---------- Price lists ----------

fn load_items(ui: &AppWindow) {
    let g = ui.global::<OffersState>();
    let id = st(|s| s.list_id.clone());
    if id.is_empty() {
        g.set_items(model(vec![]));
        st(|s| s.items.clear());
        return;
    }
    bg(
        move |b| b.price_list_items(&id).map(|i| (id, i)),
        |ui, r| {
            if !on_screen() {
                return;
            }
            match r {
                Ok((id, items)) => {
                    if st(|s| s.list_id != id) {
                        return;
                    }
                    let g = ui.global::<OffersState>();
                    g.set_items(model(items.iter().map(|i| row(&i.product_id, &[i.product_name.clone(), fmt_money(i.price)], 0)).collect()));
                    g.set_items_count(if items.is_empty() { "".into() } else if items.len() == 1 { "1 product with a special price".into() } else { format!("{} products with a special price", items.len()).into() });
                    st(|s| s.items = items);
                }
                Err(e) => toast_err(ui, &e),
            }
        },
    );
}

fn open_list(ui: &AppWindow, l: PriceList) {
    let g = ui.global::<OffersState>();
    g.set_p_title(if l.id.is_empty() { "New price list".into() } else { "Edit price list".into() });
    g.set_p_name(l.name.as_str().into());
    g.set_p_active(l.id.is_empty() || l.is_active);
    g.set_pe_name("".into());
    g.set_form_error("".into());
    g.set_busy(false);
    st(|s| s.list = l);
    g.set_drawer("pricelist".into());
}

fn save_list(ui: &AppWindow) {
    let g = ui.global::<OffersState>();
    if g.get_busy() || deny(ui) {
        return;
    }
    let mut l = st(|s| s.list.clone());
    l.name = g.get_p_name().trim().to_string();
    if l.name.is_empty() {
        g.set_pe_name("Enter the name. Example: Wholesale".into());
        return;
    }
    l.is_active = g.get_p_active();
    g.set_pe_name("".into());
    g.set_form_error("".into());
    g.set_busy(true);
    let cx = ctx();
    bg(
        move |b| b.save_price_list(&cx, l),
        |ui, r| {
            if let Ok(l) = &r {
                st(|s| s.list_id = l.id.clone());
            }
            saved(ui, r.map(|l| l.name), "The price list is not saved.");
        },
    );
}

/// Opens the price editor of one product in the selected list.
fn open_item(ui: &AppWindow, p: &Product, price: Option<Micros>) {
    let g = ui.global::<OffersState>();
    g.set_item_name(p.name.as_str().into());
    g.set_item_facts(format!("MRP {} · Standard price {}", rupees_short(p.mrp), rupees_short(p.price)).into());
    g.set_item_price(fmt_money(price.unwrap_or(p.price)).replace(',', "").into());
    g.set_item_is_new(price.is_none());
    g.set_item_error("".into());
    g.set_item_busy(false);
    st(|s| s.item = (p.id.clone(), p.mrp));
    g.set_item_open(true);
}

fn save_item(ui: &AppWindow, remove: bool) {
    let g = ui.global::<OffersState>();
    if g.get_item_busy() || deny(ui) {
        return;
    }
    let (list_id, (product_id, mrp)) = st(|s| (s.list_id.clone(), s.item.clone()));
    if list_id.is_empty() || product_id.is_empty() {
        return;
    }
    let price = if remove {
        None
    } else {
        match check_item_price(g.get_item_price().as_str(), mrp) {
            Ok(p) => Some(p),
            Err(e) => {
                g.set_item_error(e.into());
                return;
            }
        }
    };
    g.set_item_error("".into());
    g.set_item_busy(true);
    let cx = ctx();
    bg(
        move |b| b.set_price_list_item(&cx, &list_id, &product_id, price),
        move |ui, r| {
            let g = ui.global::<OffersState>();
            g.set_item_busy(false);
            match r {
                Ok(()) => {
                    g.set_item_open(false);
                    toast(ui, if remove { "The special price is removed." } else { "The price is saved." }, 3);
                    if on_screen() {
                        load_items(ui);
                    }
                }
                // The error stays next to the price field. Example: the price is more than the MRP.
                Err(e) => g.set_item_error(sentence(&err_text(&e)).into()),
            }
        },
    );
}

// ---------- Coupons ----------

fn set_coupon_errors(ui: &AppWindow, e: &CouponErrors) {
    let g = ui.global::<OffersState>();
    g.set_ce_code(e.code.as_str().into());
    g.set_ce_discount(e.discount.as_str().into());
    g.set_ce_min(e.min_bill.as_str().into());
    g.set_ce_dates(e.dates.as_str().into());
    g.set_ce_max(e.max_uses.as_str().into());
}

fn open_coupon(ui: &AppWindow, c: Coupon) {
    let g = ui.global::<OffersState>();
    let is_new = c.id.is_empty();
    g.set_c_title(if is_new { "New coupon".into() } else if can_edit() { "Edit coupon".into() } else { "Coupon".into() });
    g.set_c_code(c.code.as_str().into());
    g.set_c_discount(if c.discount == Discount::None { "".into() } else { fmt_discount(c.discount).replace(',', "").into() });
    g.set_c_min(if c.min_bill > 0 { fmt_money(c.min_bill).replace(',', "").into() } else { "".into() });
    g.set_c_from(c.valid_from.as_str().into());
    g.set_c_to(c.valid_to.as_str().into());
    g.set_c_max(if c.max_uses > 0 { c.max_uses.to_string().into() } else { "".into() });
    g.set_c_active(is_new || c.is_active);
    g.set_c_used(if is_new { "".into() } else { format!("Used: {}", uses_text(&c)).into() });
    set_coupon_errors(ui, &CouponErrors::default());
    g.set_form_error("".into());
    g.set_busy(false);
    st(|s| s.coupon = c);
    g.set_drawer("coupon".into());
}

fn save_coupon(ui: &AppWindow) {
    let g = ui.global::<OffersState>();
    if g.get_busy() || deny(ui) {
        return;
    }
    let text = CouponText {
        code: g.get_c_code().to_string(),
        discount: g.get_c_discount().to_string(),
        min_bill: g.get_c_min().to_string(),
        from: g.get_c_from().to_string(),
        to: g.get_c_to().to_string(),
        max_uses: g.get_c_max().to_string(),
        active: g.get_c_active(),
    };
    let base = st(|s| s.coupon.clone());
    let coupon = match build_coupon(&text, &base) {
        Ok(c) => c,
        Err(e) => {
            set_coupon_errors(ui, &e);
            g.set_form_error("Correct the marked fields. Nothing is saved yet.".into());
            return;
        }
    };
    set_coupon_errors(ui, &CouponErrors::default());
    g.set_form_error("".into());
    g.set_busy(true);
    let cx = ctx();
    bg(move |b| b.save_coupon(&cx, coupon).map(|c| format!("Coupon {}", c.code)), |ui, r| saved(ui, r, "The coupon is not saved."));
}

// ---------- Gift vouchers ----------

fn open_voucher_new(ui: &AppWindow) {
    let g = ui.global::<OffersState>();
    g.set_v_code("".into());
    g.set_v_amount("".into());
    g.set_ve_code("".into());
    g.set_ve_amount("".into());
    g.set_form_error("".into());
    g.set_busy(false);
    g.set_drawer("voucher-new".into());
}

fn issue_voucher(ui: &AppWindow) {
    let g = ui.global::<OffersState>();
    if g.get_busy() || deny(ui) {
        return;
    }
    let code = g.get_v_code().trim().to_uppercase();
    let amount = parse_money(g.get_v_amount().as_str()).filter(|m| *m > 0);
    // An empty code is allowed: the back end makes one.
    let code_bad = !code.is_empty() && !code_ok(&code);
    g.set_ve_code(if code_bad { "Use 1 to 32 letters and digits, or leave it empty for an automatic code.".into() } else { "".into() });
    g.set_ve_amount(if amount.is_none() { "Enter an amount larger than 0. Example: 500".into() } else { "".into() });
    let (Some(amount), false) = (amount, code_bad) else { return };
    g.set_form_error("".into());
    g.set_busy(true);
    let cx = ctx();
    bg(move |b| b.issue_gift_voucher(&cx, &code, amount).map(|v| format!("Gift voucher {}", v.code)), |ui, r| saved(ui, r, "The voucher is not issued."));
}

fn open_voucher(ui: &AppWindow, v: &GiftVoucher) {
    let g = ui.global::<OffersState>();
    let fact = |label: &str, value: String| KeyValueItem { label: label.into(), value: value.into() };
    g.set_v_title(format!("Gift voucher {}", v.code).into());
    g.set_v_state(voucher_state(v).into());
    g.set_v_balance(format!("₹{}", fmt_money(v.balance)).into());
    g.set_v_share(if v.initial > 0 { (v.balance as f64 / v.initial as f64).clamp(0.0, 1.0) as f32 } else { 0.0 });
    g.set_v_facts(model(vec![
        fact("Code", v.code.clone()),
        fact("Issued on", dates::fmt_date_time(&v.issued_at)),
        fact("Value at issue", format!("₹{}", fmt_money(v.initial))),
        fact("Used", format!("₹{}", fmt_money(v.initial - v.balance))),
        fact("Balance", format!("₹{}", fmt_money(v.balance))),
    ]));
    g.set_drawer("voucher".into());
}

// ---------- Loyalty ----------

fn set_loyalty_errors(ui: &AppWindow, e: &LoyaltyErrors) {
    let g = ui.global::<OffersState>();
    g.set_le_per100(e.per_100.as_str().into());
    g.set_le_value(e.value.as_str().into());
    g.set_le_min(e.min.as_str().into());
}

fn fill_loyalty(ui: &AppWindow, l: &LoyaltySettings) {
    let g = ui.global::<OffersState>();
    g.set_l_enabled(l.is_enabled);
    g.set_l_per100(l.points_per_100.to_string().into());
    g.set_l_value(fmt_money(l.point_value).into());
    g.set_l_min(l.min_redeem_points.to_string().into());
    g.set_l_example(loyalty_example(l).into());
    set_loyalty_errors(ui, &LoyaltyErrors::default());
    g.set_l_dirty(false);
    g.set_l_saving(false);
}

fn read_loyalty(ui: &AppWindow) -> Result<LoyaltySettings, LoyaltyErrors> {
    let g = ui.global::<OffersState>();
    build_loyalty(g.get_l_enabled(), g.get_l_per100().as_str(), g.get_l_value().as_str(), g.get_l_min().as_str())
}

/// Shows the worked example again after each change of a field.
fn loyalty_changed(ui: &AppWindow) {
    let g = ui.global::<OffersState>();
    g.set_l_dirty(true);
    match read_loyalty(ui) {
        Ok(l) => {
            set_loyalty_errors(ui, &LoyaltyErrors::default());
            g.set_l_example(loyalty_example(&l).into());
        }
        Err(e) => {
            set_loyalty_errors(ui, &e);
            g.set_l_example("Correct the marked fields to see an example.".into());
        }
    }
}

fn save_loyalty(ui: &AppWindow) {
    let g = ui.global::<OffersState>();
    if g.get_l_saving() || deny(ui) {
        return;
    }
    let l = match read_loyalty(ui) {
        Ok(l) => l,
        Err(e) => {
            set_loyalty_errors(ui, &e);
            toast(ui, "Correct the marked fields. Nothing is saved yet.", 2);
            return;
        }
    };
    g.set_l_saving(true);
    let cx = ctx();
    let keep = l.clone();
    bg(
        move |b| b.save_loyalty_settings(&cx, l),
        move |ui, r| {
            let g = ui.global::<OffersState>();
            g.set_l_saving(false);
            match r {
                Ok(()) => {
                    st(|s| s.loyalty = keep.clone());
                    fill_loyalty(ui, &keep);
                    render(ui);
                    toast(ui, "The loyalty rules are saved.", 3);
                }
                Err(e) => toast(ui, &format!("The loyalty rules are not saved. {}", sentence(&err_text(&e))), 2),
            }
        },
    );
}

// ---------- Wiring ----------

fn action(ui: &AppWindow, id: &str, arg: &str) {
    let g = ui.global::<OffersState>();
    match id {
        "refresh" => load(ui),
        "tab" => {
            if g.get_l_dirty() && g.get_tab() == "loyalty" && arg != "loyalty" {
                toast(ui, "Save or discard the loyalty changes first.", 0);
                return;
            }
            g.set_tab(arg.into());
        }
        "filter" => {
            g.set_filter(arg.into());
            render(ui);
        }
        "close" => g.set_drawer("".into()),
        "sell" => shell::navigate(ui, "sell"),

        "offer-new" => {
            if !deny(ui) {
                open_offer(ui, Offer { is_active: true, kind: "PERCENT".into(), scope: "PRODUCT".into(), ..Offer::default() });
            }
        }
        "offer-edit" => {
            if let Some(o) = st(|s| s.offers.iter().find(|o| o.id == arg).cloned()) {
                open_offer(ui, o);
            }
        }
        "offer-scope" => {
            g.set_o_scope(arg.into());
            g.set_o_target_id("".into());
            g.set_o_target_name("".into());
            g.set_oe_target("".into());
            if arg == "Whole bill" && g.get_o_kind() == "Buy X get Y" {
                g.set_o_kind("Percent".into());
            }
            fill_targets(ui);
        }
        "offer-kind" => {
            g.set_o_kind(arg.into());
            g.set_oe_value("".into());
            g.set_oe_buy("".into());
        }
        "offer-target" => {
            let name = st(|s| s.categories.iter().find(|c| c.id == arg).map(|c| c.name.clone()).or_else(|| s.brands.iter().find(|c| c.id == arg).map(|c| c.name.clone()))).unwrap_or_default();
            g.set_o_target_id(arg.into());
            g.set_o_target_name(name.into());
            g.set_oe_target("".into());
        }
        "offer-product" => crate::shell_menu::pick_product(ui, "Select the product of the offer", |ui, p| {
            let g = ui.global::<OffersState>();
            st(|s| s.names.push((p.id.clone(), p.name.clone())));
            g.set_o_target_id(p.id.into());
            g.set_o_target_name(p.name.into());
            g.set_oe_target("".into());
        }),
        "offer-status" => fill_offer_status(ui),
        "offer-save" => save_offer(ui),

        "list-new" => {
            if !deny(ui) {
                open_list(ui, PriceList { is_active: true, ..PriceList::default() });
            }
        }
        "list-edit" => {
            if deny(ui) {
                return;
            }
            let id = if arg.is_empty() { st(|s| s.list_id.clone()) } else { arg.to_string() };
            if let Some(l) = st(|s| s.lists.iter().find(|l| l.id == id).cloned()) {
                open_list(ui, l);
            }
        }
        "list-select" => {
            st(|s| s.list_id = arg.to_string());
            g.set_list_name(st(|s| s.lists.iter().find(|l| l.id == arg).map(|l| l.name.clone()).unwrap_or_default()).into());
            g.set_items(model(vec![]));
            g.set_items_count("".into());
            g.set_item_open(false);
            load_items(ui);
        }
        "list-save" => save_list(ui),
        "item-add" => {
            if deny(ui) {
                return;
            }
            crate::shell_menu::pick_product(ui, "Select a product for the price list", |ui, p| {
                let price = st(|s| s.items.iter().find(|i| i.product_id == p.id).map(|i| i.price));
                open_item(ui, &p, price);
            });
        }
        "item-edit" => {
            if !can_edit() {
                return;
            }
            let Some(item) = st(|s| s.items.iter().find(|i| i.product_id == arg).cloned()) else { return };
            let cx = ctx();
            bg(
                move |b| b.product(&cx, &item.product_id).map(|p| (p, item.price)),
                |ui, r| match r {
                    Ok((p, price)) => open_item(ui, &p, Some(price)),
                    Err(e) => toast_err(ui, &e),
                },
            );
        }
        "item-save" => save_item(ui, false),
        "item-remove" => save_item(ui, true),
        "item-close" => g.set_item_open(false),

        "coupon-new" => {
            if !deny(ui) {
                open_coupon(ui, Coupon { is_active: true, ..Coupon::default() });
            }
        }
        "coupon-edit" => {
            if let Some(c) = st(|s| s.coupons.iter().find(|c| c.id == arg).cloned()) {
                open_coupon(ui, c);
            }
        }
        "coupon-save" => save_coupon(ui),

        "voucher-new" => {
            if !deny(ui) {
                open_voucher_new(ui);
            }
        }
        "voucher-issue" => issue_voucher(ui),
        "voucher-open" => {
            if let Some(v) = st(|s| s.vouchers.iter().find(|v| v.id == arg).cloned()) {
                open_voucher(ui, &v);
            }
        }

        "loyalty-changed" => loyalty_changed(ui),
        "loyalty-save" => save_loyalty(ui),
        "loyalty-discard" => {
            let l = st(|s| s.loyalty.clone());
            fill_loyalty(ui, &l);
        }
        _ => {}
    }
}

/// Debug steps for screenshots: `offers_tab:ID`, `offers_seed`, `offers_new`, `offers_edit:N`, `offers_bad`,
/// `offers_coupon`, `offers_voucher:N`, `offers_item`, `offers_item_bad`.
#[cfg(debug_assertions)]
pub fn dev_step(ui: &AppWindow, name: &str, arg: &str) {
    let g = ui.global::<OffersState>();
    let n: usize = arg.parse().unwrap_or(0);
    match name {
        "offers_tab" => action(ui, "tab", arg),
        "offers_new" => action(ui, "offer-new", ""),
        "offers_edit" => {
            if let Some(id) = st(|s| s.offers.get(n).map(|o| o.id.clone())) {
                action(ui, "offer-edit", &id);
            }
        }
        "offers_scope" => action(ui, "offer-scope", arg),
        "offers_bad" => {
            g.set_o_name("".into());
            g.set_o_value("abc".into());
            g.set_o_priority("high".into());
            action(ui, "offer-save", "");
        }
        "offers_coupon" => action(ui, "coupon-new", ""),
        "offers_list_select" => {
            if let Some(id) = st(|s| s.lists.get(n).map(|l| l.id.clone())) {
                action(ui, "list-select", &id);
            }
        }
        "offers_voucher_new" => action(ui, "voucher-new", ""),
        "offers_list_edit" => {
            if let Some(id) = st(|s| s.lists.get(n).map(|l| l.id.clone())) {
                action(ui, "list-edit", &id);
            }
        }
        "offers_voucher" => {
            if let Some(id) = st(|s| s.vouchers.get(n).map(|v| v.id.clone())) {
                action(ui, "voucher-open", &id);
            }
        }
        "offers_item" => {
            if let Some(id) = st(|s| s.items.get(n).map(|i| i.product_id.clone())) {
                action(ui, "item-edit", &id);
            }
        }
        // A price above the MRP: the back end refuses it, and the error shows next to the field.
        "offers_item_bad" => {
            g.set_item_price("99999".into());
            st(|s| s.item.1 = 0);
            action(ui, "item-save", "");
        }
        "offers_loyalty_edit" => {
            g.set_l_enabled(true);
            g.set_l_per100("1".into());
            g.set_l_value("0.50".into());
            g.set_l_min("100".into());
            action(ui, "loyalty-changed", "");
        }
        // Makes demo offers, a price list, coupons and vouchers.
        "offers_seed" => {
            let cx = ctx();
            let day = dates::today_local();
            let iso = |d: i64| dates::iso(day + chrono::Duration::days(d));
            let (past_a, past_b, soon, later) = (iso(-40), iso(-10), iso(7), iso(30));
            bg(
                move |b| {
                    let products = b.search_products(&cx, "", 20, 0).unwrap_or_default();
                    let cats = b.categories().unwrap_or_default();
                    let mk = |name: &str, kind: &str, scope: &str, id: Option<Id>| Offer { name: name.into(), kind: kind.into(), scope: scope.into(), scope_id: id, is_active: true, ..Offer::default() };
                    let p0 = products.first().map(|p| p.id.clone());
                    let _ = b.save_offer(&cx, Offer { value_bps: 1000, valid_to: later.clone(), priority: 1, ..mk("Festival 10% off", "PERCENT", "CATEGORY", cats.first().map(|c| c.id.clone())) });
                    let _ = b.save_offer(&cx, Offer { buy_qty: 2000, get_qty: 1000, ..mk("Buy 2 get 1", "BUY_X_GET_Y", "PRODUCT", p0.clone()) });
                    let _ = b.save_offer(&cx, Offer { value_amount: 50_000_000, min_bill: 1_000_000_000, valid_from: soon.clone(), valid_to: later.clone(), is_stackable: true, ..mk("₹50 off above ₹1,000", "BILL_AMOUNT", "BILL", None) });
                    let _ = b.save_offer(&cx, Offer { value_bps: 500, valid_from: past_a.clone(), valid_to: past_b.clone(), ..mk("Monsoon 5% off", "BILL_PERCENT", "BILL", None) });
                    let _ = b.save_offer(&cx, Offer { value_bps: 1500, is_active: false, ..mk("Clearance 15%", "PERCENT", "PRODUCT", products.get(1).map(|p| p.id.clone())) });
                    if let Ok(l) = b.save_price_list(&cx, PriceList { name: "Wholesale".into(), is_active: true, ..PriceList::default() }) {
                        for p in products.iter().take(6) {
                            let _ = b.set_price_list_item(&cx, &l.id, &p.id, Some(p.price - p.price / 10));
                        }
                    }
                    let _ = b.save_price_list(&cx, PriceList { name: "Staff".into(), is_active: true, ..PriceList::default() });
                    let _ = b.save_coupon(&cx, Coupon { code: "WELCOME10".into(), discount: Discount::Percent(1000), max_uses: 100, valid_to: later.clone(), is_active: true, ..Coupon::default() });
                    let _ = b.save_coupon(&cx, Coupon { code: "FLAT50".into(), discount: Discount::Amount(50_000_000), min_bill: 500_000_000, is_active: true, ..Coupon::default() });
                    let _ = b.save_coupon(&cx, Coupon { code: "OLD5".into(), discount: Discount::Percent(500), valid_from: past_a, valid_to: past_b, is_active: true, ..Coupon::default() });
                    let _ = b.issue_gift_voucher(&cx, "GV-1001", 500_000_000);
                    let _ = b.issue_gift_voucher(&cx, "GV-1002", 1_000_000_000);
                },
                |ui, _| load(ui),
            );
        }
        _ => {}
    }
}

pub fn init(ui: &AppWindow) {
    shell::on_show("offers", show);
    let g = ui.global::<OffersState>();
    let weak = ui.as_weak();
    g.on_action(move |id, arg| {
        if let Some(ui) = weak.upgrade() {
            action(&ui, id.as_str(), arg.as_str());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shop() -> (rasidu_store::SqliteBackend, Ctx) {
        let b = rasidu_store::SqliteBackend::open_in_memory().expect("open");
        let session = b
            .onboard(OnboardingInput {
                org_name: "Demo".into(),
                store: Store { name: "Main".into(), state_code: "36".into(), is_active: true, ..Store::default() },
                owner_name: "Asha".into(),
                owner_username: "owner".into(),
                owner_password: "secret1".into(),
                owner_pin: "1234".into(),
                load_demo_data: true,
                ..OnboardingInput::default()
            })
            .expect("onboard");
        let store = b.stores().expect("stores").remove(0);
        let cx = Ctx { user_id: session.user.id, store_id: store.id, register_id: None };
        (b, cx)
    }

    fn offer_text() -> OfferText {
        OfferText { name: "Tea 10%".into(), scope: "Product".into(), kind: "Percent".into(), target_id: "p1".into(), value: "10%".into(), priority: "0".into(), active: true, ..OfferText::default() }
    }

    #[test]
    fn offer_status_follows_dates_and_the_active_flag() {
        let today = "2026-11-27";
        assert_eq!(status_of("", "", true, today), Status::Active);
        assert_eq!(status_of("2026-11-27", "2026-11-27", true, today), Status::Active);
        assert_eq!(status_of("2026-12-01", "", true, today), Status::Scheduled);
        assert_eq!(status_of("", "2026-11-26", true, today), Status::Expired);
        // An expired offer shows as expired, also when it is not active.
        assert_eq!(status_of("", "2026-11-26", false, today), Status::Expired);
        assert_eq!(status_of("", "", false, today), Status::Paused);
        assert_eq!(status_of("2026-12-01", "", false, today), Status::Paused);
        assert_eq!(Status::Scheduled.label(), "Scheduled");
        assert_eq!(validity_text("", ""), "Always");
        assert_eq!(validity_text("2026-11-01", "2026-11-30"), "1 Nov 2026 to 30 Nov 2026");
        assert!(!validity_text("", "2026-11-30").contains("2026-11"));
    }

    #[test]
    fn offer_form_makes_the_kind_from_scope_and_type() {
        let o = build_offer(&offer_text(), &Offer::default()).expect("valid");
        assert_eq!((o.kind.as_str(), o.scope.as_str(), o.value_bps, o.scope_id.as_deref()), ("PERCENT", "PRODUCT", 1000, Some("p1")));
        let bill = build_offer(&OfferText { scope: "Whole bill".into(), kind: "Amount".into(), value: "50".into(), target_id: "old".into(), min_bill: "1,000".into(), ..offer_text() }, &Offer::default()).expect("valid");
        assert_eq!((bill.kind.as_str(), bill.scope.as_str(), bill.value_amount, bill.scope_id.clone(), bill.min_bill), ("BILL_AMOUNT", "BILL", 50_000_000, None, 1_000_000_000));
        assert_eq!(offer_value_text(&bill), "₹50 off");
        let bxgy = build_offer(&OfferText { kind: "Buy X get Y".into(), buy: "2".into(), get: "1".into(), value: "".into(), ..offer_text() }, &Offer::default()).expect("valid");
        assert_eq!((bxgy.kind.as_str(), bxgy.buy_qty, bxgy.get_qty), ("BUY_X_GET_Y", 2000, 1000));
        assert_eq!(offer_value_text(&bxgy), "Buy 2 get 1");
        assert_eq!(type_label(&bxgy.kind), "Buy X get Y");
    }

    #[test]
    fn offer_form_reports_each_bad_field() {
        let bad = OfferText { name: " ".into(), target_id: "".into(), value: "abc".into(), min_bill: "x".into(), from: "2026-12-01".into(), to: "2026-11-01".into(), priority: "high".into(), ..offer_text() };
        let e = build_offer(&bad, &Offer::default()).expect_err("errors");
        assert!(!e.name.is_empty() && !e.target.is_empty() && !e.value.is_empty() && !e.min_bill.is_empty() && !e.dates.is_empty() && !e.priority.is_empty());
        // A percent above 100 and an amount with a percent sign are errors, not a silent zero.
        assert!(build_offer(&OfferText { value: "150%".into(), ..offer_text() }, &Offer::default()).is_err());
        assert!(build_offer(&OfferText { kind: "Amount".into(), value: "10%".into(), ..offer_text() }, &Offer::default()).is_err());
        assert!(!build_offer(&OfferText { kind: "Buy X get Y".into(), buy: "2".into(), ..offer_text() }, &Offer::default()).expect_err("qty").buy.is_empty());
    }

    #[test]
    fn offer_saves_and_loads_again() {
        let (b, cx) = shop();
        let p = b.search_products(&cx, "", 1, 0).expect("products").remove(0);
        let text = OfferText { target_id: p.id.clone(), from: "2026-11-01".into(), to: "2026-11-30".into(), priority: "2".into(), stackable: true, ..offer_text() };
        let saved = b.save_offer(&cx, build_offer(&text, &Offer::default()).expect("valid")).expect("save");
        let again = b.offers().expect("offers").into_iter().find(|o| o.id == saved.id).expect("found");
        assert_eq!((again.name.as_str(), again.value_bps, again.priority, again.is_stackable, again.scope_id.as_deref()), ("Tea 10%", 1000, 2, true, Some(p.id.as_str())));
        assert_eq!(status_of(&again.valid_from, &again.valid_to, again.is_active, "2026-11-15"), Status::Active);
        // An edit keeps the id. Pause the offer.
        let edited = b.save_offer(&cx, build_offer(&OfferText { active: false, value: "12.5%".into(), ..text }, &again).expect("valid")).expect("edit");
        assert_eq!(edited.id, saved.id);
        let list = b.offers().expect("offers");
        let o = list.iter().find(|o| o.id == saved.id).expect("found");
        assert_eq!(o.value_bps, 1250);
        assert_eq!(status_of(&o.valid_from, &o.valid_to, o.is_active, "2026-11-15"), Status::Paused);
        // The back end refuses an offer without a target. The form finds this first.
        assert!(build_offer(&OfferText { target_id: String::new(), ..offer_text() }, &Offer::default()).is_err());
    }

    #[test]
    fn price_list_refuses_a_price_above_the_mrp() {
        let (b, cx) = shop();
        let p = b.search_products(&cx, "", 50, 0).expect("products").into_iter().find(|p| p.mrp > 0).expect("product with MRP");
        let list = b.save_price_list(&cx, PriceList { name: "Wholesale".into(), is_active: true, ..PriceList::default() }).expect("list");
        // The form check gives a text with the MRP.
        let e = check_item_price(&fmt_money(p.mrp + 1_000_000), p.mrp).expect_err("above MRP");
        assert!(e.contains("MRP"), "{e}");
        assert!(check_item_price("abc", p.mrp).is_err());
        assert!(check_item_price("0", p.mrp).is_err());
        // The back end gives the same refusal, and the text is a full sentence for the user.
        let err = b.set_price_list_item(&cx, &list.id, &p.id, Some(p.mrp + 1_000_000)).expect_err("back end refuses");
        assert_eq!(sentence(&err_text(&err)), "The price cannot be more than the MRP.");
        assert!(b.price_list_items(&list.id).expect("items").is_empty());
        // A good price saves, then a remove clears it.
        let price = check_item_price(&fmt_money(p.mrp), p.mrp).expect("MRP is allowed");
        b.set_price_list_item(&cx, &list.id, &p.id, Some(price)).expect("save");
        assert_eq!(b.price_list_items(&list.id).expect("items").first().map(|i| i.price), Some(p.mrp));
        b.set_price_list_item(&cx, &list.id, &p.id, None).expect("remove");
        assert!(b.price_list_items(&list.id).expect("items").is_empty());
    }

    #[test]
    fn coupon_form_and_save() {
        let (b, cx) = shop();
        let text = CouponText { code: " diwali10 ".into(), discount: "10%".into(), min_bill: "500".into(), max_uses: "3".into(), active: true, ..CouponText::default() };
        let c = build_coupon(&text, &Coupon::default()).expect("valid");
        assert_eq!((c.code.as_str(), c.discount, c.min_bill, c.max_uses), ("DIWALI10", Discount::Percent(1000), 500_000_000, 3));
        let saved = b.save_coupon(&cx, c).expect("save");
        assert_eq!(uses_text(&saved), "0 of 3");
        assert_eq!(coupon_status(&saved, "2026-11-27"), Status::Active);
        assert_eq!(coupon_status(&Coupon { used: 3, ..saved.clone() }, "2026-11-27"), Status::Expired);
        let e = build_coupon(&CouponText { code: "A B".into(), discount: "free".into(), min_bill: "x".into(), from: "2026-12-02".into(), to: "2026-12-01".into(), max_uses: "many".into(), active: true }, &Coupon::default()).expect_err("errors");
        assert!(!e.code.is_empty() && !e.discount.is_empty() && !e.min_bill.is_empty() && !e.dates.is_empty() && !e.max_uses.is_empty());
        // Vouchers: issue, then the state follows the balance.
        let v = b.issue_gift_voucher(&cx, "GV-1", 500_000_000).expect("issue");
        assert_eq!((v.balance, voucher_state(&v)), (500_000_000, "Active"));
        assert_eq!(voucher_state(&GiftVoucher { balance: 0, ..v }), "Used");
    }

    #[test]
    fn loyalty_example_shows_points_and_value() {
        let l = build_loyalty(true, "1", "0.50", "").expect("valid");
        assert_eq!(loyalty_example(&l), "A ₹1,000 bill earns 10 points worth ₹5.");
        let l = build_loyalty(true, "2", "1", "100").expect("valid");
        assert_eq!(loyalty_example(&l), "A ₹1,000 bill earns 20 points worth ₹20. The customer can pay with points from 100 points (₹100).");
        let e = build_loyalty(true, "one", "abc", "x").expect_err("errors");
        assert!(!e.per_100.is_empty() && !e.value.is_empty() && !e.min.is_empty());
        // Zero points with loyalty on is an error. With loyalty off it is allowed.
        assert!(build_loyalty(true, "0", "1", "").is_err());
        assert!(build_loyalty(false, "0", "0", "").is_ok());
        let (b, cx) = shop();
        b.save_loyalty_settings(&cx, build_loyalty(true, "1", "0.50", "50").expect("valid")).expect("save");
        let saved = b.loyalty_settings().expect("load");
        assert_eq!((saved.is_enabled, saved.points_per_100, saved.point_value, saved.min_redeem_points), (true, 1, 500_000, 50));
    }
}
