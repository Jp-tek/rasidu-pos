//! Purchase import, pure logic: header row, column mapping, cell values, unit conversion, checks and
//! decisions. No UI and no back end here.
//!
//! Money and stock rule: the file values change one time to the values for ONE base unit, in integers.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use chrono::{Datelike, NaiveDate};
use rasidu_api::*;
use rasidu_core::gst;
use rasidu_core::money::{bps_of, line_amount, mul_div_round};
use rasidu_store::sheet::SheetRow;

use crate::dates;
use crate::money::{fmt_bps, fmt_qty};
use crate::screens::purchases::{fmt_exact, kit, mismatch_text, Line, Rules};

// ---------- Fields and columns ----------

/// A Rasidu field of the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Field {
    Code,
    Name,
    Batch,
    Expiry,
    Qty,
    Free,
    Rate,
    Disc,
    Mrp,
    Price,
    Gst,
    Pack,
    Amount,
    Hsn,
}

use Field::*;

pub const FIELDS: [Field; 14] = [
    Code, Name, Batch, Expiry, Qty, Free, Rate, Disc, Mrp, Price, Gst, Pack, Amount, Hsn,
];

impl Field {
    /// The key in the saved mapping. Do not change these texts.
    pub fn key(self) -> &'static str {
        match self {
            Code => "code",
            Name => "name",
            Batch => "batch",
            Expiry => "expiry",
            Qty => "qty",
            Free => "free",
            Rate => "rate",
            Disc => "discount",
            Mrp => "mrp",
            Price => "price",
            Gst => "gst",
            Pack => "pack",
            Amount => "amount",
            Hsn => "hsn",
        }
    }

    pub fn parse(key: &str) -> Option<Field> {
        FIELDS.into_iter().find(|f| f.key() == key)
    }

    pub fn label(self) -> &'static str {
        match self {
            Code => "Product code or barcode",
            Name => "Product name",
            Batch => "Batch",
            Expiry => "Expiry",
            Qty => "Quantity",
            Free => "Free quantity",
            Rate => "Rate (cost without tax)",
            Disc => "Discount %",
            Mrp => "MRP",
            Price => "Selling price",
            Gst => "GST % (check only)",
            Pack => "Pack size (check only)",
            Amount => "Line amount (check only)",
            Hsn => "HSN (for new products)",
        }
    }

    /// Header texts that mean this field, best text first. Compare them with `norm_header`.
    fn names(self) -> &'static [&'static str] {
        match self {
            Code => &[
                "barcode",
                "ean",
                "eancode",
                "productcode",
                "itemcode",
                "prodcode",
                "pcode",
                "icode",
                "sku",
                "code",
                "materialcode",
                "productid",
                "itemid",
                "itemno",
            ],
            Name => &[
                "productname",
                "itemname",
                "itemdescription",
                "productdescription",
                "nameofproduct",
                "nameofitem",
                "descriptionofgoods",
                "medicinename",
                "product",
                "item",
                "description",
                "particulars",
                "name",
                "medicine",
                "goods",
            ],
            Batch => &[
                "batchno",
                "batchnumber",
                "batch",
                "bno",
                "btchno",
                "lotno",
                "lot",
            ],
            Expiry => &[
                "expirydate",
                "expdate",
                "expiry",
                "expdt",
                "exp",
                "expd",
                "expmmyy",
                "expirymmyy",
                "expmonth",
            ],
            Qty => &[
                "qty",
                "quantity",
                "billedqty",
                "billqty",
                "invoiceqty",
                "invqty",
                "saleqty",
                "qnty",
                "purchaseqty",
                "purqty",
                "quan",
                "nos",
            ],
            Free => &[
                "freeqty",
                "free",
                "freequantity",
                "schemeqty",
                "schqty",
                "fqty",
                "bonus",
                "bonusqty",
                "scheme",
                "sch",
                "frqty",
            ],
            Rate => &[
                "purchaserate",
                "purrate",
                "prate",
                "ptr",
                "pts",
                "rate",
                "costprice",
                "cost",
                "purchaseprice",
                "unitrate",
                "unitprice",
                "traderate",
                "trate",
            ],
            Disc => &[
                "discpercent",
                "discountpercent",
                "discper",
                "dispercent",
                "tdpercent",
                "discount",
                "disc",
                "dis",
                "disper",
            ],
            Mrp => &[
                "mrp",
                "mrprs",
                "newmrp",
                "maxretailprice",
                "maximumretailprice",
            ],
            Price => &[
                "sellingprice",
                "saleprice",
                "salesprice",
                "sellprice",
                "salerate",
                "srate",
                "sprice",
                "retailprice",
            ],
            Gst => &[
                "gstpercent",
                "gstper",
                "gstrate",
                "gst",
                "igstpercent",
                "taxpercent",
                "taxper",
                "taxrate",
                "igst",
                "totalgstpercent",
                "tax",
            ],
            Pack => &["packsize", "packing", "pack", "pkg", "pckg", "pkgsize"],
            Amount => &[
                "taxableamount",
                "taxablevalue",
                "taxable",
                "taxableamt",
                "amount",
                "amt",
                "netamount",
                "netamt",
                "lineamount",
                "linetotal",
                "total",
                "value",
                "itemtotal",
            ],
            Hsn => &["hsncode", "hsn", "hsnsac", "hsnsaccode"],
        }
    }
}

/// The header in lower case with letters and digits only. "%" becomes "percent".
pub fn norm_header(h: &str) -> String {
    h.replace('%', "percent")
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// The field of each column from the header texts. Each field is used one time.
pub fn guess(headers: &[String]) -> Vec<Option<Field>> {
    let normed: Vec<String> = headers.iter().map(|h| norm_header(h)).collect();
    let mut out = vec![None; headers.len()];
    for f in FIELDS {
        let at = f
            .names()
            .iter()
            .find_map(|n| normed.iter().position(|h| h == n));
        if let Some(i) = at {
            if out[i].is_none() {
                out[i] = Some(f);
            }
        }
    }
    out
}

/// The saved mapping of the supplier on the columns of this file. A column that is not in the saved mapping
/// gets the guess, if its field is free. The `bool` is `true` when one saved column or more is in the file.
pub fn apply_map(headers: &[String], map: &PurchaseImportMap) -> (Vec<Option<Field>>, bool) {
    let mut out = vec![None; headers.len()];
    let mut known = vec![false; headers.len()];
    let mut taken = vec![false; map.columns.len()];
    for (i, h) in headers.iter().enumerate() {
        let key = norm_header(h);
        // Two columns can have the same header: use the saved entries in their order.
        let entry = map
            .columns
            .iter()
            .enumerate()
            .find(|(j, (saved, _))| !taken[*j] && !key.is_empty() && norm_header(saved) == key);
        if let Some((j, (_, field))) = entry {
            taken[j] = true;
            known[i] = true;
            out[i] = Field::parse(field);
        }
    }
    let used = known.iter().any(|k| *k);
    for (i, g) in guess(headers).into_iter().enumerate() {
        if !known[i] && g.is_some() && !out.contains(&g) {
            out[i] = g;
        }
    }
    (out, used)
}

/// The mapping to save for the supplier.
pub fn to_map(headers: &[String], cols: &[Option<Field>], units: Units) -> PurchaseImportMap {
    PurchaseImportMap {
        columns: headers
            .iter()
            .zip(cols)
            .filter(|(h, _)| !norm_header(h).is_empty())
            .map(|(h, f)| (h.clone(), f.map_or("skip", Field::key).to_string()))
            .collect(),
        qty_per_pack: units.qty_per_pack,
        rate_per_pack: units.rate_per_pack,
    }
}

/// The index (in `rows`) of the row that looks most like a header. Title rows can be above it.
pub fn find_header(rows: &[SheetRow]) -> usize {
    let mut best = (0, 0);
    for (i, r) in rows.iter().take(40).enumerate() {
        let n = guess(&r.cells).iter().flatten().count();
        if n > best.1 {
            best = (i, n);
        }
    }
    if best.1 >= 2 {
        return best.0;
    }
    // No known header text: use the first row that has 3 cells or more.
    rows.iter()
        .take(40)
        .position(|r| r.cells.iter().filter(|c| !c.is_empty()).count() >= 3)
        .unwrap_or(0)
}

/// The header texts for all columns that the header row or an item row has.
pub fn headers_of(rows: &[SheetRow], header: usize) -> Vec<String> {
    let width = rows
        .iter()
        .skip(header)
        .map(|r| r.cells.len())
        .max()
        .unwrap_or(0);
    let mut h = rows
        .get(header)
        .map(|r| r.cells.clone())
        .unwrap_or_default();
    h.resize(width, String::new());
    h
}

/// Checks the mapping. `Err` = the text for the user.
pub fn check_columns(cols: &[Option<Field>]) -> Result<(), String> {
    for f in FIELDS {
        if cols.iter().filter(|c| **c == Some(f)).count() > 1 {
            return Err(format!(
                "Two columns are set to {}. Set one of them to a different field or to Do not import.",
                f.label()
            ));
        }
    }
    let has = |f| cols.contains(&Some(f));
    if !has(Code) && !has(Name) {
        return Err("Set a column to Product name, or to Product code or barcode.".into());
    }
    for f in [Qty, Rate] {
        if !has(f) {
            return Err(format!(
                "Set a column to {}. The import needs it.",
                f.label()
            ));
        }
    }
    Ok(())
}

// ---------- Cell values ----------

/// Reads a decimal number to a scaled integer. `digits` = 6 for money, 3 for quantity, 2 for percent.
/// It accepts "₹ 1,23,456.50", "Rs. 12/-" and spaces. It rounds money after 6 decimals.
/// It refuses "12,50": that comma can be a decimal comma, and a guess can make the value 100 times too large.
pub fn number(text: &str, digits: usize, round: bool) -> Option<i64> {
    let mut t = text.trim().trim_start_matches('₹').trim();
    let lower = t.to_ascii_lowercase();
    for p in ["rs.", "rs", "inr"] {
        if lower.starts_with(p) {
            t = t[p.len()..].trim();
            break;
        }
    }
    let t = t.strip_suffix("/-").unwrap_or(t).trim();
    let (neg, t) = match t.strip_prefix('-') {
        Some(r) => (true, r.trim()),
        None => (false, t),
    };
    let (whole, frac) = t.split_once('.').unwrap_or((t, ""));
    if whole.is_empty() && frac.is_empty() {
        return None;
    }
    if !frac.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    // Commas: the last group has 3 digits, the other groups 2 or 3, the first group 1 to 3.
    let groups: Vec<&str> = whole.split(',').collect();
    if groups.len() > 1 {
        let last = groups.len() - 1;
        let good = groups.iter().enumerate().all(|(i, g)| match i {
            0 => (1..=3).contains(&g.len()),
            i if i == last => g.len() == 3,
            _ => (2..=3).contains(&g.len()),
        });
        if !good {
            return None;
        }
    }
    let whole: String = groups.concat();
    if !whole.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let extra = frac.get(digits..).unwrap_or("").trim_end_matches('0');
    if !extra.is_empty() && !round {
        return None;
    }
    let scale = 10i64.pow(digits as u32);
    let w: i64 = if whole.is_empty() {
        0
    } else {
        whole.parse().ok()?
    };
    let kept = &frac[..frac.len().min(digits)];
    let f: i64 = format!("{kept:0<digits$}").parse().ok()?;
    let up = i64::from(extra.starts_with(['5', '6', '7', '8', '9']));
    let v = w.checked_mul(scale)?.checked_add(f)?.checked_add(up)?;
    Some(if neg { -v } else { v })
}

/// A cell that means "no value": empty, "-", "NA", "NIL".
fn is_blank(t: &str) -> bool {
    matches!(
        t.trim().to_ascii_lowercase().as_str(),
        "" | "-" | "--" | "na" | "n/a" | "nil" | "none"
    )
}

/// The last day of a month.
pub fn month_end(year: i32, month: u32) -> Option<NaiveDate> {
    let next = if month == 12 {
        NaiveDate::from_ymd_opt(year.checked_add(1)?, 1, 1)
    } else {
        NaiveDate::from_ymd_opt(year, month.checked_add(1)?, 1)
    };
    next?.pred_opt().filter(|_| (1..=12).contains(&month))
}

fn month_of(text: &str) -> Option<u32> {
    const NAMES: [&str; 12] = [
        "january",
        "february",
        "march",
        "april",
        "may",
        "june",
        "july",
        "august",
        "september",
        "october",
        "november",
        "december",
    ];
    let t = text.to_ascii_lowercase();
    if t.len() < 3 {
        return None;
    }
    NAMES
        .iter()
        .position(|n| n.starts_with(&t) || (t == "sept" && *n == "september"))
        .map(|i| i as u32 + 1)
}

fn year_of(text: &str) -> Option<i32> {
    if !text.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let y: i32 = text.parse().ok()?;
    match text.len() {
        2 => Some(2000 + y),
        4 if (2000..2100).contains(&y) => Some(y),
        _ => None,
    }
}

/// An expiry date from the file.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ExpiryDate {
    pub date: NaiveDate,
    /// The file has the first day of a month as a full Excel date. Excel makes such a date when a person types
    /// a month and a year, so `date` is the last day of that month.
    pub from_first_day: bool,
}

/// Reads an expiry: MM/YY, MM-YYYY, Mon-YY, DD/MM/YYYY, DD-Mon-YYYY, YYYY-MM-DD, and an Excel serial number.
/// A month without a day means the last day of the month.
pub fn expiry(text: &str) -> Option<ExpiryDate> {
    let t = text.trim();
    let day = |date| ExpiryDate {
        date,
        from_first_day: false,
    };
    let excel = |d: NaiveDate| -> Option<ExpiryDate> {
        if !(2000..2100).contains(&d.year()) {
            return None;
        }
        if d.day() == 1 {
            return Some(ExpiryDate {
                date: month_end(d.year(), d.month())?,
                from_first_day: true,
            });
        }
        Some(day(d))
    };
    // The XLSX reader gives a date cell as YYYY-MM-DD. A CSV can have a time after it.
    if t.len() >= 10 && t.as_bytes()[4] == b'-' && t.as_bytes()[7] == b'-' {
        let rest = t.get(10..)?;
        if !(rest.is_empty() || rest.starts_with([' ', 'T'])) {
            return None;
        }
        return excel(NaiveDate::parse_from_str(t.get(..10)?, "%Y-%m-%d").ok()?);
    }
    // "01/11/2027 00:00:00": remove the time.
    let t = match t.split_once(' ') {
        Some((d, time)) if time.contains(':') => d,
        _ => t,
    };
    // An Excel serial number: days from 30 Dec 1899. 5 digits = the years 1927 to 2173.
    if t.len() == 5 && t.chars().all(|c| c.is_ascii_digit()) {
        let base = NaiveDate::from_ymd_opt(1899, 12, 30)?;
        return excel(base.checked_add_days(chrono::Days::new(t.parse().ok()?))?);
    }
    // Parts: a separator, or a change between letters and digits ("NOV27").
    let mut parts: Vec<String> = Vec::new();
    let mut last = ' ';
    for c in t.chars() {
        if matches!(c, '/' | '-' | '.' | ',' | '\'') || c.is_whitespace() {
            last = ' ';
            continue;
        }
        if !c.is_ascii_alphanumeric() {
            return None;
        }
        let same = last != ' ' && last.is_ascii_digit() == c.is_ascii_digit();
        match parts.last_mut() {
            Some(p) if same => p.push(c),
            _ => parts.push(c.to_string()),
        }
        last = c;
    }
    let num = |s: &str| s.parse::<u32>().ok().filter(|_| s.len() <= 2);
    let month = |s: &str| num(s).or_else(|| month_of(s));
    match parts.as_slice() {
        [m, y] => month_end(year_of(y)?, month(m)?).map(day),
        [d, m, y] => NaiveDate::from_ymd_opt(year_of(y)?, month(m)?, num(d)?).map(day),
        _ => None,
    }
}

/// The number of units in one pack, from texts such as "10'S", "10 TAB", "1x15" and "15". `None` = not clear.
pub fn pack_size(text: &str) -> Option<Milli> {
    let t: String = text
        .to_ascii_lowercase()
        .replace(['*', '×'], "x")
        .replace(['\'', '’', '`', '.', ' '], "");
    let t = t.strip_prefix("1x").unwrap_or(&t);
    let end = t.find(|c: char| !c.is_ascii_digit()).unwrap_or(t.len());
    let (n, unit) = t.split_at(end);
    let good = matches!(
        unit,
        "" | "s"
            | "t"
            | "c"
            | "tab"
            | "tabs"
            | "tablet"
            | "tablets"
            | "cap"
            | "caps"
            | "capsule"
            | "capsules"
            | "pcs"
            | "nos"
    );
    let n: i64 = n.parse().ok()?;
    (good && (1..=10_000).contains(&n)).then_some(n * MILLI_PER_UNIT)
}

/// Excel changes a long barcode to "8.90123E+12". The other digits are lost.
fn is_broken_code(code: &str) -> bool {
    let c = code.to_ascii_lowercase();
    c.split_once("e+").is_some_and(|(a, b)| {
        !a.is_empty()
            && a.chars().all(|c| c.is_ascii_digit() || c == '.')
            && !b.is_empty()
            && b.chars().all(|c| c.is_ascii_digit())
    })
}

// ---------- Rows and decisions ----------

/// What the numbers in the file mean.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Units {
    /// The quantity and the free quantity are packs.
    pub qty_per_pack: bool,
    /// The rate, the MRP and the selling price are for one pack.
    pub rate_per_pack: bool,
}

/// The choice of the user for a product that is not known.
#[derive(Debug, Clone, PartialEq)]
pub enum Choice {
    /// Use this product of Rasidu.
    Link(Product),
    /// Make this product with the save of the purchase. It has a temporary id.
    Create(Product),
}

impl Choice {
    fn product(&self) -> &Product {
        match self {
            Choice::Link(p) | Choice::Create(p) => p,
        }
    }
}

/// The start of a temporary id of a new product.
pub const NEW_ID: &str = "new:";

pub fn is_new(p: &Product) -> bool {
    p.id.starts_with(NEW_ID)
}

/// One item of the file: the product code and the product name. The rows of one item share one decision.
pub type ItemKey = (String, String);

/// `false` = the row has no code and no name. Its key is the row number, so that it shares no decision.
fn has_item(key: &ItemKey) -> bool {
    !key.1.starts_with('\0')
}

/// All the facts for the check.
#[derive(Debug, Clone, Default)]
pub struct Job {
    pub rows: Vec<SheetRow>,
    /// Index of the header row in `rows`.
    pub header: usize,
    pub cols: Vec<Option<Field>>,
    pub units: Units,
    /// What the back end found for each item.
    pub found: HashMap<ItemKey, Option<PurchaseProductMatch>>,
    // Decisions of the user.
    pub choices: HashMap<ItemKey, Choice>,
    /// File row number: `true` = skip, `false` = use a row that Rasidu leaves out by itself.
    pub skipped: HashMap<u32, bool>,
    /// Units in one pack of the file, by product id.
    pub packs: HashMap<Id, Milli>,
    /// Corrected cells, by file row number.
    pub edits: HashMap<u32, BTreeMap<Field, String>>,
}

/// The rules of the shop and the values for the checks.
#[derive(Debug, Clone, Default)]
pub struct Shop {
    pub rules: Rules,
    /// The shop tracks expiry dates: a row without a date gives a warning.
    pub expiry_tracking: bool,
    pub taxes: Vec<TaxRate>,
    pub today: NaiveDate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Ready,
    Warning,
    /// The user must select the product or the pack size.
    Decide,
    Error,
    Skipped,
}

impl State {
    /// The state blocks the import.
    pub fn blocks(self) -> bool {
        matches!(self, State::Decide | State::Error)
    }
}

/// The result of the check of one row.
#[derive(Debug, Clone)]
pub struct Checked {
    pub no: u32,
    pub key: ItemKey,
    pub state: State,
    /// The problems and the warnings, most important first.
    pub notes: Vec<String>,
    pub product: Option<Product>,
    /// A product that the code found, but its name is different. The user can accept it.
    pub suggestion: Option<Product>,
    pub batch: String,
    /// ISO date or empty.
    pub expiry: String,
    pub qty_text: String,
    /// The values for one base unit.
    pub qty: Milli,
    pub free: Milli,
    pub rate: Micros,
    pub disc: u32,
    pub mrp: Micros,
    pub price: Micros,
    pub gst: Option<u32>,
    /// Units in one pack for the conversion.
    pub pack: Milli,
    pub total: Micros,
}

impl Job {
    /// The rows below the header.
    pub fn items(&self) -> &[SheetRow] {
        self.rows.get(self.header + 1..).unwrap_or(&[])
    }

    pub fn cell(&self, row: &SheetRow, f: Field) -> String {
        if let Some(t) = self.edits.get(&row.no).and_then(|e| e.get(&f)) {
            return t.trim().to_string();
        }
        self.cols
            .iter()
            .position(|c| *c == Some(f))
            .and_then(|i| row.cells.get(i))
            .map(|t| t.trim().to_string())
            .unwrap_or_default()
    }

    /// The item of a row. A code that Excel destroyed is not used.
    pub fn key(&self, row: &SheetRow) -> ItemKey {
        let mut code = self.cell(row, Code);
        if is_blank(&code) || is_broken_code(&code) {
            code.clear();
        }
        let mut name = self.cell(row, Name);
        if is_blank(&name) {
            name.clear();
        }
        if code.is_empty() && name.is_empty() {
            name = format!("\0{}", row.no);
        }
        (code.to_lowercase(), name.to_lowercase())
    }

    /// The items to look for in the back end.
    pub fn queries(&self) -> Vec<(ItemKey, PurchaseProductQuery)> {
        let mut seen = BTreeSet::new();
        self.items()
            .iter()
            .filter_map(|r| {
                let key = self.key(r);
                if !has_item(&key) || !seen.insert(key.clone()) {
                    return None;
                }
                let q = PurchaseProductQuery {
                    code: if key.0.is_empty() {
                        String::new()
                    } else {
                        self.cell(r, Code)
                    },
                    name: if key.1.is_empty() {
                        String::new()
                    } else {
                        self.cell(r, Name)
                    },
                };
                Some((key, q))
            })
            .collect()
    }

    /// Why Rasidu leaves out a row by itself: a total row, a note, or a second header row.
    fn not_an_item(&self, row: &SheetRow) -> Option<&'static str> {
        let key = self.key(row);
        let name = key.1.as_str();
        let no_values = [Batch, Rate].iter().all(|f| is_blank(&self.cell(row, *f)));
        let total = [
            "total",
            "grand total",
            "sub total",
            "subtotal",
            "net total",
            "net amount",
        ]
        .iter()
        .any(|t| name.starts_with(t) || key.0.starts_with(t));
        if total && is_blank(&self.cell(row, Batch)) {
            return Some("This is a total row, not a product.");
        }
        if !has_item(&key) && no_values {
            return Some("This row has no product.");
        }
        if no_values && is_blank(&self.cell(row, Qty)) {
            return Some("This row has no quantity, no rate and no batch.");
        }
        let header = &self.rows[self.header].cells;
        if row.cells.len() > 2 && row.cells == *header {
            return Some("This row is a copy of the header row.");
        }
        None
    }

    pub fn check(&self, shop: &Shop) -> Vec<Checked> {
        let mut out: Vec<Checked> = self
            .items()
            .iter()
            .map(|r| self.check_row(r, shop))
            .collect();
        mark_duplicates(&mut out);
        out
    }

    fn check_row(&self, row: &SheetRow, shop: &Shop) -> Checked {
        let key = self.key(row);
        let mut c = Checked {
            no: row.no,
            key: key.clone(),
            state: State::Ready,
            notes: vec![],
            product: None,
            suggestion: None,
            batch: self.cell(row, Batch),
            expiry: String::new(),
            qty_text: self.cell(row, Qty),
            qty: 0,
            free: 0,
            rate: 0,
            disc: 0,
            mrp: 0,
            price: 0,
            gst: None,
            pack: MILLI_PER_UNIT,
            total: 0,
        };
        match (self.skipped.get(&row.no), self.not_an_item(row)) {
            (Some(true), _) => {
                c.state = State::Skipped;
                c.notes.push("You skipped this row.".into());
                return c;
            }
            (None, Some(why)) => {
                c.state = State::Skipped;
                c.notes.push(why.into());
                return c;
            }
            _ => {}
        }
        let mut errors: Vec<String> = Vec::new();
        let mut decide: Vec<String> = Vec::new();
        let mut warnings: Vec<String> = Vec::new();

        // Batch and expiry.
        if is_blank(&c.batch) {
            c.batch.clear();
            if shop.rules.batch_required {
                errors.push("The batch number is missing.".into());
            }
        }
        let text = self.cell(row, Expiry);
        if !is_blank(&text) {
            match expiry(&text) {
                Some(e) => {
                    c.expiry = dates::iso(e.date);
                    if e.date < shop.today {
                        warnings.push(format!(
                            "The product expired on {}.",
                            dates::fmt_date(&c.expiry)
                        ));
                    }
                }
                None => errors.push(format!(
                    "\"{text}\" is not an expiry date. Example: 11/27 or 30/11/2027."
                )),
            }
        } else if shop.expiry_tracking {
            warnings.push("The row has no expiry date.".into());
        }

        // Numbers as they are in the file.
        let (qty, free) = self.quantities(row, &mut errors);
        let mut money = |f: Field| -> Option<Micros> {
            let t = self.cell(row, f);
            if is_blank(&t) {
                return None;
            }
            let v = number(&t, 6, true).filter(|v| *v >= 0);
            if v.is_none() {
                errors.push(format!("{}: \"{t}\" is not an amount.", short(f)));
            }
            v
        };
        let (rate, mrp, price) = (money(Rate), money(Mrp), money(Price));
        let amount = self.cell(row, Amount);
        let amount = number(&amount, 6, true);
        if rate.is_none() && is_blank(&self.cell(row, Rate)) {
            errors.push("The rate is missing.".into());
        }
        if rate == Some(0) {
            warnings.push("The rate is 0.".into());
        }
        let percent = |f: Field| -> Result<Option<u32>, String> {
            let t = self.cell(row, f);
            if is_blank(&t) {
                return Ok(None);
            }
            number(t.trim_end_matches('%'), 2, true)
                .filter(|v| (0..=10_000).contains(v))
                .map(|v| Some(v as u32))
                .ok_or_else(|| format!("{}: \"{t}\" is not a percent from 0 to 100.", short(f)))
        };
        match percent(Disc) {
            Ok(d) => {
                c.disc = d.unwrap_or(0);
                // Excel stores 5% as 0.05.
                if (1..100).contains(&c.disc) {
                    warnings.push(format!(
                        "The discount is only {}. Check the discount in the file.",
                        fmt_bps(c.disc)
                    ));
                }
            }
            Err(e) => errors.push(e),
        }
        match percent(Gst) {
            // Excel stores 12% as 0.12.
            Ok(g) => {
                c.gst = g.map(|g| {
                    if (1..100).contains(&g) && g != 25 {
                        g * 100
                    } else {
                        g
                    }
                })
            }
            Err(e) => warnings.push(e),
        }
        if is_broken_code(&self.cell(row, Code)) {
            warnings.push(
                "Excel changed the product code to a short number. Rasidu used the name only."
                    .into(),
            );
        }

        // Product.
        self.find(&key, &mut c, &mut decide);
        if let Some(p) = c.product.clone() {
            if !p.is_active {
                warnings.push("This product is not active in Rasidu.".into());
            }
            if self.units.qty_per_pack || self.units.rate_per_pack {
                match self.pack_of(&p, &self.cell(row, Pack)) {
                    Ok(size) => {
                        c.pack = size;
                        if size == MILLI_PER_UNIT
                            && p.conversions.is_empty()
                            && !self.packs.contains_key(&p.id)
                            && is_loose_unit(&p.base_unit)
                        {
                            warnings.push(format!(
                                "The product has no pack size in Rasidu. 1 in the file = 1 {}.",
                                p.base_unit
                            ));
                        }
                    }
                    Err(e) => decide.push(e),
                }
            }
            let taxes = tax_of(&p, &shop.taxes);
            self.convert(&mut c, (qty, free), (rate, mrp, price), taxes);
            if errors.is_empty() && decide.is_empty() {
                if c.qty <= 0 {
                    errors.push("The quantity is too small for the unit of the product.".into());
                }
                self.compare(&c, &p, amount, taxes, shop, &mut errors, &mut warnings);
            }
        }
        c.state = if !errors.is_empty() {
            State::Error
        } else if !decide.is_empty() {
            State::Decide
        } else if !warnings.is_empty() {
            State::Warning
        } else {
            State::Ready
        };
        c.notes = errors;
        c.notes.extend(decide);
        c.notes.extend(warnings);
        c
    }

    /// The quantity and the free quantity of the file. "10+1" in the quantity cell is 10 and 1 free.
    fn quantities(&self, row: &SheetRow, errors: &mut Vec<String>) -> (Milli, Milli) {
        let (text, free_text) = (self.cell(row, Qty), self.cell(row, Free));
        let (main, extra) = match text.split_once('+') {
            Some((a, b)) => (a.trim(), Some(b.trim())),
            None => (text.as_str(), None),
        };
        let mut free = 0;
        if !is_blank(&free_text) {
            // Some files write the full scheme "10+1" in the free column.
            let t = free_text
                .split_once('+')
                .filter(|(a, _)| a.trim().is_empty() || a.trim() == main)
                .map_or(free_text.as_str(), |(_, b)| b.trim());
            match number(t, 3, false).filter(|v| *v >= 0) {
                Some(v) => free = v,
                None => errors.push(format!(
                    "The free quantity \"{free_text}\" is not a number."
                )),
            }
        }
        if let Some(b) = extra {
            match number(b, 3, false).filter(|v| *v >= 0) {
                Some(v) if free == 0 || free == v => free = v,
                Some(_) => errors.push(
                    "The quantity cell and the free cell have different free quantities.".into(),
                ),
                None => errors.push(format!("The quantity \"{text}\" is not a number.")),
            }
        }
        let qty = if is_blank(main) {
            errors.push(if free > 0 {
                FREE_ONLY.into()
            } else {
                "The quantity is missing.".into()
            });
            0
        } else {
            match number(main, 3, false) {
                Some(0) if free > 0 => {
                    errors.push(FREE_ONLY.into());
                    0
                }
                Some(q) if q > 0 => q,
                Some(q) if q < 0 => {
                    errors.push("The quantity is below 0. Enter a return in Return to supplier, and skip this row.".into());
                    0
                }
                Some(_) => {
                    errors.push("The quantity is 0.".into());
                    0
                }
                None => {
                    errors.push(format!("The quantity \"{text}\" is not a number."));
                    0
                }
            }
        };
        (qty, free)
    }

    /// Sets the product of the row, or adds the reason why the user must select it.
    fn find(&self, key: &ItemKey, c: &mut Checked, decide: &mut Vec<String>) {
        if let Some(choice) = self.choices.get(key) {
            c.product = Some(choice.product().clone());
            return;
        }
        match self.found.get(key).and_then(|f| f.as_ref()) {
            Some(m) if m.by_code && !key.1.is_empty() && !same_name(&key.1, &m.product.name) => {
                // The codes of the supplier and the codes of the shop can be equal by accident.
                decide.push(format!(
                    "The code is the code of {} in Rasidu, but the name is different. Is it the same product?",
                    m.product.name
                ));
                c.suggestion = Some(m.product.clone());
            }
            Some(m) => c.product = Some(m.product.clone()),
            None if !has_item(key) => {
                decide.push("The row has no product name and no code. Select the product.".into())
            }
            None => decide.push(
                "This product is not in Rasidu. Link it to a product, create it, or skip the row."
                    .into(),
            ),
        }
    }

    /// The number of base units in one pack of the file. `Err` = the user must set it.
    fn pack_of(&self, p: &Product, file_pack: &str) -> Result<Milli, String> {
        if let Some(size) = self.packs.get(&p.id) {
            return Ok(*size);
        }
        let mut sizes: Vec<Milli> = p
            .conversions
            .iter()
            .map(|c| c.base_qty)
            .filter(|q| *q > 0)
            .collect();
        sizes.sort_unstable();
        sizes.dedup();
        let in_file = pack_size(file_pack);
        match (sizes.as_slice(), in_file) {
            (_, Some(f)) if sizes.contains(&f) => Ok(f),
            ([], None) => Ok(MILLI_PER_UNIT),
            ([], Some(f)) if f == MILLI_PER_UNIT => Ok(f),
            ([], Some(f)) => Err(format!(
                "The file has packs of {}. The product has no pack size in Rasidu. Set the pack size.",
                fmt_qty(f)
            )),
            ([one], None) => Ok(*one),
            ([one], Some(f)) => Err(format!(
                "The file has packs of {}. Rasidu has packs of {}. Set the pack size.",
                fmt_qty(f),
                fmt_qty(*one)
            )),
            _ => Err(format!(
                "The product has more than one pack: {}. Set the pack size of the file.",
                packs_text(p)
            )),
        }
    }

    /// Changes the file values to the values for one base unit.
    fn convert(
        &self,
        c: &mut Checked,
        (qty, free): (Milli, Milli),
        (rate, mrp, price): (Option<Micros>, Option<Micros>, Option<Micros>),
        (tax, cess): (u32, u32),
    ) {
        let units = |q: Milli| {
            if self.units.qty_per_pack {
                mul_div_round(q, c.pack, MILLI_PER_UNIT)
            } else {
                q
            }
        };
        let one = |v: Micros| {
            if self.units.rate_per_pack {
                mul_div_round(v, MILLI_PER_UNIT, c.pack)
            } else {
                v
            }
        };
        let (qty, free) = (units(qty), units(free));
        let (rate, mrp, price) = (
            one(rate.unwrap_or(0)),
            one(mrp.unwrap_or(0)),
            one(price.unwrap_or(0)),
        );
        // A new product has no price in Rasidu. Without a price in the file, the price is the MRP of the row.
        let price = if price == 0 && c.product.as_ref().is_some_and(is_new) {
            mrp
        } else {
            price
        };
        let gross = line_amount(rate, qty);
        let taxable = gross - bps_of(gross, c.disc);
        c.total = taxable.saturating_add(gst::tax_exclusive(taxable, tax, cess));
        (c.qty, c.free, c.rate, c.mrp, c.price) = (qty, free, rate, mrp, price);
    }

    /// Compares the converted values with the product and with the check columns of the file.
    #[allow(clippy::too_many_arguments)]
    fn compare(
        &self,
        c: &Checked,
        p: &Product,
        amount: Option<Micros>,
        (tax, cess): (u32, u32),
        shop: &Shop,
        errors: &mut Vec<String>,
        warnings: &mut Vec<String>,
    ) {
        if let Some(g) = c.gst.filter(|g| *g != tax && *g != tax + cess) {
            warnings.push(format!(
                "GST in the file is {}. GST of the product in Rasidu is {}. Rasidu uses {}.",
                fmt_bps(g),
                fmt_bps(tax),
                fmt_bps(tax)
            ));
        }
        let mrp = if c.mrp > 0 { c.mrp } else { p.mrp };
        let price = if c.price > 0 { c.price } else { p.price };
        if shop.rules.mrp_enforced && mrp > 0 && price > mrp {
            let text = format!(
                "The selling price {} is above the MRP {} for 1 {}.",
                fmt_exact(price),
                fmt_exact(mrp),
                p.base_unit
            );
            if c.price > 0 {
                errors.push(text);
            } else {
                warnings.push(format!("{text} Correct the price in the purchase form."));
            }
        }
        if mrp > 0 && c.rate > mrp {
            warnings.push(format!(
                "The rate {} is above the MRP {} for 1 {}. Check the pack setting.",
                fmt_exact(c.rate),
                fmt_exact(mrp),
                p.base_unit
            ));
        }
        if !is_new(p) && c.mrp > 0 && p.mrp > 0 && (c.mrp >= p.mrp * 3 || c.mrp <= p.mrp / 3) {
            warnings.push(format!(
                "The MRP {} is very different from the MRP {} in Rasidu. Check the pack setting.",
                fmt_exact(c.mrp),
                fmt_exact(p.mrp)
            ));
        }
        if is_new(p) && price == 0 {
            warnings.push(
                "The new product has no selling price. Enter it in the purchase form.".into(),
            );
        }
        if let Some(a) = amount.filter(|a| *a > 0) {
            let gross = line_amount(c.rate, c.qty);
            let taxable = gross - bps_of(gross, c.disc);
            if ![gross, taxable, c.total]
                .iter()
                .any(|v| (v - a).abs() <= MICROS_PER_RUPEE)
            {
                warnings.push(format!(
                    "The amount in the file is {}. Rasidu calculates {} without tax and {} with tax.",
                    kit::rupee(a),
                    kit::rupee(taxable),
                    kit::rupee(c.total)
                ));
            }
        }
    }

    /// The number of expiry dates that are the first day of a month in Excel.
    pub fn first_day_dates(&self) -> usize {
        self.items()
            .iter()
            .filter(|r| {
                expiry(&self.cell(r, Expiry)).is_some_and(|e| e.from_first_day)
                    && self.skipped.get(&r.no) != Some(&true)
            })
            .count()
    }
}

const FREE_ONLY: &str =
    "The row has only free units. Skip it, and add the free units to the row that has the same product and batch.";

/// A short field name for an error text.
fn short(f: Field) -> &'static str {
    match f {
        Rate => "Rate",
        Disc => "Discount",
        Gst => "GST",
        Mrp => "MRP",
        Price => "Selling price",
        _ => f.label(),
    }
}

/// A unit that a shop buys in packs: a wrong pack size gives a wrong stock.
fn is_loose_unit(unit: &str) -> bool {
    let u = unit.to_lowercase();
    u.starts_with("tab") || u.starts_with("cap") || matches!(u.as_str(), "ml" | "g" | "gm" | "gram")
}

/// "strip = 10 tab, box = 100 tab".
pub fn packs_text(p: &Product) -> String {
    p.conversions
        .iter()
        .map(|c| format!("{} = {}", c.unit, kit::qty_unit(c.base_qty, &p.base_unit)))
        .collect::<Vec<_>>()
        .join(", ")
}

/// GST and cess of a product in basis points.
pub fn tax_of(p: &Product, taxes: &[TaxRate]) -> (u32, u32) {
    taxes
        .iter()
        .find(|t| Some(&t.id) == p.tax_rate_id.as_ref())
        .map_or((0, 0), |t| (t.rate_bps, t.cess_bps))
}

/// Two names can be the same product when they have one word of 3 letters or more in common.
fn same_name(a: &str, b: &str) -> bool {
    let words = |s: &str| -> BTreeSet<String> {
        s.to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| w.chars().filter(|c| c.is_alphabetic()).count() >= 3)
            .filter(|w| {
                !matches!(
                    *w,
                    "tab"
                        | "tabs"
                        | "tablet"
                        | "tablets"
                        | "cap"
                        | "caps"
                        | "capsule"
                        | "capsules"
                        | "syrup"
                        | "syp"
                        | "inj"
                        | "injection"
                        | "cream"
                        | "gel"
                        | "drops"
                        | "strip"
                        | "new"
                )
            })
            .map(str::to_string)
            .collect()
    };
    let (x, y) = (words(a), words(b));
    x.is_empty() || y.is_empty() || x.intersection(&y).next().is_some()
}

/// Adds a warning to each row that is equal to a row above it.
fn mark_duplicates(rows: &mut [Checked]) {
    let mut seen: HashMap<String, u32> = HashMap::new();
    for c in rows.iter_mut().filter(|c| c.state != State::Skipped) {
        let who = c
            .product
            .as_ref()
            .map_or_else(|| format!("{:?}", c.key), |p| p.id.clone());
        let key = format!(
            "{who}|{}|{}|{}|{}|{}",
            c.batch.to_lowercase(),
            c.expiry,
            c.qty_text,
            c.free,
            c.rate
        );
        match seen.get(&key) {
            Some(first) => {
                c.notes.push(format!(
                    "This row is the same as row {first}. Check that it is not a duplicate."
                ));
                if c.state == State::Ready {
                    c.state = State::Warning;
                }
            }
            None => {
                seen.insert(key, c.no);
            }
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Counts {
    pub all: usize,
    /// Rows that the import uses.
    pub used: usize,
    pub decide: usize,
    pub errors: usize,
    pub warnings: usize,
    pub skipped: usize,
    pub total: Micros,
}

pub fn counts(rows: &[Checked]) -> Counts {
    let mut n = Counts {
        all: rows.len(),
        ..Counts::default()
    };
    for r in rows {
        match r.state {
            State::Ready => {}
            State::Warning => n.warnings += 1,
            State::Decide => n.decide += 1,
            State::Error => n.errors += 1,
            State::Skipped => n.skipped += 1,
        }
        if !r.state.blocks() && r.state != State::Skipped {
            n.used += 1;
            n.total = n.total.saturating_add(r.total);
        }
    }
    n
}

/// The reason why the import cannot continue. `None` = it can.
pub fn blocker(n: &Counts) -> Option<String> {
    if n.errors + n.decide > 0 {
        let mut parts = Vec::new();
        if n.decide > 0 {
            parts.push(format!(
                "{} a decision",
                if n.decide == 1 {
                    "1 row needs".to_string()
                } else {
                    format!("{} rows need", n.decide)
                }
            ));
        }
        if n.errors > 0 {
            parts.push(format!(
                "{} an error",
                if n.errors == 1 {
                    "1 row has".to_string()
                } else {
                    format!("{} rows have", n.errors)
                }
            ));
        }
        return Some(format!(
            "{}. Correct or skip each of these rows before you continue.",
            parts.join(" and ")
        ));
    }
    (n.used == 0).then(|| "No row of the file is an item to import.".to_string())
}

/// The warning when the rows and the invoice total are different.
pub fn total_note(n: &Counts, invoice_total: Micros) -> String {
    if n.errors + n.decide > 0 {
        return String::new();
    }
    mismatch_text(n.total, invoice_total)
}

/// The lines for the purchase form. `Err` when one row is not resolved: then nothing goes to the form.
pub fn to_lines(rows: &[Checked], taxes: &[TaxRate]) -> Result<Vec<Line>, String> {
    if let Some(why) = blocker(&counts(rows)) {
        return Err(why);
    }
    let amount = |v: Micros| {
        if v > 0 {
            fmt_exact(v)
        } else {
            String::new()
        }
    };
    let mut out = Vec::new();
    for c in rows.iter().filter(|c| c.state != State::Skipped) {
        let p = c
            .product
            .clone()
            .ok_or_else(|| format!("Row {} has no product.", c.no))?;
        let mut line = Line {
            batch: c.batch.clone(),
            expiry: dates::fmt_date(&c.expiry),
            qty: fmt_qty(c.qty),
            free: if c.free > 0 {
                fmt_qty(c.free)
            } else {
                String::new()
            },
            rate: fmt_exact(c.rate),
            disc: if c.disc > 0 {
                fmt_bps(c.disc)
            } else {
                String::new()
            },
            mrp: amount(c.mrp),
            price: amount(c.price),
            ..Line::default()
        };
        line.set_product(p, taxes);
        out.push(line);
    }
    Ok(out)
}

/// A new product from a row, before the user completes it. The prices are for one base unit.
pub fn draft_product(name: &str, code: &str, hsn: &str) -> Product {
    let digits = code.chars().all(|c| c.is_ascii_digit());
    Product {
        name: name.to_string(),
        // A barcode has 8 to 14 digits. A different code is a code of the supplier, not of the shop.
        barcodes: if digits && (8..=14).contains(&code.len()) {
            vec![code.to_string()]
        } else {
            vec![]
        },
        hsn: hsn
            .chars()
            .filter(|c| c.is_ascii_digit())
            .collect::<String>(),
        is_active: true,
        ..Product::default()
    }
}

#[cfg(test)]
#[path = "rows_test.rs"]
mod tests;
