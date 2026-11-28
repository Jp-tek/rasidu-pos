//! Second set of integration tests for the S1 modules.
use rasidu_api::*;
use rasidu_store::SqliteBackend;
use std::path::PathBuf;
use std::sync::Arc;

const R: i64 = MICROS_PER_RUPEE;

struct Env {
    be: SqliteBackend,
    ctx: Ctx,
    owner: User,
}

fn onboard(be: SqliteBackend, profile: BusinessProfile, demo: bool) -> Env {
    let session = be
        .onboard(OnboardingInput {
            org_name: "Sri Stores".into(),
            profile,
            store: Store {
                name: "Hyderabad Main".into(),
                state_code: "36".into(),
                bill_prefix: "HYD".into(),
                ..Store::default()
            },
            owner_name: "Asha".into(),
            owner_username: "asha".into(),
            owner_password: "secret1".into(),
            owner_pin: "1234".into(),
            load_demo_data: demo,
        })
        .unwrap();
    let store = be.stores().unwrap().remove(0);
    let register = be.registers(&store.id).unwrap().remove(0);
    let ctx = Ctx {
        user_id: session.user.id.clone(),
        store_id: store.id,
        register_id: Some(register.id),
    };
    Env {
        be,
        ctx,
        owner: session.user,
    }
}

fn setup(profile: BusinessProfile, demo: bool) -> Env {
    onboard(SqliteBackend::open_in_memory().unwrap(), profile, demo)
}

/// A new database file path in the temporary directory.
fn temp_db(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rasidu-s1-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("rasidu.db")
}

fn product(env: &Env, name: &str, price: i64, rate_bps: u32, barcode: &str) -> Product {
    let rate = env
        .be
        .tax_rates()
        .unwrap()
        .into_iter()
        .find(|t| t.rate_bps == rate_bps)
        .unwrap();
    let p = Product {
        name: name.into(),
        barcodes: vec![barcode.into()],
        tax_rate_id: Some(rate.id),
        mrp: price,
        price,
        is_active: true,
        ..Product::default()
    };
    env.be.save_product(&env.ctx, p).unwrap()
}

fn stock_in(env: &Env, product: &Product, qty: Milli, rate: i64) {
    let lines = vec![PurchaseLineInput {
        product_id: product.id.clone(),
        qty,
        rate,
        ..PurchaseLineInput::default()
    }];
    env.be
        .save_purchase(
            &env.ctx,
            PurchaseInput {
                lines,
                ..PurchaseInput::default()
            },
        )
        .unwrap();
}

fn line(key: &str, product: &Product, qty: Milli) -> CartLineInput {
    CartLineInput {
        key: key.into(),
        product_id: product.id.clone(),
        qty,
        ..CartLineInput::default()
    }
}

fn cart(product: &Product, qty: Milli) -> CartInput {
    CartInput {
        lines: vec![line("a", product, qty)],
        ..CartInput::default()
    }
}

fn pay(mode: PaymentMode, amount: i64) -> PaymentInput {
    PaymentInput {
        mode,
        amount,
        reference: String::new(),
    }
}

fn stock(env: &Env, product: &Product) -> Milli {
    let lots: Milli = env
        .be
        .lots(&env.ctx, &product.id)
        .unwrap()
        .iter()
        .map(|l| l.qty)
        .sum();
    let moves: Milli = env
        .be
        .stock_movements(&env.ctx, &product.id, 5000)
        .unwrap()
        .iter()
        .map(|m| m.qty_delta)
        .sum();
    assert_eq!(
        lots, moves,
        "lot quantity must equal the sum of the movements"
    );
    lots
}

fn customer(env: &Env, name: &str) -> Customer {
    env.be.search_customers(name, 5).unwrap().remove(0)
}

#[test]
fn supplier_purchase_writes_ledger_and_updates_prices() {
    let env = setup(BusinessProfile::General, false);
    let be = &env.be;
    let soap = product(&env, "Bath Soap", 118 * R, 1800, "501");
    let supplier = be
        .save_supplier(
            &env.ctx,
            Supplier {
                name: "Lakshmi Traders".into(),
                ..Supplier::default()
            },
        )
        .unwrap();
    let input = PurchaseInput {
        supplier_id: Some(supplier.id.clone()),
        invoice_no: "INV-77".into(),
        invoice_date: "2026-11-20".into(),
        lines: vec![PurchaseLineInput {
            product_id: soap.id.clone(),
            batch_no: "B7".into(),
            qty: 10_000,
            rate: 100 * R,
            mrp: 150 * R,
            price: 140 * R,
            ..PurchaseLineInput::default()
        }],
        entered_total: 1180 * R,
        paid: 180 * R,
        update_product_prices: true,
        ..PurchaseInput::default()
    };
    // A supplier bill needs the invoice number.
    assert!(matches!(
        be.save_purchase(
            &env.ctx,
            PurchaseInput {
                invoice_no: String::new(),
                ..input.clone()
            }
        ),
        Err(ApiError::Validation(_))
    ));
    // The paid amount cannot be more than the total.
    assert!(matches!(
        be.save_purchase(
            &env.ctx,
            PurchaseInput {
                paid: 2000 * R,
                ..input.clone()
            }
        ),
        Err(ApiError::Validation(_))
    ));
    let summary = be.save_purchase(&env.ctx, input).unwrap();
    assert_eq!(
        (
            summary.total,
            summary.supplier_name.as_str(),
            summary.is_opening_stock
        ),
        (1180 * R, "Lakshmi Traders", false)
    );
    assert_eq!(stock(&env, &soap), 10_000);

    let ledger = be.supplier_ledger(&supplier.id, "", "").unwrap();
    // The ledger can also hold an opening balance row. Count the rows of this purchase only.
    assert_eq!(
        ledger
            .iter()
            .filter(|e| e.kind == "PURCHASE" && e.ref_no == "INV-77")
            .count(),
        1
    );
    assert_eq!(ledger.iter().filter(|e| e.kind == "PAYMENT").count(), 1);
    assert_eq!(ledger.iter().map(|e| e.credit).sum::<i64>(), 1180 * R);
    assert_eq!(ledger.iter().map(|e| e.debit).sum::<i64>(), 180 * R);
    assert_eq!(
        be.search_suppliers("Lakshmi", 5).unwrap()[0].balance,
        1000 * R
    );

    // update_product_prices changed the product. The lot holds the cost, the MRP, and the price.
    let after = be.product(&env.ctx, &soap.id).unwrap();
    assert_eq!((after.mrp, after.price), (150 * R, 140 * R));
    let lot = be.lots(&env.ctx, &soap.id).unwrap().remove(0);
    assert_eq!(
        (lot.cost, lot.mrp, lot.price, lot.batch_no.as_str()),
        (100 * R, 150 * R, 140 * R, "B7")
    );

    // Without the flag, the product does not change.
    let pen = product(&env, "Pen", 10 * R, 1800, "502");
    let lines = vec![PurchaseLineInput {
        product_id: pen.id.clone(),
        qty: 5_000,
        rate: 5 * R,
        mrp: 12 * R,
        price: 11 * R,
        ..PurchaseLineInput::default()
    }];
    be.save_purchase(
        &env.ctx,
        PurchaseInput {
            lines,
            ..PurchaseInput::default()
        },
    )
    .unwrap();
    assert_eq!(be.product(&env.ctx, &pen.id).unwrap().price, 10 * R);

    // Purchase return: debit note, stock out, supplier balance down by cost plus tax.
    let entry = be
        .return_purchase(
            &env.ctx,
            &supplier.id,
            vec![(lot.id.clone(), 2_000)],
            "Damaged",
        )
        .unwrap();
    assert_eq!((entry.debit, entry.balance), (236 * R, 764 * R));
    assert!(entry.ref_no.starts_with("DN/") && entry.ref_no.len() <= 16);
    assert_eq!(stock(&env, &soap), 8_000);
    assert!(matches!(
        be.return_purchase(&env.ctx, &supplier.id, vec![(lot.id, 9_000)], "x"),
        Err(ApiError::OutOfStock(_))
    ));
}

#[test]
fn scale_barcode_through_scan() {
    let env = setup(BusinessProfile::Grocery, false);
    let be = &env.be;
    let p = Product {
        name: "Onion".into(),
        base_unit: "kg".into(),
        is_weighed: true,
        plu: "123".into(),
        price: 91 * R,
        mrp: 91 * R,
        is_active: true,
        ..Product::default()
    };
    let onion = be.save_product(&env.ctx, p).unwrap();
    let code = |first12: &str| {
        format!(
            "{first12}{}",
            rasidu_core::scan::ean13_check_digit(first12).unwrap()
        )
    };
    // Prefix 21: weight 1.250 kg.
    let by_weight = be.scan(&env.ctx, &code("210012301250")).unwrap();
    assert!(by_weight.is_exact);
    assert_eq!(
        (by_weight.products[0].id.as_str(), by_weight.qty),
        (onion.id.as_str(), 1_250)
    );
    // Prefix 28: price 45.50 at 91.00 for each kg gives 0.500 kg.
    let by_price = be.scan(&env.ctx, &code("280012304550")).unwrap();
    assert!(by_price.is_exact);
    assert_eq!(by_price.qty, 500);
    // An unknown PLU and a bad check digit give no exact match.
    assert!(!be.scan(&env.ctx, &code("210099901250")).unwrap().is_exact);
    assert!(
        !be.scan(&env.ctx, "2100123012500").unwrap().is_exact
            || code("210012301250") == "2100123012500"
    );
    // The weighed quantity prices correctly.
    stock_in(&env, &onion, 10_000, 50 * R);
    let preview = be
        .preview_cart(&env.ctx, &cart(&onion, by_weight.qty))
        .unwrap();
    assert_eq!(preview.lines[0].total, 113_750_000);
}

#[test]
fn price_list_resolution_customer_store_default_and_mrp_cap() {
    let env = setup(BusinessProfile::General, false);
    let be = &env.be;
    let tea = product(&env, "Tea", 100 * R, 500, "601");
    let unit_price = |c: &CartInput| be.preview_cart(&env.ctx, c).unwrap().lines[0].unit_price;
    stock_in(&env, &tea, 10_000, 60 * R);
    // Default: the product price.
    assert_eq!(unit_price(&cart(&tea, 1_000)), 100 * R);
    // Store list.
    let store_list = be
        .save_price_list(
            &env.ctx,
            PriceList {
                name: "Store".into(),
                store_id: Some(env.ctx.store_id.clone()),
                is_active: true,
                ..PriceList::default()
            },
        )
        .unwrap();
    be.set_price_list_item(&env.ctx, &store_list.id, &tea.id, Some(95 * R))
        .unwrap();
    assert_eq!(unit_price(&cart(&tea, 1_000)), 95 * R);
    // Customer list has priority over the store list.
    let vip = be
        .save_price_list(
            &env.ctx,
            PriceList {
                name: "VIP".into(),
                is_active: true,
                ..PriceList::default()
            },
        )
        .unwrap();
    be.set_price_list_item(&env.ctx, &vip.id, &tea.id, Some(90 * R))
        .unwrap();
    let c = be
        .save_customer(
            &env.ctx,
            Customer {
                name: "Kiran".into(),
                phone: "9000000002".into(),
                price_list_id: Some(vip.id.clone()),
                ..Customer::default()
            },
        )
        .unwrap();
    let with_customer = CartInput {
        customer_id: Some(c.id.clone()),
        ..cart(&tea, 1_000)
    };
    assert_eq!(unit_price(&with_customer), 90 * R);
    assert_eq!(unit_price(&cart(&tea, 1_000)), 95 * R);
    // A product that is not in a list uses the default price.
    let pen = product(&env, "Pen", 10 * R, 1800, "602");
    stock_in(&env, &pen, 5_000, 5 * R);
    assert_eq!(
        unit_price(&CartInput {
            customer_id: Some(c.id.clone()),
            ..cart(&pen, 1_000)
        }),
        10 * R
    );
    // MRP cap: a lot with a lower MRP limits the list price.
    let low = be
        .save_product(
            &env.ctx,
            Product {
                name: "Old Stock Tea".into(),
                mrp: 100 * R,
                price: 100 * R,
                is_active: true,
                ..Product::default()
            },
        )
        .unwrap();
    be.set_price_list_item(&env.ctx, &vip.id, &low.id, Some(98 * R))
        .unwrap();
    let lines = vec![PurchaseLineInput {
        product_id: low.id.clone(),
        qty: 5_000,
        rate: 50 * R,
        mrp: 80 * R,
        ..PurchaseLineInput::default()
    }];
    be.save_purchase(
        &env.ctx,
        PurchaseInput {
            lines,
            ..PurchaseInput::default()
        },
    )
    .unwrap();
    let capped = be
        .preview_cart(
            &env.ctx,
            &CartInput {
                customer_id: Some(c.id),
                ..cart(&low, 1_000)
            },
        )
        .unwrap();
    assert_eq!(
        (capped.lines[0].unit_price, capped.lines[0].mrp),
        (80 * R, 80 * R)
    );
    // The posted sale uses the same price as the preview.
    be.open_shift(&env.ctx, 0).unwrap();
    let sale = be
        .complete_sale(
            &env.ctx,
            &with_customer,
            vec![pay(PaymentMode::Cash, 90 * R)],
            "pl1",
        )
        .unwrap();
    assert_eq!(sale.preview.lines[0].unit_price, 90 * R);
}

#[test]
fn bill_offer_and_buy_x_get_y_through_sale() {
    let env = setup(BusinessProfile::General, false);
    let be = &env.be;
    let pen = product(&env, "Pen", 100 * R, 1800, "701");
    stock_in(&env, &pen, 50_000, 50 * R);
    be.open_shift(&env.ctx, 0).unwrap();
    let offer = |name: &str, kind: &str, scope: &str| Offer {
        name: name.into(),
        kind: kind.into(),
        scope: scope.into(),
        is_active: true,
        ..Offer::default()
    };
    be.save_offer(
        &env.ctx,
        Offer {
            value_bps: 1000,
            min_bill: 500 * R,
            ..offer("Big bill 10%", "BILL_PERCENT", "BILL")
        },
    )
    .unwrap();
    // Below the minimum bill: no offer.
    let small = be.preview_cart(&env.ctx, &cart(&pen, 3_000)).unwrap();
    assert_eq!(
        (small.grand_total, small.applied_offers.len()),
        (300 * R, 0)
    );
    // At the minimum bill: 10 % off.
    let big = be.preview_cart(&env.ctx, &cart(&pen, 6_000)).unwrap();
    assert_eq!((big.grand_total, big.discount_total), (540 * R, 60 * R));
    assert_eq!(big.applied_offers, vec!["Big bill 10%".to_string()]);
    let sale = be
        .complete_sale(
            &env.ctx,
            &cart(&pen, 6_000),
            vec![pay(PaymentMode::Upi, 540 * R)],
            "o1",
        )
        .unwrap();
    assert_eq!(sale.preview.grand_total, 540 * R);
    assert_eq!(sale.preview.taxable_total + sale.preview.tax_total, 540 * R);
    // Buy 3 get 1 on the product: 8 pens, 2 are free. The bill offer applies after it.
    be.save_offer(
        &env.ctx,
        Offer {
            scope_id: Some(pen.id.clone()),
            buy_qty: 3_000,
            get_qty: 1_000,
            ..offer("Buy 3 get 1", "BUY_X_GET_Y", "PRODUCT")
        },
    )
    .unwrap();
    let p = be.preview_cart(&env.ctx, &cart(&pen, 8_000)).unwrap();
    assert_eq!(p.lines[0].offers, vec!["Buy 3 get 1".to_string()]);
    assert_eq!((p.subtotal, p.grand_total), (800 * R, 540 * R));
    let sale = be
        .complete_sale(
            &env.ctx,
            &cart(&pen, 8_000),
            vec![pay(PaymentMode::Cash, 540 * R)],
            "o2",
        )
        .unwrap();
    assert_eq!(
        sale.preview,
        CartPreview {
            blockers: vec![],
            ..p
        }
    );
    // The free units leave the stock too.
    assert_eq!(stock(&env, &pen), 36_000);
}

#[test]
fn allow_negative_stock_off_and_on() {
    let env = setup(BusinessProfile::General, false);
    let be = &env.be;
    let pen = product(&env, "Pen", 10 * R, 1800, "801");
    stock_in(&env, &pen, 1_000, 5 * R);
    be.open_shift(&env.ctx, 0).unwrap();
    let two = cart(&pen, 2_000);
    assert!(be.preview_cart(&env.ctx, &two).unwrap().blockers[0].contains("only 1"));
    assert!(matches!(
        be.complete_sale(&env.ctx, &two, vec![pay(PaymentMode::Cash, 20 * R)], "n1"),
        Err(ApiError::OutOfStock(_))
    ));
    assert_eq!(stock(&env, &pen), 1_000);
    let mut settings = be.settings().unwrap();
    settings.allow_negative_stock = true;
    be.save_settings(&env.ctx, settings).unwrap();
    assert!(be.preview_cart(&env.ctx, &two).unwrap().blockers.is_empty());
    be.complete_sale(&env.ctx, &two, vec![pay(PaymentMode::Cash, 20 * R)], "n1")
        .unwrap();
    // `stock` also checks that the lot quantity equals the sum of the movements.
    assert_eq!(stock(&env, &pen), -1_000);
    // The integrity check finds no problem other than a possible note about the negative lot.
    let problems = be.integrity_check().unwrap();
    assert!(
        problems.iter().all(|p| p.contains("negative stock")),
        "{problems:?}"
    );
    // A product without a lot cannot sell, also with the setting on: there is no lot for the movement.
    let ghost = product(&env, "Ghost", 10 * R, 1800, "802");
    assert!(matches!(
        be.complete_sale(
            &env.ctx,
            &cart(&ghost, 1_000),
            vec![pay(PaymentMode::Cash, 10 * R)],
            "n2"
        ),
        Err(ApiError::OutOfStock(_))
    ));
}

#[test]
fn cashier_discount_limit_with_and_without_approver() {
    let env = setup(BusinessProfile::General, false);
    let be = &env.be;
    let pen = product(&env, "Pen", 100 * R, 1800, "901");
    stock_in(&env, &pen, 20_000, 50 * R);
    let user = |name: &str, role| {
        let u = UserInput {
            name: name.into(),
            username: name.into(),
            role,
            store_ids: vec![env.ctx.store_id.clone()],
            password: Some("pass1".into()),
            is_active: true,
            ..UserInput::default()
        };
        be.save_user(&env.ctx, u).unwrap()
    };
    let (ravi, sita) = (
        user("ravi", RoleKind::Cashier),
        user("sita", RoleKind::Cashier),
    );
    let manager = user("mani", RoleKind::Manager);
    let cctx = Ctx {
        user_id: ravi.id.clone(),
        ..env.ctx.clone()
    };
    be.open_shift(&cctx, 0).unwrap();
    let with = |discount: Discount, line_discount: Discount, approver: Option<&User>| CartInput {
        lines: vec![CartLineInput {
            discount: line_discount,
            ..line("a", &pen, 1_000)
        }],
        bill_discount: discount,
        approver_id: approver.map(|u| u.id.clone()),
        ..CartInput::default()
    };
    let blocked = |c: &CartInput| !be.preview_cart(&cctx, c).unwrap().blockers.is_empty();
    // At the limit (5 %): permitted. Above the limit: blocked.
    assert!(!blocked(&with(
        Discount::Percent(500),
        Discount::None,
        None
    )));
    assert!(blocked(&with(Discount::Percent(501), Discount::None, None)));
    // The line discount and the bill discount add up.
    assert!(blocked(&with(
        Discount::Amount(3 * R),
        Discount::Amount(3 * R),
        None
    )));
    // A different cashier cannot approve. A manager and the owner can.
    assert!(blocked(&with(
        Discount::Percent(2000),
        Discount::None,
        Some(&sita)
    )));
    assert!(!blocked(&with(
        Discount::Percent(2000),
        Discount::None,
        Some(&manager)
    )));
    assert!(!blocked(&with(
        Discount::Percent(2000),
        Discount::None,
        Some(&env.owner)
    )));
    let over = with(Discount::Percent(2000), Discount::None, None);
    assert!(matches!(
        be.complete_sale(&cctx, &over, vec![pay(PaymentMode::Cash, 80 * R)], "c1"),
        Err(ApiError::Validation(_))
    ));
    let approved = with(Discount::Percent(2000), Discount::None, Some(&manager));
    assert_eq!(
        be.complete_sale(&cctx, &approved, vec![pay(PaymentMode::Cash, 80 * R)], "c1")
            .unwrap()
            .preview
            .grand_total,
        80 * R
    );
    // A manager has no limit.
    let mctx = Ctx {
        user_id: manager.id.clone(),
        ..env.ctx.clone()
    };
    assert!(be.preview_cart(&mctx, &over).unwrap().blockers.is_empty());
}

#[test]
fn schedule_h1_needs_prescription_and_customer() {
    let env = setup(BusinessProfile::Pharmacy, true);
    let be = &env.be;
    be.open_shift(&env.ctx, 0).unwrap();
    let alprazolam = be
        .scan(&env.ctx, "8903000000095")
        .unwrap()
        .products
        .remove(0);
    assert_eq!(alprazolam.schedule, "H1");
    let rx = Prescription {
        patient_name: "Kiran".into(),
        doctor_name: "Dr Rao".into(),
        doctor_reg_no: "TS123".into(),
    };
    let mut c = cart(&alprazolam, 10_000);
    let p = be.preview_cart(&env.ctx, &c).unwrap();
    assert!(p.needs_prescription && p.needs_customer);
    assert_eq!(p.blockers.len(), 2);
    c.prescription = Some(rx.clone());
    assert_eq!(be.preview_cart(&env.ctx, &c).unwrap().blockers.len(), 1);
    assert!(matches!(
        be.complete_sale(&env.ctx, &c, vec![pay(PaymentMode::Cash, 30 * R)], "h1"),
        Err(ApiError::Validation(_))
    ));
    // Prescription data without the doctor name is not sufficient.
    let who = be
        .save_customer(
            &env.ctx,
            Customer {
                name: "Kiran".into(),
                phone: "9000000003".into(),
                ..Customer::default()
            },
        )
        .unwrap();
    c.customer_id = Some(who.id.clone());
    c.prescription = Some(Prescription {
        doctor_name: String::new(),
        ..rx.clone()
    });
    assert_eq!(be.preview_cart(&env.ctx, &c).unwrap().blockers.len(), 1);
    c.prescription = Some(rx.clone());
    let sale = be
        .complete_sale(&env.ctx, &c, vec![pay(PaymentMode::Cash, 30 * R)], "h1")
        .unwrap();
    assert_eq!(sale.prescription, Some(rx));
    assert_eq!(sale.customer.unwrap().id, who.id);
    // A medicine without a schedule needs no prescription.
    let paracetamol = be
        .scan(&env.ctx, "8903000000019")
        .unwrap()
        .products
        .remove(0);
    let p = be
        .preview_cart(&env.ctx, &cart(&paracetamol, 10_000))
        .unwrap();
    assert!(!p.needs_prescription && !p.needs_customer && p.blockers.is_empty());
}

#[test]
fn inter_state_b2b_sale_gives_igst() {
    let env = setup(BusinessProfile::General, false);
    let be = &env.be;
    let soap = product(&env, "Soap", 118 * R, 1800, "1001");
    stock_in(&env, &soap, 10_000, 80 * R);
    be.open_shift(&env.ctx, 0).unwrap();
    let b2b = CartInput {
        buyer_gstin: "29ABCDE1234F1Z5".into(),
        ..cart(&soap, 2_000)
    };
    let sale = be
        .complete_sale(&env.ctx, &b2b, vec![pay(PaymentMode::Upi, 236 * R)], "g1")
        .unwrap();
    let l = &sale.preview.lines[0];
    assert!(sale.preview.is_inter_state);
    assert_eq!((l.taxable, l.igst, l.cgst, l.sgst), (200 * R, 36 * R, 0, 0));
    assert_eq!(
        (
            sale.place_of_supply.as_str(),
            sale.buyer_gstin.as_str(),
            sale.invoice_type.as_str()
        ),
        ("29", "29ABCDE1234F1Z5", "TAX_INVOICE")
    );
    // Same state B2B: CGST and SGST.
    let local = CartInput {
        buyer_gstin: "36ABCDE1234F1Z5".into(),
        ..cart(&soap, 1_000)
    };
    let sale = be
        .complete_sale(&env.ctx, &local, vec![pay(PaymentMode::Upi, 118 * R)], "g2")
        .unwrap();
    let l = &sale.preview.lines[0];
    assert_eq!((l.igst, l.cgst, l.sgst), (0, 9 * R, 9 * R));
    // An explicit place of supply has priority over the GSTIN.
    let pos = CartInput {
        place_of_supply: "27".into(),
        ..local
    };
    assert!(be.preview_cart(&env.ctx, &pos).unwrap().is_inter_state);
    // Composition dealer: bill of supply, no tax.
    let mut settings = be.settings().unwrap();
    settings.is_composition = true;
    be.save_settings(&env.ctx, settings).unwrap();
    let sale = be
        .complete_sale(
            &env.ctx,
            &cart(&soap, 1_000),
            vec![pay(PaymentMode::Cash, 118 * R)],
            "g3",
        )
        .unwrap();
    assert_eq!(
        (
            sale.invoice_type.as_str(),
            sale.preview.tax_total,
            sale.preview.taxable_total
        ),
        ("BILL_OF_SUPPLY", 0, 118 * R)
    );
}

#[test]
fn bill_numbers_are_gap_free_and_reset_on_a_new_financial_year() {
    let env = setup(BusinessProfile::General, false);
    let be = &env.be;
    let pen = product(&env, "Pen", 10 * R, 1800, "1101");
    stock_in(&env, &pen, 50_000, 5 * R);
    be.open_shift(&env.ctx, 0).unwrap();
    let sell = |key: &str| {
        be.complete_sale(
            &env.ctx,
            &cart(&pen, 1_000),
            vec![pay(PaymentMode::Cash, 10 * R)],
            key,
        )
        .unwrap()
    };
    let number = |s: &Sale| {
        s.bill_no
            .rsplit('/')
            .next()
            .unwrap()
            .parse::<u32>()
            .unwrap()
    };
    let fy = |s: &Sale| s.bill_no.split('/').nth(1).unwrap().to_string();
    let (s1, s2) = (sell("a"), sell("b"));
    be.void_sale(&env.ctx, &s2.id, "Mistake").unwrap();
    // A failed sale and a voided bill do not make a gap or a repeat.
    assert!(be
        .complete_sale(
            &env.ctx,
            &cart(&pen, 1_000),
            vec![pay(PaymentMode::Cash, R)],
            "bad"
        )
        .is_err());
    let s3 = sell("c");
    assert_eq!((number(&s1), number(&s2), number(&s3)), (1, 2, 3));
    assert_eq!(fy(&s1), fy(&s3));
    // Move the start month of the financial year so that today is in a different financial year.
    let mut settings = be.settings().unwrap();
    let month: u8 = s1.at[5..7].parse().unwrap();
    settings.fy_start_month = if month == 12 { 1 } else { month + 1 };
    be.save_settings(&env.ctx, settings.clone()).unwrap();
    let n1 = sell("d");
    assert_ne!(fy(&n1), fy(&s1));
    assert_eq!((number(&n1), number(&sell("e"))), (1, 2));
    // Back in the first financial year, the series continues.
    settings.fy_start_month = 4;
    be.save_settings(&env.ctx, settings).unwrap();
    let s4 = sell("f");
    assert_eq!((fy(&s4), number(&s4)), (fy(&s1), 4));
    let all = be.search_sales(&env.ctx, "", "", "", 50).unwrap();
    let mut numbers: Vec<&str> = all.iter().map(|s| s.bill_no.as_str()).collect();
    numbers.sort_unstable();
    numbers.dedup();
    assert_eq!(numbers.len(), 6);
    assert!(all.iter().all(|s| s.bill_no.len() <= 16));
}

#[test]
fn two_threads_sell_the_last_unit_on_a_file_database() {
    let path = temp_db("race");
    let env = onboard(
        SqliteBackend::open(&path).unwrap(),
        BusinessProfile::General,
        false,
    );
    let pen = product(&env, "Pen", 10 * R, 1800, "1201");
    for round in 0..5 {
        stock_in(&env, &pen, 1_000, 5 * R);
        if round == 0 {
            env.be.open_shift(&env.ctx, 0).unwrap();
        }
        // Two connections to the same file, one for each thread.
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let handles: Vec<_> = (0..2)
            .map(|i| {
                let (path, ctx, c, barrier) = (
                    path.clone(),
                    env.ctx.clone(),
                    cart(&pen, 1_000),
                    barrier.clone(),
                );
                std::thread::spawn(move || {
                    let be = SqliteBackend::open(&path).unwrap();
                    barrier.wait();
                    be.complete_sale(
                        &ctx,
                        &c,
                        vec![pay(PaymentMode::Cash, 10 * R)],
                        &format!("race-{round}-{i}"),
                    )
                })
            })
            .collect();
        let results: Vec<ApiResult<Sale>> =
            handles.into_iter().map(|h| h.join().unwrap()).collect();
        assert_eq!(
            results.iter().filter(|r| r.is_ok()).count(),
            1,
            "{results:?}"
        );
        assert_eq!(
            results
                .iter()
                .filter(|r| matches!(r, Err(ApiError::OutOfStock(_))))
                .count(),
            1,
            "{results:?}"
        );
        assert_eq!(stock(&env, &pen), 0);
    }
    // Five sales, five numbers, no gap.
    let mut numbers: Vec<String> = env
        .be
        .search_sales(&env.ctx, "", "", "", 50)
        .unwrap()
        .into_iter()
        .map(|s| s.bill_no)
        .collect();
    numbers.sort();
    assert_eq!(numbers.len(), 5);
    assert!(numbers[0].ends_with("/000001") && numbers[4].ends_with("/000005"));
    assert!(env.be.integrity_check().unwrap().is_empty());
}

#[test]
fn database_is_consistent_after_a_drop_without_a_clean_close() {
    let path = temp_db("crash");
    let (ctx, pen, bill_no) = {
        let env = onboard(
            SqliteBackend::open(&path).unwrap(),
            BusinessProfile::General,
            false,
        );
        let pen = product(&env, "Pen", 10 * R, 1800, "1301");
        stock_in(&env, &pen, 10_000, 5 * R);
        env.be.open_shift(&env.ctx, 100 * R).unwrap();
        let mut last = String::new();
        for i in 0..5 {
            last = env
                .be
                .complete_sale(
                    &env.ctx,
                    &cart(&pen, 1_000),
                    vec![pay(PaymentMode::Cash, 10 * R)],
                    &format!("k{i}"),
                )
                .unwrap()
                .bill_no;
        }
        let (ctx, be) = (env.ctx.clone(), env.be);
        // No clean close: the connection is never closed and the WAL file has no checkpoint.
        std::mem::forget(be);
        (ctx, pen, last)
    };
    let be = SqliteBackend::open(&path).unwrap();
    assert_eq!(be.integrity_check().unwrap(), Vec::<String>::new());
    let sales = be.search_sales(&ctx, "", "", "", 50).unwrap();
    assert_eq!(sales.len(), 5);
    assert!(sales.iter().any(|s| s.bill_no == bill_no));
    assert_eq!(be.product(&ctx, &pen.id).unwrap().stock, 5_000);
    assert_eq!(be.current_shift(&ctx).unwrap().unwrap().bill_count, 5);
    // The idempotency key survives: a retry after the restart gives the same bill.
    let again = be
        .complete_sale(
            &ctx,
            &cart(&pen, 1_000),
            vec![pay(PaymentMode::Cash, 10 * R)],
            "k4",
        )
        .unwrap();
    assert_eq!(again.bill_no, bill_no);
    // The next sale continues the series.
    let next = be
        .complete_sale(
            &ctx,
            &cart(&pen, 1_000),
            vec![pay(PaymentMode::Cash, 10 * R)],
            "k5",
        )
        .unwrap();
    assert!(next.bill_no.ends_with("/000006"));
    assert!(be.integrity_check().unwrap().is_empty());
}

#[test]
fn partial_return_restores_tenders_and_reverses_points_in_proportion() {
    let env = setup(BusinessProfile::General, false);
    let be = &env.be;
    let pen = product(&env, "Pen", 100 * R, 1800, "1401");
    stock_in(&env, &pen, 50_000, 50 * R);
    be.open_shift(&env.ctx, 1000 * R).unwrap();
    let who = be
        .save_customer(
            &env.ctx,
            Customer {
                name: "Kiran".into(),
                phone: "9000000004".into(),
                credit_limit: 500 * R,
                ..Customer::default()
            },
        )
        .unwrap();
    be.save_loyalty_settings(
        &env.ctx,
        LoyaltySettings {
            is_enabled: true,
            points_per_100: 10,
            point_value: R,
            min_redeem_points: 5,
        },
    )
    .unwrap();
    be.issue_gift_voucher(&env.ctx, "GV1", 100 * R).unwrap();
    let for_customer = |qty: Milli| CartInput {
        customer_id: Some(who.id.clone()),
        ..cart(&pen, qty)
    };
    // First bill: 1000 in cash earns 100 points.
    be.complete_sale(
        &env.ctx,
        &for_customer(10_000),
        vec![pay(PaymentMode::Cash, 1000 * R)],
        "r0",
    )
    .unwrap();
    assert_eq!(customer(&env, "Kiran").loyalty_points, 100);
    // Second bill: 200 = khata 50 + voucher 60 + points 20 + cash 70. It earns 18 points on 180.
    let two = CartInput {
        lines: vec![line("a", &pen, 1_000), line("b", &pen, 1_000)],
        customer_id: Some(who.id.clone()),
        ..CartInput::default()
    };
    let payments = vec![
        pay(PaymentMode::Khata, 50 * R),
        PaymentInput {
            mode: PaymentMode::Voucher,
            amount: 60 * R,
            reference: "GV1".into(),
        },
        pay(PaymentMode::Loyalty, 20 * R),
        pay(PaymentMode::Cash, 70 * R),
    ];
    let sale = be.complete_sale(&env.ctx, &two, payments, "r1").unwrap();
    let c = customer(&env, "Kiran");
    assert_eq!((c.khata_balance, c.loyalty_points), (50 * R, 100 - 20 + 18));
    assert_eq!(be.gift_vouchers().unwrap()[0].balance, 40 * R);
    let cash = |be: &SqliteBackend| {
        be.current_shift(&env.ctx)
            .unwrap()
            .unwrap()
            .totals
            .iter()
            .find(|t| t.mode == PaymentMode::Cash)
            .unwrap()
            .expected
    };
    assert_eq!(cash(be), 2070 * R);

    // Return one of two pens (100) with a cash refund. Khata and voucher take the value first: no cash goes out.
    let give_back = |key: &str| {
        let lines = vec![ReturnLineInput {
            sale_line_key: key.into(),
            qty: 1_000,
            to_damage: false,
        }];
        be.return_sale(
            &env.ctx,
            ReturnInput {
                sale_id: sale.id.clone(),
                lines,
                refund_mode: PaymentMode::Cash,
                reason: "Not needed".into(),
            },
        )
        .unwrap()
    };
    let parts = |r: &SaleReturn| {
        r.refunds
            .iter()
            .map(|p| (p.mode, p.amount))
            .collect::<Vec<_>>()
    };
    let first = give_back("a");
    assert_eq!(first.total, 100 * R);
    assert_eq!(
        parts(&first),
        vec![(PaymentMode::Khata, 50 * R), (PaymentMode::Voucher, 50 * R)]
    );
    assert_eq!(first.refunds[1].reference, "GV1");
    let c = customer(&env, "Kiran");
    // Half of the bill is back: half of the 18 earned points are reversed.
    assert_eq!((c.khata_balance, c.loyalty_points), (0, 98 - 9));
    assert_eq!(be.gift_vouchers().unwrap()[0].balance, 90 * R);
    assert_eq!(cash(be), 2070 * R);

    // Return the second pen: voucher 10, points 20, cash 70. All earned points of the bill are reversed.
    let second = give_back("b");
    assert_eq!(
        parts(&second),
        vec![
            (PaymentMode::Voucher, 10 * R),
            (PaymentMode::Loyalty, 20 * R),
            (PaymentMode::Cash, 70 * R)
        ]
    );
    assert_eq!(
        parts(&second).iter().map(|p| p.1).sum::<i64>(),
        second.total
    );
    let c = customer(&env, "Kiran");
    assert_eq!((c.khata_balance, c.loyalty_points), (0, 100));
    assert_eq!(be.gift_vouchers().unwrap()[0].balance, 100 * R);
    assert_eq!(cash(be), 2000 * R);
    assert_eq!(stock(&env, &pen), 40_000);
    assert!(be.integrity_check().unwrap().is_empty());

    // Points are reversed in proportion over three returns of one line: 30 earned, 10 for each unit.
    let three = be
        .complete_sale(
            &env.ctx,
            &for_customer(3_000),
            vec![pay(PaymentMode::Upi, 300 * R)],
            "r2",
        )
        .unwrap();
    assert_eq!(customer(&env, "Kiran").loyalty_points, 130);
    for expected in [120, 110, 100] {
        let lines = vec![ReturnLineInput {
            sale_line_key: "a".into(),
            qty: 1_000,
            to_damage: false,
        }];
        let r = be
            .return_sale(
                &env.ctx,
                ReturnInput {
                    sale_id: three.id.clone(),
                    lines,
                    refund_mode: PaymentMode::Upi,
                    reason: String::new(),
                },
            )
            .unwrap();
        assert_eq!(parts(&r), vec![(PaymentMode::Upi, 100 * R)]);
        assert_eq!(customer(&env, "Kiran").loyalty_points, expected);
    }
    // A khata refund by choice gives the customer a credit.
    let four = be
        .complete_sale(
            &env.ctx,
            &for_customer(1_000),
            vec![pay(PaymentMode::Cash, 100 * R)],
            "r3",
        )
        .unwrap();
    let lines = vec![ReturnLineInput {
        sale_line_key: "a".into(),
        qty: 1_000,
        to_damage: false,
    }];
    be.return_sale(
        &env.ctx,
        ReturnInput {
            sale_id: four.id,
            lines,
            refund_mode: PaymentMode::Khata,
            reason: String::new(),
        },
    )
    .unwrap();
    assert_eq!(customer(&env, "Kiran").khata_balance, -100 * R);
}

#[test]
fn timezone_setting_is_validated() {
    let env = setup(BusinessProfile::General, false);
    let mut settings = env.be.settings().unwrap();
    assert_eq!(settings.timezone, "Asia/Kolkata");
    for bad in ["America/New_York", "Europe/London", "IST", ""] {
        settings.timezone = bad.into();
        assert!(
            matches!(
                env.be.save_settings(&env.ctx, settings.clone()),
                Err(ApiError::Validation(_))
            ),
            "{bad}"
        );
    }
    for good in ["UTC", "+05:30", "UTC-08:00", "Asia/Dubai", "Asia/Kolkata"] {
        settings.timezone = good.into();
        env.be.save_settings(&env.ctx, settings.clone()).unwrap();
    }
}

#[test]
fn customer_purchase_detail_and_shift_close_preview() {
    let env = setup(BusinessProfile::General, false);
    let be = &env.be;
    let pen = product(&env, "Pen", 100 * R, 1800, "1501");
    // Purchase detail.
    let supplier = be
        .save_supplier(
            &env.ctx,
            Supplier {
                name: "Lakshmi Traders".into(),
                ..Supplier::default()
            },
        )
        .unwrap();
    let line = PurchaseLineInput {
        product_id: pen.id.clone(),
        batch_no: "B1".into(),
        expiry: "2030-01-31".into(),
        qty: 10_000,
        free_qty: 1_000,
        rate: 50 * R,
        discount_bps: 1000,
        mrp: 100 * R,
        price: 95 * R,
    };
    let input = PurchaseInput {
        supplier_id: Some(supplier.id.clone()),
        invoice_no: "INV-9".into(),
        invoice_date: "2026-11-25".into(),
        lines: vec![line],
        paid: 31 * R,
        ..PurchaseInput::default()
    };
    let summary = be.save_purchase(&env.ctx, input).unwrap();
    let detail = be.purchase(&env.ctx, &summary.id).unwrap();
    assert_eq!(detail.summary, summary);
    assert_eq!(
        (
            detail.supplier_id.as_deref(),
            detail.invoice_date.as_str(),
            detail.paid
        ),
        (Some(supplier.id.as_str()), "2026-11-25", 31 * R)
    );
    assert_eq!(
        (detail.taxable_total, detail.tax_total, detail.summary.total),
        (450 * R, 81 * R, 531 * R)
    );
    let l = &detail.lines[0];
    assert_eq!(
        (
            l.product_name.as_str(),
            l.batch_no.as_str(),
            l.expiry.as_str()
        ),
        ("Pen", "B1", "2030-01-31")
    );
    assert_eq!(
        (
            l.qty,
            l.free_qty,
            l.rate,
            l.discount_bps,
            l.tax_rate_bps,
            l.mrp,
            l.price,
            l.line_total
        ),
        (10_000, 1_000, 50 * R, 1000, 1800, 100 * R, 95 * R, 531 * R)
    );
    assert!(matches!(
        be.purchase(&env.ctx, &"missing".to_string()),
        Err(ApiError::NotFound(_))
    ));

    // Customer with the khata balance and the points.
    be.save_loyalty_settings(
        &env.ctx,
        LoyaltySettings {
            is_enabled: true,
            points_per_100: 10,
            point_value: R,
            min_redeem_points: 5,
        },
    )
    .unwrap();
    let who = be
        .save_customer(
            &env.ctx,
            Customer {
                name: "Kiran".into(),
                phone: "9000000005".into(),
                credit_limit: 500 * R,
                ..Customer::default()
            },
        )
        .unwrap();
    be.open_shift(&env.ctx, 500 * R).unwrap();
    let for_customer = CartInput {
        customer_id: Some(who.id.clone()),
        bill_discount: Discount::Amount(5 * R),
        ..cart(&pen, 2_000)
    };
    let s1 = be
        .complete_sale(
            &env.ctx,
            &for_customer,
            vec![
                pay(PaymentMode::Khata, 85 * R),
                pay(PaymentMode::Cash, 100 * R),
            ],
            "x1",
        )
        .unwrap();
    let c = be.customer(&who.id).unwrap();
    assert_eq!(
        (
            c.name.as_str(),
            c.khata_balance,
            c.loyalty_points,
            c.credit_limit
        ),
        ("Kiran", 85 * R, 18, 500 * R)
    );
    assert!(matches!(
        be.customer(&"missing".to_string()),
        Err(ApiError::NotFound(_))
    ));

    // Shift numbers: counts for each mode, discount, tax, and returns.
    be.complete_sale(
        &env.ctx,
        &cart(&pen, 1_000),
        vec![pay(PaymentMode::Cash, 95 * R)],
        "x2",
    )
    .unwrap();
    let voided = be
        .complete_sale(
            &env.ctx,
            &cart(&pen, 1_000),
            vec![pay(PaymentMode::Upi, 95 * R)],
            "x3",
        )
        .unwrap();
    be.void_sale(&env.ctx, &voided.id, "Mistake").unwrap();
    let lines = vec![ReturnLineInput {
        sale_line_key: "a".into(),
        qty: 1_000,
        to_damage: false,
    }];
    be.return_sale(
        &env.ctx,
        ReturnInput {
            sale_id: s1.id.clone(),
            lines,
            refund_mode: PaymentMode::Cash,
            reason: String::new(),
        },
    )
    .unwrap();
    let open = be.current_shift(&env.ctx).unwrap().unwrap();
    let count = |s: &Shift, m: PaymentMode| {
        s.mode_counts
            .iter()
            .find(|c| c.mode == m)
            .map(|c| c.count)
            .unwrap_or(0)
    };
    assert_eq!((open.bill_count, open.return_count), (2, 1));
    assert_eq!(
        (
            count(&open, PaymentMode::Cash),
            count(&open, PaymentMode::Khata),
            count(&open, PaymentMode::Upi)
        ),
        (2, 1, 0)
    );
    assert_eq!(open.discount_total, 5 * R);
    assert_eq!(
        open.tax_total,
        s1.preview.tax_total + 95 * R
            - rasidu_core::gst::split_inclusive(95 * R, 1800, 0, false).taxable
    );
    assert!(!open.needs_approval);

    // Close preview: the owner needs no approval. A cashier with a large variance does.
    let counted = |cash: i64| {
        vec![ModeTotal {
            mode: PaymentMode::Cash,
            counted: cash,
            ..ModeTotal::default()
        }]
    };
    let expected_cash = open
        .totals
        .iter()
        .find(|t| t.mode == PaymentMode::Cash)
        .unwrap()
        .expected;
    let preview = be
        .shift_close_preview(&env.ctx, counted(expected_cash - 300 * R))
        .unwrap();
    assert_eq!(
        (preview.variance, preview.needs_approval),
        (-300 * R, false)
    );
    assert!(preview.closed_at.is_none());
    assert!(be.current_shift(&env.ctx).unwrap().is_some());
    be.close_shift(&env.ctx, counted(expected_cash), None)
        .unwrap();
    assert!(matches!(
        be.shift_close_preview(&env.ctx, counted(0)),
        Err(ApiError::Validation(_))
    ));

    let u = UserInput {
        name: "Ravi".into(),
        username: "ravi".into(),
        role: RoleKind::Cashier,
        store_ids: vec![env.ctx.store_id.clone()],
        password: Some("pass1".into()),
        is_active: true,
        ..UserInput::default()
    };
    let ravi = be.save_user(&env.ctx, u).unwrap();
    let cctx = Ctx {
        user_id: ravi.id,
        ..env.ctx.clone()
    };
    be.open_shift(&cctx, 1000 * R).unwrap();
    // Variance at the limit (100): no approval. Above the limit: approval.
    let at_limit = be.shift_close_preview(&cctx, counted(900 * R)).unwrap();
    assert_eq!(
        (at_limit.variance, at_limit.needs_approval),
        (-100 * R, false)
    );
    let over = be.shift_close_preview(&cctx, counted(800 * R)).unwrap();
    assert_eq!((over.variance, over.needs_approval), (-200 * R, true));
    assert_eq!(
        over.totals
            .iter()
            .find(|t| t.mode == PaymentMode::Cash)
            .map(|t| (t.expected, t.counted)),
        Some((1000 * R, 800 * R))
    );
    assert!(matches!(
        be.close_shift(&cctx, counted(800 * R), None),
        Err(ApiError::PermissionDenied(_))
    ));
    let closed = be
        .close_shift(&cctx, counted(800 * R), Some(env.owner.id.clone()))
        .unwrap();
    assert_eq!(closed.variance, -200 * R);
    assert!(closed.closed_at.is_some());
}

#[test]
fn edited_bill_shows_net_payments_and_void_reverses_the_net() {
    let env = setup(BusinessProfile::General, false);
    let be = &env.be;
    let pen = product(&env, "Pen", 100 * R, 1800, "1601");
    stock_in(&env, &pen, 10_000, 50 * R);
    be.open_shift(&env.ctx, 500 * R).unwrap();
    let who = be
        .save_customer(
            &env.ctx,
            Customer {
                name: "Kiran".into(),
                phone: "9000000006".into(),
                credit_limit: 1000 * R,
                ..Customer::default()
            },
        )
        .unwrap();
    let c = CartInput {
        customer_id: Some(who.id.clone()),
        ..cart(&pen, 2_000)
    };
    let sale = be
        .complete_sale(
            &env.ctx,
            &c,
            vec![
                pay(PaymentMode::Khata, 150 * R),
                pay(PaymentMode::Cash, 50 * R),
            ],
            "e1",
        )
        .unwrap();
    assert_eq!(be.sale_version(&sale.id).unwrap(), 1);
    assert!(matches!(
        be.sale_version(&"missing".to_string()),
        Err(ApiError::NotFound(_))
    ));
    let tenders = |s: &Sale| {
        s.payments
            .iter()
            .map(|p| (p.mode, p.amount))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        tenders(&sale),
        vec![(PaymentMode::Khata, 150 * R), (PaymentMode::Cash, 50 * R)]
    );

    // Edit 1: three pens. The customer pays the difference of 100 on khata.
    let mut edit = be.sale_edit_input(&env.ctx, &sale.id).unwrap();
    edit.lines[0].qty = 3_000;
    edit.settlement = vec![SettlementLine {
        mode: PaymentMode::Khata,
        amount: 100 * R,
        ..SettlementLine::default()
    }];
    edit.reason = "One more pen".into();
    be.sale_edit_commit(&env.ctx, edit, "e2").unwrap();
    // One line for each tender with the net amount, not one line for each payment row.
    let after = be.sale(&sale.id).unwrap();
    assert_eq!(
        tenders(&after),
        vec![(PaymentMode::Khata, 250 * R), (PaymentMode::Cash, 50 * R)]
    );
    assert_eq!(be.sale_version(&sale.id).unwrap(), 2);
    assert_eq!(be.customer(&who.id).unwrap().khata_balance, 250 * R);

    // Edit 2: one pen. The difference of 200 goes back as the back end suggests.
    let mut edit = be.sale_edit_input(&env.ctx, &sale.id).unwrap();
    edit.lines[0].qty = 1_000;
    let preview = be.sale_edit_preview(&env.ctx, &edit).unwrap();
    assert_eq!(preview.delta, -200 * R);
    edit.settlement = preview.suggested_settlement.clone();
    edit.reason = "Two pens back".into();
    be.sale_edit_commit(&env.ctx, edit, "e3").unwrap();
    let after = be.sale(&sale.id).unwrap();
    assert_eq!(be.sale_version(&sale.id).unwrap(), 3);
    assert_eq!(after.preview.grand_total, 100 * R);
    assert_eq!(
        after.payments.iter().map(|p| p.amount).sum::<i64>(),
        100 * R
    );
    // No tender is there two times, and no tender has a zero amount.
    assert!(after.payments.iter().all(|p| p.amount != 0));
    let mut modes: Vec<String> = after
        .payments
        .iter()
        .map(|p| format!("{:?}{}", p.mode, p.reference))
        .collect();
    modes.sort();
    modes.dedup();
    assert_eq!(modes.len(), after.payments.len());
    let khata_before_void = be.customer(&who.id).unwrap().khata_balance;
    assert_eq!(
        khata_before_void,
        after
            .payments
            .iter()
            .filter(|p| p.mode == PaymentMode::Khata)
            .map(|p| p.amount)
            .sum::<i64>()
    );

    // Void: stock, khata, and the shift totals go back to the start.
    let voided = be
        .void_sale(&env.ctx, &sale.id, "Customer cancelled")
        .unwrap();
    assert_eq!(voided.status, "VOIDED");
    assert_eq!(stock(&env, &pen), 10_000);
    assert_eq!(be.customer(&who.id).unwrap().khata_balance, 0);
    let shift = be.current_shift(&env.ctx).unwrap().unwrap();
    let expected = |m: PaymentMode| {
        shift
            .totals
            .iter()
            .find(|t| t.mode == m)
            .map(|t| t.expected)
            .unwrap_or(0)
    };
    assert_eq!(
        (
            expected(PaymentMode::Cash),
            expected(PaymentMode::Khata),
            shift.bill_count
        ),
        (500 * R, 0, 0)
    );
    // Each khata entry has one positive side. The integrity check needs no exception.
    let ledger = be.customer_ledger(&who.id, "", "").unwrap();
    assert!(
        ledger.iter().all(|e| e.debit >= 0 && e.credit >= 0),
        "{ledger:?}"
    );
    assert_eq!(
        ledger.iter().filter(|e| e.kind == "SALE_VOID").count(),
        if khata_before_void == 0 { 0 } else { 1 }
    );
    assert!(be.integrity_check().unwrap().is_empty());
}
