//! Reports controller: report menu, period presets, store and product filters, sort, chart, and exports.
//! The back end gives each report as a table of display texts. Sort and paging run on the loaded rows.

use std::cell::RefCell;
use std::cmp::Ordering;

use chrono::{Datelike, Duration, NaiveDate};
use rasidu_api::*;
use rasidu_core::perm;
use slint::ComponentHandle;

use crate::app::{bg, can, ctx, data_dir, err_text, model, row, toast, with};
use crate::dates;
use crate::screens::home::short_amount;
use crate::shell;
use crate::shell_menu::menu_item;
use crate::{AppWindow, BarPoint, ReportNav, ReportPreset, ReportsState, TableCol, TableSpec, Theme};

/// Rows on one page of the result table.
const PAGE: usize = 200;
/// Largest number of bars in the chart.
const BARS: usize = 14;

/// Period presets: (id, label).
pub const PRESETS: [(&str, &str); 7] = [
    ("today", "Today"),
    ("yesterday", "Yesterday"),
    ("week", "This week"),
    ("month", "This month"),
    ("last-month", "Last month"),
    ("year", "Financial year"),
    ("custom", "Custom"),
];

#[derive(Default)]
struct Local {
    infos: Vec<ReportInfo>,
    stores: Vec<Store>,
    /// `None` = all stores.
    store: Option<Id>,
    store_set: bool,
    product: Option<(Id, String)>,
    /// The loaded report with only the columns that the user can see.
    table: Option<ReportTable>,
    /// (column, ascending).
    sort: Option<(usize, bool)>,
    page: usize,
    seq: u64,
    export_kind: String,
}

thread_local! {
    static LOCAL: RefCell<Local> = RefCell::new(Local::default());
}

fn local<R>(f: impl FnOnce(&mut Local) -> R) -> R {
    LOCAL.with(|l| f(&mut l.borrow_mut()))
}

// ---------- Pure logic ----------

/// First and last day of a period preset. `None` for "custom" and unknown names.
pub fn preset_range(name: &str, today: NaiveDate, fy_start_month: u32) -> Option<(NaiveDate, NaiveDate)> {
    let month_start = dates::preset("month-start", today, fy_start_month);
    Some(match name {
        "today" => (today, today),
        "yesterday" => (today - Duration::days(1), today - Duration::days(1)),
        "week" => (dates::preset("week-start", today, fy_start_month), today),
        "month" => (month_start, today),
        "last-month" => {
            let last = month_start - Duration::days(1);
            (last.with_day(1).unwrap_or(last), last)
        }
        "year" => (dates::preset("year-start", today, fy_start_month), today),
        _ => return None,
    })
}

/// The preset that has this period, or "custom".
pub fn preset_of(from: &str, to: &str, today: NaiveDate, fy_start_month: u32) -> &'static str {
    PRESETS
        .iter()
        .map(|p| p.0)
        .find(|id| preset_range(id, today, fy_start_month).map(|(f, t)| dates::iso(f) == from && dates::iso(t) == to).unwrap_or(false))
        .unwrap_or("custom")
}

fn starts_with_iso_date(text: &str) -> bool {
    let b = text.as_bytes();
    b.len() >= 10 && b[..10].iter().enumerate().all(|(i, c)| if i == 4 || i == 7 { *c == b'-' } else { c.is_ascii_digit() })
}

/// The text of a cell for the user. An ISO date shows as "27 Nov 2026" and an instant as "27 Nov, 3:46 pm".
pub fn pretty_cell(text: &str) -> String {
    if !starts_with_iso_date(text) {
        return text.to_string();
    }
    match text.as_bytes().get(10) {
        None => dates::fmt_date(text),
        Some(b'T') | Some(b' ') => dates::fmt_short(text),
        _ => text.to_string(),
    }
}

/// The number in a cell text: "₹1,23,456.50" gives 123456.5. `None` for text that is not a number.
pub fn number_of(text: &str) -> Option<f64> {
    let clean: String = text.chars().filter(|c| !matches!(c, '₹' | ',' | '%' | ' ')).collect();
    if clean.is_empty() {
        return None;
    }
    clean.replace('−', "-").parse::<f64>().ok()
}

fn is_numeric(kind: &str) -> bool {
    matches!(kind, "money" | "qty" | "number")
}

/// The row order for a sort on one column. Number columns sort by value. Text columns ignore the case.
/// Empty cells are last in both directions.
pub fn sort_order(t: &ReportTable, col: usize, ascending: bool) -> Vec<usize> {
    let numeric = t.columns.get(col).map(|c| is_numeric(&c.kind)).unwrap_or(false);
    let cell = |i: usize| t.rows[i].get(col).map(|s| s.as_str()).unwrap_or("");
    let mut order: Vec<usize> = (0..t.rows.len()).collect();
    order.sort_by(|a, b| {
        let (x, y) = (cell(*a), cell(*b));
        match (x.is_empty(), y.is_empty()) {
            (true, true) => return Ordering::Equal,
            (true, false) => return Ordering::Greater,
            (false, true) => return Ordering::Less,
            _ => {}
        }
        let ord = if numeric {
            number_of(x).partial_cmp(&number_of(y)).unwrap_or(Ordering::Equal)
        } else {
            x.to_lowercase().cmp(&y.to_lowercase())
        };
        if ascending { ord } else { ord.reverse() }
    });
    order
}

/// Removes the cost and margin columns for a user without the cost permission.
pub fn visible_table(mut t: ReportTable, can_cost: bool) -> ReportTable {
    if can_cost {
        return t;
    }
    let keep: Vec<bool> = t.columns.iter().map(|c| !matches!(c.title.as_str(), "Cost" | "Margin")).collect();
    if keep.iter().all(|k| *k) {
        return t;
    }
    let pick = |v: Vec<String>| -> Vec<String> { v.into_iter().enumerate().filter(|(i, _)| keep.get(*i).copied().unwrap_or(true)).map(|(_, x)| x).collect() };
    t.rows = t.rows.into_iter().map(pick).collect();
    t.totals = pick(t.totals);
    t.columns = t.columns.into_iter().enumerate().filter(|(i, _)| keep[*i]).map(|(_, c)| c).collect();
    t
}

/// `true` for the reports that show a bar chart above the table.
pub fn has_chart(key: &str) -> bool {
    matches!(key, "sales_by_day" | "sales_by_category" | "sales_by_cashier")
}

/// One bar: (label, value in rupees, value text, highlight).
pub type Bar = (String, f32, String, bool);

/// The bars for a sales report, and the scale top. The value is the net (taxable) sales.
/// Days stay in date order (the last 14 days). Other groups show the 14 largest values.
pub fn chart_bars(key: &str, t: &ReportTable) -> (Vec<Bar>, f32) {
    let col = t.columns.iter().position(|c| c.title.starts_with("Net")).unwrap_or(6);
    let mut items: Vec<(String, f64)> = t.rows.iter().filter_map(|r| Some((r.first()?.clone(), number_of(r.get(col)?)?))).collect();
    let by_day = key == "sales_by_day";
    if by_day {
        let skip = items.len().saturating_sub(BARS);
        items.drain(..skip);
    } else {
        items.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(Ordering::Equal));
        items.truncate(BARS);
    }
    let top = items.iter().map(|i| i.1).fold(0.0, f64::max).max(1.0);
    let last = items.len().saturating_sub(1);
    let bars = items
        .into_iter()
        .enumerate()
        .map(|(i, (label, value))| {
            let label = if by_day {
                // "27 Nov": the year is in the period line.
                pretty_cell(&label).split(' ').take(2).collect::<Vec<_>>().join(" ")
            } else if label.is_empty() {
                "(none)".to_string()
            } else {
                label
            };
            (label, value as f32, short_amount((value * MICROS_PER_RUPEE as f64) as Micros), if by_day { i == last } else { i == 0 })
        })
        .collect();
    (bars, top as f32)
}

fn group_icon(group: &str) -> &'static str {
    match group {
        "Sales" => "chart-column",
        "Stock" => "boxes",
        "Tax" => "badge-percent",
        "Parties" => "users",
        "Accounts" => "notebook-text",
        "Pharmacy" => "shield-check",
        "Register" => "clock",
        _ => "file-text",
    }
}

/// The report menu: (id, label, icon, is a group header). The H1 register shows only for a pharmacy.
pub fn menu_rows(infos: &[ReportInfo], pharmacy: bool) -> Vec<(String, String, &'static str, bool)> {
    let mut out = Vec::new();
    let mut group = "";
    for r in infos.iter().filter(|r| pharmacy || r.key != "h1_register") {
        if r.group != group {
            group = &r.group;
            out.push((String::new(), r.group.clone(), group_icon(&r.group), true));
        }
        // The menu is narrow. A note in brackets stays in the page title only.
        let label = r.title.split(" (").next().unwrap_or(&r.title).to_string();
        out.push((r.key.clone(), label, "", false));
    }
    out
}

/// File name of an export. `kind`: "csv", "gstr1", "gstr3b" or "tally".
pub fn export_name(kind: &str, key: &str, from: &str, to: &str) -> String {
    match kind {
        "gstr1" => format!("gstr1_{from}_{to}.json"),
        "gstr3b" => format!("gstr3b_{from}_{to}.csv"),
        "tally" => format!("tally_{from}_{to}.xml"),
        _ => format!("{key}_{from}_{to}.csv"),
    }
}

/// Column widths for a report: (title, width, stretch, right). Number widths fit the largest usual value.
fn column_defs(t: &ReportTable) -> Vec<(String, f32, f32, bool)> {
    t.columns
        .iter()
        .enumerate()
        .map(|(i, c)| match c.kind.as_str() {
            "money" => (c.title.clone(), 100.0, 0.0, true),
            "qty" => (c.title.clone(), 60.0, 0.0, true),
            "number" => (c.title.clone(), 52.0, 0.0, true),
            "date" => {
                let with_time = t.rows.iter().take(20).any(|r| r.get(i).map(|x| x.len() > 10 && starts_with_iso_date(x)).unwrap_or(false));
                (c.title.clone(), if with_time { 148.0 } else { 104.0 }, 0.0, false)
            }
            _ => (c.title.clone(), if i == 0 { 120.0 } else { 100.0 }, if i == 0 { 2.0 } else { 1.0 }, false),
        })
        .collect()
}

// ---------- Load and render ----------

fn on_screen() -> bool {
    with(|s| s.page == "reports")
}

fn fy_month() -> u32 {
    with(|s| u32::from(s.settings.fy_start_month))
}

fn load(ui: &AppWindow) {
    let st = ui.global::<ReportsState>();
    let param = shell::take_param();
    st.set_presets(model(PRESETS.iter().map(|(id, label)| ReportPreset { id: (*id).into(), label: (*label).into() }).collect()));
    if st.get_from().is_empty() || st.get_to().is_empty() {
        apply_preset(ui, "month");
    }
    let all_stores = can(perm::REPORTS_ALL_STORES);
    let cx = ctx();
    local(|l| {
        if !l.store_set || !all_stores {
            l.store = Some(cx.store_id.clone());
            l.store_set = true;
        }
    });
    bg(
        move |b| (b.report_list(), if all_stores { b.stores().unwrap_or_default() } else { Vec::new() }),
        move |ui, (list, stores)| {
            if !on_screen() {
                return;
            }
            let st = ui.global::<ReportsState>();
            match list {
                Ok(infos) => {
                    let pharmacy = with(|s| s.settings.profile == BusinessProfile::Pharmacy);
                    let rows = menu_rows(&infos, pharmacy);
                    st.set_menu(model(rows.iter().map(|(id, label, icon, header)| ReportNav { id: id.as_str().into(), label: label.as_str().into(), icon: (*icon).into(), header: *header }).collect()));
                    let known = |k: &str| rows.iter().any(|r| !r.3 && r.0 == k);
                    let current = st.get_key().to_string();
                    let key = match param {
                        Some(p) if known(&p) => p,
                        _ if known(&current) => current,
                        _ => rows.iter().find(|r| !r.3).map(|r| r.0.clone()).unwrap_or_default(),
                    };
                    local(|l| {
                        l.infos = infos;
                        l.stores = stores;
                    });
                    render_stores(ui);
                    open(ui, &key);
                }
                Err(e) => {
                    st.set_loading(false);
                    st.set_error(err_text(&e).into());
                }
            }
        },
    );
}

fn render_stores(ui: &AppWindow) {
    let st = ui.global::<ReportsState>();
    let (stores, current) = local(|l| (l.stores.clone(), l.store.clone()));
    st.set_show_store(can(perm::REPORTS_ALL_STORES) && !stores.is_empty());
    let mut items = vec![crate::MenuItem { checked: current.is_none(), ..menu_item("all", "All stores", "building") }];
    items.extend(stores.iter().map(|s| crate::MenuItem { checked: current.as_deref() == Some(s.id.as_str()), ..menu_item(&s.id, &s.name, "store") }));
    st.set_stores(model(items));
    st.set_store_label(store_name(&stores, &current).into());
}

fn store_name(stores: &[Store], current: &Option<Id>) -> String {
    match current {
        None => "All stores".to_string(),
        Some(id) => stores
            .iter()
            .find(|s| &s.id == id)
            .map(|s| s.name.clone())
            .or_else(|| with(|s| s.store.as_ref().map(|x| x.name.clone())))
            .unwrap_or_else(|| "This store".to_string()),
    }
}

fn apply_preset(ui: &AppWindow, id: &str) {
    let st = ui.global::<ReportsState>();
    if let Some((from, to)) = preset_range(id, dates::today_local(), fy_month()) {
        st.set_from(dates::iso(from).into());
        st.set_to(dates::iso(to).into());
    }
    st.set_preset(id.into());
}

fn open(ui: &AppWindow, key: &str) {
    let st = ui.global::<ReportsState>();
    if key.is_empty() {
        st.set_loading(false);
        return;
    }
    if st.get_key() != key {
        local(|l| {
            l.sort = None;
            l.table = None;
        });
        st.set_export_kind("".into());
    }
    st.set_key(key.into());
    let title = local(|l| l.infos.iter().find(|r| r.key == key).map(|r| r.title.clone())).unwrap_or_default();
    st.set_title(title.into());
    st.set_needs_product(key == "movement_ledger");
    st.set_product_label(local(|l| l.product.as_ref().map(|p| p.1.clone())).unwrap_or_else(|| "Select a product".into()).into());
    run(ui);
}

fn query(ui: &AppWindow) -> ReportQuery {
    let st = ui.global::<ReportsState>();
    let (store, product) = local(|l| (l.store.clone(), l.product.as_ref().map(|p| p.0.clone())));
    ReportQuery { key: st.get_key().to_string(), from: st.get_from().to_string(), to: st.get_to().to_string(), store_id: store, party_id: None, product_id: product }
}

fn run(ui: &AppWindow) {
    let st = ui.global::<ReportsState>();
    let q = query(ui);
    if q.key.is_empty() {
        return;
    }
    st.set_error("".into());
    let (stores, store) = local(|l| (l.stores.clone(), l.store.clone()));
    st.set_subtitle(format!("{} to {} · {}", dates::fmt_date(&q.from), dates::fmt_date(&q.to), store_name(&stores, &store)).into());
    let seq = local(|l| {
        l.seq += 1;
        l.page = 0;
        l.seq
    });
    if q.from > q.to {
        local(|l| l.table = None);
        render(ui);
        st.set_loading(false);
        st.set_error("The \"from\" date is after the \"to\" date. Change one of the dates.".into());
        return;
    }
    if q.key == "movement_ledger" && q.product_id.is_none() {
        local(|l| l.table = None);
        st.set_loading(false);
        render(ui);
        return;
    }
    st.set_loading(true);
    let cx = ctx();
    let can_cost = can(perm::COST_VIEW);
    bg(
        move |b| b.run_report(&cx, &q).map(|t| visible_table(t, can_cost)),
        move |ui, r| {
            if !on_screen() || local(|l| l.seq) != seq {
                return;
            }
            let st = ui.global::<ReportsState>();
            st.set_loading(false);
            match r {
                Ok(t) => local(|l| {
                    // Keep the sort only when the column still exists.
                    if l.sort.map(|s| s.0 >= t.columns.len()).unwrap_or(false) {
                        l.sort = None;
                    }
                    l.table = Some(t);
                }),
                Err(e) => {
                    local(|l| l.table = None);
                    st.set_error(format!("The report did not load. {}", err_text(&e)).into());
                }
            }
            render(ui);
        },
    );
}

fn render(ui: &AppWindow) {
    let st = ui.global::<ReportsState>();
    let key = st.get_key().to_string();
    let (table, sort, page) = local(|l| (l.table.clone(), l.sort, l.page));
    let needs_product = key == "movement_ledger" && local(|l| l.product.is_none());
    if needs_product {
        st.set_empty_icon("package".into());
        st.set_empty_title("Select a product".into());
        st.set_empty_text("The movement ledger shows each stock change of one product.".into());
        st.set_empty_action("Select a product".into());
    } else {
        st.set_empty_icon("chart-column".into());
        st.set_empty_title("No data for this period".into());
        st.set_empty_text("Change the dates or the store, or select a different report.".into());
        st.set_empty_action(if st.get_preset() == "year" { "".into() } else { "Show the financial year".into() });
    }
    let Some(t) = table else {
        st.set_rows(model(vec![]));
        st.set_totals(model(vec![]));
        st.set_count_text("".into());
        st.set_page_count(0);
        st.set_has_chart(false);
        return;
    };
    // Columns.
    let scale = ui.global::<Theme>().get_font_scale().max(1.0);
    let defs = column_defs(&t);
    let fixed: f32 = defs.iter().map(|d| d.1 * scale).sum();
    let stretch: f32 = defs.iter().map(|d| d.2).sum();
    st.set_spec(TableSpec {
        columns: model(defs.iter().map(|(title, width, stretch, right)| TableCol { title: title.as_str().into(), width: width * scale, stretch: *stretch, right: *right, sortable: true }).collect()),
        fixed,
        stretch,
    });
    st.set_table_width(fixed + 12.0 * defs.len().saturating_sub(1) as f32 + 2.0 * 16.0 + 14.0);
    // Rows of the page, in the sort order.
    let order = match sort {
        Some((col, asc)) => sort_order(&t, col, asc),
        None => (0..t.rows.len()).collect(),
    };
    let pages = order.len().div_ceil(PAGE).max(1);
    let page = page.min(pages - 1);
    let rows = order.iter().skip(page * PAGE).take(PAGE).map(|i| row("", &t.rows[*i].iter().map(|c| pretty_cell(c)).collect::<Vec<_>>(), 0)).collect();
    st.set_rows(model(rows));
    st.set_totals(model(if t.rows.is_empty() { vec![] } else { t.totals.iter().map(|s| s.as_str().into()).collect() }));
    st.set_sort_column(sort.map(|s| s.0 as i32).unwrap_or(-1));
    st.set_sort_ascending(sort.map(|s| s.1).unwrap_or(true));
    st.set_page(page as i32);
    st.set_page_count(pages as i32);
    st.set_count_text(match t.rows.len() {
        0 => "".into(),
        1 => "1 row".into(),
        n if pages > 1 => format!("Rows {} to {} of {}", page * PAGE + 1, (page * PAGE + PAGE).min(n), n).into(),
        n => format!("{n} rows").into(),
    });
    // Chart.
    let show_chart = has_chart(&key) && !t.rows.is_empty();
    st.set_has_chart(show_chart);
    if show_chart {
        let (bars, top) = chart_bars(&key, &t);
        st.set_chart_title(
            match key.as_str() {
                "sales_by_day" => "Net sales for each day (₹)",
                "sales_by_category" => "Net sales for each category (₹)",
                _ => "Net sales for each cashier (₹)",
            }
            .into(),
        );
        st.set_chart_top(top);
        st.set_chart(model(bars.into_iter().map(|(label, value, text, highlight)| BarPoint { label: label.into(), value, text: text.into(), highlight }).collect()));
    }
}

fn sort(ui: &AppWindow, col: i32) {
    let Ok(col) = usize::try_from(col) else { return };
    local(|l| {
        l.sort = match l.sort {
            Some((c, true)) if c == col => Some((col, false)),
            Some((c, false)) if c == col => None,
            _ => Some((col, true)),
        };
        l.page = 0;
    });
    render(ui);
}

// ---------- Export ----------

fn export_open(ui: &AppWindow, kind: &str) {
    let st = ui.global::<ReportsState>();
    if !can(perm::REPORTS_VIEW) {
        toast(ui, "You do not have the permission to export reports.", 2);
        return;
    }
    let q = query(ui);
    if kind == "csv" && q.key == "movement_ledger" && q.product_id.is_none() {
        toast(ui, "Select a product first.", 0);
        return;
    }
    let name = export_name(kind, &q.key, &q.from, &q.to);
    st.set_export_title(
        match kind {
            "gstr1" => "Save GSTR-1 (JSON) to",
            "gstr3b" => "Save GSTR-3B (CSV) to",
            "tally" => "Save Tally vouchers (XML) to",
            _ => "Save this report (CSV) to",
        }
        .into(),
    );
    st.set_export_path(data_dir().join("exports").join(name).display().to_string().into());
    st.set_export_error("".into());
    st.set_export_busy(false);
    local(|l| l.export_kind = kind.to_string());
    st.set_export_kind(kind.into());
}

fn export_save(ui: &AppWindow) {
    let st = ui.global::<ReportsState>();
    let path = st.get_export_path().trim().to_string();
    if path.is_empty() {
        st.set_export_error("Enter a file path. Example: C:\\Reports\\sales.csv".into());
        return;
    }
    let kind = local(|l| l.export_kind.clone());
    let q = query(ui);
    if q.from > q.to {
        st.set_export_error("The \"from\" date is after the \"to\" date.".into());
        return;
    }
    st.set_export_error("".into());
    st.set_export_busy(true);
    let cx = ctx();
    bg(
        move |b| {
            if let Some(dir) = std::path::Path::new(&path).parent() {
                if !dir.as_os_str().is_empty() {
                    std::fs::create_dir_all(dir).map_err(|e| ApiError::Validation(format!("The folder is not available: {e}")))?;
                }
            }
            match kind.as_str() {
                "gstr1" => b.export_gstr1_json(&cx, &q.from, &q.to, &path),
                "gstr3b" => b.export_gstr3b_csv(&cx, &q.from, &q.to, &path),
                "tally" => b.export_tally_xml(&cx, &q.from, &q.to, &path),
                _ => b.export_report_csv(&cx, &q, &path),
            }
            .map(|_| path)
        },
        |ui, r| {
            let st = ui.global::<ReportsState>();
            st.set_export_busy(false);
            match r {
                Ok(path) => {
                    let p = std::path::Path::new(&path);
                    let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| path.clone());
                    let folder = p.parent().and_then(|d| d.file_name()).map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                    st.set_export_kind("".into());
                    toast(ui, &format!("Saved {name} in the folder \"{folder}\"."), 3);
                }
                Err(e) => st.set_export_error(format!("The file is not saved. {}", err_text(&e)).into()),
            }
        },
    );
}

/// Debug step: picks the first product that has stock and runs the report. It shows the movement ledger.
#[cfg(debug_assertions)]
pub fn dev_pick_product(_ui: &AppWindow) {
    let cx = ctx();
    bg(
        move |b| b.search_products(&cx, "", 20, 0).unwrap_or_default().into_iter().next(),
        |ui, p| {
            if let Some(p) = p {
                ui.global::<ReportsState>().set_product_label(p.name.as_str().into());
                local(|l| l.product = Some((p.id, p.name)));
                run(ui);
            }
        },
    );
}

// ---------- Wiring ----------

pub fn init(ui: &AppWindow) {
    shell::on_show("reports", load);
    let st = ui.global::<ReportsState>();
    let weak = ui.as_weak();
    st.on_open(move |key| {
        if let Some(ui) = weak.upgrade() {
            open(&ui, key.as_str());
        }
    });
    let weak = ui.as_weak();
    st.on_refresh(move || {
        if let Some(ui) = weak.upgrade() {
            run(&ui);
        }
    });
    let weak = ui.as_weak();
    st.on_set_preset(move |id| {
        if let Some(ui) = weak.upgrade() {
            apply_preset(&ui, id.as_str());
            if id != "custom" {
                run(&ui);
            }
        }
    });
    let weak = ui.as_weak();
    st.on_dates_changed(move || {
        if let Some(ui) = weak.upgrade() {
            let st = ui.global::<ReportsState>();
            if st.get_from().is_empty() || st.get_to().is_empty() {
                st.set_preset("custom".into());
                st.set_error("Enter the two dates of the period.".into());
                return;
            }
            st.set_preset(preset_of(st.get_from().as_str(), st.get_to().as_str(), dates::today_local(), fy_month()).into());
            run(&ui);
        }
    });
    let weak = ui.as_weak();
    st.on_pick_store(move |id| {
        if let Some(ui) = weak.upgrade() {
            if !can(perm::REPORTS_ALL_STORES) {
                return;
            }
            local(|l| l.store = if id == "all" { None } else { Some(id.to_string()) });
            render_stores(&ui);
            run(&ui);
        }
    });
    let weak = ui.as_weak();
    let pick = move || {
        if let Some(ui) = weak.upgrade() {
            crate::shell_menu::pick_product(&ui, "Product for the movement ledger", |ui, p| {
                ui.global::<ReportsState>().set_product_label(p.name.as_str().into());
                local(|l| l.product = Some((p.id, p.name)));
                run(ui);
            });
        }
    };
    st.on_pick_product(pick.clone());
    let weak = ui.as_weak();
    st.on_empty_action_clicked(move || {
        if let Some(ui) = weak.upgrade() {
            if ui.global::<ReportsState>().get_key() == "movement_ledger" && local(|l| l.product.is_none()) {
                pick();
            } else {
                apply_preset(&ui, "year");
                run(&ui);
            }
        }
    });
    let weak = ui.as_weak();
    st.on_sort(move |col| {
        if let Some(ui) = weak.upgrade() {
            sort(&ui, col);
        }
    });
    let weak = ui.as_weak();
    st.on_page_changed(move |p| {
        if let Some(ui) = weak.upgrade() {
            local(|l| l.page = usize::try_from(p).unwrap_or(0));
            render(&ui);
        }
    });
    let weak = ui.as_weak();
    st.on_export(move |kind| {
        if let Some(ui) = weak.upgrade() {
            export_open(&ui, kind.as_str());
        }
    });
    let weak = ui.as_weak();
    st.on_export_save(move || {
        if let Some(ui) = weak.upgrade() {
            export_save(&ui);
        }
    });
    let weak = ui.as_weak();
    st.on_export_cancel(move || {
        if let Some(ui) = weak.upgrade() {
            ui.global::<ReportsState>().set_export_kind("".into());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).expect("date")
    }

    #[test]
    fn preset_ranges() {
        let today = d(2026, 11, 27); // a Friday
        assert_eq!(preset_range("today", today, 4), Some((today, today)));
        assert_eq!(preset_range("yesterday", today, 4), Some((d(2026, 11, 26), d(2026, 11, 26))));
        assert_eq!(preset_range("week", today, 4), Some((d(2026, 11, 23), today)));
        assert_eq!(preset_range("month", today, 4), Some((d(2026, 11, 1), today)));
        assert_eq!(preset_range("last-month", today, 4), Some((d(2026, 10, 1), d(2026, 10, 31))));
        assert_eq!(preset_range("year", today, 4), Some((d(2026, 4, 1), today)));
        assert_eq!(preset_range("custom", today, 4), None);
        // January: the last month is in the year before, and the financial year started in the year before.
        let jan = d(2027, 1, 15);
        assert_eq!(preset_range("last-month", jan, 4), Some((d(2026, 12, 1), d(2026, 12, 31))));
        assert_eq!(preset_range("year", jan, 4), Some((d(2026, 4, 1), jan)));
        assert_eq!(preset_of("2026-10-01", "2026-10-31", today, 4), "last-month");
        assert_eq!(preset_of("2026-10-02", "2026-10-31", today, 4), "custom");
    }

    #[test]
    fn cells_show_no_raw_iso_date() {
        assert_eq!(pretty_cell("2026-11-27"), "27 Nov 2026");
        let instant = pretty_cell("2026-11-27T10:16:00Z");
        assert!(!instant.contains('T') && instant.contains("27 Nov"), "{instant}");
        assert_eq!(pretty_cell("OPEN"), "OPEN");
        assert_eq!(pretty_cell("₹1,200.00"), "₹1,200.00");
        assert_eq!(pretty_cell("2026-11-27-A"), "2026-11-27-A");
    }

    fn table() -> ReportTable {
        let col = |t: &str, k: &str| ReportColumn { title: t.into(), kind: k.into() };
        let r = |a: &str, b: &str, c: &str, m: &str| vec![a.to_string(), b.to_string(), c.to_string(), m.to_string()];
        ReportTable {
            title: "Sales".into(),
            columns: vec![col("Group", "text"), col("Net (taxable)", "money"), col("Cost", "money"), col("Margin", "money")],
            rows: vec![r("tea", "₹1,200.00", "₹900.00", "₹300.00"), r("Biscuit", "₹90.50", "₹70.00", "₹20.50"), r("", "", "", ""), r("Soap", "₹10,000.00", "₹8,000.00", "₹2,000.00")],
            totals: vec!["Total".into(), "₹11,290.50".into(), "₹8,970.00".into(), "₹2,320.50".into()],
        }
    }

    #[test]
    fn number_columns_sort_by_value() {
        assert_eq!(number_of("₹1,23,456.50"), Some(123456.5));
        assert_eq!(number_of("12.5%"), Some(12.5));
        assert_eq!(number_of("abc"), None);
        let t = table();
        // A text sort would put "₹10,000.00" first. The empty row is last in both directions.
        assert_eq!(sort_order(&t, 1, true), vec![1, 0, 3, 2]);
        assert_eq!(sort_order(&t, 1, false), vec![3, 0, 1, 2]);
        assert_eq!(sort_order(&t, 0, true), vec![1, 3, 0, 2]);
    }

    #[test]
    fn cost_columns_need_the_cost_permission() {
        let t = visible_table(table(), false);
        assert_eq!(t.columns.len(), 2);
        assert!(t.rows.iter().all(|r| r.len() == 2));
        assert_eq!(t.totals, vec!["Total".to_string(), "₹11,290.50".to_string()]);
        assert_eq!(visible_table(table(), true).columns.len(), 4);
    }

    #[test]
    fn chart_uses_the_net_sales() {
        let (bars, top) = chart_bars("sales_by_category", &table());
        // The row with no amount has no bar.
        assert_eq!(bars.len(), 3);
        assert_eq!(bars[0].0, "Soap");
        assert!(bars[0].3 && !bars[1].3);
        assert_eq!(bars[0].2, "10k");
        assert_eq!(top, 10000.0);
        let mut days = table();
        days.rows = (1..=20).map(|i| vec![format!("2026-11-{i:02}"), format!("₹{i}00.00"), String::new(), String::new()]).collect();
        let (bars, _) = chart_bars("sales_by_day", &days);
        assert_eq!(bars.len(), BARS);
        assert_eq!(bars[0].0, "7 Nov");
        assert_eq!(bars[BARS - 1].0, "20 Nov");
        assert!(bars[BARS - 1].3);
    }

    #[test]
    fn menu_groups_reports_and_hides_h1_for_other_shops() {
        let b = rasidu_store::SqliteBackend::open_in_memory().expect("open");
        let infos = b.report_list().expect("list");
        let general = menu_rows(&infos, false);
        assert!(!general.iter().any(|r| r.0 == "h1_register" || (r.3 && r.1 == "Pharmacy")));
        let pharmacy = menu_rows(&infos, true);
        assert!(pharmacy.iter().any(|r| r.0 == "h1_register"));
        assert!(pharmacy.iter().filter(|r| r.3).all(|r| !r.2.is_empty()));
        assert_eq!(pharmacy.iter().filter(|r| !r.3).count(), infos.len());
        assert_eq!(export_name("gstr3b", "x", "2026-11-01", "2026-11-27"), "gstr3b_2026-11-01_2026-11-27.csv");
        assert_eq!(export_name("csv", "sales_by_day", "a", "b"), "sales_by_day_a_b.csv");
    }

    #[test]
    fn each_report_runs_on_the_demo_shop() {
        let b = rasidu_store::SqliteBackend::open_in_memory().expect("open");
        let session = b
            .onboard(OnboardingInput {
                org_name: "Demo".into(),
                profile: BusinessProfile::Pharmacy,
                store: Store { name: "Main".into(), state_code: "36".into(), is_active: true, ..Store::default() },
                owner_name: "Asha".into(),
                owner_username: "owner".into(),
                owner_password: "secret1".into(),
                owner_pin: "1234".into(),
                load_demo_data: true,
            })
            .expect("onboard");
        let store = b.stores().expect("stores").remove(0);
        let register = b.registers(&store.id).expect("registers").into_iter().next().map(|r| r.id);
        let cx = Ctx { user_id: session.user.id, store_id: store.id.clone(), register_id: register };

        // One bill, so that the sales reports have a row.
        b.open_shift(&cx, 0).expect("shift");
        let product = b.search_products(&cx, "", 50, 0).expect("products").into_iter().find(|p| p.schedule.is_empty() && p.stock > 0).expect("product");
        let cart = CartInput { lines: vec![CartLineInput { key: "1".into(), product_id: product.id.clone(), qty: 2000, ..CartLineInput::default() }], ..CartInput::default() };
        let preview = b.preview_cart(&cx, &cart).expect("preview");
        b.complete_sale(&cx, &cart, vec![PaymentInput { mode: PaymentMode::Cash, amount: preview.grand_total, reference: String::new() }], "report-test-1").expect("sale");

        let today = dates::today_local();
        let (from, to) = preset_range("year", today, 4).expect("range");
        let infos = b.report_list().expect("list");
        assert!(infos.len() >= 20);
        for info in &infos {
            let q = ReportQuery {
                key: info.key.clone(),
                from: dates::iso(from),
                to: dates::iso(to + Duration::days(1)),
                store_id: Some(store.id.clone()),
                party_id: None,
                product_id: if info.key == "movement_ledger" { Some(product.id.clone()) } else { None },
            };
            let t = b.run_report(&cx, &q).unwrap_or_else(|e| panic!("report {}: {e:?}", info.key));
            let t = visible_table(t, true);
            assert!(!t.columns.is_empty() && t.columns.len() <= 12, "{} has {} columns", info.key, t.columns.len());
            assert!(t.rows.iter().all(|r| r.len() == t.columns.len()), "{}", info.key);
            // No cell shows a raw ISO date, and each column sorts with no panic.
            for r in &t.rows {
                for c in r {
                    let shown = pretty_cell(c);
                    assert!(!starts_with_iso_date(&shown), "{}: {shown}", info.key);
                }
            }
            for col in 0..t.columns.len() {
                assert_eq!(sort_order(&t, col, false).len(), t.rows.len());
            }
            assert_eq!(column_defs(&t).len(), t.columns.len());
            if has_chart(&info.key) {
                let (bars, top) = chart_bars(&info.key, &t);
                assert!(!bars.is_empty() && top > 0.0, "{}", info.key);
            }
        }
        // The sales report has the bill of the test.
        let q = ReportQuery { key: "sales_by_day".into(), from: dates::iso(from), to: dates::iso(to + Duration::days(1)), store_id: Some(store.id), ..ReportQuery::default() };
        assert!(!b.run_report(&cx, &q).expect("sales").rows.is_empty());
    }
}
