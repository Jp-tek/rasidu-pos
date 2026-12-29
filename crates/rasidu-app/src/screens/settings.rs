//! Settings controller. Forms save in place with a dirty state. Lists open the shared edit dialogs.

use rasidu_api::*;
use rasidu_core::perm;
use slint::{ComponentHandle, Model};

use crate::app::*;
use crate::dates;
use crate::money::*;
use crate::print_wiring;
use crate::shell::{self, table_spec, Col};
use crate::{AppWindow, KeyValueItem, MenuItem, SettingsCheck, SettingsNav, SettingsState, Theme};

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
    Section { id: "billing", label: "Billing rules", icon: "receipt-text", description: "Rounding, discount limit, GST scheme, stock rules, the sell unit and the code field.", words: "rounding round discount limit cashier manager pin variance shift expiry near composition gst negative stock code field drug search hash pack unit strip sell unit default", admin: true },
    Section { id: "stores", label: "Stores and registers", icon: "building", description: "Each store has an address, a GSTIN and one or more registers.", words: "store branch register counter gstin state bill prefix drug licence address", admin: true },
    Section { id: "users", label: "Users and roles", icon: "users", description: "Who can sign in, and what each role can do.", words: "user role owner manager cashier accountant password pin permission staff", admin: true },
    Section { id: "taxes", label: "Tax rates", icon: "badge-percent", description: "GST and cess rates for products.", words: "tax gst cess rate hsn percent", admin: true },
    Section { id: "custom_fields", label: "Custom fields", icon: "sliders-horizontal", description: "Extra product details: colour, warranty, size and more.", words: "custom field extra attribute colour color size warranty column detail", admin: true },
    Section { id: "printers", label: "Printers", icon: "printer", description: "Receipt printer, label printer, paper width and the Z report.", words: "printer receipt label paper 58 80 a4 a5 thermal tspl zpl test print drawer z report shift close", admin: false },
    Section { id: "receipt", label: "Receipt format", icon: "file-text", description: "What a bill shows and how it looks, with a live preview.", words: "receipt bill invoice format template layout logo columns font size bold footer header copies qr barcode a5 a4 58 80", admin: true },
    Section { id: "backup", label: "Backup and integrity", icon: "database", description: "Copy the data to a file, and check that the records agree.", words: "backup back up restore copy integrity check data folder database", admin: true },
    Section { id: "sync", label: "Sync", icon: "cloud", description: "Send a copy of the data to your own database.", words: "sync cloud postgres mysql mongodb sql server connection schedule consent", admin: true },
    Section { id: "ai_apps", label: "AI apps", icon: "command", description: "Let Claude, ChatGPT or a different AI app on this computer read the shop data and make draft purchase orders.", words: "ai claude chatgpt openai anthropic mcp assistant connect", admin: true },
    Section { id: "import", label: "Import", icon: "file-up", description: "Bring in products, stock, customers or suppliers from a CSV file.", words: "import csv file products opening stock customers suppliers excel", admin: true },
    Section { id: "appearance", label: "Appearance", icon: "palette", description: "Theme, density, text size and motion on this computer.", words: "appearance theme dark light system density compact comfortable font text size motion animation", admin: false },
    Section { id: "activity", label: "Activity log", icon: "history", description: "Each change of a record, with the user and the time.", words: "activity audit log history changes who when", admin: true },
    Section { id: "about", label: "About and updates", icon: "download", description: "The app version and the automatic updates.", words: "about version update updates upgrade install release new check automatic download", admin: false },
];

/// Sections that the catalogue permission (`catalog.edit`) opens without the admin permission.
pub const CATALOG_SECTIONS: &[&str] = &["custom_fields"];

/// True when a user with these permissions can open the section.
pub fn allowed(s: &Section, is_admin: bool, can_catalog: bool) -> bool {
    is_admin || !s.admin || (can_catalog && CATALOG_SECTIONS.contains(&s.id))
}

/// Sections for a search text and a permission. The search looks at the label, the description and the words.
#[cfg(test)]
pub fn find_sections(query: &str, is_admin: bool) -> Vec<&'static Section> {
    find_sections_for(query, is_admin, false)
}

/// Sections for a search text, the admin permission and the catalogue permission.
pub fn find_sections_for(query: &str, is_admin: bool, can_catalog: bool) -> Vec<&'static Section> {
    let q = query.trim().to_lowercase();
    SECTIONS
        .iter()
        .filter(|s| allowed(s, is_admin, can_catalog))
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

/// The value of the "Code field" choice for the setting `OrgSettings::search_code_field`:
/// "auto" (no value), "none" (empty key), or the field key.
pub fn code_choice(setting: Option<&str>) -> String {
    match setting.map(str::trim) {
        None => "auto".into(),
        Some("") => "none".into(),
        Some(key) => key.to_string(),
    }
}

/// The setting for a "Code field" choice. The opposite of `code_choice`.
pub fn code_setting(choice: &str) -> Option<String> {
    match choice.trim() {
        "auto" | "" => None,
        "none" => Some(String::new()),
        key => Some(key.to_string()),
    }
}

/// The items of the "Code field" choice: (id, text). Automatic, None, then each active text or number field.
pub fn code_field_items(fields: &[CustomFieldDef]) -> Vec<(String, String)> {
    let mut items = vec![
        ("auto".to_string(), "Automatic (Drug code)".to_string()),
        ("none".to_string(), "None".to_string()),
    ];
    items.extend(
        fields
            .iter()
            .filter(|f| f.is_active && f.field_type.can_search())
            .map(|f| (f.key.clone(), f.label.clone())),
    );
    items
}

/// The text of a "Code field" choice. A key of a field that is not active or not text or number shows
/// that billing does not use it.
pub fn code_field_text(choice: &str, fields: &[CustomFieldDef]) -> String {
    match code_field_items(fields).into_iter().find(|(id, _)| id == choice) {
        Some((_, text)) => text,
        None => format!("{choice} (not available: billing uses no code field)"),
    }
}

thread_local! {
    /// The custom fields for the "Code field" choice of the Billing rules section.
    static CODE_FIELDS: std::cell::RefCell<Vec<CustomFieldDef>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Fills the "Code field" choice from the setting and the custom fields.
fn fill_code_field(ui: &AppWindow, choice: &str) {
    let st = ui.global::<SettingsState>();
    let fields = CODE_FIELDS.with(|f| f.borrow().clone());
    let menu: Vec<MenuItem> = code_field_items(&fields)
        .into_iter()
        .map(|(id, label)| MenuItem { checked: id == choice, id: id.into(), label: label.into(), ..MenuItem::default() })
        .collect();
    st.set_code_field(choice.into());
    st.set_code_field_text(code_field_text(choice, &fields).into());
    st.set_code_field_menu(model(menu));
}

fn is_admin() -> bool {
    can(perm::ADMIN_MANAGE)
}

fn can_open(s: &Section) -> bool {
    allowed(s, is_admin(), can(perm::CATALOG_EDIT))
}

fn yes_no(b: bool) -> &'static str {
    if b { "Yes" } else { "No" }
}

fn set_sections(ui: &AppWindow, query: &str) {
    let st = ui.global::<SettingsState>();
    let found = find_sections_for(query, is_admin(), can(perm::CATALOG_EDIT));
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
    let Some(sec) = SECTIONS.iter().find(|s| s.id == id && can_open(s)) else { return };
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
    let allowed = SECTIONS.iter().any(|s| s.id == target && can_open(s));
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
    st.set_pack_unit_first(s.start_in_pack_unit);
    let shown = |m: SearchMode| !s.search_hidden_modes.contains(&m);
    st.set_mode_code(shown(SearchMode::DrugCode));
    st.set_mode_name(shown(SearchMode::Name));
    st.set_mode_salt(shown(SearchMode::Salt));
    st.set_mode_barcode(shown(SearchMode::BarcodeSku));
    fill_code_field(ui, &code_choice(s.search_code_field.as_deref()));
    set_errors(ui, &FormErrors::default());
    st.set_dirty(false);
    st.set_saving(false);
}

fn fill_printers(ui: &AppWindow) {
    let st = ui.global::<SettingsState>();
    let p = with(|s| s.prefs.clone());
    st.set_printer(p.printer.as_str().into());
    st.set_paper(if p.paper.is_empty() { "80".into() } else { p.paper.as_str().into() });
    st.set_print_dialog(p.print_dialog);
    st.set_label_printer(p.label_printer.as_str().into());
    st.set_label_lang(crate::screens::labels::output_ui(&p.label_lang).into());
    st.set_z_paper(ui_text(&Z_PAPERS, &p.z_paper).into());
    st.set_z_orientation(if p.z_landscape { "Landscape" } else { "Portrait" }.into());
    st.set_z_font(ui_text(&Z_FONTS, &p.z_font).into());
    st.set_z_title(p.z_title.as_str().into());
    st.set_z_copies(if p.z_copies >= 2 { "2" } else { "1" }.into());
    st.set_z_header(p.z_header);
    st.set_z_details(p.z_details);
    st.set_z_modes(p.z_modes);
    st.set_z_summary(p.z_summary);
    st.set_z_cash(p.z_cash);
    st.set_z_signatures(p.z_signatures);
    st.set_z_footer(p.z_footer);
    st.set_dirty(false);
}

/// The Z report paper choices: (text of the choice, stored value).
const Z_PAPERS: [(&str, &str); 5] = [("Same as bills", ""), ("A4", "A4"), ("A5", "A5"), ("80 mm", "80"), ("58 mm", "58")];
/// The Z report text sizes: (text of the choice, stored value).
const Z_FONTS: [(&str, &str); 3] = [("Small", "small"), ("Normal", ""), ("Large", "large")];

/// The text of the choice for a stored value. An unknown value gives the first choice with an empty value.
fn ui_text(choices: &[(&'static str, &'static str)], value: &str) -> &'static str {
    choices.iter().find(|(_, v)| *v == value).or_else(|| choices.iter().find(|(_, v)| v.is_empty())).map(|(t, _)| *t).unwrap_or("")
}

/// The stored value for the text of a choice. An unknown text gives an empty value.
fn pref_value(choices: &[(&'static str, &'static str)], text: &str) -> &'static str {
    choices.iter().find(|(t, _)| *t == text).map(|(_, v)| *v).unwrap_or("")
}

/// Reads the Z report settings of the Printers form into the preferences.
fn read_z_form(st: &SettingsState, p: &mut crate::prefs::Prefs) {
    p.z_paper = pref_value(&Z_PAPERS, &st.get_z_paper()).into();
    p.z_landscape = st.get_z_orientation() == "Landscape";
    p.z_font = pref_value(&Z_FONTS, &st.get_z_font()).into();
    p.z_title = st.get_z_title().trim().to_string();
    p.z_copies = if st.get_z_copies() == "2" { 2 } else { 1 };
    p.z_header = st.get_z_header();
    p.z_details = st.get_z_details();
    p.z_modes = st.get_z_modes();
    p.z_summary = st.get_z_summary();
    p.z_cash = st.get_z_cash();
    p.z_signatures = st.get_z_signatures();
    p.z_footer = st.get_z_footer();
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
        "shop" | "billing" => {
            st.set_is_owner(with(|s| s.session.as_ref().map(|x| x.user.role == RoleKind::Owner).unwrap_or(false)));
            bg(
                |b| (b.settings(), b.books_lock(), b.custom_fields(false).unwrap_or_default()),
                |ui, (r, lock, fields)| {
                    CODE_FIELDS.with(|f| *f.borrow_mut() = fields);
                    match r {
                        Ok(s) => {
                            with(|st| st.settings = s.clone());
                            fill_forms(ui, &s);
                        }
                        Err(e) => toast_err(ui, &e),
                    }
                    // A back end without the books lock gives an error. The row then shows "No lock".
                    show_books_lock(ui, lock.ok().flatten());
                },
            );
        }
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
            st.set_roles_spec(table_spec(ui, &[Col::text("Function", 220.0, 1.0), Col::text("Owner", 78.0, 0.0), Col::text("Manager", 78.0, 0.0), Col::text("Cashier", 78.0, 0.0), Col::text("Accountant", 92.0, 0.0)]));
            st.set_roles(model(role_matrix().into_iter().map(|(label, cells)| row("", &[label.to_string(), cells[0].into(), cells[1].into(), cells[2].into(), cells[3].into()], 0)).collect()));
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
        "receipt" => crate::receipt_format::show(ui),
        "backup" => fill_backup(ui),
        "sync" => load_sync(ui),
        "ai_apps" => crate::ai_apps::show(ui),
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
        "custom_fields" => super::custom_fields::show(ui),
        "activity" => load_log(ui, 0),
        "about" => crate::updater::show(ui),
        _ => {}
    }
}

fn show_registers(ui: &AppWindow, store_id: &str) {
    let st = ui.global::<SettingsState>();
    let rows = with(|s| {
        let store = s.stores.iter().find(|x| x.id == store_id).map(|x| x.name.clone()).unwrap_or_default();
        s.registers.iter().filter(|r| r.store_id == store_id).map(|r| row(&r.id, &[r.name.clone(), store.clone(), yes_no(r.is_active).to_string()], if r.is_active { 0 } else { 1 })).collect::<Vec<_>>()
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
                            crate::forms::kind_name(c.kind).to_string(),
                            crate::forms::schedule_text(&c.schedule),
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
        let print_dialog = st.get_print_dialog();
        shell::update_prefs(ui, |p| {
            p.printer = printer;
            p.paper = paper;
            p.print_dialog = print_dialog;
            p.label_printer = label_printer;
            p.label_lang = crate::screens::labels::output_pref(&label_lang).into();
            read_z_form(&st, p);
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
    settings.start_in_pack_unit = st.get_pack_unit_first();
    settings.search_hidden_modes = [
        (SearchMode::DrugCode, st.get_mode_code()),
        (SearchMode::Name, st.get_mode_name()),
        (SearchMode::Salt, st.get_mode_salt()),
        (SearchMode::BarcodeSku, st.get_mode_barcode()),
    ]
    .into_iter()
    .filter(|(_, on)| !on)
    .map(|(m, _)| m)
    .collect();
    settings.search_code_field = code_setting(&st.get_code_field());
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

fn show_books_lock(ui: &AppWindow, lock: Option<String>) {
    let st = ui.global::<SettingsState>();
    st.set_books_lock_text(match &lock {
        Some(d) => format!("Now: locked up to {}", dates::fmt_date(d)).into(),
        None => "Now: no lock".into(),
    });
    st.set_books_lock(lock.unwrap_or_default().into());
}

/// Text of each permission for the role table, in the order of the table.
pub const PERM_LABELS: &[(&str, &str)] = &[
    (perm::SALE_CREATE, "Make bills"),
    (perm::SALE_RETURN, "Return items"),
    (perm::SALE_VOID, "Void a bill"),
    (perm::SALE_EDIT_ANY, "Edit a bill of a different user or a closed shift"),
    (perm::SALE_DISCOUNT_OVER_LIMIT, "Give a discount above the cashier limit"),
    (perm::SHIFT_USE, "Open and close a shift"),
    (perm::SHIFT_APPROVE, "Approve a shift with a cash difference"),
    (perm::PARTY_EDIT, "Add customers and collect khata"),
    (perm::CATALOG_VIEW, "See products and prices"),
    (perm::CATALOG_EDIT, "Change products, prices and offers"),
    (perm::CATALOG_BULK_EDIT, "Bulk edit products and revert a bulk edit"),
    (perm::COST_VIEW, "See cost price and profit"),
    (perm::STOCK_VIEW, "See stock"),
    (perm::STOCK_ADJUST, "Adjust stock and do a stock take"),
    (perm::LOCATION_MANAGE, "Design store locations"),
    (perm::PURCHASE_VIEW, "See purchases and suppliers"),
    (perm::PURCHASE_EDIT, "Enter purchases and pay suppliers"),
    (perm::REPORTS_VIEW, "See reports"),
    (perm::REPORTS_ALL_STORES, "See reports of all stores"),
    (perm::ADMIN_MANAGE, "Change settings, users and stores"),
    (perm::INTEGRATIONS_MANAGE, "Set up sync"),
];

/// The role table: one row for each permission, with "Yes" or "–" for owner, manager, cashier, accountant.
/// A permission without a label shows with its code, so that a new permission is not hidden.
pub fn role_matrix() -> Vec<(String, [&'static str; 4])> {
    let roles = [RoleKind::Owner, RoleKind::Manager, RoleKind::Cashier, RoleKind::Accountant];
    let cells = |p: &str| roles.map(|r| if perm::has_permission(r, p) { "Yes" } else { "–" });
    let mut out: Vec<(String, [&'static str; 4])> = PERM_LABELS.iter().map(|(p, label)| (label.to_string(), cells(p))).collect();
    for p in perm::permissions(RoleKind::Owner) {
        if !PERM_LABELS.iter().any(|(known, _)| known == p) {
            out.push((p.to_string(), cells(p)));
        }
    }
    out
}

// ---------- Editor drawer: store, register, user, sync connection ----------

/// Index of each field in the error list of the editor.
pub const E_NAME: usize = 0;
pub const E_USERNAME: usize = 1;
pub const E_STATE: usize = 2;
pub const E_GSTIN: usize = 3;
pub const E_PASSWORD: usize = 4;
pub const E_PIN: usize = 5;
pub const E_STORES: usize = 6;
pub const E_URL: usize = 7;
pub const E_SCHEDULE: usize = 8;
pub const E_CONSENT: usize = 9;

pub type FieldErrors = Vec<(usize, String)>;

pub fn db_kind(name: &str) -> SyncDbKind {
    match name {
        "MySQL" => SyncDbKind::MySql,
        "MongoDB" => SyncDbKind::MongoDb,
        "SQL Server" => SyncDbKind::SqlServer,
        _ => SyncDbKind::Postgres,
    }
}

/// URL schemes of each database kind.
fn schemes(kind: SyncDbKind) -> &'static [&'static str] {
    match kind {
        SyncDbKind::Postgres => &["postgres", "postgresql"],
        SyncDbKind::MySql => &["mysql"],
        SyncDbKind::MongoDb => &["mongodb", "mongodb+srv"],
        SyncDbKind::SqlServer => &["sqlserver", "mssql"],
    }
}

/// The text of the sync form.
#[derive(Debug, Clone, Default)]
pub struct SyncText {
    pub name: String,
    pub db: String,
    pub url: String,
    pub mode: String,
    pub every: String,
    pub time: String,
    pub day: i32,
    pub consent: bool,
    pub enabled: bool,
}

/// Checks the sync form and writes the values to the connection. Each bad field gets its own error.
pub fn check_sync(t: &SyncText, base: SyncConnection) -> Result<SyncConnection, FieldErrors> {
    let mut e = FieldErrors::new();
    let kind = db_kind(&t.db);
    if t.name.trim().is_empty() {
        e.push((E_NAME, "Enter a name for the connection.".into()));
    }
    let url = t.url.trim();
    match url.split_once("://") {
        _ if url.is_empty() => e.push((E_URL, "Enter the connection URL.".into())),
        Some((scheme, rest)) if schemes(kind).contains(&scheme.to_ascii_lowercase().as_str()) && !rest.is_empty() => {}
        _ => e.push((E_URL, format!("A {} URL starts with {}://", crate::forms::kind_name(kind), schemes(kind)[0]))),
    }
    let schedule = match crate::forms::parse_schedule(&t.mode, &t.every, t.time.trim(), &t.day.to_string()) {
        Ok(s) => s,
        Err(text) => {
            e.push((E_SCHEDULE, text));
            SyncSchedule::Manual
        }
    };
    if !t.consent {
        e.push((E_CONSENT, "Tick the consent box. Without consent, Rasidu does not send data.".into()));
    }
    if !e.is_empty() {
        return Err(e);
    }
    Ok(SyncConnection { name: t.name.trim().to_string(), kind, url: url.to_string(), schedule, has_consent: true, is_enabled: t.enabled, ..base })
}

/// The text of the user form.
#[derive(Debug, Clone, Default)]
pub struct UserText {
    pub name: String,
    pub username: String,
    pub role: String,
    pub password: String,
    pub pin: String,
    pub store_ids: Vec<Id>,
    pub active: bool,
}

/// Checks the user form. `existing` = the user to change; `None` = a new user, who needs a username and a password.
pub fn check_user(t: &UserText, existing: Option<&User>) -> Result<UserInput, FieldErrors> {
    let mut e = FieldErrors::new();
    if t.name.trim().is_empty() {
        e.push((E_NAME, "Enter the name of the person.".into()));
    }
    let username = t.username.trim().to_lowercase();
    if existing.is_none() && (username.len() < 3 || !username.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_')) {
        e.push((E_USERNAME, "Enter a username of 3 or more letters and digits, with no spaces. Example: ravi".into()));
    }
    if t.password.is_empty() {
        if existing.is_none() {
            e.push((E_PASSWORD, "Enter a password of 4 characters or more.".into()));
        }
    } else if t.password.chars().count() < 4 {
        e.push((E_PASSWORD, "The password must have 4 characters or more.".into()));
    }
    if !t.pin.is_empty() && (!(4..=6).contains(&t.pin.len()) || !t.pin.chars().all(|c| c.is_ascii_digit())) {
        e.push((E_PIN, "The PIN has 4 to 6 digits.".into()));
    }
    if t.store_ids.is_empty() {
        e.push((E_STORES, "Select one store or more.".into()));
    }
    if !e.is_empty() {
        return Err(e);
    }
    Ok(UserInput {
        id: existing.map(|u| u.id.clone()),
        name: t.name.trim().to_string(),
        username: existing.map(|u| u.username.clone()).unwrap_or(username),
        role: perm::parse_role(&t.role),
        store_ids: t.store_ids.clone(),
        password: (!t.password.is_empty()).then(|| t.password.clone()),
        pin: (!t.pin.is_empty()).then(|| t.pin.clone()),
        is_active: t.active,
    })
}

/// Checks the store form and writes the values to the store.
pub fn check_store(mut s: Store) -> Result<Store, FieldErrors> {
    let mut e = FieldErrors::new();
    s.name = s.name.trim().to_string();
    s.state_code = s.state_code.trim().to_string();
    s.gstin = s.gstin.trim().to_uppercase();
    if s.name.is_empty() {
        e.push((E_NAME, "Enter the store name.".into()));
    }
    if s.state_code.len() != 2 || !s.state_code.chars().all(|c| c.is_ascii_digit()) {
        e.push((E_STATE, "Enter the 2-digit GST state code. Example: 36".into()));
    }
    if !s.gstin.is_empty() && (s.gstin.len() != 15 || !s.gstin.chars().all(|c| c.is_ascii_alphanumeric())) {
        e.push((E_GSTIN, "A GSTIN has 15 letters and digits.".into()));
    } else if !s.gstin.is_empty() && s.state_code.len() == 2 && !s.gstin.starts_with(&s.state_code) {
        e.push((E_GSTIN, format!("The GSTIN of a store in state {} starts with {}.", s.state_code, s.state_code)));
    }
    if e.is_empty() { Ok(s) } else { Err(e) }
}

thread_local! {
    /// The record that the editor changes: (kind, record id, store id for a register).
    static EDITOR: std::cell::RefCell<(String, String, String)> = const { std::cell::RefCell::new((String::new(), String::new(), String::new())) };
}

fn set_field_errors(ui: &AppWindow, errors: &[(usize, String)]) {
    let mut list = vec![slint::SharedString::new(); 10];
    for (i, text) in errors {
        if let Some(slot) = list.get_mut(*i) {
            *slot = text.as_str().into();
        }
    }
    ui.global::<SettingsState>().set_x_errors(model(list));
}

fn open_editor(ui: &AppWindow, action: &str, arg: &str) {
    let st = ui.global::<SettingsState>();
    let needs_sync = action.starts_with("sync");
    if (needs_sync && !can(perm::INTEGRATIONS_MANAGE)) || (!needs_sync && !is_admin()) {
        return toast(ui, "You do not have the permission to change this.", 2);
    }
    st.set_x_name("".into());
    st.set_x_username("".into());
    st.set_x_address("".into());
    st.set_x_state("".into());
    st.set_x_gstin("".into());
    st.set_x_licence("".into());
    st.set_x_phone("".into());
    st.set_x_prefix("".into());
    st.set_x_password("".into());
    st.set_x_pin("".into());
    st.set_x_url("".into());
    st.set_x_every("15".into());
    st.set_x_time("21:00".into());
    st.set_x_day(1);
    st.set_x_mode("Manual".into());
    st.set_x_db("PostgreSQL".into());
    st.set_x_role("Cashier".into());
    st.set_x_active(true);
    st.set_x_consent(false);
    st.set_x_error("".into());
    st.set_x_busy(false);
    st.set_x_test_tone(0);
    st.set_x_stores(model(vec![]));
    set_field_errors(ui, &[]);
    let is_new = action.ends_with("-new");
    st.set_x_new(is_new);
    let (kind, mut record, mut store_id) = (action.split('-').next().unwrap_or("").to_string(), arg.to_string(), String::new());
    match kind.as_str() {
        "store" => {
            if is_new {
                st.set_x_title("Add a store".into());
                st.set_x_sub("A store has its own stock, bill numbers and registers.".into());
                st.set_x_state(with(|s| s.store.as_ref().map(|x| x.state_code.clone()).unwrap_or_default()).into());
                record.clear();
            } else {
                let Some(s) = with(|s| s.stores.iter().find(|x| x.id == arg).cloned()) else { return };
                st.set_x_title("Edit the store".into());
                st.set_x_sub(s.name.as_str().into());
                st.set_x_name(s.name.into());
                st.set_x_address(s.address.into());
                st.set_x_state(s.state_code.into());
                st.set_x_gstin(s.gstin.into());
                st.set_x_licence(s.drug_licence_nos.into());
                st.set_x_phone(s.phone.into());
                st.set_x_prefix(s.bill_prefix.into());
                st.set_x_active(s.is_active);
            }
        }
        "register" => {
            if is_new {
                // The argument is the store id.
                let Some(s) = with(|s| s.stores.iter().find(|x| x.id == arg).cloned()) else { return };
                st.set_x_title("Add a register".into());
                st.set_x_sub(format!("Store: {}", s.name).into());
                store_id = s.id;
                record.clear();
            } else {
                let Some(r) = with(|s| s.registers.iter().find(|x| x.id == arg).cloned()) else { return };
                st.set_x_title("Edit the register".into());
                st.set_x_sub(with(|s| s.stores.iter().find(|x| x.id == r.store_id).map(|x| format!("Store: {}", x.name))).unwrap_or_default().into());
                st.set_x_name(r.name.into());
                st.set_x_active(r.is_active);
                store_id = r.store_id;
            }
        }
        "user" => {
            let user = with(|s| s.users.iter().find(|x| x.id == arg).cloned()).filter(|_| !is_new);
            if !is_new && user.is_none() {
                return;
            }
            let stores = with(|s| s.stores.clone());
            let one = stores.len() == 1;
            st.set_x_stores(model(
                stores
                    .iter()
                    .map(|s| SettingsCheck { id: s.id.as_str().into(), label: s.name.as_str().into(), checked: one || user.as_ref().map(|u| u.store_ids.contains(&s.id)).unwrap_or(false) })
                    .collect(),
            ));
            match user {
                Some(u) => {
                    st.set_x_title("Edit the user".into());
                    st.set_x_sub(format!("{} · {}", u.username, if u.has_pin { "has a PIN" } else { "no PIN" }).into());
                    st.set_x_name(u.name.into());
                    st.set_x_username(u.username.into());
                    st.set_x_role(perm::role_name(u.role).into());
                    st.set_x_active(u.is_active);
                }
                None => {
                    st.set_x_title("Add a user".into());
                    st.set_x_sub("The user signs in with the username and the password, or with the PIN.".into());
                    record.clear();
                }
            }
        }
        "sync" => {
            if is_new {
                st.set_x_title("Add a sync connection".into());
                st.set_x_sub("Your own database gets a copy of the shop data.".into());
                record.clear();
            } else {
                let Some(c) = with(|s| s.connections.iter().find(|x| x.id == arg).cloned()) else { return };
                st.set_x_title("Edit the sync connection".into());
                st.set_x_sub(c.last_sync_at.as_deref().map(|t| format!("Last sync: {}", dates::fmt_short(t))).unwrap_or_else(|| "No sync yet".into()).into());
                st.set_x_name(c.name.into());
                st.set_x_db(crate::forms::kind_name(c.kind).into());
                st.set_x_url(c.url.into());
                st.set_x_consent(c.has_consent);
                st.set_x_active(c.is_enabled);
                match c.schedule {
                    SyncSchedule::Manual => {}
                    SyncSchedule::EveryMinutes(n) => {
                        st.set_x_mode("Minutes".into());
                        st.set_x_every(n.to_string().into());
                    }
                    SyncSchedule::EveryHours(n) => {
                        st.set_x_mode("Hours".into());
                        st.set_x_every(n.to_string().into());
                    }
                    SyncSchedule::Daily(t) => {
                        st.set_x_mode("Daily".into());
                        st.set_x_time(t.into());
                    }
                    SyncSchedule::Weekly(d, t) => {
                        st.set_x_mode("Weekly".into());
                        st.set_x_day(i32::from(d) + 1);
                        st.set_x_time(t.into());
                    }
                }
            }
        }
        _ => return,
    }
    EDITOR.with(|e| *e.borrow_mut() = (kind.clone(), record, store_id));
    st.set_x_kind(kind.into());
}

fn close_editor(ui: &AppWindow) {
    ui.global::<SettingsState>().set_x_kind("".into());
    EDITOR.with(|e| *e.borrow_mut() = Default::default());
}

/// Shows the result of an editor save: closes the drawer and loads the list, or shows the error in the drawer.
fn editor_done<T>(ui: &AppWindow, r: ApiResult<T>, ok_text: &str) {
    let st = ui.global::<SettingsState>();
    st.set_x_busy(false);
    match r {
        Ok(_) => {
            close_editor(ui);
            toast(ui, ok_text, 3);
            if with(|s| s.page == "settings") {
                load_section(ui, st.get_section().as_str());
            }
        }
        Err(e) => st.set_x_error(format!("Not saved. {}", err_text(&e)).into()),
    }
}

fn save_editor(ui: &AppWindow) {
    let st = ui.global::<SettingsState>();
    let (kind, record, store_id) = EDITOR.with(|e| e.borrow().clone());
    let fail = |errors: FieldErrors| {
        set_field_errors(ui, &errors);
        st.set_x_error("Correct the marked fields. Nothing is saved yet.".into());
    };
    set_field_errors(ui, &[]);
    st.set_x_error("".into());
    let cx = ctx();
    match kind.as_str() {
        "store" => {
            let base = with(|s| s.stores.iter().find(|x| x.id == record).cloned()).unwrap_or_default();
            let store = Store {
                name: st.get_x_name().to_string(),
                address: st.get_x_address().trim().to_string(),
                state_code: st.get_x_state().to_string(),
                gstin: st.get_x_gstin().to_string(),
                drug_licence_nos: st.get_x_licence().trim().to_string(),
                phone: st.get_x_phone().trim().to_string(),
                bill_prefix: st.get_x_prefix().trim().to_string(),
                is_active: st.get_x_active(),
                ..base
            };
            match check_store(store) {
                Ok(store) => {
                    st.set_x_busy(true);
                    bg(
                        move |b| b.save_store(&cx, store),
                        |ui, r| {
                            if let Ok(s) = &r {
                                // The top bar shows the name of the store of the session.
                                if with(|st| st.ctx.store_id == s.id) {
                                    ui.global::<crate::Shell>().set_store_name(s.name.as_str().into());
                                    with(|st| st.store = Some(s.clone()));
                                }
                            }
                            editor_done(ui, r, "The store is saved.");
                        },
                    );
                }
                Err(e) => fail(e),
            }
        }
        "register" => {
            let name = st.get_x_name().trim().to_string();
            if name.is_empty() {
                return fail(vec![(E_NAME, "Enter the register name. Example: Counter 2".into())]);
            }
            let reg = Register { id: record, store_id, name, is_active: st.get_x_active() };
            st.set_x_busy(true);
            bg(move |b| b.save_register(&cx, reg), |ui, r| editor_done(ui, r, "The register is saved."));
        }
        "user" => {
            use slint::Model;
            let existing = with(|s| s.users.iter().find(|x| x.id == record).cloned());
            let text = UserText {
                name: st.get_x_name().to_string(),
                username: st.get_x_username().to_string(),
                role: st.get_x_role().to_string(),
                password: st.get_x_password().to_string(),
                pin: st.get_x_pin().trim().to_string(),
                store_ids: st.get_x_stores().iter().filter(|c| c.checked).map(|c| c.id.to_string()).collect(),
                active: st.get_x_active(),
            };
            // The owner of the session must not lock the own account.
            let own = with(|s| s.session.as_ref().map(|x| x.user.id == record).unwrap_or(false));
            if own && (!text.active || perm::parse_role(&text.role) != RoleKind::Owner) && existing.as_ref().map(|u| u.role == RoleKind::Owner).unwrap_or(false) {
                st.set_x_error("You cannot remove the owner role or the active state from your own account. Sign in as a different owner to do that.".into());
                return;
            }
            match check_user(&text, existing.as_ref()) {
                Ok(input) => {
                    st.set_x_busy(true);
                    bg(move |b| b.save_user(&cx, input), |ui, r| editor_done(ui, r, "The user is saved."));
                }
                Err(e) => fail(e),
            }
        }
        "sync" => {
            let Some(g) = globals() else { return };
            let base = with(|s| s.connections.iter().find(|x| x.id == record).cloned()).unwrap_or_default();
            let text = SyncText {
                name: st.get_x_name().to_string(),
                db: st.get_x_db().to_string(),
                url: st.get_x_url().to_string(),
                mode: st.get_x_mode().to_string(),
                every: st.get_x_every().to_string(),
                time: st.get_x_time().to_string(),
                day: st.get_x_day(),
                consent: st.get_x_consent(),
                enabled: st.get_x_active(),
            };
            match check_sync(&text, base) {
                Ok(c) => {
                    let sync = g.sync.clone();
                    st.set_x_busy(true);
                    bg_slow(
                        move || sync.save_connection(c),
                        |ui, r| {
                            editor_done(ui, r, "The connection is saved.");
                            crate::forms::refresh_sync_badge(ui);
                        },
                    );
                }
                Err(e) => fail(e),
            }
        }
        _ => {}
    }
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

/// Shows the result of the stock-take photo import in the Import section.
fn show_photo_result(ui: &AppWindow, r: Result<PhotoImportResult, String>) {
    let st = ui.global::<SettingsState>();
    st.set_photo_busy(false);
    match r {
        Ok(r) => {
            let problems = r.missing + r.bad_file + r.unknown_sku + r.over_limit;
            st.set_photo_tone(if problems > 0 { 4 } else { 3 });
            st.set_photo_summary(r.summary().into());
            st.set_photo_problems(model(r.problems.iter().take(5).map(|p| p.as_str().into()).collect()));
            if r.added > 0 {
                crate::checkout::photos_changed();
            }
        }
        Err(e) => {
            st.set_photo_tone(2);
            st.set_photo_summary(format!("The photo import failed. {e}").into());
            st.set_photo_problems(model(vec![]));
        }
    }
}

/// Runs the stock-take photo import on its own thread: the image work takes some seconds, and the
/// worker thread of the screens stays free.
fn import_photos(ui: &AppWindow) {
    let st = ui.global::<SettingsState>();
    let dir = st.get_photo_dir().trim().trim_matches('"').to_string();
    if dir.is_empty() {
        return;
    }
    let Some(backend) = globals().map(|g| g.backend.clone()) else { return };
    st.set_photo_busy(true);
    st.set_photo_tone(1);
    st.set_photo_summary("Importing the photos. This can take a minute.".into());
    st.set_photo_problems(model(vec![]));
    let cx = ctx();
    bg_slow(move || backend.import_photos_from_stocktake(&cx, &dir).map_err(|e| err_text(&e)), show_photo_result);
}

fn action(ui: &AppWindow, id: &str, arg: &str) {
    let st = ui.global::<SettingsState>();
    match id {
        "save" => save(ui),
        "photo-pick" => {
            if let Some(dir) = crate::photos::pick_folder("Choose the stock-take data folder") {
                st.set_photo_dir(dir.display().to_string().into());
            }
        }
        "photo-import" => import_photos(ui),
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
            let (dir, prefs, store) = (data_dir(), with(|s| s.prefs.clone()), with(|s| s.settings.org_name.clone()));
            let when = dates::fmt_date_time(&chrono::Local::now().to_rfc3339());
            bg_slow(
                move || print_wiring::print_test(&dir, &prefs, &store, &test_lines("receipt"), &when),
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
        // The import dialog is shared with the old pages.
        "import-start" => crate::forms::start_import(ui),
        "store-new" | "store-edit" | "register-new" | "register-edit" | "user-new" | "user-edit" | "sync-new" | "sync-edit" => open_editor(ui, id, arg),
        "x-cancel" => close_editor(ui),
        "x-save" => save_editor(ui),
        "x-test" => {
            let (kind, url) = (db_kind(&st.get_x_db()), st.get_x_url().trim().to_string());
            if url.is_empty() {
                st.set_x_test("Enter the connection URL first.".into());
                st.set_x_test_tone(2);
                return;
            }
            let Some(g) = globals() else { return };
            let sync = g.sync.clone();
            st.set_x_test("Testing…".into());
            st.set_x_test_tone(1);
            bg_slow(
                move || sync.test_connection(kind, &url),
                |ui, r| {
                    let st = ui.global::<SettingsState>();
                    match r {
                        Ok(m) => {
                            st.set_x_test(format!("The connection works. {m}").into());
                            st.set_x_test_tone(3);
                        }
                        Err(e) => {
                            st.set_x_test(format!("The connection failed. {}", err_text(&e)).into());
                            st.set_x_test_tone(2);
                        }
                    }
                },
            );
        }
        "sync-note-clear" => st.set_sync_note_tone(0),
        "sync-now" | "sync-test" => {
            let (Some(g), Some(c)) = (globals(), with(|s| s.connections.iter().find(|c| c.id == arg).cloned())) else { return };
            if id == "sync-now" && !c.has_consent {
                st.set_sync_note(format!("\"{}\" has no consent. Edit the connection and tick the consent box.", c.name).into());
                st.set_sync_note_tone(2);
                return;
            }
            let (sync, now) = (g.sync.clone(), id == "sync-now");
            st.set_sync_note(if now { format!("Sync to \"{}\" runs…", c.name).into() } else { format!("Testing \"{}\"…", c.name).into() });
            st.set_sync_note_tone(1);
            bg_slow(
                move || {
                    if now {
                        sync.sync_now(&c.id).map(|r| (r.is_ok, if r.is_ok { format!("Sync to \"{}\" is complete. {} changes sent.", c.name, r.pushed) } else { format!("Sync to \"{}\" failed: {}", c.name, r.message) }))
                    } else {
                        sync.test_connection(c.kind, &c.url).map(|m| (true, format!("\"{}\" works. {m}", c.name)))
                    }
                },
                move |ui, r| {
                    let st = ui.global::<SettingsState>();
                    let (ok, text) = match r {
                        Ok(x) => x,
                        Err(e) => (false, err_text(&e)),
                    };
                    if on_section("sync") {
                        if now {
                            load_sync(ui);
                        }
                        st.set_sync_note(text.into());
                        st.set_sync_note_tone(if ok { 3 } else { 2 });
                    }
                    crate::forms::refresh_sync_badge(ui);
                },
            );
        }
        "sync-remove" => {
            let name = with(|s| s.connections.iter().find(|c| c.id == arg).map(|c| c.name.clone())).unwrap_or_default();
            let id_arg = arg.to_string();
            crate::shell_menu::confirm(ui, "Remove the sync connection", &format!("Rasidu stops the sync to \"{name}\". The data in that database stays."), "Remove", move |_ui| {
                let Some(g) = globals() else { return };
                let sync = g.sync.clone();
                bg_slow(
                    move || sync.remove_connection(&id_arg),
                    |ui, r| {
                        match r {
                            Ok(()) => toast(ui, "The connection is removed.", 3),
                            Err(e) => toast_err(ui, &e),
                        }
                        if on_section("sync") {
                            load_sync(ui);
                        }
                        crate::forms::refresh_sync_badge(ui);
                    },
                );
            });
        }
        "books-lock" | "books-unlock" => {
            let date = if id == "books-lock" { Some(st.get_books_lock().to_string()).filter(|d| !d.is_empty()) } else { None };
            if id == "books-lock" && date.is_none() {
                return toast(ui, "Enter the lock date first.", 2);
            }
            let run = move |_ui: &AppWindow| {
                let cx = ctx();
                let keep = date.clone();
                bg(
                    move |b| b.set_books_lock(&cx, date),
                    move |ui, r| match r {
                        Ok(()) => {
                            show_books_lock(ui, keep.clone());
                            toast(ui, if keep.is_some() { "The books are locked." } else { "The books lock is removed." }, 3);
                        }
                        Err(e) => toast(ui, &format!("The lock did not change. {}", err_text(&e)), 2),
                    },
                );
            };
            if id == "books-lock" {
                let text = format!("Bills on or before {} cannot change after this. You can remove the lock later.", dates::fmt_date(&st.get_books_lock()));
                crate::shell_menu::confirm(ui, "Lock the books", &text, "Lock", run);
            } else {
                run(ui);
            }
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
    bg(move |b| b.save_tax_rate(&cx, t), crate::forms::saved_reload);
    true
}

/// Debug steps for screenshots: `settings:user-new`, `settings:sync-new`, `settings:store-new`, `settings:roles`.
#[cfg(debug_assertions)]
pub fn dev(ui: &AppWindow, step: &str) {
    match step {
        "roles" => ui.global::<SettingsState>().set_users_tab("roles".into()),
        // `density=Compact`, `font=Larger`, `motion=on`, `theme=dark`: Appearance changes.
        // `lock=2026-11-01` sets the books lock date and saves it.
        other => match other.split_once('=') {
            Some(("lock", date)) => {
                ui.global::<SettingsState>().set_books_lock(date.into());
                action(ui, "books-lock", "");
            }
            Some((key, value)) => appearance(ui, key, value),
            None => action(ui, other, ""),
        },
    }
}

pub fn init(ui: &AppWindow) {
    shell::on_show("settings", show);
    super::custom_fields::init(ui);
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
    st.on_x_store_toggled(move |i, on| {
        use slint::Model;
        if let Some(ui) = weak.upgrade() {
            let m = ui.global::<SettingsState>().get_x_stores();
            if let Some(mut c) = m.row_data(i.max(0) as usize) {
                c.checked = on;
                m.set_row_data(i.max(0) as usize, c);
            }
        }
    });
    let weak = ui.as_weak();
    st.on_code_field_picked(move |id| {
        let Some(ui) = weak.upgrade() else { return };
        if !is_admin() {
            return;
        }
        fill_code_field(&ui, id.as_str());
        ui.global::<SettingsState>().set_dirty(true);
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
    fn z_report_choices_map_to_the_stored_values() {
        for (text, value) in Z_PAPERS {
            assert_eq!(ui_text(&Z_PAPERS, value), text);
            assert_eq!(pref_value(&Z_PAPERS, text), value);
        }
        for (text, value) in Z_FONTS {
            assert_eq!(ui_text(&Z_FONTS, value), text);
            assert_eq!(pref_value(&Z_FONTS, text), value);
        }
        // An unknown stored value shows the default choice.
        assert_eq!(ui_text(&Z_PAPERS, "A3"), "Same as bills");
        assert_eq!(ui_text(&Z_FONTS, "huge"), "Normal");
        assert_eq!(pref_value(&Z_PAPERS, "Letter"), "");
        // The Printers section is found with "z report".
        let ids: Vec<&str> = find_sections("z report", false).iter().map(|s| s.id).collect();
        assert_eq!(ids, vec!["printers"]);
    }

    #[test]
    fn code_field_choice_round_trip() {
        assert_eq!(code_choice(None), "auto");
        assert_eq!(code_choice(Some("")), "none");
        assert_eq!(code_choice(Some("custom.drug_code")), "custom.drug_code");
        for choice in ["auto", "none", "custom.batch"] {
            assert_eq!(code_choice(code_setting(choice).as_deref()), choice);
        }
        let field = |key: &str, label: &str, t: CustomFieldType, active: bool| CustomFieldDef { key: key.into(), label: label.into(), field_type: t, is_active: active, ..CustomFieldDef::default() };
        let fields = vec![
            field("custom.drug_code", "Drug code", CustomFieldType::Text, true),
            field("custom.pack", "Pack size", CustomFieldType::Number, true),
            field("custom.launch", "Launch date", CustomFieldType::Date, true),
            field("custom.old", "Old code", CustomFieldType::Text, false),
        ];
        let ids: Vec<String> = code_field_items(&fields).into_iter().map(|i| i.0).collect();
        assert_eq!(ids, vec!["auto", "none", "custom.drug_code", "custom.pack"]);
        assert_eq!(code_field_text("auto", &fields), "Automatic (Drug code)");
        assert_eq!(code_field_text("custom.pack", &fields), "Pack size");
        assert!(code_field_text("custom.old", &fields).contains("not available"));
        let billing: Vec<&str> = find_sections("code", true).iter().map(|s| s.id).collect();
        assert_eq!(billing, vec!["billing"]);
    }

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
        assert_eq!(ids("", false), vec!["printers", "appearance", "about"]);
        // The catalogue permission adds the custom fields.
        let cat = find_sections_for("", false, true).iter().map(|s| s.id).collect::<Vec<_>>();
        assert_eq!(cat, vec!["custom_fields", "printers", "appearance", "about"]);
        assert_eq!(find_sections_for("warranty", true, false).iter().map(|s| s.id).collect::<Vec<_>>(), vec!["custom_fields"]);
    }

    #[test]
    fn sync_connection_is_checked_field_by_field() {
        let good = SyncText { name: "Office".into(), db: "PostgreSQL".into(), url: "postgres://u:p@host:5432/pos".into(), mode: "Minutes".into(), every: "15".into(), time: "21:00".into(), day: 1, consent: true, enabled: true };
        let c = check_sync(&good, SyncConnection::default()).expect("valid");
        assert_eq!((c.kind, c.schedule.clone(), c.has_consent, c.is_enabled), (SyncDbKind::Postgres, SyncSchedule::EveryMinutes(15), true, true));
        let fields = |t: &SyncText| check_sync(t, SyncConnection::default()).err().map(|e| e.into_iter().map(|x| x.0).collect::<Vec<_>>()).unwrap_or_default();
        // Shorter than 5 minutes, no consent, the URL of a different database, no name.
        assert_eq!(fields(&SyncText { every: "2".into(), ..good.clone() }), vec![E_SCHEDULE]);
        assert_eq!(fields(&SyncText { consent: false, ..good.clone() }), vec![E_CONSENT]);
        assert_eq!(fields(&SyncText { db: "MySQL".into(), ..good.clone() }), vec![E_URL]);
        assert_eq!(fields(&SyncText { url: "host:5432".into(), ..good.clone() }), vec![E_URL]);
        assert_eq!(fields(&SyncText { name: " ".into(), url: "".into(), ..good.clone() }), vec![E_NAME, E_URL]);
        assert_eq!(fields(&SyncText { mode: "Daily".into(), time: "9pm".into(), ..good.clone() }), vec![E_SCHEDULE]);
        let weekly = check_sync(&SyncText { mode: "Weekly".into(), day: 7, time: "06:30".into(), ..good.clone() }, SyncConnection::default()).expect("weekly");
        assert_eq!(weekly.schedule, SyncSchedule::Weekly(6, "06:30".into()));
        let mongo = check_sync(&SyncText { db: "MongoDB".into(), url: "mongodb+srv://u:p@cluster.x.net/pos".into(), mode: "Manual".into(), ..good.clone() }, SyncConnection { id: "c1".into(), ..SyncConnection::default() }).expect("mongo");
        assert_eq!((mongo.id.as_str(), mongo.kind, mongo.schedule), ("c1", SyncDbKind::MongoDb, SyncSchedule::Manual));
    }

    #[test]
    fn user_and_store_forms_are_checked() {
        let new_user = UserText { name: "Ravi".into(), username: "Ravi".into(), role: "Manager".into(), password: "pass1".into(), pin: "4321".into(), store_ids: vec!["s1".into()], active: true };
        let input = check_user(&new_user, None).expect("valid");
        assert_eq!((input.id.clone(), input.username.as_str(), input.role), (None, "ravi", RoleKind::Manager));
        assert_eq!((input.password.as_deref(), input.pin.as_deref()), (Some("pass1"), Some("4321")));
        let fields = |t: &UserText, u: Option<&User>| check_user(t, u).err().map(|e| e.into_iter().map(|x| x.0).collect::<Vec<_>>()).unwrap_or_default();
        assert_eq!(fields(&UserText { name: "".into(), username: "a b".into(), password: "".into(), pin: "12a".into(), store_ids: vec![], ..new_user.clone() }, None), vec![E_NAME, E_USERNAME, E_PASSWORD, E_PIN, E_STORES]);
        // An edit keeps the username, and empty password and PIN fields keep the old values.
        let old = User { id: "u1".into(), username: "ravi".into(), ..User::default() };
        let edit = check_user(&UserText { username: "other".into(), password: "".into(), pin: "".into(), ..new_user.clone() }, Some(&old)).expect("edit");
        assert_eq!((edit.id.as_deref(), edit.username.as_str(), edit.password, edit.pin), (Some("u1"), "ravi", None, None));

        let store = Store { name: " Branch ".into(), state_code: "36".into(), gstin: "36abcde1234f1z5".into(), ..Store::default() };
        let ok = check_store(store.clone()).expect("store");
        assert_eq!((ok.name.as_str(), ok.gstin.as_str()), ("Branch", "36ABCDE1234F1Z5"));
        let bad = check_store(Store { name: "".into(), state_code: "TS".into(), gstin: "123".into(), ..store.clone() }).expect_err("errors");
        assert_eq!(bad.iter().map(|x| x.0).collect::<Vec<_>>(), vec![E_NAME, E_STATE, E_GSTIN]);
        assert!(check_store(Store { gstin: "29ABCDE1234F1Z5".into(), ..store }).is_err(), "the GSTIN must start with the state code");
    }

    #[test]
    fn role_table_has_each_permission() {
        let m = role_matrix();
        assert_eq!(m.len(), perm::permissions(RoleKind::Owner).len());
        assert!(m.iter().all(|(_, cells)| cells[0] == "Yes"));
        let row = |label: &str| m.iter().find(|(l, _)| l == label).map(|(_, c)| *c);
        assert_eq!(row("Void a bill"), Some(["Yes", "Yes", "–", "–"]));
        assert_eq!(row("See cost price and profit"), Some(["Yes", "Yes", "–", "Yes"]));
        assert_eq!(row("Change settings, users and stores"), Some(["Yes", "–", "–", "–"]));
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
