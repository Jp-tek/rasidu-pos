//! Receipt formats (templates): the file store, the shop logo and the
//! "Receipt format" settings page with its live preview.
//!
//! The templates are in `<data dir>/receipt_templates.json`, so each computer
//! has its own formats. The built-in "Standard" format is not in the file.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use rasidu_devices::{
    FontSize, MonoImage, PageOp, PageSize, PaperWidth, ReceiptDoc, ReceiptLine, ReceiptPayment,
    ReceiptTax, ReceiptTemplate, STANDARD_TEMPLATE,
};
use serde::{Deserialize, Serialize};
use slint::{ComponentHandle, SharedString};

use crate::app::{bg_slow, data_dir, model, toast, with};
use crate::{AppWindow, MenuItem, ReceiptFormatState, RfField, RfGroup, RfOp};

/// The template file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Templates {
    /// The name of the default template. Empty = "Standard".
    pub default: String,
    /// The user templates. "Standard" is not in this list.
    pub templates: Vec<ReceiptTemplate>,
}

impl Templates {
    /// All templates: "Standard" first, then the user templates.
    pub fn all(&self) -> Vec<ReceiptTemplate> {
        let mut v = vec![ReceiptTemplate::default()];
        v.extend(self.templates.iter().cloned());
        v
    }

    pub fn find(&self, name: &str) -> Option<ReceiptTemplate> {
        self.all().into_iter().find(|t| t.name == name)
    }

    /// The default template. A missing name gives "Standard".
    pub fn active(&self) -> ReceiptTemplate {
        self.find(&self.default).unwrap_or_default()
    }

    /// Checks a new name. Returns an error text for the user.
    pub fn check_name(&self, name: &str, except: Option<&str>) -> Result<String, String> {
        let n = name.trim();
        if n.is_empty() {
            return Err("Enter a name for the format.".into());
        }
        if n.chars().count() > 40 {
            return Err("Use 40 characters or less for the name.".into());
        }
        let taken = self
            .all()
            .iter()
            .any(|t| t.name.eq_ignore_ascii_case(n) && Some(t.name.as_str()) != except);
        if taken {
            return Err(format!(
                "A format with the name \"{n}\" exists. Use a different name."
            ));
        }
        Ok(n.to_string())
    }
}

fn file(dir: &Path) -> PathBuf {
    dir.join("receipt_templates.json")
}

/// Reads the templates. A missing or damaged file gives only "Standard".
pub fn load(dir: &Path) -> Templates {
    let mut t: Templates = std::fs::read_to_string(file(dir))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    t.templates
        .retain(|x| !x.is_standard() && !x.name.trim().is_empty());
    t.templates = t
        .templates
        .into_iter()
        .map(ReceiptTemplate::clamped)
        .collect();
    t
}

/// Writes the templates. It writes a temporary file first, so a crash does not damage the file.
pub fn save(dir: &Path, t: &Templates) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let text = serde_json::to_string_pretty(t).map_err(|e| e.to_string())?;
    let tmp = dir.join("receipt_templates.json.tmp");
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, file(dir)).map_err(|e| e.to_string())
}

/// The default template of this computer.
pub fn active(dir: &Path) -> ReceiptTemplate {
    load(dir).active()
}

/// The logo of a template as a black and white image, or `None`.
/// The result is kept in memory until the file changes.
pub fn logo(tpl: &ReceiptTemplate) -> Option<Arc<MonoImage>> {
    if !tpl.show_logo || tpl.logo_path.trim().is_empty() {
        return None;
    }
    load_logo(Path::new(tpl.logo_path.trim())).ok()
}

type LogoCache = Mutex<HashMap<PathBuf, (std::time::SystemTime, Arc<MonoImage>)>>;

/// Reads a PNG or JPG file and makes a black and white image of at most 576 pixels width.
pub fn load_logo(path: &Path) -> Result<Arc<MonoImage>, String> {
    static CACHE: OnceLock<LogoCache> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let modified = std::fs::metadata(path)
        .and_then(|m| m.modified())
        .map_err(|e| format!("The logo file cannot be read: {e}"))?;
    if let Ok(c) = cache.lock() {
        if let Some((t, img)) = c.get(path) {
            if *t == modified {
                return Ok(img.clone());
            }
        }
    }
    let img =
        image::open(path).map_err(|e| format!("The logo file is not a PNG or JPG image: {e}"))?;
    let img = if img.width() > 576 {
        img.resize(576, 4000, image::imageops::FilterType::Triangle)
    } else {
        img
    };
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    // Put the image on white paper: a transparent pixel is white.
    let gray: Vec<u8> = rgba
        .pixels()
        .map(|p| {
            let [r, g, b, a] = p.0;
            let lum = (u32::from(r) * 299 + u32::from(g) * 587 + u32::from(b) * 114) / 1000;
            let a = u32::from(a);
            ((lum * a + 255 * (255 - a)) / 255) as u8
        })
        .collect();
    let mono = Arc::new(MonoImage::from_gray(w, h, &gray));
    if !mono.is_valid() {
        return Err("The logo image is empty.".into());
    }
    if let Ok(mut c) = cache.lock() {
        c.insert(path.to_path_buf(), (modified, mono.clone()));
    }
    Ok(mono)
}

// ---------------------------------------------------------------------------
// The settings page.

/// One editable option. `kind`: 0 = switch, 1 = choice, 2 = text, 3 = text size (choice + bold).
struct Def {
    key: &'static str,
    label: &'static str,
    help: &'static str,
    kind: i32,
    options: &'static [&'static str],
}

const fn sw(key: &'static str, label: &'static str, help: &'static str) -> Def {
    Def {
        key,
        label,
        help,
        kind: 0,
        options: &[],
    }
}
const fn ch(
    key: &'static str,
    label: &'static str,
    help: &'static str,
    options: &'static [&'static str],
) -> Def {
    Def {
        key,
        label,
        help,
        kind: 1,
        options,
    }
}
const fn tx(key: &'static str, label: &'static str, help: &'static str) -> Def {
    Def {
        key,
        label,
        help,
        kind: 2,
        options: &[],
    }
}
const fn fo(key: &'static str, label: &'static str) -> Def {
    Def {
        key,
        label,
        help: "",
        kind: 3,
        options: &["Small", "Normal", "Large", "Extra large"],
    }
}

const GROUPS: &[(&str, &[Def])] = &[
    (
        "Shop header",
        &[
            sw("show_store_name", "Shop name", ""),
            sw("show_logo", "Logo", "Prints the logo file at the top."),
            tx("logo_path", "Logo file", "The full path of a PNG or JPG file. Example: C:\\Shop\\logo.png. A black and white logo prints best."),
            ch("logo_width_pct", "Logo width (%)", "Percent of the paper width.", &["25", "40", "50", "75", "100"]),
            sw("show_address", "Address", ""),
            sw("show_phone", "Phone", ""),
            sw("show_gstin", "GSTIN", ""),
            sw("show_dl", "Drug licence numbers", ""),
            sw("show_header_text", "Header text", ""),
            tx("header_text", "Header text of this format", "Empty = the header text of Settings > Shop."),
            ch("header_align", "Header alignment", "", &["Left", "Center"]),
        ],
    ),
    (
        "Bill details",
        &[
            sw("show_title", "Bill title", "For example TAX INVOICE."),
            sw("show_cashier", "Cashier", ""),
            sw("show_customer", "Customer name", ""),
            sw("show_customer_phone", "Customer phone", ""),
            sw("show_customer_gstin", "Customer GSTIN", ""),
            sw("show_place_of_supply", "Place of supply", ""),
            sw("show_patient", "Patient and doctor", ""),
        ],
    ),
    (
        "Item table",
        &[
            sw("col_qty", "Quantity", "The item name and the amount always show."),
            sw("col_rate", "Rate", ""),
            sw("col_mrp", "MRP", ""),
            sw("col_discount", "Discount", ""),
            sw("col_tax", "GST %", ""),
            sw("col_hsn", "HSN", ""),
            sw("col_batch", "Batch and expiry", ""),
        ],
    ),
    (
        "Totals and extras",
        &[
            sw("show_item_count", "Item count", ""),
            sw("show_tax_summary", "GST summary", ""),
            sw("show_savings", "\"You saved\" line", ""),
            sw("show_payments", "Payments", ""),
            sw("show_change", "Change", ""),
            sw("show_upi_qr", "UPI QR code", "Needs the UPI ID in Settings > Shop."),
            sw("show_bill_barcode", "Barcode of the bill number", ""),
            sw("show_signatory", "Signatory", "A4 and A5 only."),
            sw("show_footer", "Footer text", ""),
            tx("footer_text", "Footer text of this format", "Empty = the footer text of Settings > Shop."),
        ],
    ),
    (
        "Text size",
        &[
            fo("font_store_name", "Shop name"),
            fo("font_header", "Shop header"),
            fo("font_details", "Bill details"),
            fo("font_items", "Items"),
            fo("font_totals", "Totals"),
            fo("font_grand_total", "Grand total"),
            fo("font_footer", "Footer"),
        ],
    ),
    (
        "Paper and print",
        &[
            ch("line_spacing", "Line spacing", "", &["Compact", "Normal", "Relaxed"]),
            ch("margin_mm", "Margin (mm)", "A4 and A5.", &["5", "8", "10", "12", "15", "20"]),
            ch("thermal_left_margin", "Left margin (characters)", "58 mm and 80 mm.", &["0", "1", "2", "3", "4"]),
            ch("chars_58", "Characters on a 58 mm line", "Auto = 32. Change it when the printer has a different font.", &["Auto", "32", "35", "42"]),
            ch("chars_80", "Characters on an 80 mm line", "Auto = 48.", &["Auto", "42", "48", "56", "64"]),
            ch("copies", "Copies", "", &["1", "2", "3"]),
            ch("feed_lines", "Lines before the cut", "58 mm and 80 mm.", &["0", "2", "4", "6", "8"]),
            sw("cut", "Cut the paper", "58 mm and 80 mm."),
        ],
    ),
];

fn as_json(tpl: &ReceiptTemplate) -> serde_json::Map<String, serde_json::Value> {
    match serde_json::to_value(tpl) {
        Ok(serde_json::Value::Object(m)) => m,
        _ => serde_json::Map::new(),
    }
}

/// The text of a value for the settings controls.
fn value_text(v: Option<&serde_json::Value>) -> String {
    match v {
        Some(serde_json::Value::String(s)) => s.clone(),
        Some(serde_json::Value::Number(n)) => {
            if n.as_u64() == Some(0) {
                "Auto".into()
            } else {
                n.to_string()
            }
        }
        Some(serde_json::Value::Bool(b)) => if *b { "on" } else { "off" }.into(),
        _ => String::new(),
    }
}

/// Changes one option. `key` is a field name, or "font_x.size" / "font_x.bold".
/// Unknown keys and values that are not allowed do not change the template.
pub fn apply(tpl: &ReceiptTemplate, key: &str, value: &str) -> ReceiptTemplate {
    let mut m = as_json(tpl);
    let (field, sub) = key
        .split_once('.')
        .map_or((key, None), |(a, b)| (a, Some(b)));
    let Some(def) = GROUPS
        .iter()
        .flat_map(|g| g.1.iter())
        .find(|d| d.key == field)
    else {
        return tpl.clone();
    };
    let new_value = match (def.kind, sub) {
        (0, None) => serde_json::Value::Bool(value == "on" || value == "true"),
        (2, None) => serde_json::Value::String(value.to_string()),
        (1, None) => {
            if !def.options.contains(&value) {
                return tpl.clone();
            }
            match m.get(field) {
                Some(serde_json::Value::Number(_)) => {
                    let n: u64 = if value == "Auto" {
                        0
                    } else {
                        value.parse().unwrap_or(0)
                    };
                    serde_json::Value::from(n)
                }
                _ => serde_json::Value::String(value.to_string()),
            }
        }
        (3, Some("size")) => {
            let Some(size) = FontSize::from_name(value) else {
                return tpl.clone();
            };
            let mut f = m.get(field).cloned().unwrap_or_default();
            f["size"] = serde_json::to_value(size).unwrap_or_default();
            f
        }
        (3, Some("bold")) => {
            let mut f = m.get(field).cloned().unwrap_or_default();
            f["bold"] = serde_json::Value::Bool(value == "on" || value == "true");
            f
        }
        _ => return tpl.clone(),
    };
    m.insert(field.to_string(), new_value);
    serde_json::from_value::<ReceiptTemplate>(serde_json::Value::Object(m))
        .map(ReceiptTemplate::clamped)
        .unwrap_or_else(|_| tpl.clone())
}

fn groups(tpl: &ReceiptTemplate) -> Vec<RfGroup> {
    let m = as_json(tpl);
    GROUPS
        .iter()
        .map(|(title, defs)| RfGroup {
            title: (*title).into(),
            fields: model(
                defs.iter()
                    .map(|d| {
                        let (checked, value) = if d.kind == 3 {
                            let f = m.get(d.key);
                            let size = f
                                .and_then(|f| f.get("size"))
                                .and_then(|s| serde_json::from_value::<FontSize>(s.clone()).ok())
                                .unwrap_or_default();
                            (
                                f.and_then(|f| f.get("bold"))
                                    .and_then(|b| b.as_bool())
                                    .unwrap_or(false),
                                size.name().to_string(),
                            )
                        } else {
                            let v = value_text(m.get(d.key));
                            (v == "on", v)
                        };
                        RfField {
                            key: d.key.into(),
                            label: d.label.into(),
                            help: d.help.into(),
                            kind: d.kind,
                            checked,
                            value: value.into(),
                            options: model(
                                d.options.iter().map(|o| SharedString::from(*o)).collect(),
                            ),
                        }
                    })
                    .collect(),
            ),
        })
        .collect()
}

/// A sample bill for the preview, with the shop details of this computer.
pub fn sample_doc() -> ReceiptDoc {
    let (settings, store) = with(|s| (s.settings.clone(), s.store.clone()));
    let line =
        |name: &str, hsn: &str, qty: i64, mrp: i64, rate: i64, disc: i64, bps: u32| ReceiptLine {
            name: name.into(),
            hsn: hsn.into(),
            batch: "B2611".into(),
            expiry: "06/28".into(),
            qty_milli: qty * 1000,
            unit: "pc".into(),
            mrp: mrp * 1_000_000,
            unit_price: rate * 1_000_000,
            discount: disc * 1_000_000,
            tax_rate_bps: bps,
            line_total: (rate * qty - disc) * 1_000_000,
        };
    let lines = vec![
        line(
            "Paracetamol 650 mg tablet (strip of 15)",
            "30049099",
            2,
            35,
            33,
            0,
            1200,
        ),
        line("Hand sanitiser 500 ml", "38089400", 1, 250, 225, 25, 1800),
        line("Cotton roll 100 g", "30059010", 3, 40, 40, 0, 500),
    ];
    let mut doc = ReceiptDoc {
        store_name: store
            .as_ref()
            .map(|s| s.name.clone())
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| {
                if settings.org_name.trim().is_empty() {
                    "My Shop".into()
                } else {
                    settings.org_name.clone()
                }
            }),
        store_address: store
            .as_ref()
            .map(|s| s.address.clone())
            .filter(|a| !a.trim().is_empty())
            .unwrap_or_else(|| "12, Main Road, Chennai 600001".into()),
        store_phone: store
            .as_ref()
            .map(|s| s.phone.clone())
            .filter(|a| !a.trim().is_empty())
            .unwrap_or_else(|| "98765 43210".into()),
        store_gstin: store
            .as_ref()
            .map(|s| s.gstin.clone())
            .filter(|a| !a.trim().is_empty())
            .unwrap_or_else(|| "33ABCDE1234F1Z5".into()),
        drug_licence_nos: vec!["TN-01-20B-1234".into()],
        header_text: settings.receipt_header.clone(),
        footer_text: if settings.receipt_footer.trim().is_empty() {
            "Thank you. Visit again.".into()
        } else {
            settings.receipt_footer.clone()
        },
        title: "TAX INVOICE".into(),
        bill_no: "MAIN/2627/000123".into(),
        date_time: "28-11-2026 10:15".into(),
        cashier: "Asha".into(),
        customer_name: "Ravi Kumar".into(),
        customer_phone: "90000 00001".into(),
        place_of_supply: "Tamil Nadu (33)".into(),
        lines,
        subtotal: 461_000_000,
        discount_total: 25_000_000,
        taxable_total: 393_220_000,
        taxes: vec![
            ReceiptTax {
                rate_bps: 500,
                taxable: 114_290_000,
                cgst: 2_855_000,
                sgst: 2_855_000,
                igst: 0,
                cess: 0,
            },
            ReceiptTax {
                rate_bps: 1200,
                taxable: 58_930_000,
                cgst: 3_535_000,
                sgst: 3_535_000,
                igst: 0,
                cess: 0,
            },
            ReceiptTax {
                rate_bps: 1800,
                taxable: 220_000_000,
                cgst: 19_800_000,
                sgst: 19_800_000,
                igst: 0,
                cess: 0,
            },
        ],
        round_off: 0,
        grand_total: 436_000_000,
        payments: vec![ReceiptPayment {
            mode: "Cash".into(),
            amount: 500_000_000,
        }],
        change_due: 64_000_000,
        savings: 27_000_000,
        ..ReceiptDoc::default()
    };
    if !settings.upi_vpa.trim().is_empty() {
        doc.upi_uri = rasidu_core::upi::upi_uri(
            settings.upi_vpa.trim(),
            &settings.org_name,
            doc.grand_total,
            &doc.bill_no,
        );
    } else {
        doc.upi_uri = "upi://pay?pa=shop@upi&pn=Shop&am=436.00&cu=INR".into();
    }
    doc
}

/// The state of the page: the selected template.
fn selected() -> String {
    SELECTED.with(|s| s.borrow().clone())
}
fn set_selected(name: &str) {
    SELECTED.with(|s| *s.borrow_mut() = name.to_string());
}
thread_local! {
    static SELECTED: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

/// The preview width of a sheet in pixels.
const SHEET_PX: f32 = 380.0;

fn mono_to_image(img: &MonoImage) -> slint::Image {
    let mut buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(img.width, img.height);
    let px = buf.make_mut_slice();
    for y in 0..img.height {
        for x in 0..img.width {
            let v = if img.get(x, y) { 0 } else { 255 };
            px[(y * img.width + x) as usize] = slint::Rgba8Pixel {
                r: v,
                g: v,
                b: v,
                a: if v == 0 { 255 } else { 0 },
            };
        }
    }
    slint::Image::from_rgba8(buf)
}

fn fill_preview(ui: &AppWindow, tpl: &ReceiptTemplate) {
    let st = ui.global::<ReceiptFormatState>();
    let paper = st.get_preview_paper().to_string();
    let doc = sample_doc();
    let logo = logo(tpl);
    st.set_logo_error("".into());
    if tpl.show_logo && !tpl.logo_path.trim().is_empty() {
        if let Err(e) = load_logo(Path::new(tpl.logo_path.trim())) {
            st.set_logo_error(e.into());
        }
    }
    match paper.as_str() {
        "A4" | "A5" => {
            let size = if paper == "A4" {
                PageSize::A4
            } else {
                PageSize::A5
            };
            let pages = rasidu_devices::layout_invoice_with(&doc, size, tpl, logo.as_deref());
            let (w_mm, h_mm) = rasidu_devices::page_mm(size);
            let s = SHEET_PX / w_mm;
            let gap = 12.0;
            let page_h = h_mm * s;
            let mut ops: Vec<RfOp> = Vec::new();
            for (i, p) in pages.iter().enumerate() {
                let dy = i as f32 * (page_h + gap);
                ops.push(RfOp {
                    kind: 2,
                    x: 0.0,
                    y: dy,
                    w: SHEET_PX,
                    h: page_h,
                    shade: slint::Color::from_rgb_u8(255, 255, 255),
                    ..RfOp::default()
                });
                for op in &p.ops {
                    ops.push(match op {
                        PageOp::Text {
                            x,
                            y,
                            w,
                            size_pt,
                            bold,
                            mono,
                            align,
                            text,
                        } => RfOp {
                            kind: 0,
                            x: x * s,
                            y: y * s + dy,
                            w: w * s,
                            h: size_pt * 25.4 / 72.0 * 1.3 * s,
                            text: text.as_str().into(),
                            size: size_pt * 25.4 / 72.0 * s,
                            bold: *bold,
                            mono: *mono,
                            align: match align {
                                rasidu_devices::Align::Left => 0,
                                rasidu_devices::Align::Center => 1,
                                rasidu_devices::Align::Right => 2,
                            },
                            ..RfOp::default()
                        },
                        PageOp::Line {
                            x1,
                            y1,
                            x2,
                            y2,
                            width_mm,
                        } => {
                            let t = (width_mm * s).max(0.6);
                            RfOp {
                                kind: 1,
                                x: x1.min(*x2) * s,
                                y: y1.min(*y2) * s + dy,
                                w: ((x2 - x1).abs() * s).max(t),
                                h: ((y2 - y1).abs() * s).max(t),
                                shade: slint::Color::from_rgb_u8(0, 0, 0),
                                ..RfOp::default()
                            }
                        }
                        PageOp::Fill { x, y, w, h, gray } => RfOp {
                            kind: 2,
                            x: x * s,
                            y: y * s + dy,
                            w: w * s,
                            h: h * s,
                            shade: slint::Color::from_rgb_u8(*gray, *gray, *gray),
                            ..RfOp::default()
                        },
                        PageOp::Image { x, y, w, h, image } => RfOp {
                            kind: 3,
                            x: x * s,
                            y: y * s + dy,
                            w: w * s,
                            h: h * s,
                            img: mono_to_image(image),
                            ..RfOp::default()
                        },
                    });
                }
            }
            st.set_sheet_height(pages.len() as f32 * (page_h + gap));
            st.set_preview_ops(model(ops));
            st.set_preview_text("".into());
            st.set_sheet(true);
        }
        _ => {
            let width = if paper == "58" {
                PaperWidth::Mm58
            } else {
                PaperWidth::Mm80
            };
            st.set_preview_text(rasidu_devices::render_receipt_text_with(&doc, width, tpl).into());
            st.set_preview_ops(model(Vec::new()));
            st.set_sheet(false);
        }
    }
}

/// Fills the page from the file. `pick` selects a template by name.
fn refresh(ui: &AppWindow, pick: Option<&str>) {
    let t = load(&data_dir());
    let mut name = pick.map(str::to_string).unwrap_or_else(selected);
    if t.find(&name).is_none() {
        name = t.active().name;
    }
    set_selected(&name);
    let tpl = t.find(&name).unwrap_or_default();
    let default_name = t.active().name;
    let st = ui.global::<ReceiptFormatState>();
    st.set_templates(model(
        t.all()
            .iter()
            .map(|x| MenuItem {
                id: x.name.as_str().into(),
                label: if x.name == default_name {
                    format!("{} (default)", x.name).into()
                } else {
                    x.name.as_str().into()
                },
                checked: x.name == name,
                ..MenuItem::default()
            })
            .collect(),
    ));
    st.set_current(name.as_str().into());
    st.set_is_default(name == default_name);
    st.set_read_only(tpl.is_standard());
    st.set_groups(model(groups(&tpl)));
    fill_preview(ui, &tpl);
}

/// Opens the page. The settings controller calls it.
pub fn show(ui: &AppWindow) {
    let st = ui.global::<ReceiptFormatState>();
    if st.get_preview_paper().is_empty() {
        let paper = with(|s| s.prefs.paper.clone());
        st.set_preview_paper(if paper.is_empty() {
            "80".into()
        } else {
            paper.into()
        });
    }
    st.set_new_name("".into());
    refresh(ui, None);
}

fn change(ui: &AppWindow, key: &str, value: &str) {
    let dir = data_dir();
    let mut t = load(&dir);
    let name = selected();
    let Some(pos) = t.templates.iter().position(|x| x.name == name) else {
        toast(
            ui,
            "Standard cannot change. Duplicate it to make your own format.",
            0,
        );
        return refresh(ui, None);
    };
    let new = apply(&t.templates[pos], key, value);
    if new == t.templates[pos] {
        return refresh(ui, None);
    }
    t.templates[pos] = new;
    if let Err(e) = save(&dir, &t) {
        toast(ui, &format!("The format did not save: {e}"), 2);
    }
    // Keep the text fields as the user types: update only the preview for text.
    if GROUPS
        .iter()
        .flat_map(|g| g.1.iter())
        .any(|d| d.key == key && d.kind == 2)
    {
        let tpl = t.templates[pos].clone();
        fill_preview(ui, &tpl);
    } else {
        refresh(ui, None);
    }
}

fn action(ui: &AppWindow, id: &str) {
    let dir = data_dir();
    let mut t = load(&dir);
    let st = ui.global::<ReceiptFormatState>();
    let name = selected();
    let new_name = st.get_new_name().to_string();
    let result: Result<(String, String), String> = match id {
        "new" | "duplicate" => {
            let base = if id == "new" {
                ReceiptTemplate::default()
            } else {
                t.find(&name).unwrap_or_default()
            };
            let wanted = if new_name.trim().is_empty() {
                let mut i = t.templates.len() + 1;
                loop {
                    let n = format!("Format {i}");
                    if t.find(&n).is_none() {
                        break n;
                    }
                    i += 1;
                }
            } else {
                new_name.clone()
            };
            t.check_name(&wanted, None).map(|n| {
                t.templates.push(ReceiptTemplate {
                    name: n.clone(),
                    ..base
                });
                (n.clone(), format!("Format \"{n}\" added."))
            })
        }
        "rename" => match t.templates.iter().position(|x| x.name == name) {
            None => Err("Standard cannot get a new name.".into()),
            Some(pos) => t.check_name(&new_name, Some(&name)).map(|n| {
                if t.default == name {
                    t.default = n.clone();
                }
                t.templates[pos].name = n.clone();
                (n.clone(), format!("Renamed to \"{n}\"."))
            }),
        },
        "delete" => match t.templates.iter().position(|x| x.name == name) {
            None => Err("Standard cannot be deleted.".into()),
            Some(pos) => {
                t.templates.remove(pos);
                if t.default == name {
                    t.default = String::new();
                }
                Ok((
                    STANDARD_TEMPLATE.to_string(),
                    format!("Format \"{name}\" deleted."),
                ))
            }
        },
        "default" => {
            t.default = if name == STANDARD_TEMPLATE {
                String::new()
            } else {
                name.clone()
            };
            Ok((name.clone(), format!("Bills now print with \"{name}\".")))
        }
        "test" => {
            let tpl = t.find(&name).unwrap_or_default();
            let (prefs, dir2) = (with(|s| s.prefs.clone()), dir.clone());
            let doc = sample_doc();
            bg_slow(
                move || crate::print_wiring::print_doc_with(&dir2, &prefs, &doc, &tpl),
                |ui, r| match r {
                    Ok(m) => toast(ui, &format!("Test: {m}"), 3),
                    Err(e) => toast(ui, &format!("The test did not print: {e}"), 2),
                },
            );
            return;
        }
        _ => return,
    };
    match result {
        Ok((pick, msg)) => {
            if let Err(e) = save(&dir, &t) {
                return toast(ui, &format!("The format did not save: {e}"), 2);
            }
            st.set_new_name("".into());
            toast(ui, &msg, 3);
            refresh(ui, Some(&pick));
        }
        Err(e) => toast(ui, &e, 2),
    }
}

pub fn init(ui: &AppWindow) {
    let st = ui.global::<ReceiptFormatState>();
    let weak = ui.as_weak();
    st.on_pick(move |name| {
        if let Some(ui) = weak.upgrade() {
            refresh(&ui, Some(name.as_str()));
        }
    });
    let weak = ui.as_weak();
    st.on_field(move |key, value| {
        if let Some(ui) = weak.upgrade() {
            change(&ui, key.as_str(), value.as_str());
        }
    });
    let weak = ui.as_weak();
    st.on_action(move |id| {
        if let Some(ui) = weak.upgrade() {
            action(&ui, id.as_str());
        }
    });
    let weak = ui.as_weak();
    st.on_set_preview(move |paper| {
        if let Some(ui) = weak.upgrade() {
            ui.global::<ReceiptFormatState>().set_preview_paper(paper);
            let tpl = load(&data_dir()).find(&selected()).unwrap_or_default();
            fill_preview(&ui, &tpl);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "rasidu-rf-{}-{}",
            std::process::id(),
            uuid::Uuid::now_v7()
        ));
        let _ = std::fs::create_dir_all(&d);
        d
    }

    #[test]
    fn missing_file_gives_standard() {
        let d = dir();
        let t = load(&d);
        assert_eq!(t.active(), ReceiptTemplate::default());
        assert_eq!(t.all().len(), 1);
    }

    #[test]
    fn save_and_load_round_trip() {
        let d = dir();
        let mut t = Templates::default();
        t.templates.push(ReceiptTemplate {
            name: "Half sheet".into(),
            col_hsn: false,
            ..ReceiptTemplate::default()
        });
        t.default = "Half sheet".into();
        save(&d, &t).expect("save");
        let back = load(&d);
        assert_eq!(back, t);
        assert!(!back.active().col_hsn);
    }

    #[test]
    fn damaged_file_gives_standard() {
        let d = dir();
        std::fs::write(file(&d), "{not json").expect("write");
        assert_eq!(load(&d).active(), ReceiptTemplate::default());
    }

    #[test]
    fn names_are_checked() {
        let mut t = Templates::default();
        t.templates.push(ReceiptTemplate {
            name: "Mine".into(),
            ..ReceiptTemplate::default()
        });
        assert!(t.check_name("", None).is_err());
        assert!(t.check_name("standard", None).is_err());
        assert!(t.check_name("MINE", None).is_err());
        assert!(t.check_name("MINE", Some("Mine")).is_ok());
        assert_eq!(t.check_name("  New  ", None), Ok("New".into()));
    }

    #[test]
    fn apply_changes_each_kind() {
        let t = ReceiptTemplate {
            name: "X".into(),
            ..ReceiptTemplate::default()
        };
        assert!(!apply(&t, "col_hsn", "off").col_hsn);
        assert_eq!(apply(&t, "copies", "2").copies, 2);
        assert_eq!(apply(&t, "chars_80", "Auto").chars_80, 0);
        assert_eq!(apply(&t, "chars_80", "56").chars_80, 56);
        assert_eq!(
            apply(&t, "header_align", "Left").header_align,
            rasidu_devices::HeaderAlign::Left
        );
        assert_eq!(
            apply(&t, "line_spacing", "Relaxed").line_spacing,
            rasidu_devices::LineSpacing::Relaxed
        );
        assert_eq!(apply(&t, "footer_text", "Bye").footer_text, "Bye");
        assert_eq!(
            apply(&t, "font_items.size", "Large").font_items.size,
            FontSize::Large
        );
        assert!(apply(&t, "font_items.bold", "on").font_items.bold);
        // Values that are not allowed and unknown keys change nothing.
        assert_eq!(apply(&t, "copies", "9"), t);
        assert_eq!(apply(&t, "name", "Y"), t);
        assert_eq!(apply(&t, "nothing", "on"), t);
    }

    #[test]
    fn every_option_key_is_a_template_field() {
        let m = as_json(&ReceiptTemplate::default());
        for (_, defs) in GROUPS {
            for d in *defs {
                assert!(m.contains_key(d.key), "{}", d.key);
            }
        }
        // Every field except the name has an option on the page.
        let keys: Vec<&str> = GROUPS
            .iter()
            .flat_map(|g| g.1.iter().map(|d| d.key))
            .collect();
        for k in m.keys().filter(|k| *k != "name") {
            assert!(keys.contains(&k.as_str()), "no option for {k}");
        }
    }

    #[test]
    fn logo_loads_from_png() {
        let d = dir();
        let p = d.join("logo.png");
        let mut img = image::RgbaImage::new(20, 10);
        for (x, _, px) in img.enumerate_pixels_mut() {
            *px = if x < 10 {
                image::Rgba([0, 0, 0, 255])
            } else {
                image::Rgba([255, 255, 255, 0])
            };
        }
        img.save(&p).expect("save png");
        let m = load_logo(&p).expect("logo");
        assert_eq!((m.width, m.height), (20, 10));
        assert!(m.get(0, 0) && !m.get(15, 5));
        assert!(load_logo(&d.join("missing.png")).is_err());
    }
}
