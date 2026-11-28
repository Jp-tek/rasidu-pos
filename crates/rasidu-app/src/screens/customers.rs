//! Customers controller: customer list, khata ageing, customer detail (khata ledger, loyalty, bills),
//! the add and edit form, the collect payment form, and the statement print.

use std::cell::RefCell;

use rasidu_api::*;
use rasidu_core::perm;
use slint::ComponentHandle;

use crate::app::{bg, bg_slow, can, ctx, data_dir, err_text, model, row, toast, toast_err, with};
use crate::dates;
use crate::money::{fmt_money, parse_money};
use crate::print_wiring;
use crate::shell::{self, table_spec, Col};
use crate::{AppWindow, CustomersState, KeyValueItem, TabItem, TableRow};

const PAGE: usize = 50;
const LOAD_LIMIT: u32 = 500;

// ---------- Pure logic ----------

/// The text of the customer form fields.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CustomerText {
    pub name: String,
    pub phone: String,
    pub gstin: String,
    pub state_code: String,
    pub address: String,
    pub credit_limit: String,
}

/// Error texts for the customer form. An empty text = the field is valid.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CustomerErrors {
    pub name: String,
    pub phone: String,
    pub gstin: String,
    pub state_code: String,
    pub credit_limit: String,
}

impl CustomerErrors {
    pub fn is_empty(&self) -> bool {
        *self == CustomerErrors::default()
    }
}

/// Checks the form. Gives the customer to save, or one error for each bad field.
pub fn validate_customer(t: &CustomerText, base: &Customer) -> Result<Customer, CustomerErrors> {
    let mut e = CustomerErrors::default();
    let mut c = base.clone();
    c.name = t.name.trim().to_string();
    if c.name.is_empty() {
        e.name = "Enter the customer name.".into();
    }
    let phone: String = t.phone.chars().filter(|ch| !ch.is_whitespace() && *ch != '-').collect();
    let phone = phone.strip_prefix("+91").unwrap_or(&phone).to_string();
    if !phone.is_empty() && (phone.len() != 10 || !phone.chars().all(|ch| ch.is_ascii_digit())) {
        e.phone = "Enter a phone number of 10 digits. Example: 9876543210".into();
    }
    c.phone = phone;
    c.gstin = t.gstin.trim().to_uppercase();
    if !c.gstin.is_empty() && (c.gstin.len() != 15 || !c.gstin.chars().all(|ch| ch.is_ascii_alphanumeric())) {
        e.gstin = "A GSTIN has 15 letters and digits. Example: 36ABCDE1234F1Z5".into();
    }
    c.state_code = t.state_code.trim().to_string();
    if !c.state_code.is_empty() && (c.state_code.len() != 2 || !c.state_code.chars().all(|ch| ch.is_ascii_digit())) {
        e.state_code = "Enter the GST state code of 2 digits. Example: 36".into();
    } else if e.gstin.is_empty() && !c.gstin.is_empty() {
        if c.state_code.is_empty() {
            // The first 2 characters of a GSTIN are the state code.
            c.state_code = c.gstin.chars().take(2).collect();
        } else if !c.gstin.starts_with(&c.state_code) {
            e.state_code = format!("The GSTIN starts with {}. Use the same state code.", c.gstin.chars().take(2).collect::<String>());
        }
    }
    c.address = t.address.trim().to_string();
    if t.credit_limit.trim().is_empty() {
        c.credit_limit = 0;
    } else {
        match parse_money(&t.credit_limit).filter(|m| *m >= 0) {
            Some(m) => c.credit_limit = m,
            None => e.credit_limit = "Enter an amount in rupees. Example: 5000. Use 0 for no khata.".into(),
        }
    }
    if e.is_empty() {
        Ok(c)
    } else {
        Err(e)
    }
}

/// Sorts the customer list. Columns: 0 name, 1 phone, 2 khata balance, 3 credit limit, 4 points.
pub fn sort_customers(list: &mut [Customer], column: i32, ascending: bool) {
    list.sort_by(|a, b| {
        let o = match column {
            1 => a.phone.cmp(&b.phone),
            2 => a.khata_balance.cmp(&b.khata_balance),
            3 => a.credit_limit.cmp(&b.credit_limit),
            4 => a.loyalty_points.cmp(&b.loyalty_points),
            _ => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
        };
        if ascending { o } else { o.reverse() }
    });
}

/// `true` when the customer owes more than the credit limit. A limit of 0 with a balance is also over.
pub fn over_limit(balance: Micros, limit: Micros) -> bool {
    balance > 0 && balance > limit
}

/// Cells of one customer row.
pub fn customer_cells(c: &Customer) -> Vec<String> {
    vec![
        c.name.clone(),
        c.phone.clone(),
        fmt_money(c.khata_balance),
        if c.credit_limit > 0 { fmt_money(c.credit_limit) } else { "No khata".into() },
        c.loyalty_points.to_string(),
        if over_limit(c.khata_balance, c.credit_limit) { "Over limit".into() } else { String::new() },
    ]
}

/// Sums of the ageing buckets: (0 to 30, 31 to 60, 61 to 90, over 90, total).
pub fn ageing_totals(list: &[KhataAgeing]) -> [Micros; 5] {
    let mut t = [0i64; 5];
    for a in list {
        t[0] = t[0].saturating_add(a.days_0_30);
        t[1] = t[1].saturating_add(a.days_31_60);
        t[2] = t[2].saturating_add(a.days_61_90);
        t[3] = t[3].saturating_add(a.days_over_90);
        t[4] = t[4].saturating_add(a.total);
    }
    t
}

fn zero_blank(m: Micros) -> String {
    if m == 0 { String::new() } else { fmt_money(m) }
}

/// Cells of one ageing row, and the row tone (2 = over the credit limit).
pub fn ageing_cells(a: &KhataAgeing) -> (Vec<String>, i32) {
    let over = over_limit(a.total, a.credit_limit);
    (
        vec![
            a.name.clone(),
            a.phone.clone(),
            zero_blank(a.days_0_30),
            zero_blank(a.days_31_60),
            zero_blank(a.days_61_90),
            zero_blank(a.days_over_90),
            fmt_money(a.total),
            if a.credit_limit > 0 { fmt_money(a.credit_limit) } else { "None".into() },
            a.last_payment_at.as_deref().map(dates::fmt_date).unwrap_or_else(|| "Never".into()),
            if over { "Over limit".into() } else { String::new() },
        ],
        if over { 2 } else { 0 },
    )
}

/// The totals row of the ageing table.
pub fn ageing_total_cells(list: &[KhataAgeing]) -> Vec<String> {
    let t = ageing_totals(list);
    vec![
        format!("{} customers", list.len()),
        String::new(),
        fmt_money(t[0]),
        fmt_money(t[1]),
        fmt_money(t[2]),
        fmt_money(t[3]),
        fmt_money(t[4]),
        String::new(),
        String::new(),
        String::new(),
    ]
}

/// A plain name for a ledger entry kind.
pub fn kind_label(kind: &str) -> String {
    match kind {
        "OPENING" => "Opening balance".into(),
        "SALE" => "Bill".into(),
        "COLLECTION" => "Payment".into(),
        "RETURN" | "SALE_RETURN" => "Return".into(),
        "VOID" | "SALE_VOID" => "Cancelled bill".into(),
        "SALE_EDIT" => "Bill change".into(),
        "ADJUST" => "Adjustment".into(),
        other => {
            let lower = other.replace('_', " ").to_lowercase();
            let mut ch = lower.chars();
            match ch.next() {
                Some(f) => f.to_uppercase().collect::<String>() + ch.as_str(),
                None => String::new(),
            }
        }
    }
}

/// Cells of one ledger row: date, entry, note, debit, credit, balance.
pub fn ledger_cells(e: &LedgerEntry) -> Vec<String> {
    let entry = if e.ref_no.is_empty() { kind_label(&e.kind) } else { format!("{} {}", kind_label(&e.kind), e.ref_no) };
    vec![
        if e.kind == "OPENING" { dates::fmt_date(&e.at) } else { dates::fmt_short(&e.at) },
        entry,
        if e.kind == "OPENING" { String::new() } else { e.note.clone() },
        zero_blank(e.debit),
        zero_blank(e.credit),
        fmt_money(e.balance),
    ]
}

/// The totals row of the ledger: sums of debit and credit, and the closing balance.
pub fn ledger_total_cells(entries: &[LedgerEntry]) -> Vec<String> {
    let debit: Micros = entries.iter().map(|e| e.debit).sum();
    let credit: Micros = entries.iter().map(|e| e.credit).sum();
    let closing = entries.last().map(|e| e.balance).unwrap_or(0);
    vec!["Closing balance".into(), String::new(), String::new(), fmt_money(debit), fmt_money(credit), fmt_money(closing)]
}

/// Checks the collect payment form. Gives the payment or the error text.
pub fn parse_collection(amount: &str, mode: &str, reference: &str) -> Result<PaymentInput, String> {
    let Some(amount) = parse_money(amount).filter(|m| *m > 0) else {
        return Err("Enter an amount larger than 0. Example: 500".into());
    };
    let mode = match mode {
        "UPI" => PaymentMode::Upi,
        "Card" => PaymentMode::Card,
        _ => PaymentMode::Cash,
    };
    Ok(PaymentInput { mode, amount, reference: reference.trim().to_string() })
}

/// The money value of loyalty points.
pub fn points_value(points: i64, l: &LoyaltySettings) -> Micros {
    points.max(0).saturating_mul(l.point_value)
}

/// Starts a back-end error text with a capital letter and ends it with a full stop.
pub fn sentence(text: &str) -> String {
    let mut ch = text.trim().chars();
    let mut out = match ch.next() {
        Some(f) => f.to_uppercase().collect::<String>() + ch.as_str(),
        None => return String::new(),
    };
    if !out.ends_with(['.', '?', '!']) {
        out.push('.');
    }
    out
}

/// What the screen does with a navigation argument.
#[derive(Debug, Clone, PartialEq)]
pub enum Param {
    None,
    Dues,
    Detail(String),
    Search(String),
}

pub fn parse_param(p: Option<&str>) -> Param {
    match p.map(str::trim) {
        None | Some("") => Param::None,
        Some("dues") => Param::Dues,
        Some(x) => match x.strip_prefix("id:") {
            Some(id) if !id.is_empty() => Param::Detail(id.to_string()),
            Some(_) => Param::None,
            None => Param::Search(x.to_string()),
        },
    }
}

// ---------- Screen state ----------

#[derive(Default)]
struct St {
    all: Vec<Customer>,
    ageing: Vec<KhataAgeing>,
    lists: Vec<PriceList>,
    page: usize,
    sort: i32,
    ascending: bool,
    seq: u64,
    /// Customer on the detail page.
    current: Option<Customer>,
    /// Customer in the form. An empty id = a new customer.
    form: Customer,
    bills: Vec<SaleSummary>,
    loyalty: LoyaltySettings,
}

thread_local! {
    static ST: RefCell<St> = RefCell::new(St { ascending: true, ..St::default() });
}

fn st<R>(f: impl FnOnce(&mut St) -> R) -> R {
    ST.with(|s| f(&mut s.borrow_mut()))
}

fn on_screen() -> bool {
    with(|s| s.page == "customers")
}

fn rupees(m: Micros) -> String {
    format!("₹{}", fmt_money(m))
}

// ---------- List ----------

fn set_tabs(ui: &AppWindow) {
    let (n, due) = st(|s| (s.all.len(), s.ageing.len()));
    let count = |n: usize| if n == 0 { "".into() } else if n >= LOAD_LIMIT as usize { format!("{n}+").into() } else { n.to_string().into() };
    ui.global::<CustomersState>().set_tabs(model(vec![
        TabItem { id: "customers".into(), label: "Customers".into(), count: count(n) },
        TabItem { id: "ageing".into(), label: "Ageing".into(), count: count(due) },
    ]));
}

fn render_list(ui: &AppWindow) {
    let g = ui.global::<CustomersState>();
    let (rows, page, pages, total) = st(|s| {
        let pages = s.all.len().div_ceil(PAGE).max(1);
        s.page = s.page.min(pages - 1);
        let rows: Vec<TableRow> = s
            .all
            .iter()
            .skip(s.page * PAGE)
            .take(PAGE)
            .map(|c| row(&c.id, &customer_cells(c), if over_limit(c.khata_balance, c.credit_limit) { 2 } else { 0 }))
            .collect();
        (rows, s.page, pages, s.all.len())
    });
    let shown = rows.len();
    g.set_count_text(if total == 0 {
        "".into()
    } else {
        format!("{} to {} of {} customers", page * PAGE + 1, page * PAGE + shown, total).into()
    });
    g.set_rows(model(rows));
    g.set_page(page as i32);
    g.set_page_count(pages as i32);
    g.set_selected(-1);
    let (col, asc) = st(|s| (s.sort, s.ascending));
    g.set_sort_column(col);
    g.set_sort_ascending(asc);
}

fn load_list(ui: &AppWindow) {
    let g = ui.global::<CustomersState>();
    g.set_loading(true);
    let query = g.get_query().to_string();
    let seq = st(|s| {
        s.seq += 1;
        s.seq
    });
    bg(
        move |b| b.search_customers(&query, LOAD_LIMIT),
        move |ui, r| {
            if !on_screen() || st(|s| s.seq != seq) {
                return;
            }
            let g = ui.global::<CustomersState>();
            g.set_loading(false);
            match r {
                Ok(mut list) => {
                    st(|s| {
                        // The back end sorts by name. A different sort is done here.
                        if s.sort != 0 || !s.ascending {
                            sort_customers(&mut list, s.sort, s.ascending);
                        }
                        s.all = list;
                        s.page = 0;
                    });
                    g.set_error("".into());
                }
                Err(e) => {
                    st(|s| s.all.clear());
                    g.set_error(err_text(&e).into());
                }
            }
            render_list(ui);
            set_tabs(ui);
        },
    );
}

fn load_ageing(ui: &AppWindow) {
    let g = ui.global::<CustomersState>();
    g.set_ageing_loading(true);
    let cx = ctx();
    bg(
        move |b| b.khata_ageing(&cx),
        |ui, r| {
            if !on_screen() {
                return;
            }
            let g = ui.global::<CustomersState>();
            g.set_ageing_loading(false);
            match r {
                Ok(list) => {
                    g.set_ageing_rows(model(
                        list.iter()
                            .map(|a| {
                                let (cells, tone) = ageing_cells(a);
                                row(&a.customer_id, &cells, tone)
                            })
                            .collect(),
                    ));
                    g.set_ageing_totals(model(if list.is_empty() { vec![] } else { ageing_total_cells(&list).into_iter().map(Into::into).collect() }));
                    let over = list.iter().filter(|a| over_limit(a.total, a.credit_limit)).count();
                    let t = ageing_totals(&list);
                    g.set_ageing_note(if list.is_empty() {
                        "".into()
                    } else if over > 0 {
                        format!("{} to collect from {} customers. {} over the credit limit.", rupees(t[4]), list.len(), over).into()
                    } else {
                        format!("{} to collect from {} customers.", rupees(t[4]), list.len()).into()
                    });
                    g.set_ageing_error("".into());
                    st(|s| s.ageing = list);
                }
                Err(e) => {
                    g.set_ageing_rows(model(vec![]));
                    g.set_ageing_totals(model(vec![]));
                    g.set_ageing_note("".into());
                    // A user without the reports permission cannot see the ageing.
                    g.set_ageing_error(err_text(&e).into());
                    st(|s| s.ageing.clear());
                }
            }
            set_tabs(ui);
        },
    );
}

fn set_specs(ui: &AppWindow) {
    let g = ui.global::<CustomersState>();
    g.set_spec(table_spec(
        ui,
        &[
            Col::text("Customer", 150.0, 2.0).sortable(),
            Col::text("Phone", 100.0, 0.6).sortable(),
            Col::num("Khata balance (₹)", 136.0).sortable(),
            Col::num("Credit limit (₹)", 120.0).sortable(),
            Col::num("Points", 64.0).sortable(),
            Col::text("", 76.0, 0.0),
        ],
    ));
    g.set_ageing_spec(table_spec(
        ui,
        &[
            Col::text("Customer", 110.0, 1.6),
            Col::text("Phone", 88.0, 0.4),
            Col::num("0–30 days", 86.0),
            Col::num("31–60", 78.0),
            Col::num("61–90", 78.0),
            Col::num("Over 90", 78.0),
            Col::num("Total (₹)", 92.0),
            Col::num("Limit (₹)", 84.0),
            Col::text("Last payment", 96.0, 0.0),
            Col::text("", 70.0, 0.0),
        ],
    ));
    g.set_ledger_spec(table_spec(
        ui,
        &[
            Col::date_time("Date"),
            Col::text("Entry", 150.0, 1.0),
            Col::text("Note", 80.0, 1.0),
            Col::num("Debit (₹)", 100.0),
            Col::num("Credit (₹)", 100.0),
            Col::num("Balance (₹)", 110.0),
        ],
    ));
    g.set_bills_spec(table_spec(
        ui,
        &[
            Col::text("Bill no.", 150.0, 1.0),
            Col::date_time("Date"),
            Col::text("Cashier", 100.0, 1.0),
            Col::text("Status", 80.0, 0.0),
            Col::num("Total (₹)", 110.0),
        ],
    ));
}

fn show(ui: &AppWindow) {
    let g = ui.global::<CustomersState>();
    g.set_can_edit(can(perm::PARTY_EDIT));
    set_specs(ui);
    match parse_param(shell::take_param().as_deref()) {
        Param::Dues => {
            g.set_view("list".into());
            g.set_tab("ageing".into());
        }
        Param::Detail(id) => {
            load_ageing(ui);
            load_list(ui);
            open_detail(ui, id);
            return;
        }
        Param::Search(q) => {
            g.set_view("list".into());
            g.set_tab("customers".into());
            g.set_query(q.into());
        }
        Param::None => {}
    }
    if g.get_view() == "detail" {
        if let Some(id) = st(|s| s.current.as_ref().map(|c| c.id.clone())) {
            load_detail(ui, id);
        } else {
            g.set_view("list".into());
        }
    }
    load_list(ui);
    load_ageing(ui);
}

// ---------- Detail ----------

fn fill_header(ui: &AppWindow, c: &Customer) {
    let g = ui.global::<CustomersState>();
    let loyalty = st(|s| s.loyalty.clone());
    g.set_d_name(c.name.as_str().into());
    let mut sub: Vec<String> = Vec::new();
    if !c.phone.is_empty() {
        sub.push(c.phone.clone());
    }
    if !c.gstin.is_empty() {
        sub.push(format!("GSTIN {}", c.gstin));
    }
    if !c.address.is_empty() {
        sub.push(c.address.replace('\n', ", "));
    }
    g.set_d_sub(if sub.is_empty() { "No phone number".into() } else { sub.join(" · ").into() });
    g.set_d_balance(rupees(c.khata_balance).into());
    g.set_d_balance_hint(
        if c.khata_balance > 0 { "The customer owes the shop" } else if c.khata_balance < 0 { "The shop owes the customer" } else { "Nothing to collect" }.into(),
    );
    g.set_d_limit(if c.credit_limit > 0 { rupees(c.credit_limit).into() } else { "No khata".into() });
    let over = over_limit(c.khata_balance, c.credit_limit);
    g.set_d_over(over && c.credit_limit > 0);
    g.set_d_limit_hint(if c.credit_limit <= 0 {
        "Set a credit limit to sell on khata".into()
    } else if over {
        format!("Over the limit by {}", rupees(c.khata_balance - c.credit_limit)).into()
    } else {
        format!("{} available", rupees(c.credit_limit - c.khata_balance.max(0))).into()
    });
    g.set_d_points(c.loyalty_points.to_string().into());
    g.set_d_points_hint(if loyalty.is_enabled { format!("Worth {}", rupees(points_value(c.loyalty_points, &loyalty))).into() } else { "Loyalty is off".into() });
    g.set_can_collect(c.khata_balance > 0 && can(perm::PARTY_EDIT));
    let fact = |label: &str, value: String| KeyValueItem { label: label.into(), value: value.into() };
    let facts = if loyalty.is_enabled {
        vec![
            fact("Points now", c.loyalty_points.to_string()),
            fact("Value of the points", rupees(points_value(c.loyalty_points, &loyalty))),
            fact("Value of 1 point", rupees(loyalty.point_value)),
            fact("Points for each ₹100", loyalty.points_per_100.to_string()),
            fact("Minimum to redeem", format!("{} points", loyalty.min_redeem_points)),
            fact(
                "Can redeem now",
                if c.loyalty_points >= i64::from(loyalty.min_redeem_points) && c.loyalty_points > 0 {
                    "Yes. Select Loyalty in the payment dialog.".into()
                } else {
                    format!("No. {} more points are necessary.", (i64::from(loyalty.min_redeem_points) - c.loyalty_points).max(1))
                },
            ),
        ]
    } else {
        vec![]
    };
    g.set_loyalty_on(loyalty.is_enabled);
    g.set_loyalty_facts(model(facts));
}

fn open_detail(ui: &AppWindow, id: String) {
    let g = ui.global::<CustomersState>();
    g.set_view("detail".into());
    g.set_d_tab("ledger".into());
    g.set_d_name("".into());
    g.set_d_sub("".into());
    g.set_ledger_rows(model(vec![]));
    g.set_ledger_totals(model(vec![]));
    g.set_bills_rows(model(vec![]));
    // The default period is the financial year.
    let fy = with(|s| u32::from(s.settings.fy_start_month));
    g.set_from(dates::iso(dates::preset("year-start", dates::today_local(), fy)).into());
    g.set_to(crate::app::today().into());
    g.set_range("year".into());
    st(|s| s.current = None);
    load_detail(ui, id);
}

fn load_detail(ui: &AppWindow, id: String) {
    let g = ui.global::<CustomersState>();
    g.set_d_loading(true);
    let (from, to) = (g.get_from().to_string(), g.get_to().to_string());
    let cx = ctx();
    bg(
        move |b| {
            let c = b.customer(&id)?;
            let ledger = b.customer_ledger(&id, &from, &to)?;
            // These two lists are optional: an error gives an empty list.
            let bills = b.customer_sales(&cx, &id, 200).unwrap_or_default();
            let loyalty = b.loyalty_settings().unwrap_or_default();
            Ok::<_, ApiError>((c, ledger, bills, loyalty))
        },
        |ui, r| {
            if !on_screen() {
                return;
            }
            let g = ui.global::<CustomersState>();
            g.set_d_loading(false);
            match r {
                Ok((c, ledger, bills, loyalty)) => {
                    st(|s| s.loyalty = loyalty);
                    fill_header(ui, &c);
                    fill_ledger(ui, &ledger);
                    g.set_bills_rows(model(
                        bills
                            .iter()
                            .map(|s| {
                                let voided = s.status == "VOIDED";
                                row(&s.id, &[s.bill_no.clone(), dates::fmt_short(&s.at), s.cashier_name.clone(), if voided { "Cancelled".into() } else { "Posted".to_string() }, fmt_money(s.total)], if voided { 1 } else { 0 })
                            })
                            .collect(),
                    ));
                    g.set_d_tabs(model(vec![
                        TabItem { id: "ledger".into(), label: "Khata ledger".into(), count: "".into() },
                        TabItem { id: "loyalty".into(), label: "Loyalty".into(), count: "".into() },
                        TabItem { id: "bills".into(), label: "Bills".into(), count: if bills.is_empty() { "".into() } else { bills.len().to_string().into() } },
                    ]));
                    st(|s| {
                        s.current = Some(c);
                        s.bills = bills;
                    });
                }
                Err(e) => {
                    toast_err(ui, &e);
                    if st(|s| s.current.is_none()) {
                        g.set_view("list".into());
                    }
                }
            }
        },
    );
}

fn fill_ledger(ui: &AppWindow, entries: &[LedgerEntry]) {
    let g = ui.global::<CustomersState>();
    // Only the opening row = no entry in the period.
    let has_entries = entries.iter().any(|e| e.kind != "OPENING");
    if has_entries {
        g.set_ledger_rows(model(entries.iter().map(|e| row(&e.id, &ledger_cells(e), if e.kind == "OPENING" { 1 } else { 0 })).collect()));
        g.set_ledger_totals(model(ledger_total_cells(entries).into_iter().map(Into::into).collect()));
    } else {
        g.set_ledger_rows(model(vec![]));
        g.set_ledger_totals(model(vec![]));
    }
}

fn reload_ledger(ui: &AppWindow) {
    let Some(id) = st(|s| s.current.as_ref().map(|c| c.id.clone())) else { return };
    let g = ui.global::<CustomersState>();
    let (from, to) = (g.get_from().to_string(), g.get_to().to_string());
    if !from.is_empty() && !to.is_empty() && from > to {
        toast(ui, "The start date is after the end date.", 2);
        return;
    }
    g.set_d_loading(true);
    bg(
        move |b| b.customer_ledger(&id, &from, &to).map(|l| (id, l)),
        |ui, r| {
            if !on_screen() {
                return;
            }
            ui.global::<CustomersState>().set_d_loading(false);
            match r {
                Ok((id, l)) => {
                    if st(|s| s.current.as_ref().map(|c| c.id == id).unwrap_or(false)) {
                        fill_ledger(ui, &l);
                    }
                }
                Err(e) => toast_err(ui, &e),
            }
        },
    );
}

fn set_range(ui: &AppWindow, id: &str) {
    let g = ui.global::<CustomersState>();
    let today = dates::today_local();
    let fy = with(|s| u32::from(s.settings.fy_start_month));
    let from = match id {
        "month" => dates::iso(dates::preset("month-start", today, fy)),
        "year" => dates::iso(dates::preset("year-start", today, fy)),
        _ => String::new(),
    };
    g.set_range(id.into());
    g.set_from(from.into());
    g.set_to(dates::iso(today).into());
    reload_ledger(ui);
}

fn print_statement(ui: &AppWindow) {
    let Some(c) = st(|s| s.current.clone()) else { return };
    let g = ui.global::<CustomersState>();
    let (from, to) = (g.get_from().to_string(), g.get_to().to_string());
    let shop = with(|s| s.store.as_ref().map(|x| x.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| s.settings.org_name.clone()));
    toast(ui, "The statement opens in the print dialog…", 0);
    bg(
        move |b| {
            b.customer_ledger(&c.id, &from, &to).map(|l| {
                let from_text = if from.is_empty() { "the first entry".to_string() } else { dates::fmt_date(&from) };
                let to_text = if to.is_empty() { dates::fmt_date(&crate::app::today()) } else { dates::fmt_date(&to) };
                crate::pages::statement_html(&shop, &c, &from_text, &to_text, &l)
            })
        },
        |ui, r| match r {
            Ok(html) => bg_slow(
                move || print_wiring::print_html(&html),
                |ui, r| match r {
                    Ok(m) => toast(ui, &format!("Statement: {m}"), 0),
                    Err(e) => toast(ui, &format!("The statement did not open: {e}"), 2),
                },
            ),
            Err(e) => toast_err(ui, &e),
        },
    );
}

// ---------- Add and edit form ----------

fn set_form_errors(ui: &AppWindow, e: &CustomerErrors) {
    let g = ui.global::<CustomersState>();
    g.set_e_name(e.name.as_str().into());
    g.set_e_phone(e.phone.as_str().into());
    g.set_e_gstin(e.gstin.as_str().into());
    g.set_e_state(e.state_code.as_str().into());
    g.set_e_limit(e.credit_limit.as_str().into());
}

fn open_form(ui: &AppWindow, c: Customer) {
    if !can(perm::PARTY_EDIT) {
        toast(ui, "You do not have the permission to change customers.", 2);
        return;
    }
    let g = ui.global::<CustomersState>();
    g.set_form_title(if c.id.is_empty() { "Add customer".into() } else { "Edit customer".into() });
    g.set_f_name(c.name.as_str().into());
    g.set_f_phone(c.phone.as_str().into());
    g.set_f_gstin(c.gstin.as_str().into());
    g.set_f_state(if c.id.is_empty() && c.state_code.is_empty() { with(|s| s.store.as_ref().map(|x| x.state_code.clone()).unwrap_or_default()).into() } else { c.state_code.as_str().into() });
    g.set_f_address(c.address.as_str().into());
    g.set_f_limit(if c.credit_limit > 0 { fmt_money(c.credit_limit).replace(',', "").into() } else { "".into() });
    g.set_f_price_list(c.price_list_id.clone().unwrap_or_default().into());
    set_form_errors(ui, &CustomerErrors::default());
    g.set_form_error("".into());
    g.set_form_busy(false);
    st(|s| s.form = c);
    g.set_form_open(true);
    // The price lists are a choice in the form.
    bg(
        |b| b.price_lists().unwrap_or_default(),
        |ui, lists| {
            let g = ui.global::<CustomersState>();
            let current = g.get_f_price_list().to_string();
            let rows: Vec<TableRow> = lists.iter().filter(|l| l.is_active || l.id == current).map(|l| row(&l.id, std::slice::from_ref(&l.name), 0)).collect();
            g.set_price_lists(model(rows));
            st(|s| s.lists = lists);
        },
    );
}

fn save_form(ui: &AppWindow) {
    let g = ui.global::<CustomersState>();
    if g.get_form_busy() || !can(perm::PARTY_EDIT) {
        return;
    }
    let text = CustomerText {
        name: g.get_f_name().to_string(),
        phone: g.get_f_phone().to_string(),
        gstin: g.get_f_gstin().to_string(),
        state_code: g.get_f_state().to_string(),
        address: g.get_f_address().to_string(),
        credit_limit: g.get_f_limit().to_string(),
    };
    let base = st(|s| s.form.clone());
    let mut c = match validate_customer(&text, &base) {
        Ok(c) => c,
        Err(e) => {
            set_form_errors(ui, &e);
            g.set_form_error("Correct the marked fields. Nothing is saved yet.".into());
            return;
        }
    };
    set_form_errors(ui, &CustomerErrors::default());
    let list = g.get_f_price_list().to_string();
    c.price_list_id = if list.is_empty() { None } else { Some(list) };
    g.set_form_error("".into());
    g.set_form_busy(true);
    let cx = ctx();
    bg(
        move |b| b.save_customer(&cx, c),
        |ui, r| {
            let g = ui.global::<CustomersState>();
            g.set_form_busy(false);
            match r {
                Ok(c) => {
                    g.set_form_open(false);
                    toast(ui, &format!("{} is saved.", c.name), 3);
                    if !on_screen() {
                        return;
                    }
                    if g.get_view() == "detail" {
                        load_detail(ui, c.id);
                    }
                    load_list(ui);
                    load_ageing(ui);
                }
                Err(e) => {
                    let text = sentence(&err_text(&e));
                    // Put the back-end error at its field when the field is known.
                    if text.to_lowercase().contains("phone") {
                        g.set_e_phone(text.as_str().into());
                    }
                    g.set_form_error(format!("The customer is not saved. {text}").into());
                }
            }
        },
    );
}

// ---------- Collect payment ----------

fn open_collect(ui: &AppWindow) {
    let Some(c) = st(|s| s.current.clone()) else { return };
    if !can(perm::PARTY_EDIT) {
        toast(ui, "You do not have the permission to collect a khata payment.", 2);
        return;
    }
    let g = ui.global::<CustomersState>();
    g.set_c_amount(fmt_money(c.khata_balance.max(0)).replace(',', "").into());
    g.set_c_mode("Cash".into());
    g.set_c_reference("".into());
    g.set_c_note("".into());
    g.set_c_error("".into());
    g.set_c_busy(false);
    g.set_c_balance(format!("{} owes {}", c.name, rupees(c.khata_balance)).into());
    g.set_collect_open(true);
}

fn save_collect(ui: &AppWindow) {
    let g = ui.global::<CustomersState>();
    let Some(c) = st(|s| s.current.clone()) else { return };
    if g.get_c_busy() || !can(perm::PARTY_EDIT) {
        return;
    }
    let pay = match parse_collection(g.get_c_amount().as_str(), g.get_c_mode().as_str(), g.get_c_reference().as_str()) {
        Ok(p) => p,
        Err(e) => {
            g.set_c_error(e.into());
            return;
        }
    };
    g.set_c_error("".into());
    g.set_c_busy(true);
    let note = g.get_c_note().trim().to_string();
    let cx = ctx();
    let (id, name) = (c.id.clone(), c.name.clone());
    bg(
        move |b| b.collect_khata(&cx, &id, pay, &note).map(|e| (id, e)),
        move |ui, r| {
            let g = ui.global::<CustomersState>();
            g.set_c_busy(false);
            match r {
                Ok((id, e)) => {
                    g.set_collect_open(false);
                    let received = e.credit.max(e.debit);
                    toast(ui, &format!("Payment of {} from {} is saved. Balance: {}", rupees(received), name, rupees(e.balance)), 3);
                    print_receipt(&name, &e);
                    if on_screen() {
                        load_detail(ui, id);
                        load_ageing(ui);
                        load_list(ui);
                    }
                }
                Err(e) => g.set_c_error(format!("The payment is not saved. {}", sentence(&err_text(&e))).into()),
            }
        },
    );
}

/// Lines of the khata receipt.
pub fn receipt_lines(shop: &str, customer: &str, e: &LedgerEntry) -> Vec<String> {
    vec![
        shop.to_string(),
        "KHATA RECEIPT".into(),
        format!("Date: {}", dates::fmt_date_time(&e.at)),
        format!("Customer: {customer}"),
        format!("Received: Rs {}", fmt_money(e.credit.max(e.debit))),
        format!("Balance: Rs {}", fmt_money(e.balance)),
    ]
}

/// Prints the khata receipt on a slow thread. A print failure does not change the saved payment.
fn print_receipt(customer: &str, e: &LedgerEntry) {
    let (dir, prefs) = (data_dir(), with(|s| s.prefs.clone()));
    let shop = with(|s| s.store.as_ref().map(|x| x.name.clone()).unwrap_or_default());
    let lines = receipt_lines(&shop, customer, e);
    let name = format!("khata-receipt-{}", e.id);
    bg_slow(
        move || print_wiring::print_lines(&dir, &prefs, &name, &lines),
        |ui, r| {
            if let Err(e) = r {
                toast(ui, &format!("The payment is saved, but the receipt did not print: {e}"), 2);
            }
        },
    );
}

// ---------- Wiring ----------

fn action(ui: &AppWindow, id: &str, arg: &str) {
    let g = ui.global::<CustomersState>();
    match id {
        "refresh" => {
            load_list(ui);
            load_ageing(ui);
        }
        "search" => load_list(ui),
        "tab" => g.set_tab(arg.into()),
        "sort" => {
            let col: i32 = arg.parse().unwrap_or(0);
            st(|s| {
                if s.sort == col {
                    s.ascending = !s.ascending;
                } else {
                    s.sort = col;
                    // Money columns start with the largest value.
                    s.ascending = col < 2;
                }
                let (c, a) = (s.sort, s.ascending);
                sort_customers(&mut s.all, c, a);
                s.page = 0;
            });
            render_list(ui);
        }
        "page" => {
            st(|s| s.page = arg.parse().unwrap_or(0));
            render_list(ui);
        }
        "open" => {
            if !arg.is_empty() {
                open_detail(ui, arg.to_string());
            }
        }
        "back" => {
            g.set_view("list".into());
            st(|s| s.current = None);
        }
        "add" => open_form(ui, Customer::default()),
        "edit" => {
            let found = st(|s| s.current.clone().filter(|c| arg.is_empty() || c.id == arg).or_else(|| s.all.iter().find(|c| c.id == arg).cloned()));
            if let Some(c) = found {
                open_form(ui, c);
            }
        }
        "form-save" => save_form(ui),
        "form-close" => g.set_form_open(false),
        "d-tab" => g.set_d_tab(arg.into()),
        "range" => set_range(ui, arg),
        "dates" => {
            g.set_range("custom".into());
            reload_ledger(ui);
        }
        "collect" => open_collect(ui),
        "collect-save" => save_collect(ui),
        "collect-close" => g.set_collect_open(false),
        "statement" => print_statement(ui),
        "bill" => {
            if let Some(no) = st(|s| s.bills.iter().find(|b| b.id == arg).map(|b| b.bill_no.clone())) {
                shell::navigate_with(ui, "bills", &no);
            }
        }
        "sell" => shell::navigate(ui, "sell"),
        _ => {}
    }
}

/// Debug steps for screenshots: `customers_tab:ID`, `customers_open:N`, `customers_dtab:ID`, `customers_add`, `customers_edit`, `customers_collect`, `customers_bad`.
#[cfg(debug_assertions)]
pub fn dev_step(ui: &AppWindow, name: &str, arg: &str) {
    let g = ui.global::<CustomersState>();
    match name {
        "customers_tab" => action(ui, "tab", arg),
        "customers_open" => {
            let n: usize = arg.parse().unwrap_or(0);
            // Prefer a customer with a khata balance, so that the ledger has rows.
            let id = st(|s| s.ageing.get(n).map(|a| a.customer_id.clone()).or_else(|| s.all.get(n).map(|c| c.id.clone())));
            if let Some(id) = id {
                action(ui, "open", &id);
            }
        }
        "customers_dtab" => action(ui, "d-tab", arg),
        "customers_add" => action(ui, "add", ""),
        "customers_edit" => action(ui, "edit", ""),
        "customers_collect" => action(ui, "collect", ""),
        // Writes the statement HTML of the open customer to the file `arg`. It does not open a browser.
        "customers_statement" => {
            let Some(c) = st(|s| s.current.clone()) else { return };
            let (from, to) = (g.get_from().to_string(), g.get_to().to_string());
            let path = arg.to_string();
            bg(
                move |b| {
                    let l = b.customer_ledger(&c.id, &from, &to)?;
                    let html = crate::pages::statement_html("Shop", &c, &dates::fmt_date(&from), &dates::fmt_date(&to), &l);
                    std::fs::write(&path, html).map_err(|e| ApiError::Validation(e.to_string()))?;
                    Ok(path)
                },
                |ui, r: Result<String, ApiError>| match r {
                    Ok(p) => toast(ui, &format!("Statement file written: {p}"), 3),
                    Err(e) => toast_err(ui, &e),
                },
            );
        }
        // Fills the form with bad values and saves, to show the inline errors.
        "customers_bad" => {
            g.set_f_name("".into());
            g.set_f_phone("98765".into());
            g.set_f_gstin("36ABC".into());
            g.set_f_limit("five thousand".into());
            action(ui, "form-save", "");
        }
        // Makes demo customers with khata sales, because the demo shop has no customer.
        "customers_seed" => {
            let cx = ctx();
            bg(
                move |b| {
                    let _ = b.open_shift(&cx, 500_000_000);
                    let products: Vec<Product> = b.search_products(&cx, "", 50, 0).unwrap_or_default().into_iter().filter(|p| p.schedule.is_empty() && p.stock > 5000).collect();
                    let people = [("Ravi Kumar", "9876543210", 5_000i64, 3000i64), ("Lakshmi Medicals", "9848012345", 20_000, 5000), ("Asha Devi", "9000011122", 300, 4000), ("Mohammed Irfan", "9912345678", 0, 0), ("Sunita Rao", "9700055566", 2_000, 0)];
                    for (i, (name, phone, limit, qty)) in people.iter().enumerate() {
                        let c = Customer { name: (*name).into(), phone: (*phone).into(), state_code: "36".into(), credit_limit: 1_000_000_000_000, gstin: if i == 1 { "36ABCDE1234F1Z5".into() } else { String::new() }, ..Customer::default() };
                        let Ok(c) = b.save_customer(&cx, c) else { continue };
                        if let (true, Some(p)) = (*qty > 0, products.get(i)) {
                            let cart = CartInput { lines: vec![CartLineInput { key: format!("seed-{i}"), product_id: p.id.clone(), qty: *qty, ..CartLineInput::default() }], customer_id: Some(c.id.clone()), ..CartInput::default() };
                            if let Ok(pv) = b.preview_cart(&cx, &cart) {
                                let pay = vec![PaymentInput { mode: PaymentMode::Khata, amount: pv.grand_total, reference: String::new() }];
                                let _ = b.complete_sale(&cx, &cart, pay, &format!("seed-{i}"));
                                if i == 0 {
                                    let _ = b.collect_khata(&cx, &c.id, PaymentInput { mode: PaymentMode::Cash, amount: pv.grand_total / 4, reference: String::new() }, "Part payment");
                                }
                            }
                        }
                        let _ = b.save_customer(&cx, Customer { credit_limit: limit * MICROS_PER_RUPEE, ..c });
                    }
                },
                |ui, _| action(ui, "refresh", ""),
            );
        }
        _ => {}
    }
}

pub fn init(ui: &AppWindow) {
    shell::on_show("customers", show);
    let g = ui.global::<CustomersState>();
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
        let register = b.registers(&store.id).expect("registers").into_iter().next().map(|r| r.id);
        let cx = Ctx { user_id: session.user.id, store_id: store.id, register_id: register };
        (b, cx)
    }

    fn text(name: &str, phone: &str, gstin: &str, state: &str, limit: &str) -> CustomerText {
        CustomerText { name: name.into(), phone: phone.into(), gstin: gstin.into(), state_code: state.into(), address: String::new(), credit_limit: limit.into() }
    }

    #[test]
    fn customer_form_reports_each_bad_field() {
        let base = Customer::default();
        let c = validate_customer(&text(" Ravi Kumar ", "+91 98765 43210", "36abcde1234f1z5", "", "5,000"), &base).expect("valid");
        assert_eq!(c.name, "Ravi Kumar");
        assert_eq!(c.phone, "9876543210");
        assert_eq!(c.gstin, "36ABCDE1234F1Z5");
        // The state code comes from the GSTIN when the field is empty.
        assert_eq!(c.state_code, "36");
        assert_eq!(c.credit_limit, 5_000_000_000);

        let e = validate_customer(&text("", "12345", "36ABC", "3", "abc"), &base).expect_err("errors");
        assert!(!e.name.is_empty() && !e.phone.is_empty() && !e.gstin.is_empty() && !e.state_code.is_empty() && !e.credit_limit.is_empty());

        // A bad limit is an error, not a silent zero. An empty limit is zero.
        assert!(validate_customer(&text("A", "", "", "", "-5"), &base).is_err());
        assert_eq!(validate_customer(&text("A", "", "", "", ""), &base).expect("valid").credit_limit, 0);
        // The state code must agree with the GSTIN.
        let e = validate_customer(&text("A", "", "36ABCDE1234F1Z5", "29", ""), &base).expect_err("state");
        assert!(e.state_code.contains("36"));
        // The edit keeps the id and the read-only values.
        let old = Customer { id: "c1".into(), khata_balance: 7, loyalty_points: 3, ..Customer::default() };
        let c = validate_customer(&text("B", "", "", "", "100"), &old).expect("valid");
        assert_eq!((c.id.as_str(), c.khata_balance, c.loyalty_points), ("c1", 7, 3));
    }

    #[test]
    fn customers_sort_by_each_column() {
        let mk = |n: &str, bal: Micros| Customer { name: n.into(), khata_balance: bal, ..Customer::default() };
        let mut list = vec![mk("ravi", 5), mk("Asha", 9), mk("Meena", 1)];
        sort_customers(&mut list, 0, true);
        assert_eq!(list.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), vec!["Asha", "Meena", "ravi"]);
        sort_customers(&mut list, 2, false);
        assert_eq!(list.iter().map(|c| c.khata_balance).collect::<Vec<_>>(), vec![9, 5, 1]);
    }

    #[test]
    fn navigation_arguments() {
        assert_eq!(parse_param(None), Param::None);
        assert_eq!(parse_param(Some("dues")), Param::Dues);
        assert_eq!(parse_param(Some("id:c-1")), Param::Detail("c-1".into()));
        assert_eq!(parse_param(Some("id:")), Param::None);
        assert_eq!(parse_param(Some(" ravi ")), Param::Search("ravi".into()));
    }

    #[test]
    fn collection_amount_must_parse() {
        assert!(parse_collection("", "Cash", "").is_err());
        assert!(parse_collection("abc", "Cash", "").is_err());
        assert!(parse_collection("0", "Cash", "").is_err());
        let p = parse_collection("1,250.50", "UPI", " ref9 ").expect("valid");
        assert_eq!((p.mode, p.amount, p.reference.as_str()), (PaymentMode::Upi, 1_250_500_000, "ref9"));
    }

    #[test]
    fn ledger_rows_have_no_raw_dates() {
        let e = LedgerEntry { at: "2026-11-27T10:16:00+05:30".into(), kind: "COLLECTION".into(), ref_no: "R-1".into(), credit: 5_000_000, balance: 2_000_000, ..LedgerEntry::default() };
        let cells = ledger_cells(&e);
        assert!(!cells[0].contains("2026-11") && !cells[0].contains('T'), "{}", cells[0]);
        assert_eq!(cells[1], "Payment R-1");
        assert_eq!((cells[3].as_str(), cells[4].as_str(), cells[5].as_str()), ("", "5.00", "2.00"));
        assert_eq!(kind_label("SUPPLIER_REFUND"), "Supplier refund");
        assert_eq!(sentence("the phone number must have 10 digits"), "The phone number must have 10 digits.");
    }

    #[test]
    fn ageing_buckets_add_to_the_total() {
        let (b, cx) = shop();
        b.open_shift(&cx, 0).expect("shift");
        // A new customer with a credit limit buys on khata.
        let c = b.save_customer(&cx, validate_customer(&text("Khata Test", "9000000001", "", "", "100"), &Customer::default()).expect("valid")).expect("save");
        let p = b.search_products(&cx, "", 50, 0).expect("products").into_iter().find(|p| p.schedule.is_empty() && p.stock > 2000).expect("product");
        let cart = CartInput {
            lines: vec![CartLineInput { key: "k1".into(), product_id: p.id.clone(), qty: 2000, ..CartLineInput::default() }],
            customer_id: Some(c.id.clone()),
            ..CartInput::default()
        };
        let preview = b.preview_cart(&cx, &cart).expect("preview");
        // Raise the limit so that the sale is allowed, then sell.
        let c = b.save_customer(&cx, Customer { credit_limit: preview.grand_total * 2, ..c }).expect("limit");
        let pay = vec![PaymentInput { mode: PaymentMode::Khata, amount: preview.grand_total, reference: String::new() }];
        b.complete_sale(&cx, &cart, pay, "age-1").expect("sale");

        let list = b.khata_ageing(&cx).expect("ageing");
        let mine = list.iter().find(|a| a.customer_id == c.id).expect("row");
        assert_eq!(mine.total, preview.grand_total);
        // A sale of today is in the first bucket.
        assert_eq!(mine.days_0_30, preview.grand_total);
        for a in &list {
            assert_eq!(a.days_0_30 + a.days_31_60 + a.days_61_90 + a.days_over_90, a.total, "{}", a.name);
            assert!(a.total > 0);
        }
        let t = ageing_totals(&list);
        assert_eq!(t[0] + t[1] + t[2] + t[3], t[4]);
        assert_eq!(t[4], list.iter().map(|a| a.total).sum::<Micros>());
        let totals = ageing_total_cells(&list);
        assert_eq!(totals.len(), ageing_cells(mine).0.len());
        assert_eq!(totals[6], fmt_money(t[4]));
        assert_eq!(ageing_cells(mine).1, 0);

        // A lower limit marks the row.
        let over = KhataAgeing { credit_limit: mine.total - 1, ..mine.clone() };
        let (cells, tone) = ageing_cells(&over);
        assert_eq!((cells[9].as_str(), tone), ("Over limit", 2));

        // A collection lowers the balance and shows in the ledger and in the customer bills.
        let pay = parse_collection(&fmt_money(preview.grand_total), "Cash", "").expect("payment");
        let entry = b.collect_khata(&cx, &c.id, pay, "test").expect("collect");
        assert_eq!(entry.balance, 0);
        assert!(b.khata_ageing(&cx).expect("ageing").iter().all(|a| a.customer_id != c.id));
        let ledger = b.customer_ledger(&c.id, "", "").expect("ledger");
        assert_eq!(ledger.first().map(|e| e.kind.as_str()), Some("OPENING"));
        let totals = ledger_total_cells(&ledger);
        assert_eq!(totals[3], totals[4]);
        assert_eq!(totals[5], "0.00");
        assert_eq!(b.customer_sales(&cx, &c.id, 10).expect("bills").len(), 1);
        assert!(receipt_lines("Main", &c.name, &entry).iter().all(|l| !l.contains('T') || !l.contains("+05")));
    }
}
