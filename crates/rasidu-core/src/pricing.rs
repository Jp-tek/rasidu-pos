//! The cart pricing engine. The preview and the posted sale use this code (SELL-13).
use crate::gst::split_inclusive;
use crate::money::{bps_of, line_amount, mul_div_round, round_bill};
use rasidu_api::{CartPreview, Discount, Id, Micros, Milli, Offer, PricedLine};

/// One cart line with all facts that the engine needs. The store fills it from the database.
#[derive(Debug, Clone, Default)]
pub struct LineIn {
    pub key: String,
    pub product_id: Id,
    pub lot_id: Id,
    pub name: String,
    pub hsn: String,
    pub batch_no: String,
    pub expiry: String,
    pub qty: Milli,
    pub unit: String,
    /// Base quantity of one `unit`, in milli. 0 = the base unit. Goes to `PricedLine::unit_qty`.
    pub unit_qty: Milli,
    /// Base unit of the product. Goes to `PricedLine::base_unit`.
    pub base_unit: String,
    pub mrp: Micros,
    /// Tax-inclusive price for one base unit, after price list resolution.
    pub unit_price: Micros,
    pub tax_rate_bps: u32,
    pub cess_bps: u32,
    pub category_id: Option<Id>,
    pub brand_id: Option<Id>,
    pub discount: Discount,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct CouponIn {
    pub code: String,
    pub discount: Discount,
    pub min_bill: Micros,
}

#[derive(Debug, Clone, Default)]
pub struct PricingInput {
    pub lines: Vec<LineIn>,
    pub bill_discount: Discount,
    pub coupon: Option<CouponIn>,
    pub offers: Vec<Offer>,
    /// Local date `YYYY-MM-DD` for offer validity.
    pub today: String,
    pub is_inter_state: bool,
    /// Composition dealer: no tax on the bill.
    pub is_composition: bool,
    pub rounding_step: Micros,
}

#[derive(Debug, Clone, Default)]
pub struct Priced {
    pub preview: CartPreview,
    /// Sum of the manual discounts (line and bill). The store checks it against the cashier limit.
    pub manual_discount: Micros,
    pub coupon_applied: bool,
}

/// Resolves the unit price: customer list, then store list, then lot price, then product price.
/// When MRP is enforced, the result is never above the MRP.
pub fn resolve_price(
    customer_list_price: Option<Micros>,
    store_list_price: Option<Micros>,
    lot_price: Micros,
    product_price: Micros,
    mrp: Micros,
    mrp_enforced: bool,
) -> Micros {
    let base = customer_list_price
        .or(store_list_price)
        .unwrap_or(if lot_price > 0 {
            lot_price
        } else {
            product_price
        });
    if mrp_enforced && mrp > 0 && base > mrp {
        mrp
    } else {
        base.max(0)
    }
}

fn discount_amount(discount: Discount, base: Micros) -> Micros {
    let d = match discount {
        Discount::None => 0,
        Discount::Percent(bps) => bps_of(base, bps.min(10_000)),
        Discount::Amount(a) => a,
    };
    d.clamp(0, base.max(0))
}

fn is_valid_on(offer: &Offer, today: &str) -> bool {
    let from = offer.valid_from.get(..10).unwrap_or(&offer.valid_from);
    let to = offer.valid_to.get(..10).unwrap_or(&offer.valid_to);
    offer.is_active && (from.is_empty() || from <= today) && (to.is_empty() || to >= today)
}

fn matches_line(offer: &Offer, line: &LineIn) -> bool {
    let id = offer.scope_id.as_deref();
    match offer.scope.as_str() {
        "PRODUCT" => id == Some(line.product_id.as_str()),
        "CATEGORY" => id.is_some() && id == line.category_id.as_deref(),
        "BRAND" => id.is_some() && id == line.brand_id.as_deref(),
        _ => false,
    }
}

/// Selects offers: the highest priority first. More offers apply only when all of them are stackable.
fn select(mut candidates: Vec<&Offer>) -> Vec<&Offer> {
    candidates.sort_by(|a, b| {
        b.priority
            .cmp(&a.priority)
            .then_with(|| a.name.cmp(&b.name))
    });
    let mut out: Vec<&Offer> = Vec::new();
    for o in candidates {
        match out.first() {
            None => out.push(o),
            Some(first) if first.is_stackable && o.is_stackable => out.push(o),
            Some(_) => {}
        }
    }
    out
}

/// Prices the cart. The function is pure: the same input gives the same output.
pub fn price_cart(input: &PricingInput) -> Priced {
    let today = input.today.as_str();
    let gross: Vec<Micros> = input
        .lines
        .iter()
        .map(|l| line_amount(l.unit_price, l.qty.max(0)))
        .collect();
    let subtotal: Micros = gross.iter().sum();
    let live: Vec<&Offer> = input
        .offers
        .iter()
        .filter(|o| is_valid_on(o, today) && subtotal >= o.min_bill)
        .collect();

    let mut manual_discount: Micros = 0;
    let mut applied_offers: Vec<String> = Vec::new();
    let mut nets: Vec<Micros> = Vec::with_capacity(gross.len());
    let mut line_offers: Vec<Vec<String>> = Vec::with_capacity(gross.len());

    // Step 1: line offers, then the manual line discount.
    for (line, &g) in input.lines.iter().zip(&gross) {
        let mut net = g;
        let mut names = Vec::new();
        for offer in select(
            live.iter()
                .copied()
                .filter(|o| matches_line(o, line))
                .collect(),
        ) {
            let d = match offer.kind.as_str() {
                "PERCENT" => bps_of(net, offer.value_bps.min(10_000)),
                "AMOUNT" => line_amount(offer.value_amount, line.qty),
                "BUY_X_GET_Y" => {
                    let group = offer.buy_qty + offer.get_qty;
                    if group > 0 && offer.get_qty > 0 && offer.buy_qty > 0 {
                        line_amount(line.unit_price, (line.qty / group) * offer.get_qty)
                    } else {
                        0
                    }
                }
                _ => 0,
            }
            .clamp(0, net);
            if d > 0 {
                net -= d;
                names.push(offer.name.clone());
                if !applied_offers.contains(&offer.name) {
                    applied_offers.push(offer.name.clone());
                }
            }
        }
        let manual = discount_amount(line.discount, net);
        manual_discount += manual;
        nets.push(net - manual);
        line_offers.push(names);
    }

    // Step 2: bill offers, the coupon, then the manual bill discount.
    let base: Micros = nets.iter().sum();
    let mut remaining = base;
    let bill_offers = select(live.iter().copied().filter(|o| o.scope == "BILL").collect());
    for offer in bill_offers {
        let d = match offer.kind.as_str() {
            "BILL_PERCENT" | "PERCENT" => bps_of(remaining, offer.value_bps.min(10_000)),
            "BILL_AMOUNT" | "AMOUNT" => offer.value_amount,
            _ => 0,
        }
        .clamp(0, remaining);
        if d > 0 {
            remaining -= d;
            applied_offers.push(offer.name.clone());
        }
    }
    let mut coupon_applied = false;
    if let Some(c) = &input.coupon {
        if subtotal >= c.min_bill {
            let d = discount_amount(c.discount, remaining);
            if d > 0 {
                remaining -= d;
                coupon_applied = true;
                applied_offers.push(format!("Coupon {}", c.code));
            }
        }
    }
    let manual_bill = discount_amount(input.bill_discount, remaining);
    manual_discount += manual_bill;
    remaining -= manual_bill;
    let bill_discount = base - remaining;

    // Step 3: divide the bill discount between the lines in the ratio of the line values. Then split the tax.
    let mut preview = CartPreview {
        is_inter_state: input.is_inter_state,
        applied_offers,
        ..CartPreview::default()
    };
    let mut cum_net: Micros = 0;
    let mut allocated: Micros = 0;
    for (i, line) in input.lines.iter().enumerate() {
        let net = nets[i];
        cum_net += net;
        let target = if base > 0 {
            mul_div_round(bill_discount, cum_net, base)
        } else {
            0
        };
        let share = (target - allocated).clamp(0, net);
        allocated += share;
        let total = net - share;
        let (rate, cess) = if input.is_composition {
            (0, 0)
        } else {
            (line.tax_rate_bps, line.cess_bps)
        };
        let split = split_inclusive(total, rate, cess, input.is_inter_state);
        preview.subtotal += gross[i];
        preview.discount_total += gross[i] - total;
        preview.taxable_total += split.taxable;
        preview.tax_total += split.tax_total();
        preview.lines.push(PricedLine {
            key: line.key.clone(),
            product_id: line.product_id.clone(),
            lot_id: line.lot_id.clone(),
            name: line.name.clone(),
            hsn: line.hsn.clone(),
            batch_no: line.batch_no.clone(),
            expiry: line.expiry.clone(),
            qty: line.qty,
            unit: line.unit.clone(),
            unit_qty: line.unit_qty,
            base_unit: line.base_unit.clone(),
            mrp: line.mrp,
            unit_price: line.unit_price,
            discount: gross[i] - total,
            taxable: split.taxable,
            tax_rate_bps: rate,
            cgst: split.cgst,
            sgst: split.sgst,
            igst: split.igst,
            cess: split.cess,
            total,
            offers: line_offers[i].clone(),
            warnings: line.warnings.clone(),
        });
    }
    let net_total = preview.subtotal - preview.discount_total;
    let (grand, round_off) = round_bill(net_total, input.rounding_step);
    preview.grand_total = grand;
    preview.round_off = round_off;
    preview.item_count = preview.lines.len() as u32;
    Priced {
        preview,
        manual_discount,
        coupon_applied,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(key: &str, product: &str, price: Micros, qty: Milli, rate: u32) -> LineIn {
        LineIn {
            key: key.into(),
            product_id: product.into(),
            unit_price: price,
            qty,
            tax_rate_bps: rate,
            category_id: Some("cat1".into()),
            ..LineIn::default()
        }
    }

    fn offer(name: &str, kind: &str, scope: &str, scope_id: Option<&str>) -> Offer {
        Offer {
            name: name.into(),
            kind: kind.into(),
            scope: scope.into(),
            scope_id: scope_id.map(Into::into),
            is_active: true,
            ..Offer::default()
        }
    }

    fn check_invariants(p: &CartPreview) {
        let mut sum = 0;
        for l in &p.lines {
            assert_eq!(l.taxable + l.cgst + l.sgst + l.igst + l.cess, l.total);
            assert!(l.total >= 0 && l.discount >= 0);
            sum += l.total;
        }
        assert_eq!(p.taxable_total + p.tax_total, sum);
        assert_eq!(p.subtotal - p.discount_total, sum);
        assert_eq!(p.grand_total, sum + p.round_off);
    }

    #[test]
    fn simple_cart() {
        let input = PricingInput {
            lines: vec![
                line("a", "p1", 118_000_000, 2000, 1800),
                line("b", "p2", 10_500_000, 1000, 500),
            ],
            rounding_step: 1_000_000,
            today: "2026-01-01".into(),
            ..PricingInput::default()
        };
        let p = price_cart(&input).preview;
        assert_eq!(p.subtotal, 246_500_000);
        assert_eq!(p.grand_total, 247_000_000);
        assert_eq!(p.round_off, 500_000);
        assert_eq!(p.lines[0].taxable, 200_000_000);
        assert_eq!(p.lines[0].cgst, 18_000_000);
        check_invariants(&p);
    }

    #[test]
    fn discounts_and_offers() {
        let mut ten = offer("Ten off", "PERCENT", "PRODUCT", Some("p1"));
        ten.value_bps = 1000;
        ten.priority = 5;
        let mut cat = offer("Cat 50", "PERCENT", "CATEGORY", Some("cat1"));
        cat.value_bps = 5000;
        cat.priority = 1;
        let mut b2g1 = offer("B2G1", "BUY_X_GET_Y", "PRODUCT", Some("p3"));
        b2g1.buy_qty = 2000;
        b2g1.get_qty = 1000;
        b2g1.priority = 9;
        let mut bill = offer("Bill 100", "BILL_AMOUNT", "BILL", None);
        bill.value_amount = 100_000_000;
        bill.min_bill = 10_000_000_000;
        let mut old = offer("Old", "PERCENT", "PRODUCT", Some("p1"));
        old.value_bps = 9000;
        old.priority = 99;
        old.valid_to = "2025-12-31".into();
        let mut l2 = line("b", "p3", 30_000_000, 7000, 500);
        l2.category_id = None;
        let mut input = PricingInput {
            lines: vec![line("a", "p1", 100_000_000, 1000, 1800), l2],
            offers: vec![ten, cat, b2g1, bill, old],
            today: "2026-01-01".into(),
            bill_discount: Discount::Percent(1000),
            ..PricingInput::default()
        };
        let r = price_cart(&input);
        let p = &r.preview;
        // Line a: only the highest priority offer applies (not stackable): 100 - 10 = 90.
        // Line b: 7 units, 2 free: 210 - 60 = 150. Bill discount 10 % of 240 = 24.
        assert_eq!(p.lines[0].offers, vec!["Ten off".to_string()]);
        assert_eq!(p.lines[1].offers, vec!["B2G1".to_string()]);
        assert_eq!(p.subtotal, 310_000_000);
        assert_eq!(p.grand_total, 216_000_000);
        assert_eq!(p.lines[0].total, 81_000_000);
        assert_eq!(p.lines[1].total, 135_000_000);
        assert_eq!(r.manual_discount, 24_000_000);
        check_invariants(p);

        input.coupon = Some(CouponIn {
            code: "NEW".into(),
            discount: Discount::Amount(40_000_000),
            min_bill: 0,
        });
        input.bill_discount = Discount::Amount(999_000_000_000);
        let r = price_cart(&input);
        assert!(r.coupon_applied);
        assert_eq!(r.preview.grand_total, 0);
        assert_eq!(r.manual_discount, 200_000_000);
        check_invariants(&r.preview);
    }

    #[test]
    fn stackable_offers_apply_together() {
        let mut a = offer("A", "PERCENT", "PRODUCT", Some("p1"));
        a.value_bps = 1000;
        a.is_stackable = true;
        a.priority = 2;
        let mut b = offer("B", "AMOUNT", "CATEGORY", Some("cat1"));
        b.value_amount = 5_000_000;
        b.is_stackable = true;
        let input = PricingInput {
            lines: vec![line("a", "p1", 100_000_000, 2000, 0)],
            offers: vec![a, b],
            ..PricingInput::default()
        };
        let p = price_cart(&input).preview;
        assert_eq!(p.lines[0].total, 170_000_000);
        assert_eq!(p.applied_offers.len(), 2);
    }

    #[test]
    fn composition_and_inter_state() {
        let mut input = PricingInput {
            lines: vec![line("a", "p1", 118_000_000, 1000, 1800)],
            is_composition: true,
            ..PricingInput::default()
        };
        let p = price_cart(&input).preview;
        assert_eq!((p.tax_total, p.taxable_total), (0, 118_000_000));
        input.is_composition = false;
        input.is_inter_state = true;
        let p = price_cart(&input).preview;
        assert_eq!((p.lines[0].igst, p.lines[0].cgst), (18_000_000, 0));
    }

    #[test]
    fn invariants_hold_for_many_carts() {
        let mut seed: i64 = 12_345;
        let mut next = |m: i64| {
            seed = (seed * 1_103_515_245 + 12_345) % 2_147_483_648;
            seed % m
        };
        for _ in 0..500 {
            let n = 1 + next(6);
            let lines: Vec<LineIn> = (0..n)
                .map(|i| {
                    let mut l = line(
                        &format!("k{i}"),
                        "p",
                        1 + next(999_999_999),
                        1 + next(12_000),
                        [0, 500, 1800, 4000][next(4) as usize],
                    );
                    l.cess_bps = if next(5) == 0 { 1200 } else { 0 };
                    l.discount = match next(3) {
                        0 => Discount::None,
                        1 => Discount::Percent(next(3000) as u32),
                        _ => Discount::Amount(next(50_000_000)),
                    };
                    l
                })
                .collect();
            let input = PricingInput {
                lines,
                bill_discount: if next(2) == 0 {
                    Discount::Percent(next(2500) as u32)
                } else {
                    Discount::Amount(next(90_000_000))
                },
                is_inter_state: next(2) == 0,
                rounding_step: [0, 1_000_000, 500_000][next(3) as usize],
                ..PricingInput::default()
            };
            check_invariants(&price_cart(&input).preview);
        }
    }

    #[test]
    fn price_resolution() {
        assert_eq!(resolve_price(Some(90), Some(95), 0, 100, 120, true), 90);
        assert_eq!(resolve_price(None, Some(95), 0, 100, 120, true), 95);
        assert_eq!(resolve_price(None, None, 98, 100, 120, true), 98);
        assert_eq!(resolve_price(None, None, 0, 100, 120, true), 100);
        assert_eq!(resolve_price(Some(150), None, 0, 100, 120, true), 120);
        assert_eq!(resolve_price(Some(150), None, 0, 100, 120, false), 150);
    }
}
