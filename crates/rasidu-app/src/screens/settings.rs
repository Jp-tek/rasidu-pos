//! Settings controller. Forms save in place with a dirty state. Lists open the shared edit dialogs.

use rasidu_api::*;
use rasidu_core::perm;
use slint::{ComponentHandle, Model};

use crate::app::*;
use crate::dates;
use crate::money::*;
use crate::print_wiring;
use crate::shell::{self, table_spec, Col};
use crate::{AppWindow, KeyValueItem, SettingsNav, SettingsState, Theme};

const LOG_PAGE: u32 = 50;

/// A settings section: (id, label, icon, description, words for the search, needs the admin permission).
pub struct Section {
    pub id: &'static str,
    pub label: &'static str,
    pub icon: &'static str,
    pub description: &'static str,
    pub words: &'static str,
    pub admin: bool,
}

pub const SECTIONS: &[Section] = &[
    Section { id: "shop", label: "Shop", icon: "store", description: "Name, time zone, UPI ID and receipt text.", words: "business name organisation time zone timezone upi qr receipt header footer", admin: true },
    Section { id: "billing", label: "Billing rules", icon: "receipt-text", description: "Rounding, discount limit, GST scheme and stock rules.", words: "rounding round discount limit cashier manager pin variance shift expiry near composition gst negative stock", admin: true },
    Section { id: "stores", label: "Stores and registers", icon: "building", description: "Each store has an address, a GSTIN and one or more registers.", words: "store branch register counter gstin state bill prefix drug licence address", admin: true },
    Section { id: "users", label: "Users and roles", icon: "users", description: "Who can sign in, and what each role can do.", words: "user role owner manager cashier accountant password pin permission staff", admin: true },
    Section { id: "taxes", label: "Tax rates", icon: "badge-percent", description: "GST and cess rates for products.", words: "tax gst cess rate hsn percent", admin: true },
    Section { id: "printers", label: "Printers", icon: "printer", description: "Receipt printer, label printer and paper width.", words: "printer receipt label paper 58 80 a4 thermal tspl zpl test print drawer", admin: false },
    Section { id: "backup", label: "Backup and integrity", icon: "database", description: "Copy the data to a file, and check that the records agree.", words: "backup back up restore copy integrity check data folder database", admin: true },
    Section { id: "sync", label: "Sync", icon: "cloud", description: "Send a copy of the data to your own database.", words: "sync cloud postgres mysql mongodb sql server connection schedule consent", admin: true },
    Section { id: "import", label: "Import", icon: "file-up", description: "Bring in products, stock, customers or suppliers from a CSV file.", words: "import csv file products opening stock customers suppliers excel", admin: true },
    Section { id: "appearance", label: "Appearance", icon: "palette", description: "Theme, density, text size and motion on this computer.", words: "appearance theme dark light system density compact comfortable font text size motion animation", admin: false },
    Section { id: "activity", label: "Activity log", icon: "history", description: "Each change of a record, with the user and the time.", words: "activity audit log history changes who when", admin: true },
];

/// Sections for a search text and a permission. The search looks at the label, the description and the words.
pub fn find_sections(query: &str, is_admin: bool) -> Vec<&'static Section> {
    let q = query.trim().to_lowercase();
    SECTIONS
        .iter()
        .filter(|s| is_admin || !s.admin)
        .filter(|s| {
            q.split_whitespace().all(|w| {
                let hay = format!("{} {} {}", s.label, s.description, s.words).to_lowercase();
                hay.split(|c: char| !c.is_alphanumeric()).any(|x| x.starts_with(w))
            })
        })
        .collect()
}

/// The values of the Shop and Billing forms as text.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FormText {
    pub org_name: String,
    pub rounding: String,
    pub discount_limit: String,
    pub variance: String,
    pub near_expiry: String,
}

/// Error texts for the form fields: (org, rounding, limit, variance, expiry). Empty = valid.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FormErrors {
    pub org: String,
    pub rounding: String,
    pub limit: String,
    pub variance: String,
    pub expiry: String,
}

impl FormErrors {
    pub fn is_empty(&self) -> bool {
        *self == FormErrors::default()
    }
}

/// Checks the form and writes the values to the settings. Each field with a bad value gets its own error.
pub fn apply_form(text: &FormText, settings: &mut OrgSettings) -> FormErrors {
    let mut e = FormErrors::default();
    if text.org_name.trim().is_empty() {
        e.org = "Enter the business name.".into();
    } else {
        settings.org_name = text.org_name.trim().to_string();
    }
    match parse_money(&text.rounding).filter(|m| *m >= 0) {
        Some(m) => settings.rounding_step_micros = m,
        None => e.rounding = "Enter an amount in rupees. Example: 1 or 0.50".into(),
    }
    match parse_bps(&text.discount_limit).filter(|b| *b <= 10_000) {
        Some(b) => settings.cashier_discount_limit_bps = b,
        None => e.limit = "Enter a percent from 0 to 100. Example: 5%".into(),
    }
    match parse_money(&text.variance).filter(|m| *m >= 0) {
        Some(m) => settings.shift_variance_threshold_micros = m,
        None => e.variance = "Enter an amount in rupees. Example: 100".into(),
    }
    match text.near_expiry.trim().parse::<u32>().ok().filter(|d| *d <= 3650) {
        Some(d) => settings.near_expiry_days = d,
        None => e.expiry = "Enter a number of days. Example: 90".into(),
    }
    e
}

fn is_admin() -> bool {
    can(perm::ADMIN_MANAGE)
}

fn yes_no(b: bool) -> &'static str {
    if b { "Yes" } else { "No" }
}

fn set_sections(ui: &AppWindow, query: &str) {
    let st = ui.global::<SettingsState>();
    let found = find_sections(query, is_admin());
    let current = st.get_section().to_string();
    let nav: Vec<SettingsNav> = found
        .iter()
        .map(|s| SettingsNav { id: s.id.into(), label: s.label.into(), icon: s.icon.into(), text: s.description.into() })
        .collect();
    st.set_sections(model(nav));
    if !found.iter().any(|s| s.id == current) {
        if let Some(first) = found.first() {
            open_section(ui, first.id);
        }
    }
}

fn open_section(ui: &AppWindow, id: &str) {
    let st = ui.global::<SettingsState>();
    if st.get_dirty() && st.get_section() != id {
        toast(ui, "Save or discard the changes first.", 0);
        return;
    }
    let Some(sec) = SECTIONS.iter().find(|s| s.id == id && (is_admin() || !s.admin)) else { return };
    st.set_section(sec.id.into());
    st.set_title(sec.label.into());
    st.set_description(sec.description.into());
    st.set_can_edit(is_admin());
    st.set_can_sync(can(perm::INTEGRATIONS_MANAGE));
    load_section(ui, sec.id);
}

fn show(ui: &AppWindow) {
    let st = ui.global::<SettingsState>();
    let wanted = shell::take_param();
    if st.get_sections().row_count() == 0 {
        set_sections(ui, "");
    }
    let current = st.get_section().to_string();
    let target = wanted.unwrap_or(current);
    let allowed = SECTIONS.iter().any(|s| s.id == target && (is_admin() || !s.admin));
    open_section(ui, if allowed { &target } else { "appearance" });
}

fn fill_forms(ui: &AppWindow, s: &OrgSettings) {
    let st = ui.global::<SettingsState>();
    let zones = crate::admin::TIMEZONES;
    st.set_org_name(s.org_name.as_str().into());
    st.set_profile(format!("{:?}", s.profile).into());
    st.set_timezones(model(zones.iter().map(|z| (*z).into()).collect()));
    st.set_timezone(if zones.contains(&s.timezone.as_str()) { s.timezone.as_str().into() } else { zones[0].into() });
    st.set_upi(s.upi_vpa.as_str().into());
    st.set_receipt_header(s.receipt_header.as_str().into());
    st.set_receipt_footer(s.receipt_footer.as_str().into());
    st.set_rounding(fmt_money(s.rounding_step_micros).into());
    st.set_discount_limit(fmt_bps(s.cashier_discount_limit_bps).into());
    st.set_variance(fmt_money(s.shift_variance_threshold_micros).into());
    st.set_near_expiry(s.near_expiry_days.to_string().into());
    st.set_composition(s.is_composition);
    st.set_negative_stock(s.allow_negative_stock);
    set_errors(ui, &FormErrors::default());
    st.set_dirty(false);
    st.set_saving(false);
}

fn fill_printers(ui: &AppWindow) {
    let st = ui.global::<SettingsState>();
    let p = with(|s| s.prefs.clone());
    st.set_printer(p.printer.as_str().into());
    st.set_paper(if p.paper.is_empty() { "80".into() } else { p.paper.as_str().into() });
    st.set_label_printer(p.label_printer.as_str().into());
    st.set_label_lang(if p.label_lang == "ZPL" { "ZPL".into() } else { "TSPL".into() });
    st.set_dirty(false);
}

fn set_errors(ui: &AppWindow, e: &FormErrors) {
    let st = ui.global::<SettingsState>();
    st.set_err_org(e.org.as_str().into());
    st.set_err_rounding(e.rounding.as_str().into());
    st.set_err_limit(e.limit.as_str().into());
    st.set_err_variance(e.variance.as_str().into());
    st.set_err_expiry(e.expiry.as_str().into());
}

fn fill_appearance(ui: &AppWindow) {
    let st = ui.global::<SettingsState>();
    let t = ui.global::<Theme>();
    st.set_theme_mode(match shell::theme_mode().as_str() { "dark" => "Dark", "system" => "System", _ => "Light" }.into());
    st.set_density(if t.get_compact() { "Compact".into() } else { "Comfortable".into() });
    let scale = t.get_font_scale();
    st.set_font_size(if scale >= 1.2 { "Larger".into() } else if scale >= 1.05 { "Large".into() } else { "Normal".into() });
    st.set_reduce_motion(t.get_reduce_motion());
}

fn on_section(id: &str) -> bool {
    with(|s| s.page == "settings")
        && globals().and_then(|g| g.ui.upgrade()).map(|ui| ui.global::<SettingsState>().get_section() == id).unwrap_or(false)
}

fn load_section(ui: &AppWindow, id: &str) {
    let st = ui.global::<SettingsState>();
    match id {
        "shop" | "billing" => bg(
            |b| b.settings(),
            |ui, r| match r {
                Ok(s) => {
                    with(|st| st.settings = s.clone());
                    fill_forms(ui, &s);
                }
                Err(e) => toast_err(ui, &e),
            },
        ),
        "stores" => {
            st.set_loading(true);
            st.set_stores_spec(table_spec(ui, &[Col::text("Store", 140.0, 2.0), Col::text("State", 50.0, 0.0), Col::text("GSTIN", 140.0, 1.0), Col::text("Bill prefix", 80.0, 0.0), Col::text("Registers", 80.0, 1.0), Col::text("Active", 52.0, 0.0)]));
            st.set_registers_spec(table_spec(ui, &[Col::text("Register", 160.0, 2.0), Col::text("Store", 140.0, 1.0), Col::text("Active", 52.0, 0.0)]));
            bg(
                |b| {
                    let stores = b.stores()?;
                    let regs: Vec<Register> = stores.iter().flat_map(|s| b.registers(&s.id).unwrap_or_default()).collect();
                    Ok::<_, ApiError>((stores, regs))
                },
                |ui, r| {
                    if !on_section("stores") {
                        return;
                    }
                    let st = ui.global::<SettingsState>();
                    st.set_loading(false);
                    match r {
                        Ok((stores, regs)) => {
                            let rows = stores
                                .iter()
                                .map(|s| {
                                    let n = regs.iter().filter(|r| r.store_id == s.id && r.is_active).count();
                                    row(&s.id, &[s.name.clone(), s.state_code.clone(), s.gstin.clone(), s.bill_prefix.clone(), n.to_string(), yes_no(s.is_active).to_string()], if s.is_active { 0 } else { 1 })
                                })
                                .collect();
                            st.set_stores(model(rows));
                            with(|s| {
                                s.stores = stores;
                                s.registers = regs;
                            });
                            // Show the registers of the selected store. The first store is the default.
                            let sel = with(|s| {
                                if !s.stores.iter().any(|x| x.id == s.selected_id) {
                                    s.selected_id = s.stores.first().map(|x| x.id.clone()).unwrap_or_default();
                                }
                                s.selected_id.clone()
                            });
                            show_registers(ui, &sel);
                        }
                        Err(e) => toast_err(ui, &e),
                    }
                },
            );
        }
        "users" => {
            st.set_loading(true);
            st.set_users_spec(table_spec(ui, &[Col::text("Name", 140.0, 2.0), Col::text("Username", 120.0, 1.0), Col::text("Role", 96.0, 0.0), Col::text("Stores", 100.0, 2.0), Col::text("PIN", 44.0, 0.0), Col::text("Active", 52.0, 0.0)]));
            bg(
                |b| b.users().map(|u| (u, b.stores().unwrap_or_default())),
                |ui, r| {
                    if !on_section("users") {
                        return;
                    }
                    let st = ui.global::<SettingsState>();
                    st.set_loading(false);
                    match r {
                        Ok((users, stores)) => {
                            let rows = users
                                .iter()
                                .map(|u| {
                                    let names: Vec<&str> = stores.iter().filter(|s| u.store_ids.contains(&s.id)).map(|s| s.name.as_str()).collect();
                                    let shops = if u.store_ids.is_empty() { "All stores".to_string() } else { names.join(", ") };
                                    row(&u.id, &[u.name.clone(), u.username.clone(), perm::role_name(u.role).to_string(), shops, yes_no(u.has_pin).to_string(), yes_no(u.is_active).to_string()], if u.is_active { 0 } else { 1 })
                                })
                                .collect();
                            st.set_users(model(rows));
                            with(|s| {
                                s.users = users;
                                s.stores = stores;
                            });
                        }
                        Err(e) => toast_err(ui, &e),
                    }
                },
            );
        }
        "taxes" => {
            st.set_loading(true);
            st.set_taxes_spec(table_spec(ui, &[Col::text("Tax rate", 160.0, 1.0), Col::num("GST", 80.0), Col::num("Cess", 80.0), Col::text("Active", 60.0, 0.0)]));
            bg(
                |b| b.tax_rates(),
                |ui, r| {
                    if !on_section("taxes") {
                        return;
                    }
                    let st = ui.global::<SettingsState>();
                    st.set_loading(false);
                    match r {
                        Ok(list) => {
                            let rows = list.iter().map(|t| row(&t.id, &[t.name.clone(), fmt_bps(t.rate_bps), fmt_bps(t.cess_bps), yes_no(t.is_active).to_string()], if t.is_active { 0 } else { 1 })).collect();
                            st.set_taxes(model(rows));
                            with(|s| s.tax_rates = list);
                        }
                        Err(e) => toast_err(ui, &e),
                    }
                },
            );
        }
        "printers" => {
            fill_printers(ui);
            crate::app::bg_slow(print_wiring::printers, |ui, found| {
                ui.global::<SettingsState>().set_printers_found(found.join(", ").into());
            });
        }
        "backup" => fill_backup(ui),
        "sync" => load_sync(ui),
        "import" => {
            st.set_import_spec(table_spec(ui, &[Col::num("Row", 60.0), Col::text("Problem", 300.0, 1.0)]));
            match with(|s| s.import_result.clone()) {
                Some(r) => {
                    st.set_import_summary(format!("Last import: {} rows imported, {} skipped, {} rows with errors.", r.imported, r.skipped, r.errors.len()).into());
                    st.set_import_errors(model(r.errors.iter().map(|(n, m)| row("", &[n.to_string(), m.clone()], 2)).collect()));
                }
                None => {
                    st.set_import_summary("".into());
                    st.set_import_errors(model(vec![]));
                }
            }
        }
        "appearance" => fill_appearance(ui),
        "activity" => load_log(ui, 0),
        _ => {}
    }
}

fn show_registers(ui: &AppWindow, store_id: &str) {
    let st = ui.global::<SettingsState>();
    let rows = with(|s| {
        let store = s.stores.iter().find(|x| x.id == store_id).map(|x| x.name.clone()).unwrap_or_default();
        s.registers.iter().filter(|r| r.store_id == store_id).map(|r| row(&r.store_id, &[r.name.clone(), store.clone(), yes_no(r.is_active).to_string()], if r.is_active { 0 } else { 1 })).collect::<Vec<_>>()
    });
    st.set_registers(model(rows));
}

fn fill_backup(ui: &AppWindow) {
    let st = ui.global::<SettingsState>();
    let (at, path) = with(|s| (s.prefs.last_backup_at.clone(), s.prefs.last_backup_path.clone()));
    let fact = |label: &str, value: String| KeyValueItem { label: label.into(), value: value.into() };
    st.set_backup_facts(model(vec![
        fact("Last backup", if at.is_empty() { "No backup from this computer yet".into() } else { dates::fmt_date_time(&at) }),
        fact("Last backup file", path),
        fact("Backup folder", data_dir().join("backups").display().to_string()),
        fact("Data folder", data_dir().display().to_string()),
    ]));
}

fn load_sync(ui: &AppWindow) {
    let st = ui.global::<SettingsState>();
    let Some(g) = globals() else { return };
    st.set_loading(true);
    st.set_history_title("".into());
    st.set_sync_spec(table_spec(ui, &[Col::text("Name", 120.0, 1.0), Col::text("Database", 92.0, 0.0), Col::text("Schedule", 130.0, 1.0), Col::text("Consent", 62.0, 0.0), Col::date_time("Last sync"), Col::text("Status", 90.0, 1.0), Col::num("Pending", 64.0)]));
    st.set_history_spec(table_spec(ui, &[Col::date_time("Finished"), Col::num("Sent", 70.0), Col::text("Result", 200.0, 1.0)]));
    let sync = g.sync.clone();
    bg_slow(
        move || sync.connections(),
        |ui, r| {
            if !on_section("sync") {
                return;
            }
            let st = ui.global::<SettingsState>();
            st.set_loading(false);
            let list = match r {
                Ok(l) => l,
                Err(ApiError::NotImplemented) => Vec::new(),
                Err(e) => {
                    toast_err(ui, &e);
                    Vec::new()
                }
            };
            let rows = list
                .iter()
                .map(|c| {
                    row(
                        &c.id,
                        &[
                            c.name.clone(),
                            crate::pages::kind_name(c.kind).to_string(),
                            crate::pages::schedule_text(&c.schedule),
                            yes_no(c.has_consent).to_string(),
                            c.last_sync_at.as_deref().map(dates::fmt_short).unwrap_or_else(|| "Never".into()),
                            c.last_status.clone(),
                            c.pending_changes.to_string(),
                        ],
                        if c.is_enabled { 0 } else { 1 },
                    )
                })
                .collect();
            st.set_sync(model(rows));
            with(|s| s.connections = list);
        },
    );
}

fn load_history(ui: &AppWindow, id: String) {
    let Some(g) = globals() else { return };
    let name = with(|s| s.connections.iter().find(|c| c.id == id).map(|c| c.name.clone())).unwrap_or_default();
    ui.global::<SettingsState>().set_history_title(format!("Sync runs of {name}").into());
    ui.global::<SettingsState>().set_history(model(vec![]));
    let sync = g.sync.clone();
    bg_slow(
        move || sync.history(&id, 30).map(|h| (id, h)),
        |ui, r| {
            if let Ok((id, h)) = r {
                if with(|s| s.selected_id == id) && on_section("sync") {
                    let rows = h.iter().map(|x| row("", &[dates::fmt_short(&x.finished_at), x.pushed.to_string(), if x.is_ok { "Complete".to_string() } else { x.message.clone() }], if x.is_ok { 0 } else { 2 })).collect();
                    ui.global::<SettingsState>().set_history(model(rows));
                }
            }
        },
    );
}

fn load_log(ui: &AppWindow, page: u32) {
    let st = ui.global::<SettingsState>();
    st.set_loading(true);
    st.set_log_spec(table_spec(ui, &[Col::date_time("Time"), Col::text("User", 110.0, 1.0), Col::text("Record", 110.0, 1.0), Col::text("Action", 110.0, 1.0)]));
    let cx = ctx();
    bg(
        // One row more than the page size tells if a next page exists.
        move |b| b.audit_log(&cx, "", LOG_PAGE + 1, page * LOG_PAGE),
        move |ui, r| {
            if !on_section("activity") {
                return;
            }
            let st = ui.global::<SettingsState>();
            st.set_loading(false);
            match r {
                Ok(list) => {
                    let more = list.len() as u32 > LOG_PAGE;
                    let shown = list.len().min(LOG_PAGE as usize);
                    let rows = list.iter().take(shown).map(|e| row(&e.id, &[dates::fmt_short(&e.at), e.actor_name.clone(), e.entity.clone(), e.action.clone()], 0)).collect();
                    st.set_log(model(rows));
                    st.set_log_page(page as i32);
                    st.set_log_pages(page as i32 + if more { 2 } else { 1 });
                    let first = page * LOG_PAGE + 1;
                    st.set_log_count(if shown == 0 { "".into() } else { format!("Rows {} to {}", first, first as usize + shown - 1).into() });
                }
                Err(e) => {
                    st.set_log(model(vec![]));
                    toast_err(ui, &e);
                }
            }
        },
    );
}

fn save(ui: &AppWindow) {
    let st = ui.global::<SettingsState>();
    if st.get_section() == "printers" {
        let (printer, paper, label_printer, label_lang) = (st.get_printer().trim().to_string(), st.get_paper().to_string(), st.get_label_printer().trim().to_string(), st.get_label_lang().to_string());
        shell::update_prefs(ui, |p| {
            p.printer = printer;
            p.paper = paper;
            p.label_printer = label_printer;
            p.label_lang = label_lang;
        });
        st.set_dirty(false);
        toast(ui, "Printer settings saved.", 3);
        return;
    }
    if !is_admin() {
        return;
    }
    let mut settings = with(|s| s.settings.clone());
    let text = FormText {
        org_name: st.get_org_name().to_string(),
        rounding: st.get_rounding().to_string(),
        discount_limit: st.get_discount_limit().to_string(),
        variance: st.get_variance().to_string(),
        near_expiry: st.get_near_expiry().to_string(),
    };
    let errors = apply_form(&text, &mut settings);
    set_errors(ui, &errors);
    if !errors.is_empty() {
        // Show the section that has the first error.
        let in_shop = !errors.org.is_empty();
        let wanted = if in_shop { "shop" } else { "billing" };
        if st.get_section() != wanted {
            st.set_section(wanted.into());
            if let Some(sec) = SECTIONS.iter().find(|s| s.id == wanted) {
                st.set_title(sec.label.into());
                st.set_description(sec.description.into());
            }
        }
        toast(ui, "Correct the marked fields. Nothing is saved yet.", 2);
        return;
    }
    settings.timezone = st.get_timezone().to_string();
    settings.upi_vpa = st.get_upi().trim().to_string();
    settings.receipt_header = st.get_receipt_header().trim().to_string();
    settings.receipt_footer = st.get_receipt_footer().trim().to_string();
    settings.is_composition = st.get_composition();
    settings.allow_negative_stock = st.get_negative_stock();
    st.set_saving(true);
    let cx = ctx();
    let keep = settings.clone();
    bg(
        move |b| b.save_settings(&cx, settings),
        move |ui, r| {
            let st = ui.global::<SettingsState>();
            st.set_saving(false);
            match r {
                Ok(()) => {
                    with(|s| s.settings = keep.clone());
                    fill_forms(ui, &keep);
                    toast(ui, "Settings saved.", 3);
                }
                Err(e) => toast(ui, &format!("The settings are not saved. {}", err_text(&e)), 2),
            }
        },
    );
}

fn tax_form(ui: &AppWindow, t: &TaxRate) {
    open_form(
        ui,
        "tax-edit",
        &t.id,
        if t.id.is_empty() { "Add tax rate" } else { "Edit tax rate" },
        "",
        "Save",
        vec![
            f_hint("name", "Name", &t.name, "GST 18%"),
            f_hint("rate", "GST rate", &if t.id.is_empty() { String::new() } else { fmt_bps(t.rate_bps) }, "18%"),
            f_hint("cess", "Cess", &fmt_bps(t.cess_bps), "0%"),
            f_bool("active", "Active", t.id.is_empty() || t.is_active),
        ],
    );
}

fn test_lines(what: &str) -> Vec<String> {
    vec![
        "RASIDU".to_string(),
        format!("Test {what}"),
        dates::fmt_date_time(&chrono::Local::now().to_rfc3339()),
        "The printer works.".to_string(),
    ]
}

fn action(ui: &AppWindow, id: &str, arg: &str) {
    let st = ui.global::<SettingsState>();
    match id {
        "save" => save(ui),
        "discard" => {
            if st.get_section() == "printers" {
                fill_printers(ui);
            } else {
                let s = with(|s| s.settings.clone());
                fill_forms(ui, &s);
            }
        }
        "store-select" => {
            with(|s| s.selected_id = arg.to_string());
            show_registers(ui, arg);
        }
        "sync-select" => {
            with(|s| s.selected_id = arg.to_string());
            load_history(ui, arg.to_string());
        }
        "log-page" => load_log(ui, arg.parse().unwrap_or(0)),
        "tax-new" => tax_form(ui, &TaxRate { is_active: true, ..TaxRate::default() }),
        "tax-edit" => {
            if let Some(t) = with(|s| s.tax_rates.iter().find(|t| t.id == arg).cloned()) {
                tax_form(ui, &t);
            }
        }
        "test-receipt" => {
            let (dir, prefs) = (data_dir(), with(|s| s.prefs.clone()));
            bg_slow(
                move || print_wiring::print_lines(&dir, &prefs, "test-receipt", &test_lines("receipt")),
                |ui, r| match r {
                    Ok(m) => toast(ui, &format!("Test receipt: {m}"), 3),
                    Err(e) => toast(ui, &format!("The test receipt did not print: {e}"), 2),
                },
            );
        }
        "test-label" => {
            let (dir, prefs) = (data_dir(), with(|s| s.prefs.clone()));
            let sample = Product { name: "Test label".into(), sku: "TEST-1".into(), barcodes: vec!["8900000000001".into()], mrp: 100_000_000, price: 95_000_000, ..Product::default() };
            bg_slow(
                move || print_wiring::print_label(&dir, &prefs, &sample, 1),
                |ui, r| match r {
                    Ok(m) => toast(ui, &format!("Test label: {m}"), 3),
                    Err(e) => toast(ui, &format!("The test label did not print: {e}"), 2),
                },
            );
        }
        "backup-now" => {
            let dir = data_dir().join("backups");
            let _ = std::fs::create_dir_all(&dir);
            let now = chrono::Local::now();
            let path = dir.join(format!("rasidu-{}.db", now.format("%Y%m%d-%H%M%S"))).display().to_string();
            let at = now.to_rfc3339();
            let cx = ctx();
            bg(
                move |b| b.backup_to(&cx, &path).map(|_| path),
                move |ui, r| match r {
                    Ok(path) => {
                        toast(ui, "Backup complete.", 3);
                        shell::update_prefs(ui, |p| {
                            p.last_backup_at = at;
                            p.last_backup_path = path;
                        });
                        fill_backup(ui);
                    }
                    Err(e) => toast(ui, &format!("The backup failed. {}", err_text(&e)), 2),
                },
            );
        }
        "integrity" => bg(
            |b| b.integrity_check(),
            |ui, r| {
                let st = ui.global::<SettingsState>();
                match r {
                    Ok(p) if p.is_empty() => {
                        st.set_integrity_tone(3);
                        st.set_integrity_text("The data is correct. All stock and ledger records agree.".into());
                        st.set_problems(model(vec![]));
                    }
                    Ok(p) => {
                        st.set_integrity_tone(2);
                        st.set_integrity_text(format!("{} problems found. Make a backup, then tell your support person.", p.len()).into());
                        st.set_problems(model(p.iter().take(50).map(|x| x.as_str().into()).collect()));
                    }
                    Err(e) => toast_err(ui, &e),
                }
            },
        ),
        // The edit dialogs of these records are shared with the old pages. They read the selected id.
        "store-new" | "user-new" | "sync-new" | "import-start" => crate::pages::action_clicked(ui, id),
        "store-edit" | "register-new" | "register-edit" | "user-edit" | "sync-edit" | "sync-now" | "sync-test" => {
            with(|s| s.selected_id = arg.to_string());
            crate::pages::action_clicked(ui, id);
        }
        "sync-remove" => {
            let name = with(|s| s.connections.iter().find(|c| c.id == arg).map(|c| c.name.clone())).unwrap_or_default();
            let id_arg = arg.to_string();
            crate::shell_menu::confirm(ui, "Remove the sync connection", &format!("Rasidu stops the sync to \"{name}\". The data in that database stays."), "Remove", move |ui| {
                with(|s| s.selected_id = id_arg);
                crate::pages::action_clicked(ui, "sync-remove");
            });
        }
        _ => {}
    }
}

fn appearance(ui: &AppWindow, key: &str, value: &str) {
    match key {
        "theme" => {
            let mode = value.to_lowercase();
            shell::update_prefs(ui, |p| p.theme = mode);
        }
        "density" => {
            let compact = value == "Compact";
            shell::update_prefs(ui, |p| p.compact = compact);
        }
        "font" => {
            let scale = match value {
                "Large" => 1.1,
                "Larger" => 1.25,
                _ => 1.0,
            };
            shell::update_prefs(ui, |p| p.font_scale = scale);
        }
        "motion" => {
            let on = value == "on";
            shell::update_prefs(ui, |p| p.reduce_motion = on);
        }
        _ => {}
    }
    fill_appearance(ui);
}

/// Handles the forms of the settings screen. Returns `true` if the form is one of them.
fn on_submit(ui: &AppWindow, id: &str, arg: &str, v: &Values) -> bool {
    if id != "tax-edit" {
        return false;
    }
    let Some(rate) = parse_bps(&v.get("rate")).filter(|r| *r <= 10_000) else {
        form_error(ui, "Enter the GST rate as a percent. Example: 18%");
        return true;
    };
    let cess_text = v.get("cess");
    let cess = if cess_text.is_empty() { Some(0) } else { parse_bps(&cess_text).filter(|r| *r <= 10_000) };
    let Some(cess) = cess else {
        form_error(ui, "Enter the cess as a percent. Example: 0%");
        return true;
    };
    let mut t = with(|s| s.tax_rates.iter().find(|t| t.id == arg).cloned()).unwrap_or_default();
    t.name = if v.get("name").is_empty() { format!("GST {}", fmt_bps(rate)) } else { v.get("name") };
    t.rate_bps = rate;
    t.cess_bps = cess;
    t.is_active = v.flag("active");
    let cx = ctx();
    form_busy(ui);
    bg(move |b| b.save_tax_rate(&cx, t), crate::pages::saved_reload);
    true
}

pub fn init(ui: &AppWindow) {
    shell::on_show("settings", show);
    shell::on_form(on_submit);
    let st = ui.global::<SettingsState>();
    let weak = ui.as_weak();
    st.on_search(move |q| {
        if let Some(ui) = weak.upgrade() {
            set_sections(&ui, q.as_str());
        }
    });
    let weak = ui.as_weak();
    st.on_open_section(move |id| {
        if let Some(ui) = weak.upgrade() {
            open_section(&ui, id.as_str());
        }
    });
    let weak = ui.as_weak();
    st.on_action(move |id, arg| {
        if let Some(ui) = weak.upgrade() {
            action(&ui, id.as_str(), arg.as_str());
        }
    });
    let weak = ui.as_weak();
    st.on_appearance(move |key, value| {
        if let Some(ui) = weak.upgrade() {
            appearance(&ui, key.as_str(), value.as_str());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_finds_sections_by_keyword() {
        let all = find_sections("", true);
        assert_eq!(all.len(), SECTIONS.len());
        let ids = |q: &str, admin: bool| find_sections(q, admin).iter().map(|s| s.id).collect::<Vec<_>>();
        assert_eq!(ids("printer", true), vec!["printers"]);
        assert!(ids("gst", true).contains(&"billing") && ids("gst", true).contains(&"taxes"));
        assert_eq!(ids("pin", true), vec!["billing", "users"]);
        assert!(ids("back", true).contains(&"backup"));
        assert!(ids("zzz", true).is_empty());
        // A user without the admin permission sees only the local sections.
        assert_eq!(ids("", false), vec!["printers", "appearance"]);
    }

    #[test]
    fn form_reports_each_bad_field() {
        let mut s = OrgSettings::default();
        let good = FormText { org_name: " Sri Stores ".into(), rounding: "1".into(), discount_limit: "7.5%".into(), variance: "100".into(), near_expiry: "60".into() };
        assert!(apply_form(&good, &mut s).is_empty());
        assert_eq!(s.org_name, "Sri Stores");
        assert_eq!(s.rounding_step_micros, 1_000_000);
        assert_eq!(s.cashier_discount_limit_bps, 750);
        assert_eq!(s.shift_variance_threshold_micros, 100_000_000);
        assert_eq!(s.near_expiry_days, 60);

        let bad = FormText { org_name: "".into(), rounding: "abc".into(), discount_limit: "150%".into(), variance: "-5".into(), near_expiry: "soon".into() };
        let before = s.clone();
        let e = apply_form(&bad, &mut s);
        assert!(!e.org.is_empty() && !e.rounding.is_empty() && !e.limit.is_empty() && !e.variance.is_empty() && !e.expiry.is_empty());
        // A bad value does not change the settings to zero.
        assert_eq!(s, before);
    }

    #[test]
    fn settings_save_and_tax_edit_reach_the_database() {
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

        let mut s = b.settings().expect("settings");
        let text = FormText { org_name: "Demo Medicals".into(), rounding: "0.50".into(), discount_limit: "10%".into(), variance: "250".into(), near_expiry: "45".into() };
        assert!(apply_form(&text, &mut s).is_empty());
        b.save_settings(&cx, s).expect("save");
        let saved = b.settings().expect("settings");
        assert_eq!(saved.org_name, "Demo Medicals");
        assert_eq!(saved.rounding_step_micros, 500_000);
        assert_eq!(saved.cashier_discount_limit_bps, 1000);
        assert_eq!(saved.near_expiry_days, 45);

        // Tax rate: add, then edit the same record.
        let added = b.save_tax_rate(&cx, TaxRate { name: "GST 28%".into(), rate_bps: 2800, is_active: true, ..TaxRate::default() }).expect("add tax");
        let count = b.tax_rates().expect("rates").len();
        let edited = b.save_tax_rate(&cx, TaxRate { cess_bps: 1200, ..added.clone() }).expect("edit tax");
        assert_eq!(edited.id, added.id);
        let rates = b.tax_rates().expect("rates");
        assert_eq!(rates.len(), count);
        assert_eq!(rates.iter().find(|t| t.id == added.id).map(|t| t.cess_bps), Some(1200));
    }
}
