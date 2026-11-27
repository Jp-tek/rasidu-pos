//! Shared app state and helpers for all controllers.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex, OnceLock};

use rasidu_api::*;
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use crate::cart::Cart;
use crate::prefs::Prefs;
use crate::{ActionDef, AppWindow, Form, FormField, Page, Shell, TableColumn, TableRow, KV};

/// Fallback back end. All methods return `ApiError::NotImplemented`.
pub struct NullBackend;
impl Backend for NullBackend {}

#[derive(Default)]
pub struct State {
    pub session: Option<Session>,
    pub ctx: Ctx,
    pub settings: OrgSettings,
    pub store: Option<Store>,
    pub shift: Option<Shift>,
    pub prefs: Prefs,
    pub page: String,
    pub tab: usize,
    // Checkout
    pub cart: Cart,
    pub preview: Option<CartPreview>,
    pub preview_seq: u64,
    pub scan_seq: u64,
    pub results: Vec<Product>,
    pub results_qty: Milli,
    pub results_for: String,
    pub tenders: Vec<PaymentInput>,
    pub idem_key: String,
    pub pay_mode: PaymentMode,
    /// Command to run again after a dialog (prescription, customer, PIN).
    pub after: String,
    // Dialogs
    pub form_id: String,
    pub form_arg: String,
    pub picker_id: String,
    pub picker_customers: Vec<Customer>,
    pub picker_held: Vec<HeldSale>,
    // Generic pages
    pub offset: u32,
    pub products: Vec<Product>,
    pub lots: Vec<Lot>,
    pub customers: Vec<Customer>,
    pub suppliers: Vec<Supplier>,
    pub sale: Option<Sale>,
    pub reports: Vec<ReportInfo>,
    pub report: Option<ReportTable>,
    pub connections: Vec<SyncConnection>,
    pub selected_id: String,
    pub transfers: Vec<StockTransfer>,
    pub stores: Vec<Store>,
    pub registers: Vec<Register>,
    pub users: Vec<User>,
    pub offers: Vec<Offer>,
    pub price_lists: Vec<PriceList>,
    pub coupons: Vec<Coupon>,
    pub loyalty: LoyaltySettings,
    pub import_preview: Option<ImportPreview>,
    pub import_result: Option<ImportResult>,
    pub report_product: Option<Id>,
    pub draft: Option<crate::purchases::Draft>,
    pub pending_line: Option<crate::purchases::DraftLine>,
    /// Sale to print again from the toast action.
    pub retry_print: Option<Sale>,
    /// Credit note for an exchange: (number, amount).
    pub exchange_credit: Option<(String, Micros)>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

/// Gives access to the UI-thread state. Do not call UI callbacks inside `f`.
pub fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

pub struct Globals {
    pub backend: Arc<dyn Backend>,
    pub sync: Arc<dyn SyncControl>,
    pub sync_is_real: bool,
    pub data_dir: PathBuf,
    pub ui: slint::Weak<AppWindow>,
    tx: Mutex<Sender<Box<dyn FnOnce() + Send>>>,
}

static GLOBALS: OnceLock<Globals> = OnceLock::new();

pub fn init(
    backend: Arc<dyn Backend>,
    sync: Arc<dyn SyncControl>,
    sync_is_real: bool,
    data_dir: PathBuf,
    ui: slint::Weak<AppWindow>,
) {
    let (tx, rx) = channel::<Box<dyn FnOnce() + Send>>();
    // One worker thread keeps the back-end calls in order.
    let _ = std::thread::Builder::new()
        .name("backend".into())
        .spawn(move || {
            while let Ok(job) = rx.recv() {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
            }
        });
    let _ = GLOBALS.set(Globals {
        backend,
        sync,
        sync_is_real,
        data_dir,
        ui,
        tx: Mutex::new(tx),
    });
}

pub fn globals() -> Option<&'static Globals> {
    GLOBALS.get()
}

pub fn data_dir() -> PathBuf {
    globals().map(|g| g.data_dir.clone()).unwrap_or_default()
}

pub fn ctx() -> Ctx {
    with(|s| s.ctx.clone())
}

fn deliver<T: Send + 'static>(result: T, done: impl FnOnce(&AppWindow, T) + Send + 'static) {
    let Some(g) = globals() else { return };
    let weak = g.ui.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = weak.upgrade() {
            done(&ui, result);
        }
    });
}

/// Runs `work` on the worker thread. Then runs `done` on the UI thread.
pub fn bg<T: Send + 'static>(
    work: impl FnOnce(&dyn Backend) -> T + Send + 'static,
    done: impl FnOnce(&AppWindow, T) + Send + 'static,
) {
    let Some(g) = globals() else { return };
    let backend = g.backend.clone();
    let job: Box<dyn FnOnce() + Send> = Box::new(move || {
        let r = work(backend.as_ref());
        deliver(r, done);
    });
    if let Ok(tx) = g.tx.lock() {
        let _ = tx.send(job);
    }
}

/// Runs slow work (sync, printer) on a new thread. Then runs `done` on the UI thread.
pub fn bg_slow<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
    done: impl FnOnce(&AppWindow, T) + Send + 'static,
) {
    let _ = std::thread::Builder::new()
        .name("slow".into())
        .spawn(move || {
            let r = work();
            deliver(r, done);
        });
}

pub fn err_text(e: &ApiError) -> String {
    match e {
        ApiError::NotImplemented => "Not available yet".to_string(),
        ApiError::Validation(m) | ApiError::Conflict(m) => m.clone(),
        ApiError::NotFound(m) => format!("Not found: {m}"),
        ApiError::PermissionDenied(m) => format!("Not allowed: {m}"),
        ApiError::OutOfStock(m) => format!("Out of stock: {m}"),
        ApiError::Internal(m) => format!("Error: {m}"),
    }
}

pub fn toast(ui: &AppWindow, text: &str, tone: i32) {
    let sh = ui.global::<Shell>();
    sh.set_toast_tone(tone);
    sh.set_toast_action("".into());
    sh.set_toast_text(text.into());
}

/// Shows a toast with an action button. `Shell.toast-action-clicked` runs the action.
pub fn toast_action(ui: &AppWindow, text: &str, tone: i32, action: &str) {
    toast(ui, text, tone);
    ui.global::<Shell>().set_toast_action(action.into());
}

// ---------- Permissions ----------

/// `true` if the user of the session has the permission.
pub fn can(perm: &str) -> bool {
    with(|s| {
        s.session
            .as_ref()
            .map(|x| has_perm(&x.permissions, perm))
            .unwrap_or(false)
    })
}

pub fn has_perm(permissions: &[String], perm: &str) -> bool {
    permissions.iter().any(|p| p == perm)
}

/// The permission that an action needs. `None` = all users can do it.
pub fn action_perm(id: &str) -> Option<&'static str> {
    use rasidu_core::perm::*;
    let starts = |list: &[&str]| list.iter().any(|p| id.starts_with(p));
    if starts(&[
        "product-",
        "voucher-",
        "offer-",
        "pricelist-",
        "coupon-",
        "loyalty-",
    ]) {
        Some(CATALOG_EDIT)
    } else if starts(&["stock-adjust", "transfer-"]) {
        Some(STOCK_ADJUST)
    } else if starts(&[
        "customer-",
        "supplier-new",
        "supplier-edit",
        "khata-collect",
        "supplier-pay",
    ]) {
        Some(PARTY_EDIT)
    } else if id == "bill-return" {
        Some(SALE_RETURN)
    } else if id == "bill-void" {
        Some(SALE_VOID)
    } else if starts(&["purchase-", "supplier-return"]) {
        Some(PURCHASE_EDIT)
    } else if starts(&["export-", "report-csv"]) {
        Some(REPORTS_VIEW)
    } else if starts(&[
        "settings-",
        "store-",
        "register-",
        "user-",
        "tax-",
        "backup-",
        "import-",
    ]) {
        Some(ADMIN_MANAGE)
    } else if starts(&["sync-"]) {
        Some(INTEGRATIONS_MANAGE)
    } else if starts(&["shift-open", "shift-in", "shift-out", "shift-close"]) {
        Some(SHIFT_USE)
    } else {
        None
    }
}

pub fn allowed(id: &str) -> bool {
    action_perm(id).map(can).unwrap_or(true)
}

/// Makes an action model. It removes the actions that the user cannot do.
pub fn acts(list: Vec<ActionDef>) -> ModelRc<ActionDef> {
    model(
        list.into_iter()
            .filter(|a| allowed(a.id.as_str()))
            .collect(),
    )
}

pub fn toast_err(ui: &AppWindow, e: &ApiError) {
    let tone = if *e == ApiError::NotImplemented { 0 } else { 2 };
    toast(ui, &err_text(e), tone);
}

pub fn today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

pub fn month_start() -> String {
    chrono::Local::now().format("%Y-%m-01").to_string()
}

/// Shows only the date and time part of an RFC 3339 instant.
pub fn short_time(at: &str) -> String {
    at.chars()
        .take(16)
        .map(|c| if c == 'T' { ' ' } else { c })
        .collect()
}

// ---------- Models ----------

pub fn model<T: Clone + 'static>(v: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(v))
}

/// Updates a model in place when it is a `VecModel`. Returns `false` if the caller must set a new model.
pub fn sync_model<T: Clone + PartialEq + 'static>(m: &ModelRc<T>, new: &[T]) -> bool {
    let Some(vm) = m.as_any().downcast_ref::<VecModel<T>>() else {
        return false;
    };
    let old = vm.row_count();
    for (i, item) in new.iter().enumerate() {
        if i < old {
            if vm.row_data(i).as_ref() != Some(item) {
                vm.set_row_data(i, item.clone());
            }
        } else {
            vm.push(item.clone());
        }
    }
    for _ in new.len()..old {
        vm.remove(new.len());
    }
    true
}

pub fn row<S: AsRef<str>>(id: &str, cells: &[S], tone: i32) -> TableRow {
    let cells: Vec<SharedString> = cells
        .iter()
        .map(|c| SharedString::from(c.as_ref()))
        .collect();
    TableRow {
        id: id.into(),
        cells: model(cells),
        tone,
    }
}

pub fn columns(defs: &[(&str, f32, bool)]) -> (ModelRc<TableColumn>, f32) {
    let total: f32 = defs.iter().map(|d| d.1).sum();
    let cols = defs
        .iter()
        .map(|d| TableColumn {
            title: d.0.into(),
            weight: d.1,
            right: d.2,
        })
        .collect();
    (model(cols), if total > 0.0 { total } else { 1.0 })
}

pub fn action(id: &str, label: &str, kind: &str) -> ActionDef {
    ActionDef {
        id: id.into(),
        label: label.into(),
        kind: kind.into(),
        key: "".into(),
    }
}

pub fn kv(label: &str, value: impl AsRef<str>) -> KV {
    KV {
        label: label.into(),
        value: value.as_ref().into(),
    }
}

// ---------- Generic page ----------

/// Clears the generic page before a controller fills it.
pub fn page_reset(ui: &AppWindow, title: &str, subtitle: &str) {
    let p = ui.global::<Page>();
    p.set_title(title.into());
    p.set_subtitle(subtitle.into());
    p.set_message("Loading…".into());
    p.set_show_search(false);
    p.set_show_dates(false);
    p.set_search_placeholder("Search".into());
    p.set_actions(model(vec![]));
    p.set_stats(model(vec![]));
    p.set_columns(model(vec![]));
    p.set_rows(model(vec![]));
    p.set_totals(model(vec![]));
    p.set_selected(-1);
    p.set_has_more(false);
    page_detail_clear(ui);
}

pub fn page_detail_clear(ui: &AppWindow) {
    let p = ui.global::<Page>();
    p.set_show_detail(false);
    p.set_detail_title("".into());
    p.set_detail_kv(model(vec![]));
    p.set_detail_actions(model(vec![]));
    p.set_detail_columns(model(vec![]));
    p.set_detail_rows(model(vec![]));
}

pub fn page_table(ui: &AppWindow, defs: &[(&str, f32, bool)], rows: Vec<TableRow>, empty: &str) {
    let p = ui.global::<Page>();
    let (cols, total) = columns(defs);
    p.set_columns(cols);
    p.set_total_weight(total);
    p.set_message(if rows.is_empty() {
        empty.into()
    } else {
        "".into()
    });
    p.set_rows(model(rows));
    p.set_selected(-1);
}

pub fn page_detail_table(ui: &AppWindow, defs: &[(&str, f32, bool)], rows: Vec<TableRow>) {
    let p = ui.global::<Page>();
    let (cols, total) = columns(defs);
    p.set_detail_columns(cols);
    p.set_detail_total_weight(total);
    p.set_detail_rows(model(rows));
}

/// Shows a calm message in place of the table for a failed load.
pub fn page_error(ui: &AppWindow, e: &ApiError) {
    let p = ui.global::<Page>();
    p.set_rows(model(vec![]));
    p.set_message(err_text(e).into());
}

/// `true` if the user still looks at `page` (and `tab`). Drops stale results.
pub fn on_page(page: &str, tab: usize) -> bool {
    with(|s| s.page == page && s.tab == tab)
}

pub fn selected_row_id(ui: &AppWindow) -> Option<String> {
    let p = ui.global::<Page>();
    let i = p.get_selected();
    if i < 0 {
        return None;
    }
    p.get_rows().row_data(i as usize).map(|r| r.id.to_string())
}

// ---------- Form dialog ----------

pub fn f_text(key: &str, label: &str, value: &str) -> FormField {
    FormField {
        key: key.into(),
        label: label.into(),
        value: value.into(),
        kind: "text".into(),
        options: model(vec![]),
        hint: "".into(),
    }
}

pub fn f_hint(key: &str, label: &str, value: &str, hint: &str) -> FormField {
    FormField {
        hint: hint.into(),
        ..f_text(key, label, value)
    }
}

pub fn f_pass(key: &str, label: &str) -> FormField {
    FormField {
        kind: "password".into(),
        ..f_text(key, label, "")
    }
}

pub fn f_bool(key: &str, label: &str, value: bool) -> FormField {
    FormField {
        kind: "bool".into(),
        ..f_text(key, label, if value { "1" } else { "0" })
    }
}

pub fn f_choice(key: &str, label: &str, value: &str, options: &[&str]) -> FormField {
    let opts: Vec<SharedString> = options.iter().map(|o| SharedString::from(*o)).collect();
    FormField {
        kind: "choice".into(),
        options: model(opts),
        ..f_text(key, label, value)
    }
}

pub fn open_form(
    ui: &AppWindow,
    id: &str,
    arg: &str,
    title: &str,
    note: &str,
    submit: &str,
    fields: Vec<FormField>,
) {
    with(|s| {
        s.form_id = id.to_string();
        s.form_arg = arg.to_string();
    });
    let f = ui.global::<Form>();
    f.set_title(title.into());
    f.set_note(note.into());
    f.set_submit_label(submit.into());
    f.set_error("".into());
    f.set_busy(false);
    // More than 9 fields: two columns, so that the form fits on a small screen.
    let n = fields.len() as i32;
    let split = if n > 9 { (n + 1) / 2 } else { n };
    f.set_left(model((0..split).collect()));
    f.set_right(model((split..n).collect()));
    f.set_fields(model(fields));
    // Close first so that the dialog is made again and the first field gets the focus.
    ui.global::<Shell>().set_modal("".into());
    ui.global::<Shell>().set_modal("form".into());
}

pub struct Values(HashMap<String, String>);

impl Values {
    #[cfg(test)]
    pub fn from_pairs(pairs: &[(&str, &str)]) -> Self {
        Values(
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        )
    }

    pub fn get(&self, key: &str) -> String {
        self.0
            .get(key)
            .map(|s| s.trim().to_string())
            .unwrap_or_default()
    }
    pub fn flag(&self, key: &str) -> bool {
        self.get(key) == "1"
    }
}

pub fn form_values(ui: &AppWindow) -> Values {
    let mut map = HashMap::new();
    for f in ui.global::<Form>().get_fields().iter() {
        if !f.key.is_empty() {
            map.insert(f.key.to_string(), f.value.to_string());
        }
    }
    Values(map)
}

pub fn form_error(ui: &AppWindow, text: &str) {
    let f = ui.global::<Form>();
    f.set_busy(false);
    f.set_error(text.into());
}

pub fn form_busy(ui: &AppWindow) {
    let f = ui.global::<Form>();
    f.set_error("".into());
    f.set_busy(true);
}

/// Handles the result of a form save: closes the dialog or shows the error.
pub fn form_done<T>(ui: &AppWindow, result: &ApiResult<T>, ok_text: &str) -> bool {
    match result {
        Ok(_) => {
            close_modal(ui);
            if !ok_text.is_empty() {
                toast(ui, ok_text, 3);
            }
            true
        }
        Err(e) => {
            form_error(ui, &err_text(e));
            false
        }
    }
}

pub fn close_modal(ui: &AppWindow) {
    ui.global::<Shell>().set_modal("".into());
    ui.invoke_refocus();
}
