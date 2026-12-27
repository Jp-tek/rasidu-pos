//! Flow tests: whole shop flows against the real SQLite back end in a file.
//! They use the same controller functions as the screens.
//! Set `RASIDU_W2_OUT` to keep the output files for a manual check.

use std::path::{Path, PathBuf};

use rasidu_api::*;

use crate::cart::Cart;
use crate::prefs::Prefs;

struct Shop {
    b: rasidu_store::SqliteBackend,
    ctx: Ctx,
    store: Store,
    dir: PathBuf,
}

/// A fresh data directory. `RASIDU_W2_OUT` sets the parent. Without it, the system temp folder is the parent.
fn fresh_dir(name: &str) -> PathBuf {
    let base = std::env::var_os("RASIDU_W2_OUT")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("rasidu-flows"));
    let dir = base.join(format!("{name}-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&dir).expect("make dir");
    dir
}

fn shop(name: &str) -> Shop {
    let dir = fresh_dir(name);
    let b = rasidu_store::SqliteBackend::open(&dir.join("rasidu.db")).expect("open");
    let session = b
        .onboard(OnboardingInput {
            org_name: "Demo".into(),
            store: Store {
                name: "Main".into(),
                state_code: "36".into(),
                is_active: true,
                ..Store::default()
            },
            owner_name: "Asha".into(),
            owner_username: "owner".into(),
            owner_password: "secret1".into(),
            owner_pin: "1234".into(),
            load_demo_data: true,
            ..OnboardingInput::default()
        })
        .expect("onboard");
    let store = b.stores().expect("stores").remove(0);
    let register = b
        .registers(&store.id)
        .expect("registers")
        .into_iter()
        .next()
        .map(|r| r.id);
    let ctx = Ctx {
        user_id: session.user.id,
        store_id: store.id.clone(),
        register_id: register,
    };
    b.open_shift(&ctx, 500_000_000).expect("open shift");
    Shop { b, ctx, store, dir }
}

fn products(s: &Shop) -> Vec<Product> {
    s.b.search_products(&s.ctx, "", 100, 0)
        .expect("products")
        .into_iter()
        .filter(|p| p.schedule.is_empty() && p.stock >= 20_000 && p.price > 0)
        .collect()
}

fn cash(amount: Micros) -> Vec<PaymentInput> {
    vec![PaymentInput {
        mode: PaymentMode::Cash,
        amount,
        reference: String::new(),
    }]
}

/// Sells `qty` of a product. `edit` changes the cart input before the sale.
fn sell(
    s: &Shop,
    p: &Product,
    qty: Milli,
    edit: impl FnOnce(&mut CartInput),
    pay: impl FnOnce(&CartPreview) -> Vec<PaymentInput>,
    key: &str,
) -> Sale {
    let mut cart = Cart::default();
    cart.add_product(p, qty);
    let mut input = cart.to_input();
    edit(&mut input);
    let preview = s.b.preview_cart(&s.ctx, &input).expect("preview");
    assert!(preview.blockers.is_empty(), "{:?}", preview.blockers);
    s.b.complete_sale(&s.ctx, &input, pay(&preview), key)
        .expect("complete sale")
}

fn out_dir(s: &Shop) -> PathBuf {
    let d = s.dir.join("exports");
    std::fs::create_dir_all(&d).expect("exports dir");
    d
}

fn range() -> (&'static str, &'static str) {
    ("2000-01-01", "2099-12-31")
}

/// The sales that the export checks use: a B2C bill, a B2B bill with a buyer GSTIN,
/// an inter-state bill, and a return of part of the B2C bill.
fn export_sales(s: &Shop) -> (Sale, Sale, Sale, SaleReturn) {
    let ps = products(s);
    let b2c = sell(s, &ps[0], 3000, |_| {}, |p| cash(p.grand_total), "x-b2c");
    let b2b = sell(
        s,
        &ps[1],
        2000,
        |i| i.buyer_gstin = "29AABCU9603R1ZX".into(),
        |p| cash(p.grand_total),
        "x-b2b",
    );
    let inter = sell(
        s,
        &ps[2],
        4000,
        |i| {
            i.buyer_gstin = "27AAPFU0939F1ZV".into();
            i.place_of_supply = "27".into();
        },
        |p| cash(p.grand_total),
        "x-inter",
    );
    let ret =
        s.b.return_sale(
            &s.ctx,
            ReturnInput {
                sale_id: b2c.id.clone(),
                lines: vec![ReturnLineInput {
                    sale_line_key: b2c.preview.lines[0].key.clone(),
                    qty: 1000,
                    to_damage: false,
                }],
                refund_mode: PaymentMode::Cash,
                reason: "Wrong size".into(),
            },
        )
        .expect("return");
    (b2c, b2b, inter, ret)
}

fn rupees(m: Micros) -> f64 {
    m as f64 / 1_000_000.0
}

#[test]
fn exports_are_valid_and_agree_with_the_bills() {
    let s = shop("exports");
    let (b2c, b2b, inter, ret) = export_sales(&s);
    assert!(inter.preview.is_inter_state);
    assert!(inter.preview.lines[0].igst > 0);
    let (from, to) = range();
    let dir = out_dir(&s);

    // GSTR-1 JSON.
    let gstr1 = dir.join(crate::screens::reports::export_name("gstr1", "", from, to));
    s.b.export_gstr1_json(&s.ctx, from, to, &gstr1.display().to_string())
        .expect("gstr1");
    let text = std::fs::read_to_string(&gstr1).expect("read gstr1");
    let json: serde_json::Value = serde_json::from_str(&text).expect("gstr1 parses");
    println!(
        "GSTR1 = {}",
        serde_json::to_string_pretty(&json).expect("pretty")
    );
    for section in ["b2b", "b2cl", "b2cs", "cdnr", "cdnur", "hsn"] {
        assert!(json.get(section).is_some(), "missing section {section}");
    }
    let b2b_rows = json["b2b"].as_array().expect("b2b array");
    let gstins: Vec<&str> = b2b_rows.iter().filter_map(|r| r["ctin"].as_str()).collect();
    assert!(gstins.contains(&"29AABCU9603R1ZX"), "{gstins:?}");
    assert!(gstins.contains(&"27AAPFU0939F1ZV"), "{gstins:?}");
    // Totals: the taxable value of all sections equals the taxable value of the bills minus the return.
    let sum_txval = |v: &serde_json::Value, key: &str| -> f64 {
        fn walk(v: &serde_json::Value, key: &str, acc: &mut f64) {
            match v {
                serde_json::Value::Object(m) => {
                    for (k, x) in m {
                        if k == key {
                            *acc += x.as_f64().unwrap_or(0.0);
                        } else {
                            walk(x, key, acc);
                        }
                    }
                }
                serde_json::Value::Array(a) => a.iter().for_each(|x| walk(x, key, acc)),
                _ => {}
            }
        }
        let mut acc = 0.0;
        walk(v, key, &mut acc);
        acc
    };
    let b2b_tx = sum_txval(&json["b2b"], "txval");
    let want_b2b = rupees(b2b.preview.taxable_total + inter.preview.taxable_total);
    assert!(
        (b2b_tx - want_b2b).abs() < 0.02,
        "b2b txval {b2b_tx} vs {want_b2b}"
    );
    let b2cs_tx = sum_txval(&json["b2cs"], "txval");
    // The return of the B2C bill reduces the b2cs table. It is not a credit note row.
    let ret_taxable: Micros = ret.lines.iter().map(|l| l.taxable).sum();
    assert!(ret_taxable > 0);
    let want_b2cs = rupees(b2c.preview.taxable_total - ret_taxable);
    assert!(
        (b2cs_tx - want_b2cs).abs() < 0.02,
        "b2cs txval {b2cs_tx} vs {want_b2cs}"
    );
    assert_eq!(json["cdnr"].as_array().map(|a| a.len()), Some(0));
    assert_eq!(json["cdnur"].as_array().map(|a| a.len()), Some(0));
    assert!(ret.total > 0);
    // The HSN table is net of the return.
    let hsn_tx = sum_txval(&json["hsn"], "txval");
    let want_hsn = rupees(
        b2c.preview.taxable_total + b2b.preview.taxable_total + inter.preview.taxable_total
            - ret_taxable,
    );
    assert!(
        (hsn_tx - want_hsn).abs() < 0.03,
        "hsn txval {hsn_tx} vs {want_hsn}"
    );

    // GSTR-3B CSV.
    let gstr3b = dir.join(crate::screens::reports::export_name("gstr3b", "", from, to));
    s.b.export_gstr3b_csv(&s.ctx, from, to, &gstr3b.display().to_string())
        .expect("gstr3b");
    let csv = std::fs::read_to_string(&gstr3b).expect("read gstr3b");
    println!("GSTR3B =\n{csv}");
    assert!(csv.lines().count() >= 3, "{csv}");
    let header = csv.lines().next().unwrap_or_default().to_lowercase();
    assert!(
        header.contains("taxable") || header.contains("section"),
        "{header}"
    );
    assert_eq!(
        csv.lines().next().unwrap_or_default(),
        "Section,Description,Place of supply,Taxable value,IGST,CGST,SGST,Cess"
    );
    let row = csv
        .lines()
        .find(|l| l.starts_with("3.1(a)"))
        .expect("3.1(a) row");
    let cols: Vec<&str> = row.rsplitn(6, ',').collect();
    // From the right: cess, sgst, cgst, igst, taxable. The bills net of the return.
    let net_taxable = rupees(
        b2c.preview.taxable_total + b2b.preview.taxable_total + inter.preview.taxable_total
            - ret_taxable,
    );
    let got: f64 = cols[4].parse().expect("taxable number");
    assert!(
        (got - net_taxable).abs() < 0.03,
        "3.1(a) taxable {got} vs {net_taxable}"
    );
    let igst: f64 = cols[3].parse().expect("igst number");
    assert!(igst > 0.0, "the inter-state bill has IGST");

    // Tally XML.
    let tally = dir.join(crate::screens::reports::export_name("tally", "", from, to));
    s.b.export_tally_xml(&s.ctx, from, to, &tally.display().to_string())
        .expect("tally");
    let xml = std::fs::read_to_string(&tally).expect("read tally");
    println!("TALLY =\n{xml}");
    assert!(
        xml.starts_with("<?xml") || xml.starts_with("<ENVELOPE"),
        "{}",
        &xml[..40.min(xml.len())]
    );
    assert_eq!(
        xml.matches("<VOUCHER ").count(),
        4,
        "3 sales and 1 credit note"
    );
    assert_eq!(xml.matches("VCHTYPE=\"Credit Note\"").count(), 1);
    // Each voucher balances: the amounts add up to zero.
    for v in xml.split("<VOUCHER ").skip(1) {
        let body = v.split("</VOUCHER>").next().unwrap_or_default();
        let sum: f64 = body
            .split("<AMOUNT>")
            .skip(1)
            .filter_map(|a| a.split("</AMOUNT>").next())
            .map(|a| a.parse::<f64>().expect("amount number"))
            .sum();
        assert!(sum.abs() < 0.005, "voucher does not balance: {sum}\n{body}");
    }
    // The XML is well formed. xmllint checks it when the tool is on this computer.
    if let Ok(out) = std::process::Command::new("xmllint")
        .arg("--noout")
        .arg(&tally)
        .output()
    {
        assert!(
            out.status.success(),
            "xmllint: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // Report CSV.
    let report = dir.join(crate::screens::reports::export_name(
        "csv",
        "gst_by_rate",
        from,
        to,
    ));
    let q = ReportQuery {
        key: "gst_by_rate".into(),
        from: from.into(),
        to: to.into(),
        ..ReportQuery::default()
    };
    s.b.export_report_csv(&s.ctx, &q, &report.display().to_string())
        .expect("report csv");
    let csv = std::fs::read_to_string(&report).expect("read report");
    println!("REPORT CSV =\n{csv}");
    let table = s.b.run_report(&s.ctx, &q).expect("report");
    let header: Vec<String> = table.columns.iter().map(|c| c.title.clone()).collect();
    assert!(
        csv.starts_with('\u{feff}'),
        "the file starts with a byte order mark for Excel"
    );
    let csv = csv.trim_start_matches('\u{feff}').to_string();
    assert_eq!(
        csv.lines().next().unwrap_or_default().replace('"', ""),
        header.join(",")
    );
    assert!(!table.totals.is_empty());
    assert_eq!(
        csv.lines().count(),
        table.rows.len() + 1 + usize::from(!table.totals.is_empty())
    );
    // Sales by day: net of the return.
    let q = ReportQuery {
        key: "sales_by_day".into(),
        from: from.into(),
        to: to.into(),
        ..ReportQuery::default()
    };
    let t = s.b.run_report(&s.ctx, &q).expect("sales by day");
    println!("SALES BY DAY = {t:?}");
    let _ = Path::new(&dir);
    let _ = (&s.store, &Prefs::default());
}

// ---------- Offers, price lists, coupons, vouchers, loyalty ----------

use crate::screens::offers::{
    build_coupon, build_loyalty, build_offer, check_item_price, CouponText, OfferText,
};

fn near(a: Micros, b: Micros) -> bool {
    (a - b).abs() <= 10_000
}

fn offer_for(s: &Shop, p: &Product, kind: &str, value: &str, active: bool) -> Offer {
    let t = OfferText {
        name: format!("T {kind}"),
        scope: "Product".into(),
        kind: kind.into(),
        target_id: p.id.clone(),
        value: value.into(),
        buy: "2".into(),
        get: "1".into(),
        priority: "0".into(),
        active,
        ..OfferText::default()
    };
    s.b.save_offer(
        &s.ctx,
        build_offer(&t, &Offer::default()).expect("valid offer"),
    )
    .expect("save offer")
}

fn preview_of(s: &Shop, p: &Product, qty: Milli, edit: impl FnOnce(&mut CartInput)) -> CartPreview {
    let mut cart = Cart::default();
    cart.add_product(p, qty);
    let mut input = cart.to_input();
    edit(&mut input);
    s.b.preview_cart(&s.ctx, &input).expect("preview")
}

#[test]
fn offers_of_each_kind_change_the_bill_and_stop_when_paused() {
    let s = shop("offers");
    let ps = products(&s);
    let base = preview_of(&s, &ps[0], 4000, |_| {});
    assert_eq!(base.discount_total, 0);
    let gross = ps[0].price * 4;

    // Percent: 10% of the line.
    let mut o = offer_for(&s, &ps[0], "Percent", "10%", true);
    let p = preview_of(&s, &ps[0], 4000, |_| {});
    println!("PERCENT discount {} of {}", p.discount_total, gross);
    assert!(
        near(p.discount_total, gross / 10),
        "{} vs {}",
        p.discount_total,
        gross / 10
    );
    // Edit to 20%, then pause.
    let t = OfferText {
        name: o.name.clone(),
        scope: "Product".into(),
        kind: "Percent".into(),
        target_id: ps[0].id.clone(),
        value: "20%".into(),
        priority: "0".into(),
        active: true,
        ..OfferText::default()
    };
    o =
        s.b.save_offer(&s.ctx, build_offer(&t, &o).expect("valid"))
            .expect("edit");
    let p = preview_of(&s, &ps[0], 4000, |_| {});
    assert!(
        near(p.discount_total, gross / 5),
        "{} vs {}",
        p.discount_total,
        gross / 5
    );
    let t = OfferText { active: false, ..t };
    o =
        s.b.save_offer(&s.ctx, build_offer(&t, &o).expect("valid"))
            .expect("pause");
    assert!(!o.is_active);
    assert_eq!(preview_of(&s, &ps[0], 4000, |_| {}).discount_total, 0);

    // Amount: 15 rupees off each unit... the offer is an amount off the line.
    let o = offer_for(&s, &ps[1], "Amount", "15", true);
    let p = preview_of(&s, &ps[1], 2000, |_| {});
    println!("AMOUNT discount {}", p.discount_total);
    assert!(
        p.discount_total > 0 && p.discount_total <= 30_000_000,
        "{}",
        p.discount_total
    );
    // Pause.
    let t = OfferText {
        name: o.name.clone(),
        scope: "Product".into(),
        kind: "Amount".into(),
        target_id: ps[1].id.clone(),
        value: "15".into(),
        priority: "0".into(),
        active: false,
        ..OfferText::default()
    };
    s.b.save_offer(&s.ctx, build_offer(&t, &o).expect("valid"))
        .expect("pause");
    assert_eq!(preview_of(&s, &ps[1], 2000, |_| {}).discount_total, 0);

    // Buy 2 get 1: 3 units, one is free.
    let o = offer_for(&s, &ps[2], "Buy X get Y", "", true);
    let p = preview_of(&s, &ps[2], 3000, |_| {});
    println!(
        "BUY2GET1 discount {} unit {}",
        p.discount_total, ps[2].price
    );
    assert!(
        near(p.discount_total, ps[2].price),
        "{} vs {}",
        p.discount_total,
        ps[2].price
    );
    let t = OfferText {
        name: o.name.clone(),
        scope: "Product".into(),
        kind: "Buy X get Y".into(),
        target_id: ps[2].id.clone(),
        buy: "2".into(),
        get: "1".into(),
        priority: "0".into(),
        active: false,
        ..OfferText::default()
    };
    s.b.save_offer(&s.ctx, build_offer(&t, &o).expect("valid"))
        .expect("pause");
    assert_eq!(preview_of(&s, &ps[2], 3000, |_| {}).discount_total, 0);

    // Bill percent with a minimum bill.
    let t = OfferText {
        name: "Bill 5%".into(),
        scope: "Whole bill".into(),
        kind: "Percent".into(),
        value: "5%".into(),
        min_bill: "100000".into(),
        priority: "0".into(),
        active: true,
        ..OfferText::default()
    };
    let bo =
        s.b.save_offer(&s.ctx, build_offer(&t, &Offer::default()).expect("valid"))
            .expect("bill offer");
    assert_eq!(bo.kind, "BILL_PERCENT");
    assert_eq!(
        preview_of(&s, &ps[3], 1000, |_| {}).discount_total,
        0,
        "below the minimum bill"
    );
    let t0 = OfferText {
        min_bill: "10".into(),
        ..t.clone()
    };
    let bo =
        s.b.save_offer(&s.ctx, build_offer(&t0, &bo).expect("valid"))
            .expect("edit");
    let p = preview_of(&s, &ps[3], 1000, |_| {});
    assert!(
        near(p.discount_total, ps[3].price / 20),
        "{} vs {}",
        p.discount_total,
        ps[3].price / 20
    );
    let t1 = OfferText {
        active: false,
        ..t0
    };
    s.b.save_offer(&s.ctx, build_offer(&t1, &bo).expect("valid"))
        .expect("pause");
    assert_eq!(preview_of(&s, &ps[3], 1000, |_| {}).discount_total, 0);

    // Bill amount.
    let t = OfferText {
        name: "Bill 7 off".into(),
        scope: "Whole bill".into(),
        kind: "Amount".into(),
        value: "7".into(),
        priority: "0".into(),
        active: true,
        ..OfferText::default()
    };
    let bo =
        s.b.save_offer(&s.ctx, build_offer(&t, &Offer::default()).expect("valid"))
            .expect("bill amount");
    assert_eq!(bo.kind, "BILL_AMOUNT");
    let p = preview_of(&s, &ps[3], 1000, |_| {});
    assert!(near(p.discount_total, 7_000_000), "{}", p.discount_total);
}

#[test]
fn price_list_prices_the_customer_and_the_mrp_cap_holds() {
    let s = shop("pricelist");
    let ps = products(&s);
    let p = ps
        .iter()
        .find(|p| p.mrp > 0 && p.price > 2_000_000)
        .expect("product with MRP");
    let list =
        s.b.save_price_list(
            &s.ctx,
            PriceList {
                name: "Wholesale".into(),
                is_active: true,
                ..PriceList::default()
            },
        )
        .expect("list");
    let e = check_item_price(&crate::money::fmt_money(p.mrp + 1_000_000), p.mrp).expect_err("cap");
    assert!(e.contains("MRP"), "{e}");
    let err =
        s.b.set_price_list_item(&s.ctx, &list.id, &p.id, Some(p.mrp + 1_000_000))
            .expect_err("back end cap");
    assert!(crate::app::err_text(&err).contains("MRP"), "{err:?}");
    let list_price = (p.price * 8 / 10) / 1_000_000 * 1_000_000;
    s.b.set_price_list_item(&s.ctx, &list.id, &p.id, Some(list_price))
        .expect("set");
    let cust =
        s.b.save_customer(
            &s.ctx,
            Customer {
                name: "Ravi Traders".into(),
                phone: "9876543210".into(),
                state_code: "36".into(),
                price_list_id: Some(list.id.clone()),
                ..Customer::default()
            },
        )
        .expect("customer");
    let line_price =
        |c: Option<Id>| preview_of(&s, p, 1000, |i| i.customer_id = c).lines[0].unit_price;
    assert_eq!(line_price(None), p.price);
    assert_eq!(
        line_price(Some(cust.id)),
        list_price,
        "the price list price applies to the customer"
    );
}

#[test]
fn coupon_and_gift_voucher_work_in_checkout() {
    let s = shop("coupon");
    let ps = products(&s);
    let p = ps.iter().find(|p| p.price >= 50_000_000).unwrap_or(&ps[0]);
    let c = build_coupon(
        &CouponText {
            code: "diwali10".into(),
            discount: "10%".into(),
            min_bill: "0".into(),
            max_uses: "1".into(),
            active: true,
            ..CouponText::default()
        },
        &Coupon::default(),
    )
    .expect("coupon form");
    s.b.save_coupon(&s.ctx, c).expect("save coupon");
    let plain = preview_of(&s, p, 2000, |_| {});
    let with = preview_of(&s, p, 2000, |i| i.coupon_code = "DIWALI10".into());
    println!(
        "COUPON plain {} with {}",
        plain.grand_total, with.grand_total
    );
    assert!(with.discount_total > 0 && with.grand_total < plain.grand_total);
    assert!(
        near(with.discount_total, plain.subtotal / 10),
        "{} vs {}",
        with.discount_total,
        plain.subtotal / 10
    );
    // The coupon has one use. The first sale uses it. The second sale gets no discount or a blocker.
    let sale = sell(
        &s,
        p,
        2000,
        |i| i.coupon_code = "DIWALI10".into(),
        |pv| cash(pv.grand_total),
        "cp-1",
    );
    assert!(sale.preview.discount_total > 0);
    let used =
        s.b.coupons()
            .expect("coupons")
            .into_iter()
            .find(|c| c.code == "DIWALI10")
            .expect("coupon");
    assert_eq!(used.used, 1);
    let again = preview_of(&s, p, 2000, |i| i.coupon_code = "DIWALI10".into());
    assert!(
        again.discount_total == 0 || !again.blockers.is_empty(),
        "a used coupon must not give a discount: {again:?}"
    );

    // Gift voucher: issue 500, pay a bill part with it, the balance falls.
    let v =
        s.b.issue_gift_voucher(&s.ctx, "GV-500", 500_000_000)
            .expect("issue");
    assert_eq!(v.balance, 500_000_000);
    let big = ps.iter().max_by_key(|p| p.price).expect("product");
    let pv = preview_of(&s, big, 1000, |_| {});
    let part = pv.grand_total.min(300_000_000);
    let rest = pv.grand_total - part;
    let mut pay = vec![PaymentInput {
        mode: PaymentMode::Voucher,
        amount: part,
        reference: "GV-500".into(),
    }];
    if rest > 0 {
        pay.push(PaymentInput {
            mode: PaymentMode::Cash,
            amount: rest,
            reference: String::new(),
        });
    }
    let sale = sell(&s, big, 1000, |_| {}, |_| pay, "gv-1");
    assert!(sale
        .payments
        .iter()
        .any(|p| p.mode == PaymentMode::Voucher && p.amount == part));
    let v =
        s.b.gift_vouchers()
            .expect("vouchers")
            .into_iter()
            .find(|v| v.code == "GV-500")
            .expect("voucher");
    assert_eq!(v.balance, 500_000_000 - part);
    // A payment above the balance fails.
    let mut cart = Cart::default();
    cart.add_product(big, 2000);
    let input = cart.to_input();
    let total =
        s.b.preview_cart(&s.ctx, &input)
            .expect("preview")
            .grand_total;
    let over = s.b.complete_sale(
        &s.ctx,
        &input,
        vec![PaymentInput {
            mode: PaymentMode::Voucher,
            amount: total,
            reference: "GV-500".into(),
        }],
        "gv-2",
    );
    assert!(over.is_err(), "the voucher balance is not enough");
}

#[test]
fn loyalty_earns_redeems_and_reverses_on_return() {
    let s = shop("loyalty");
    let ps = products(&s);
    let p = ps.iter().max_by_key(|p| p.price).expect("product");
    let l = build_loyalty(true, "5", "1", "10").expect("loyalty form");
    s.b.save_loyalty_settings(&s.ctx, l).expect("save loyalty");
    let cust =
        s.b.save_customer(
            &s.ctx,
            Customer {
                name: "Meena".into(),
                phone: "9000011111".into(),
                state_code: "36".into(),
                ..Customer::default()
            },
        )
        .expect("customer");
    let points = |s: &Shop| s.b.customer(&cust.id).expect("customer").loyalty_points;
    assert_eq!(points(&s), 0);

    // Earn: 5 points for each 100 rupees.
    let sale = sell(
        &s,
        p,
        2000,
        |i| i.customer_id = Some(cust.id.clone()),
        |pv| cash(pv.grand_total),
        "ly-1",
    );
    let total = sale.preview.grand_total;
    let earned = total / 1_000_000 * 5 / 100;
    println!(
        "LOYALTY total {} earned {} have {}",
        rupees(total),
        earned,
        points(&s)
    );
    assert_eq!(points(&s), earned);
    assert!(earned >= 10, "the test needs 10 points or more");

    // Redeem 10 points (10 rupees).
    let sale2 = sell(
        &s,
        p,
        1000,
        |i| i.customer_id = Some(cust.id.clone()),
        |pv| {
            vec![
                PaymentInput {
                    mode: PaymentMode::Loyalty,
                    amount: 10_000_000,
                    reference: String::new(),
                },
                PaymentInput {
                    mode: PaymentMode::Cash,
                    amount: pv.grand_total - 10_000_000,
                    reference: String::new(),
                },
            ]
        },
        "ly-2",
    );
    let earn2 = (sale2.preview.grand_total - 10_000_000) / 1_000_000 * 5 / 100;
    assert_eq!(
        points(&s),
        earned - 10 + earn2,
        "redeem 10, earn on the cash part only"
    );

    // Return of the first bill takes the earned points back in proportion.
    let before = points(&s);
    s.b.return_sale(
        &s.ctx,
        ReturnInput {
            sale_id: sale.id.clone(),
            lines: vec![ReturnLineInput {
                sale_line_key: sale.preview.lines[0].key.clone(),
                qty: 2000,
                to_damage: false,
            }],
            refund_mode: PaymentMode::Cash,
            reason: "Not wanted".into(),
        },
    )
    .expect("return");
    assert_eq!(
        points(&s),
        before - earned,
        "a full return reverses all the points"
    );
    assert!(s.b.integrity_check().expect("integrity").is_empty());
}

// ---------- Printing without a printer ----------

#[test]
fn printing_without_a_printer_writes_files() {
    let s = shop("print");
    let ps = products(&s);
    let sale = sell(&s, &ps[0], 2000, |_| {}, |p| cash(p.grand_total), "pr-1");
    let settings = s.b.settings().expect("settings");
    let prefs = Prefs::default();

    let msg = crate::print_wiring::print_sale(&s.dir, &prefs, &sale, &settings, Some(&s.store))
        .expect("print sale");
    assert!(msg.contains("No printer is set"), "{msg}");
    let receipts = s.dir.join("receipts");
    let files: Vec<_> = std::fs::read_dir(&receipts)
        .expect("receipts")
        .flatten()
        .collect();
    assert_eq!(files.len(), 1);
    let text = std::fs::read_to_string(files[0].path()).expect("read receipt");
    println!("RECEIPT =\n{text}");
    assert!(text.contains(&sale.bill_no), "{text}");
    assert!(
        text.contains(&ps[0].name[..ps[0].name.len().min(10)]),
        "{text}"
    );
    assert!(text.to_lowercase().contains("total"), "{text}");

    // Z-report of the open shift.
    let shift =
        s.b.current_shift(&s.ctx)
            .expect("shift")
            .expect("open shift");
    let msg =
        crate::print_wiring::print_z(&s.dir, &prefs, &shift, Some(&s.store), "Org", "Thank you")
            .expect("print z");
    assert!(msg.contains("No printer is set"), "{msg}");
    let z = std::fs::read_dir(&receipts)
        .expect("dir")
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("z-report"))
        })
        .expect("z file");
    let ztext = std::fs::read_to_string(z).expect("read z");
    println!("Z =\n{ztext}");
    assert!(
        ztext.contains("Main") && ztext.to_lowercase().contains("cash"),
        "{ztext}"
    );

    // Labels to a file target: TSPL and ZPL.
    let tspl = s.dir.join("label.tspl");
    let lp = Prefs {
        label_printer: tspl.display().to_string(),
        label_lang: "TSPL".into(),
        ..Prefs::default()
    };
    crate::print_wiring::print_label(&s.dir, &lp, &ps[0], 3).expect("tspl");
    let t = std::fs::read_to_string(&tspl).expect("read tspl");
    println!("TSPL =\n{t}");
    assert!(t.contains("BARCODE") && t.contains("PRINT"), "{t}");
    let zpl = s.dir.join("label.zpl");
    let lp = Prefs {
        label_printer: zpl.display().to_string(),
        label_lang: "ZPL".into(),
        ..Prefs::default()
    };
    crate::print_wiring::print_label(&s.dir, &lp, &ps[0], 2).expect("zpl");
    let t = std::fs::read_to_string(&zpl).expect("read zpl");
    println!("ZPL =\n{t}");
    assert!(t.contains("^XA") && t.contains("^XZ"), "{t}");

    // A4 invoice HTML. The test does not open a browser.
    let doc = crate::print_wiring::receipt_doc(&sale, &settings, Some(&s.store));
    let html = rasidu_devices::render_invoice_html(&doc);
    let path = s.dir.join("invoice.html");
    std::fs::write(&path, &html).expect("write html");
    println!("HTML =\n{html}");
    assert!(
        html.contains("<html") && html.contains(&sale.bill_no) && html.contains("</html>"),
        "{html}"
    );
}

// ---------- Default sell unit ----------

#[test]
fn pack_unit_first_sells_one_strip_and_prints_it() {
    let s = shop("sell-unit");
    let mut settings = s.b.settings().expect("settings");
    settings.start_in_pack_unit = true;
    s.b.save_settings(&s.ctx, settings.clone())
        .expect("save settings");
    // A demo product with stock gets a pack unit: 1 strip = 10 base units.
    let mut p = products(&s).remove(0);
    p.conversions = vec![UnitConversion {
        unit: "strip".into(),
        base_qty: 10_000,
    }];
    let p = s.b.save_product(&s.ctx, p).expect("save product");
    assert_eq!(p.default_unit, "");
    let before = p.stock;
    // A scan adds 1 strip = 10 tablets.
    let mut cart = Cart::default();
    crate::checkout::add_to_cart(&mut cart, &p, 1000, settings.start_in_pack_unit);
    assert_eq!(
        (cart.lines[0].unit.as_str(), cart.lines[0].qty),
        ("strip", 10_000)
    );
    let input = cart.to_input();
    let preview = s.b.preview_cart(&s.ctx, &input).expect("preview");
    assert!(preview.blockers.is_empty(), "{:?}", preview.blockers);
    let line = &preview.lines[0];
    assert_eq!((line.shown_qty(), line.shown_unit()), (1000, "strip"));
    assert_eq!(line.total, crate::money::line_value(p.price, 10_000));
    let sale =
        s.b.complete_sale(&s.ctx, &input, cash(preview.grand_total), "unit-1")
            .expect("complete sale");
    assert_eq!(sale.preview.lines[0].qty, 10_000);
    assert_eq!(sale.preview.lines[0].unit, "strip");
    assert_eq!(
        s.b.product(&s.ctx, &p.id).expect("product").stock,
        before - 10_000
    );
    // The receipt shows 1 strip at the strip price, not "10 strip".
    let doc = crate::print_wiring::receipt_doc(&sale, &settings, Some(&s.store));
    assert_eq!(doc.lines[0].qty_milli, 1000);
    assert_eq!(doc.lines[0].unit, "strip");
    assert_eq!(doc.lines[0].unit_price, p.price * 10);
    let text = rasidu_devices::render_receipt_text(&doc, rasidu_devices::PaperWidth::Mm80);
    assert!(text.contains("1 strip"), "{text}");
    assert!(!text.contains("10 strip"), "{text}");
}

// ---------- Crash restore ----------

#[test]
fn saved_cart_returns_after_a_restart() {
    let s = shop("cart");
    let ps = products(&s);
    let mut cart = Cart::default();
    cart.add_product(&ps[0], 2000);
    cart.add_product(&ps[1], 1000);
    crate::cart::save_cart(&s.dir, &s.ctx.store_id, &s.ctx.user_id, &cart);
    assert!(s.dir.join("cart.json").exists());
    let back = crate::cart::load_cart(&s.dir, &s.ctx.store_id).expect("restored");
    assert_eq!(back, cart);
    assert!(crate::cart::load_cart(&s.dir, &"other-store".to_string()).is_none());
    crate::cart::save_cart(&s.dir, &s.ctx.store_id, &s.ctx.user_id, &Cart::default());
    assert!(
        !s.dir.join("cart.json").exists(),
        "an empty cart removes the file"
    );
}

// ---------- Backup ----------

#[test]
fn backup_file_opens_as_a_database() {
    let s = shop("backup");
    let ps = products(&s);
    let sale = sell(&s, &ps[0], 2000, |_| {}, |p| cash(p.grand_total), "bk-1");
    let target = s.dir.join("backups").join("copy.db");
    std::fs::create_dir_all(target.parent().expect("parent")).expect("dir");
    s.b.backup_to(&s.ctx, &target.display().to_string())
        .expect("backup");
    assert!(target.metadata().expect("meta").len() > 0);

    let dir2 = fresh_dir("backup-restore");
    std::fs::copy(&target, dir2.join("rasidu.db")).expect("copy");
    let b2 = rasidu_store::SqliteBackend::open(&dir2.join("rasidu.db")).expect("open copy");
    assert!(b2.integrity_check().expect("integrity").is_empty());
    assert!(b2.is_onboarded().expect("onboarded"));
    let got = b2.sale(&sale.id).expect("the sale is in the backup");
    assert_eq!(got.bill_no, sale.bill_no);
    assert_eq!(got.preview.grand_total, sale.preview.grand_total);
    b2.login("owner", "secret1").expect("login on the copy");
}

// ---------- Sync to PostgreSQL (needs a container; see docs/SYNC.md) ----------

/// Runs `psql` inside the container named by `RASIDU_W2_PG_CONTAINER` and gives the output.
fn psql(container: &str, sql: &str) -> String {
    let out = std::process::Command::new("docker")
        .args([
            "exec", container, "psql", "-U", "postgres", "-d", "rasidu", "-At", "-c", sql,
        ])
        .output()
        .expect("run docker");
    assert!(
        out.status.success(),
        "psql: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

#[test]
#[ignore = "needs a PostgreSQL container: set RASIDU_W2_PG_URL and RASIDU_W2_PG_CONTAINER"]
fn sync_to_postgres_pushes_new_rows() {
    let (Ok(url), Ok(container)) = (
        std::env::var("RASIDU_W2_PG_URL"),
        std::env::var("RASIDU_W2_PG_CONTAINER"),
    ) else {
        return;
    };
    let s = shop("sync");
    let ps = products(&s);
    let engine =
        rasidu_sync::SyncEngine::open(&s.dir.join("rasidu.db"), &s.dir.join("rasidu-sync.db"))
            .expect("engine");

    // The form check of the Settings screen builds the connection.
    let text = crate::screens::settings::SyncText {
        name: "Test PG".into(),
        db: "PostgreSQL".into(),
        url,
        mode: "Minutes".into(),
        every: "5".into(),
        consent: true,
        enabled: true,
        ..Default::default()
    };
    let conn =
        crate::screens::settings::check_sync(&text, SyncConnection::default()).expect("valid form");
    assert_eq!(conn.schedule, SyncSchedule::EveryMinutes(5));
    let msg = engine
        .test_connection(conn.kind, &conn.url)
        .expect("test connection");
    println!("TEST = {msg}");
    let saved = engine.save_connection(conn).expect("save connection");
    assert!(
        saved.url.contains("****"),
        "the password is masked: {}",
        saved.url
    );

    let r1 = engine.sync_now(&saved.id).expect("sync now");
    println!("SYNC 1 = {r1:?}");
    assert!(r1.is_ok && r1.pushed > 0, "{r1:?}");
    // The engine makes a remote table when the first row of the entity arrives.
    let sales_before = psql(&container, "SELECT to_regclass('rasidu_sale') IS NULL");
    let products_n = psql(&container, "SELECT count(*) FROM rasidu_product");
    println!("rasidu_sale = {sales_before}, rasidu_product = {products_n}");
    assert_eq!(sales_before, "t", "no sale yet, so no sale table");
    assert!(products_n.parse::<i64>().expect("number") > 0);

    let sale = sell(&s, &ps[0], 2000, |_| {}, |p| cash(p.grand_total), "sy-1");
    let r2 = engine.sync_now(&saved.id).expect("sync again");
    println!("SYNC 2 = {r2:?}");
    assert!(r2.is_ok && r2.pushed > 0);
    assert_eq!(psql(&container, "SELECT count(*) FROM rasidu_sale"), "1");
    let bill = psql(&container, "SELECT data->>'bill_no' FROM rasidu_sale");
    assert_eq!(bill, sale.bill_no);
    // A second run without a change pushes nothing.
    let r3 = engine.sync_now(&saved.id).expect("sync idle");
    assert!(r3.is_ok && r3.pushed == 0, "{r3:?}");
    let history = engine.history(&saved.id, 10).expect("history");
    println!("HISTORY = {history:?}");
    assert!(history.len() >= 3 && history.iter().all(|h| h.is_ok));
    engine.remove_connection(&saved.id).expect("remove");
}

/// Custom fields: a field, a product with a value, the list column and the filter, and the pick chip.
#[test]
fn custom_field_flows_from_settings_to_checkout() {
    let s = shop("custom-fields");
    let def = CustomFieldDef {
        label: "Colour".into(),
        searchable: true,
        show_in_pick: true,
        show_in_list: true,
        is_active: true,
        ..CustomFieldDef::default()
    };
    let def = s.b.create_custom_field(&s.ctx, def).expect("create field");
    assert_eq!(def.key, "custom.colour");
    // The product editor saves the product and the value in one call.
    let p =
        s.b.search_products(&s.ctx, "", 1, 0)
            .expect("products")
            .remove(0);
    let input = crate::screens::products::CfEdit {
        def: def.clone(),
        orig: String::new(),
        text: " Ruby Red ".into(),
        error: String::new(),
    };
    let values = vec![input.input().expect("a change")];
    let (_, saved) =
        s.b.save_product_with_custom(&s.ctx, p.clone(), values)
            .expect("save");
    assert_eq!(
        saved
            .iter()
            .find(|v| v.field_id == def.id)
            .map(|v| v.value.as_str()),
        Some("Ruby Red")
    );
    // Products list: the column and the filter.
    let cols = crate::screens::products_bulk::list_columns(std::slice::from_ref(&def));
    let values =
        s.b.custom_values_for_products(vec![p.id.clone()], vec![def.id.clone()])
            .expect("values");
    assert_eq!(
        crate::screens::products_bulk::column_values(&cols, &values[0].1),
        vec!["Ruby Red".to_string()]
    );
    let filter = ProductFilter {
        custom: crate::screens::products_bulk::parse_filter(
            &format!("{}|contains", def.id),
            "ruby",
        ),
        include_inactive: true,
        ..ProductFilter::default()
    };
    let (found, total) =
        s.b.search_products_filtered(&s.ctx, "", &filter, 50, 0)
            .expect("filter");
    assert_eq!(total, 1);
    assert_eq!(found[0].id, p.id);
    // Checkout: the search finds the product by the value, and the chip names the match.
    let chips =
        s.b.product_pick_chips(&s.ctx, "ruby", vec![p.id.clone()])
            .expect("chips");
    let (chip, _) = crate::checkout::chip_texts(&chips[0].chips);
    assert_eq!(chip, "Colour: Ruby Red");
}

/// Bulk set from the selection bar, then the history and a revert.
#[test]
fn bulk_set_category_then_revert() {
    let s = shop("bulk-set");
    let products = s.b.search_products(&s.ctx, "", 3, 0).expect("products");
    let ids: Vec<Id> = products.iter().map(|p| p.id.clone()).collect();
    let cat =
        s.b.save_category(
            &s.ctx,
            Category {
                id: String::new(),
                name: "Bulk test".into(),
                parent_id: None,
            },
        )
        .expect("category");
    let req = BulkSetRequest {
        product_ids: ids.clone(),
        column: BulkEditColumn::Category,
        value: cat.id.clone(),
        idempotency_key: "set-1".into(),
    };
    let batch = s.b.bulk_set_value(&s.ctx, req).expect("bulk set");
    for id in &ids {
        assert_eq!(
            s.b.product(&s.ctx, id)
                .expect("product")
                .category_id
                .as_deref(),
            Some(cat.id.as_str())
        );
    }
    let list = s.b.bulk_edit_batches(&s.ctx, 10, 0).expect("history");
    let row = crate::screens::bulk_history::history_row(&list[0]);
    assert_eq!(row.id, batch.id.as_str());
    assert!(row.can_revert);
    s.b.revert_bulk_batch(&s.ctx, &batch.id, RevertMode::OnlyUnchanged)
        .expect("revert");
    for p in &products {
        assert_eq!(
            s.b.product(&s.ctx, &p.id).expect("product").category_id,
            p.category_id
        );
    }
}

/// Counts the change_log rows of a table in the shop database. A second connection reads the file.
fn change_log_rows(s: &Shop, entity: &str) -> i64 {
    let db = rasidu_store::db::Db::open(&s.dir.join("rasidu.db")).expect("open db");
    db.with_conn(|c| {
        c.query_row(
            "SELECT count(*) FROM change_log WHERE entity=?1",
            [entity],
            |r| r.get::<_, i64>(0),
        )
        .map_err(rasidu_store::db::internal)
    })
    .expect("count")
}

/// Types a text into one grid cell: Enter opens the editor, Enter commits.
fn type_cell(g: &mut crate::screens::bulk_grid::Grid, r: usize, c: usize, text: &str) {
    use crate::screens::bulk_grid::Key;
    g.go(r, c);
    g.key(Key::Enter);
    g.edit_key(Key::Enter, text);
}

fn custom_value(s: &Shop, product_id: &Id, field_id: &Id) -> String {
    s.b.product_custom_values(product_id)
        .expect("values")
        .into_iter()
        .find(|v| &v.field_id == field_id)
        .map(|v| v.value)
        .unwrap_or_default()
}

/// End to end through the Api: custom fields, values, checkout search, a CSV import with cf columns and a new
/// field, a grid bulk edit (price, On hand, custom fields), the history, both revert modes, and change_log rows.
#[test]
fn custom_fields_import_bulk_edit_and_revert_end_to_end() {
    use crate::screens::bulk_grid::{Column, Grid, Row};
    use crate::screens::product_import::{build_plan, suggest, Target};

    let s = shop("cf-e2e");
    let cl_before = change_log_rows(&s, "product_custom_value");

    // 1. Field definitions.
    let mk = |label: &str, t: CustomFieldType, unit: &str, searchable: bool, pick: bool| {
        s.b.create_custom_field(
            &s.ctx,
            CustomFieldDef {
                label: label.into(),
                field_type: t,
                unit: unit.into(),
                searchable,
                show_in_pick: pick,
                show_in_list: true,
                is_active: true,
                ..CustomFieldDef::default()
            },
        )
        .expect("create field")
    };
    let colour = mk("Colour", CustomFieldType::Text, "", true, false);
    let warranty = mk("Warranty", CustomFieldType::Number, "months", true, true);
    let imported = mk("Imported", CustomFieldType::YesNo, "", false, false);
    assert_eq!(warranty.key, "custom.warranty");
    assert!(change_log_rows(&s, "custom_field_def") >= 3);

    // Three products with a SKU, a price below the MRP room, and stock in this store.
    let ps: Vec<Product> = products(&s)
        .into_iter()
        .filter(|p| !p.sku.is_empty() && !p.is_weighed && p.price > 2_000_000)
        .take(3)
        .collect();
    assert_eq!(ps.len(), 3, "the demo shop has products with a SKU");
    let ids: Vec<Id> = ps.iter().map(|p| p.id.clone()).collect();

    // 2. Values.
    let set = |pid: &Id, field: &CustomFieldDef, v: &str| {
        s.b.set_product_custom_values(
            &s.ctx,
            pid,
            vec![CustomValueInput {
                field_id: field.id.clone(),
                value: v.into(),
            }],
        )
        .expect("set value")
    };
    set(&ids[0], &colour, "Quartzite Blue");
    set(&ids[0], &warranty, "24");
    set(&ids[1], &colour, "Garnet Red");
    set(&ids[2], &imported, "yes");
    assert_eq!(custom_value(&s, &ids[2], &imported.id), "1");
    // A bad value is refused with the label in the message.
    assert!(matches!(
        s.b.set_product_custom_values(
            &s.ctx,
            &ids[2],
            vec![CustomValueInput { field_id: warranty.id.clone(), value: "two years".into() }]
        ),
        Err(ApiError::Validation(m)) if m.starts_with("Warranty")
    ));

    // 3. Checkout search: the scan finds the product by the custom value, and a name match ranks first.
    let mut named = ps[1].clone();
    named.id = String::new();
    named.name = "Quartzite Lamp".into();
    named.sku = "E2E-LAMP".into();
    named.barcodes = vec![];
    named.plu = String::new();
    named.conversions = vec![];
    let lamp = s.b.save_product(&s.ctx, named).expect("lamp");
    let found = s.b.scan(&s.ctx, "quartzite").expect("scan");
    let order: Vec<&str> = found.products.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(order.first(), Some(&lamp.id.as_str()), "name match first");
    assert!(order.contains(&ids[0].as_str()), "custom value match");
    let chips =
        s.b.product_pick_chips(&s.ctx, "quartzite", vec![ids[0].clone(), lamp.id.clone()])
            .expect("chips");
    let (chip, info) = crate::checkout::chip_texts(&chips[0].chips);
    assert_eq!(chip, "Colour: Quartzite Blue");
    assert_eq!(info, "Warranty: 24 months");
    let (lamp_chip, _) = crate::checkout::chip_texts(&chips[1].chips);
    assert_eq!(lamp_chip, "", "the name explains the hit");
    // A second value finds its product too.
    let found = s.b.scan(&s.ctx, "Garnet").expect("scan");
    assert!(found.products.iter().any(|p| p.id == ids[1]));

    // 4. CSV import: a label column, a cf: column, a new field, an error row and a new product.
    let csv = s.dir.join("products_dec.csv");
    let row = |p: &Product, colour: &str, warranty: &str, pack: &str| {
        format!(
            "{},{},,{colour},{warranty},{pack}\n",
            p.name.replace(',', " "),
            p.sku
        )
    };
    let mut text = String::from("name,sku,price,Colour,cf:warranty,Pack type\n");
    text += &row(&ps[0], "Emerald", "36", "Box");
    text += &row(&ps[1], "-", "", "Tube");
    text += &row(&ps[2], "", "two years", "Jar");
    text += "E2E New Item,E2E-NEW-1,55.00,Onyx,12,Bag\n";
    std::fs::write(&csv, text).expect("write csv");
    let path = csv.to_string_lossy().to_string();
    let preview = s.b.import_preview("products", &path).expect("preview");
    let defs = s.b.custom_fields(false).expect("defs");
    let targets = suggest(&preview, &defs);
    assert_eq!(targets[3], Target::Field(colour.id.clone()));
    assert_eq!(targets[4], Target::Field(warranty.id.clone()));
    assert_eq!(targets[5], Target::New(CustomFieldType::Text));
    let plan = build_plan(
        &preview.headers,
        &targets,
        &preview.target_fields,
        ImportErrorMode::Stop,
    )
    .expect("plan");
    let check =
        s.b.check_product_import(&s.ctx, &path, &plan)
            .expect("check");
    assert_eq!((check.will_create, check.will_update), (1, 2), "{check:?}");
    assert_eq!(check.error_rows.len(), 1, "{check:?}");
    assert_eq!(check.error_rows[0].0, 4);
    // Stop mode writes nothing, not even the new field.
    let stopped =
        s.b.import_products_run(&s.ctx, &path, plan.clone())
            .expect("stop");
    assert!(stopped.stopped && stopped.batch_id.is_none());
    assert!(s
        .b
        .custom_fields(true)
        .expect("defs")
        .iter()
        .all(|d| d.label != "Pack type"));
    assert_eq!(custom_value(&s, &ids[0], &colour.id), "Quartzite Blue");
    let plan = ProductImportPlan {
        on_error: ImportErrorMode::SkipRows,
        ..plan
    };
    let imp =
        s.b.import_products_run(&s.ctx, &path, plan)
            .expect("import");
    assert_eq!((imp.created, imp.updated), (1, 2), "{imp:?}");
    assert_eq!(imp.new_field_ids.len(), 1);
    let import_batch = imp.batch_id.clone().expect("import batch");
    let pack =
        s.b.custom_fields(true)
            .expect("defs")
            .into_iter()
            .find(|d| d.label == "Pack type")
            .expect("new field");
    assert_eq!(custom_value(&s, &ids[0], &colour.id), "Emerald");
    assert_eq!(custom_value(&s, &ids[0], &warranty.id), "36");
    assert_eq!(custom_value(&s, &ids[0], &pack.id), "Box");
    assert_eq!(custom_value(&s, &ids[1], &colour.id), "", "'-' clears");
    assert_eq!(
        custom_value(&s, &ids[2], &pack.id),
        "",
        "the error row is skipped"
    );
    let new_id =
        s.b.search_products(&s.ctx, "", 1000, 0)
            .expect("products")
            .into_iter()
            .find(|p| p.sku == "E2E-NEW-1")
            .map(|p| p.id)
            .expect("the import made the new product");
    // Export: the cf: columns are in the header.
    let out = s.dir.join("export.csv");
    let n =
        s.b.export_products_csv(&s.ctx, &out.to_string_lossy(), ids.clone(), false)
            .expect("export");
    assert_eq!(n, 3);
    let exported = std::fs::read_to_string(&out).expect("read export");
    let header = exported.lines().next().unwrap_or_default();
    for h in ["cf:colour", "cf:warranty", "cf:imported", "cf:pack_type"] {
        assert!(header.contains(h), "{header}");
    }
    assert!(exported.contains("Emerald"));

    // 5. Bulk edit in the grid: price, On hand and two custom fields for three products.
    let cols = vec![
        BulkEditColumn::Mrp,
        BulkEditColumn::Price,
        BulkEditColumn::OnHand,
        BulkEditColumn::Custom(colour.key.clone()),
        BulkEditColumn::Custom(warranty.key.clone()),
    ];
    let rows =
        s.b.bulk_edit_rows(&s.ctx, ids.clone(), cols.clone(), &String::new())
            .expect("rows");
    let stock_before: Vec<Milli> = ids
        .iter()
        .map(|id| s.b.product(&s.ctx, id).expect("product").stock)
        .collect();
    assert_eq!(rows[0].values[2], stock_before[0].to_string());
    let mut grid_cols: Vec<Column> = cols[..3]
        .iter()
        .map(|c| Column::standard(c.clone(), vec![]))
        .collect();
    grid_cols.push(Column::custom(&colour));
    grid_cols.push(Column::custom(&warranty));
    let mut g = Grid::new(grid_cols, rows.into_iter().map(Row::new).collect());
    // An error cell: the price above the MRP. Save stays blocked until it is fixed.
    let mrp2 = ps[2].mrp;
    if mrp2 > 0 {
        type_cell(&mut g, 2, 1, &format!("{}", mrp2 / 1_000_000 + 10));
        assert_eq!(g.error_count(), 1);
        type_cell(&mut g, 2, 1, &format!("{:.2}", ps[2].price as f64 / 1e6));
        assert_eq!(g.error_count(), 0);
    }
    let new_price0 = ps[0].price - 1_000_000;
    type_cell(&mut g, 0, 1, &format!("{:.2}", new_price0 as f64 / 1e6));
    type_cell(&mut g, 0, 2, &format!("{}", stock_before[0] / 1000 + 5));
    type_cell(&mut g, 0, 4, "48");
    type_cell(&mut g, 1, 2, &format!("{}", stock_before[1] / 1000 - 1));
    type_cell(&mut g, 1, 3, "Ruby Red");
    type_cell(&mut g, 2, 4, "18");
    assert_eq!(g.error_count(), 0);
    assert_eq!(g.change_count(), 6);
    let req = BulkEditRequest {
        changes: g.changes(),
        stock_store_id: String::new(),
        idempotency_key: "e2e-1".into(),
    };
    assert!(s
        .b
        .validate_bulk_changes(&s.ctx, &req)
        .expect("check")
        .is_empty());
    let cl_batch_before = change_log_rows(&s, "bulk_edit_change");
    let batch = s.b.save_bulk_changes(&s.ctx, req).expect("save");
    assert_eq!((batch.product_count, batch.cell_count), (3, 6));
    assert_eq!(change_log_rows(&s, "bulk_edit_change"), cl_batch_before + 6);
    let p0 = s.b.product(&s.ctx, &ids[0]).expect("p0");
    assert_eq!(p0.price, new_price0);
    assert_eq!(p0.stock, stock_before[0] + 5_000);
    assert_eq!(
        s.b.product(&s.ctx, &ids[1]).expect("p1").stock,
        stock_before[1] - 1_000
    );
    assert_eq!(custom_value(&s, &ids[1], &colour.id), "Ruby Red");
    assert_eq!(custom_value(&s, &ids[2], &warranty.id), "18");
    let moves = s.b.stock_movements(&s.ctx, &ids[0], 5).expect("moves");
    assert!(
        moves
            .iter()
            .any(|m| m.ref_no == "BULK" && m.qty_delta == 5_000),
        "{moves:?}"
    );

    // 6. History: the bulk edit, then the import.
    let list = s.b.bulk_edit_batches(&s.ctx, 10, 0).expect("history");
    assert_eq!(list[0].id, batch.id);
    assert_eq!(list[1].id, import_batch);
    assert_eq!(list[1].kind, BulkBatchKind::Import);
    let detail = s.b.bulk_edit_batch(&s.ctx, &batch.id).expect("detail");
    assert_eq!(detail.products.len(), 3);
    assert!(crate::screens::bulk_history::history_row(&list[0]).can_revert);

    // 7. Revert only the unchanged products: product 0 changes after the batch.
    let mut later = s.b.product(&s.ctx, &ids[0]).expect("p0");
    later.price -= 1_000_000;
    s.b.save_product(&s.ctx, later).expect("later edit");
    let plan = s.b.plan_bulk_revert(&s.ctx, &batch.id).expect("plan");
    assert_eq!(plan.changed_after.len(), 1);
    assert_eq!(plan.changed_after[0].product_id, ids[0]);
    assert_eq!(plan.unchanged_count, 2);
    assert!(plan.has_stock && plan.can_revert);
    let rev =
        s.b.revert_bulk_batch(&s.ctx, &batch.id, RevertMode::OnlyUnchanged)
            .expect("revert unchanged");
    assert_eq!(rev.kind, BulkBatchKind::Revert);
    assert_eq!(
        s.b.product(&s.ctx, &ids[1]).expect("p1").stock,
        stock_before[1]
    );
    assert_eq!(custom_value(&s, &ids[1], &colour.id), "");
    assert_eq!(custom_value(&s, &ids[2], &warranty.id), "");
    // Product 0 keeps the bulk edit and the later edit.
    let p0 = s.b.product(&s.ctx, &ids[0]).expect("p0");
    assert_eq!(p0.stock, stock_before[0] + 5_000);
    assert_eq!(custom_value(&s, &ids[0], &warranty.id), "48");
    let moves = s.b.stock_movements(&s.ctx, &ids[1], 5).expect("moves");
    assert!(moves
        .iter()
        .any(|m| m.qty_delta == 1_000 && m.ref_no == "BULK"));
    // A reverted batch and a revert batch cannot be reverted.
    assert!(matches!(
        s.b.revert_bulk_batch(&s.ctx, &batch.id, RevertMode::All),
        Err(ApiError::Conflict(_))
    ));
    assert!(matches!(
        s.b.revert_bulk_batch(&s.ctx, &rev.id, RevertMode::All),
        Err(ApiError::Conflict(_))
    ));
    let list = s.b.bulk_edit_batches(&s.ctx, 10, 0).expect("history");
    let orig = list.iter().find(|b| b.id == batch.id).expect("batch");
    assert_eq!(orig.status, BulkBatchStatus::Reverted);
    assert_eq!(orig.reverted_by.as_deref(), Some(rev.id.as_str()));

    // 8. Revert all of the import: product 0 changed after it (warranty 48), so the plan names it.
    let plan = s.b.plan_bulk_revert(&s.ctx, &import_batch).expect("plan");
    assert!(plan.changed_after.iter().any(|c| c.product_id == ids[0]));
    assert_eq!(plan.kept_fields, vec!["Pack type".to_string()]);
    s.b.revert_bulk_batch(&s.ctx, &import_batch, RevertMode::All)
        .expect("revert all");
    assert_eq!(custom_value(&s, &ids[0], &colour.id), "Quartzite Blue");
    assert_eq!(custom_value(&s, &ids[0], &warranty.id), "24");
    assert_eq!(custom_value(&s, &ids[0], &pack.id), "");
    assert_eq!(custom_value(&s, &ids[1], &colour.id), "Garnet Red");
    assert!(!s.b.product(&s.ctx, &new_id).expect("new").is_active);
    // The field that the import made stays.
    assert!(s
        .b
        .custom_fields(false)
        .expect("defs")
        .iter()
        .any(|d| d.id == pack.id));

    // 9. Sync: each step wrote change_log rows.
    assert!(change_log_rows(&s, "product_custom_value") > cl_before + 8);
    assert!(change_log_rows(&s, "bulk_edit_batch") >= 4);
    assert!(change_log_rows(&s, "bulk_edit_change") > cl_batch_before + 6);
    assert!(change_log_rows(&s, "stock_movement") > 0);
}
