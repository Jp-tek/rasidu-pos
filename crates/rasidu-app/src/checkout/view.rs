//! Checkout view logic with no UI dependency: location badges, expiry state, savings,
//! frequent items, scan routing, and the inline line edit.

use chrono::NaiveDate;
use rasidu_api::*;

use crate::cart::Cart;
use crate::dates;
use crate::money::{fmt_qty, line_value, parse_discount, parse_qty};

/// Data of a `LocationBadge`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Badge {
    pub text: String,
    pub locked: bool,
    /// Old free rack text, not a mapped bin.
    pub muted: bool,
    /// Number of other bins. Example: "+1".
    pub more: String,
}

/// Badge for a product: the primary bin, or the old rack text, or nothing.
pub fn badge(locs: &[LocationRef], rack: &str) -> Badge {
    let first = locs.iter().find(|l| l.is_primary).or(locs.first());
    match first {
        Some(l) => Badge {
            text: format!("{} · {}", l.unit_short_code, l.bin_code),
            locked: l.is_locked,
            muted: false,
            more: if locs.len() > 1 {
                format!("+{}", locs.len() - 1)
            } else {
                String::new()
            },
        },
        None if !rack.trim().is_empty() => Badge {
            text: format!("Rack: {}", rack.trim()),
            muted: true,
            ..Badge::default()
        },
        None => Badge::default(),
    }
}

/// Expiry text and tone for a date (`YYYY-MM-DD`). Tone: 0 normal, 2 expired, 4 near expiry.
pub fn expiry_state(expiry: &str, today: NaiveDate, near_days: u32) -> (String, i32) {
    let Some(date) = dates::parse_iso(expiry) else {
        return (String::new(), 0);
    };
    let days = (date - today).num_days();
    let text = dates::fmt_date(expiry);
    if days < 0 {
        (format!("Expired {text}"), 2)
    } else if days <= near_days as i64 {
        (format!("Expires {text}"), 4)
    } else {
        (format!("Exp. {text}"), 0)
    }
}

/// The first expiry date of the lots that have stock. Empty = no date.
pub fn nearest_expiry(lots: &[Lot]) -> String {
    lots.iter()
        .filter(|l| l.qty > 0 && !l.expiry.is_empty())
        .map(|l| l.expiry.clone())
        .min()
        .unwrap_or_default()
}

/// Saving of one line against the MRP, with its discounts. A line without an MRP gives its discount.
pub fn line_saving(pl: &PricedLine) -> Micros {
    if pl.mrp > 0 {
        line_value(pl.mrp, pl.qty).saturating_sub(pl.total).max(0)
    } else {
        pl.discount.max(0)
    }
}

/// Total saving of the bill.
pub fn bill_saving(p: &CartPreview) -> Micros {
    p.lines
        .iter()
        .fold(0i64, |a, l| a.saturating_add(line_saving(l)))
}

/// Short label of a lot for the line editor. Example: "B123 · 31 Mar 2027 · 40 left".
pub fn lot_label(l: &Lot) -> String {
    let mut parts = Vec::new();
    if !l.batch_no.is_empty() {
        parts.push(l.batch_no.clone());
    }
    if !l.expiry.is_empty() {
        parts.push(dates::fmt_date(&l.expiry));
    }
    parts.push(format!("{} left", fmt_qty(l.qty)));
    parts.join(" · ")
}

/// Applies the values of the inline line editor.
/// `lot`: `None` = no change, `Some(None)` = automatic lot, `Some(Some(id))` = this lot.
pub fn apply_line_edit(
    cart: &mut Cart,
    key: &str,
    qty_text: &str,
    unit: &str,
    discount_text: &str,
    lot: Option<Option<Id>>,
) -> Result<(), String> {
    let qty = parse_qty(qty_text)
        .filter(|q| *q > 0)
        .ok_or("Enter a quantity larger than 0. Example: 2 or 0.5")?;
    let discount =
        parse_discount(discount_text).ok_or("Enter a discount such as 5% or 50, or no text.")?;
    let i = cart
        .lines
        .iter()
        .position(|l| l.key == key)
        .ok_or("The line is not in the bill now.")?;
    if !unit.is_empty() {
        cart.set_unit(i, unit);
    }
    if let Some(lot) = lot {
        cart.lines[i].lot_id = lot;
    }
    cart.lines[i].discount = discount;
    if !cart.set_display_qty(i, qty) {
        return Err("The quantity is not valid.".to_string());
    }
    Ok(())
}

/// What a text in the scan box is.
#[derive(Debug, Clone, PartialEq)]
pub enum ScanOutcome {
    /// A bin label (`LOC:...`). It never adds a product. `None` = no bin has this code.
    BinLabel(Option<Box<BinDetail>>),
    Products(ScanResult),
}

/// Reads the text of the scan box. A text with the bin label prefix goes to the bin lookup only.
pub fn resolve_scan(b: &dyn Backend, ctx: &Ctx, text: &str) -> ApiResult<ScanOutcome> {
    if crate::screens::locations::is_bin_scan(text) {
        return Ok(ScanOutcome::BinLabel(
            b.find_bin_by_scan(ctx, text.trim())?.map(Box::new),
        ));
    }
    Ok(ScanOutcome::Products(b.scan(ctx, text)?))
}

/// Reads the text of the scan box in a search mode. `All` is `resolve_scan`.
pub fn resolve_scan_mode(
    b: &dyn Backend,
    ctx: &Ctx,
    text: &str,
    mode: SearchMode,
) -> ApiResult<ScanOutcome> {
    if mode == SearchMode::All {
        return resolve_scan(b, ctx, text);
    }
    Ok(ScanOutcome::Products(b.scan_mode(ctx, text, mode)?))
}

/// The message for a bin label in the checkout.
pub fn bin_label_text(bin: Option<&BinDetail>) -> String {
    match bin {
        Some(d) => format!(
            "That is a bin label ({} · {}). No item was added.",
            d.unit_short_code, d.bin.code
        ),
        None => "That is a bin label, but no bin has this code. No item was added.".to_string(),
    }
}

/// What Enter does with a result when no list for the text is on the screen (a scanner sends the code
/// and Enter fast).
#[derive(Debug, Clone, PartialEq)]
pub enum DirectAdd {
    /// Add this product.
    Add(Box<Product>),
    /// The code is a code field value of one product and the barcode or SKU of another. Show the list.
    Choose,
    /// No product.
    NotFound,
}

/// The action of Enter for a result that the cashier did not see.
pub fn direct_add(r: &ScanResult) -> DirectAdd {
    if r.is_ambiguous() {
        return DirectAdd::Choose;
    }
    match r.products.first() {
        Some(p) => DirectAdd::Add(Box::new(p.clone())),
        None => DirectAdd::NotFound,
    }
}

/// The message when a scanned or typed code is the code field value of one product and the barcode or SKU
/// of a different product. The checkout shows the list and adds nothing.
pub fn ambiguous_scan_text(code: &str) -> String {
    format!("\"{code}\" matches more than one product. Select the product and press Enter.")
}

/// Frequent products for the empty bill: the top sellers of the last 30 days.
/// If the report is not available, the function counts the lines of the recent bills.
pub fn quick_products(b: &dyn Backend, ctx: &Ctx, today: NaiveDate, limit: usize) -> Vec<Product> {
    let from = dates::iso(today - chrono::Duration::days(30));
    let to = dates::iso(today);
    let mut out: Vec<Product> = Vec::new();
    let query = ReportQuery {
        key: "top_sellers".into(),
        from: from.clone(),
        to: to.clone(),
        store_id: Some(ctx.store_id.clone()),
        ..ReportQuery::default()
    };
    if let Ok(table) = b.run_report(ctx, &query) {
        for name in table.rows.iter().filter_map(|r| r.first()) {
            if out.len() >= limit {
                break;
            }
            let found = b.search_products(ctx, name, 5, 0).unwrap_or_default();
            if let Some(p) = found.into_iter().find(|p| p.name == *name && p.is_active) {
                if !out.iter().any(|x| x.id == p.id) {
                    out.push(p);
                }
            }
        }
    }
    if !out.is_empty() {
        return out;
    }
    // Fallback: count the products of the last bills.
    let mut counts: Vec<(Id, u32)> = Vec::new();
    for s in b.search_sales(ctx, "", &from, &to, 25).unwrap_or_default() {
        let Ok(sale) = b.sale(&s.id) else { continue };
        for l in &sale.preview.lines {
            match counts.iter_mut().find(|c| c.0 == l.product_id) {
                Some(c) => c.1 += 1,
                None => counts.push((l.product_id.clone(), 1)),
            }
        }
    }
    counts.sort_by_key(|c| std::cmp::Reverse(c.1));
    for (id, _) in counts.into_iter().take(limit) {
        if let Ok(p) = b.product(ctx, &id) {
            if p.is_active {
                out.push(p);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loc(short: &str, bin: &str, primary: bool, locked: bool) -> LocationRef {
        LocationRef {
            unit_short_code: short.into(),
            bin_code: bin.into(),
            is_primary: primary,
            is_locked: locked,
            ..LocationRef::default()
        }
    }

    #[test]
    fn badge_prefers_the_primary_bin() {
        let b = badge(
            &[
                loc("Cab 2", "A1", false, false),
                loc("Cab 1", "B3", true, true),
            ],
            "D1",
        );
        assert_eq!(
            b,
            Badge {
                text: "Cab 1 · B3".into(),
                locked: true,
                muted: false,
                more: "+1".into()
            }
        );
        assert_eq!(
            badge(&[], " D1 "),
            Badge {
                text: "Rack: D1".into(),
                muted: true,
                ..Badge::default()
            }
        );
        assert_eq!(badge(&[], ""), Badge::default());
    }

    #[test]
    fn expiry_states() {
        let today = NaiveDate::from_ymd_opt(2026, 11, 27).expect("date");
        assert_eq!(expiry_state("", today, 90), (String::new(), 0));
        assert_eq!(
            expiry_state("2026-11-01", today, 90),
            ("Expired 1 Nov 2026".to_string(), 2)
        );
        assert_eq!(expiry_state("2026-12-14", today, 90).1, 4);
        assert_eq!(
            expiry_state("2028-03-31", today, 90),
            ("Exp. 31 Mar 2028".to_string(), 0)
        );
    }

    #[test]
    fn savings_use_the_mrp() {
        let with_mrp = PricedLine {
            mrp: 120_000_000,
            qty: 2000,
            total: 200_000_000,
            discount: 10_000_000,
            ..PricedLine::default()
        };
        assert_eq!(line_saving(&with_mrp), 40_000_000);
        let no_mrp = PricedLine {
            qty: 1000,
            total: 90_000_000,
            discount: 10_000_000,
            ..PricedLine::default()
        };
        assert_eq!(line_saving(&no_mrp), 10_000_000);
        let above = PricedLine {
            mrp: 50_000_000,
            qty: 1000,
            total: 60_000_000,
            ..PricedLine::default()
        };
        assert_eq!(line_saving(&above), 0);
        let p = CartPreview {
            lines: vec![with_mrp, no_mrp, above],
            ..CartPreview::default()
        };
        assert_eq!(bill_saving(&p), 50_000_000);
    }

    #[test]
    fn line_edit_changes_the_cart() {
        let product = Product {
            id: "a".into(),
            name: "Dolo".into(),
            base_unit: "tab".into(),
            price: 2_000_000,
            conversions: vec![UnitConversion {
                unit: "strip".into(),
                base_qty: 15_000,
            }],
            ..Product::default()
        };
        let mut cart = Cart::default();
        cart.add_product(&product, 1000);
        let key = cart.lines[0].key.clone();
        apply_line_edit(
            &mut cart,
            &key,
            "2",
            "strip",
            "5%",
            Some(Some("lot-1".into())),
        )
        .expect("edit");
        assert_eq!(cart.lines[0].qty, 30_000);
        assert_eq!(cart.lines[0].discount, Discount::Percent(500));
        assert_eq!(cart.lines[0].lot_id.as_deref(), Some("lot-1"));
        apply_line_edit(&mut cart, &key, "3", "", "", Some(None)).expect("edit");
        assert_eq!(cart.lines[0].qty, 45_000);
        assert_eq!(cart.lines[0].discount, Discount::None);
        assert_eq!(cart.lines[0].lot_id, None);
        assert!(apply_line_edit(&mut cart, &key, "0", "", "", None).is_err());
        assert!(apply_line_edit(&mut cart, &key, "1", "", "abc", None).is_err());
        assert!(apply_line_edit(&mut cart, "missing", "1", "", "", None).is_err());
        // A failed edit does not change the line.
        assert_eq!(cart.lines[0].qty, 45_000);
    }

    #[test]
    fn lot_labels() {
        let l = Lot {
            batch_no: "B12".into(),
            expiry: "2027-03-31".into(),
            qty: 40_000,
            ..Lot::default()
        };
        assert_eq!(lot_label(&l), "B12 · 31 Mar 2027 · 40 left");
        assert_eq!(
            nearest_expiry(&[
                l.clone(),
                Lot {
                    expiry: "2026-12-01".into(),
                    qty: 0,
                    ..Lot::default()
                }
            ]),
            "2027-03-31"
        );
    }
}
