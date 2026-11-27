//! S2/B2 integration tests: stock take, purchase orders, expiry returns, bill edit, and small items.
//! All steps go through the `Backend` trait. Only the upgrade test and a few checks read the file with SQL.
use rasidu_api::*;
use rasidu_store::SqliteBackend;
use rusqlite::Connection;

const R: i64 = MICROS_PER_RUPEE;
const U: i64 = MILLI_PER_UNIT;

struct W {
    be: SqliteBackend,
    path: std::path::PathBuf,
    dir: std::path::PathBuf,
    owner: Ctx,
    tea: Product,
    soap: Product,
    supplier: Supplier,
}

fn world(name: &str) -> W {
    let dir = std::env::temp_dir().join(format!("rasidu_b2_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("db.sqlite");
    let be = SqliteBackend::open(&path).unwrap();
    let session = be
        .onboard(OnboardingInput {
            org_name: "Test Mart".into(),
            store: Store {
                name: "Main".into(),
                state_code: "36".into(),
                is_active: true,
                ..Default::default()
            },
            owner_name: "Owner".into(),
            owner_username: "owner".into(),
            owner_password: "secret1".into(),
            owner_pin: "1234".into(),
            ..Default::default()
        })
        .unwrap();
    let store = be.stores().unwrap().remove(0);
    let register = be
        .registers(&store.id)
        .unwrap()
        .first()
        .map(|r| r.id.clone());
    let owner = Ctx {
        user_id: session.user.id.clone(),
        store_id: store.id.clone(),
        register_id: register,
    };
    let rate = be
        .tax_rates()
        .unwrap()
        .into_iter()
        .find(|t| t.rate_bps == 1800)
        .map(|t| t.id);
    let mk = |name: &str, sku: &str, price: i64| {
        be.save_product(
            &owner,
            Product {
                name: name.into(),
                sku: sku.into(),
                hsn: "0902".into(),
                tax_rate_id: rate.clone(),
                base_unit: "pcs".into(),
                mrp: price,
                price,
                is_active: true,
                ..Default::default()
            },
        )
        .unwrap()
    };
    let tea = mk("Tea 250g", "TEA", 118 * R);
    let soap = mk("Soap", "SOAP", 59 * R);
    let supplier = be
        .save_supplier(
            &owner,
            Supplier {
                name: "Agency".into(),
                state_code: "36".into(),
                ..Default::default()
            },
        )
        .unwrap();
    // 20 of each at cost 50 and 25 rupees.
    be.save_purchase(
        &owner,
        PurchaseInput {
            supplier_id: Some(supplier.id.clone()),
            invoice_no: "INV-1".into(),
            invoice_date: "2026-01-01".into(),
            lines: vec![
                PurchaseLineInput {
                    product_id: tea.id.clone(),
                    qty: 20 * U,
                    rate: 50 * R,
                    mrp: 118 * R,
                    price: 118 * R,
                    ..Default::default()
                },
                PurchaseLineInput {
                    product_id: soap.id.clone(),
                    qty: 20 * U,
                    rate: 25 * R,
                    mrp: 59 * R,
                    price: 59 * R,
                    ..Default::default()
                },
            ],
            ..Default::default()
        },
    )
    .unwrap();
    be.open_shift(&owner, 1000 * R).unwrap();
    W {
        be,
        path,
        dir,
        owner,
        tea,
        soap,
        supplier,
    }
}

fn stock(w: &W, p: &Product) -> i64 {
    w.be.lots(&w.owner, &p.id)
        .unwrap()
        .iter()
        .map(|l| l.qty)
        .sum()
}

fn cash(amount: i64) -> PaymentInput {
    PaymentInput {
        mode: PaymentMode::Cash,
        amount,
        reference: String::new(),
    }
}

fn sell(
    w: &W,
    ctx: &Ctx,
    lines: &[(&Product, i64)],
    customer: Option<Id>,
    payments: Vec<PaymentInput>,
    key: &str,
) -> Sale {
    let cart = CartInput {
        lines: lines
            .iter()
            .enumerate()
            .map(|(i, (p, q))| CartLineInput {
                key: format!("k{i}"),
                product_id: p.id.clone(),
                qty: *q,
                ..Default::default()
            })
            .collect(),
        customer_id: customer,
        ..Default::default()
    };
    w.be.complete_sale(ctx, &cart, payments, key).unwrap()
}

fn cash_expected(w: &W, ctx: &Ctx) -> i64 {
    let s = w.be.current_shift(ctx).unwrap().unwrap();
    s.totals
        .iter()
        .find(|t| t.mode == PaymentMode::Cash)
        .map(|t| t.expected)
        .unwrap_or(0)
}

fn assert_clean(w: &W) {
    let p = w.be.integrity_check().unwrap();
    assert!(p.is_empty(), "{p:?}");
}

// ---------- Stock take ----------

#[test]
fn stock_take_full_flow() {
    let w = world("take");
    let t =
        w.be.create_stock_take(
            &w.owner,
            StockTakeInput {
                scope: "ALL".into(),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(t.status, "DRAFT");
    assert!(w
        .be
        .set_stock_count(
            &w.owner,
            &t.id,
            StockCountInput {
                code: "TEA".into(),
                qty: U,
                ..Default::default()
            }
        )
        .is_err());
    let t = w.be.start_stock_take(&w.owner, &t.id).unwrap();
    assert_eq!((t.status.as_str(), t.line_count), ("COUNTING", 2));
    // A sale after the start stays in the stock: the post moves only the difference to the snapshot.
    sell(
        &w,
        &w.owner,
        &[(&w.tea, U)],
        None,
        vec![cash(118 * R)],
        "s1",
    );
    let line =
        w.be.set_stock_count(
            &w.owner,
            &t.id,
            StockCountInput {
                code: "TEA".into(),
                qty: 18 * U,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(line.variance_qty, -2 * U);
    assert_eq!(line.variance_value, -100 * R);
    let soap_lot = w.be.lots(&w.owner, &w.soap.id).unwrap()[0].id.clone();
    let add = |q| StockCountInput {
        lot_id: Some(soap_lot.clone()),
        qty: q,
        add: true,
        ..Default::default()
    };
    w.be.set_stock_count(&w.owner, &t.id, add(5 * U)).unwrap();
    let l = w.be.set_stock_count(&w.owner, &t.id, add(5 * U)).unwrap();
    assert_eq!(l.counted_qty, Some(10 * U));
    assert!(
        w.be.post_stock_take(&w.owner, &t.id).is_err(),
        "post needs REVIEW"
    );
    w.be.review_stock_take(&w.owner, &t.id, false).unwrap();
    let t2 =
        w.be.request_recount(&w.owner, &t.id, vec![l.id.clone()])
            .unwrap();
    assert_eq!((t2.status.as_str(), t2.recount_count), ("COUNTING", 1));
    let d = w.be.stock_take(&w.owner, &t.id, "recount").unwrap();
    assert_eq!(d.lines.len(), 1);
    w.be.set_stock_count(
        &w.owner,
        &t.id,
        StockCountInput {
            lot_id: Some(soap_lot.clone()),
            qty: 19 * U,
            ..Default::default()
        },
    )
    .unwrap();
    w.be.review_stock_take(&w.owner, &t.id, false).unwrap();
    let d = w.be.stock_take(&w.owner, &t.id, "variances").unwrap();
    assert_eq!(d.lines.len(), 2);
    assert_eq!(d.take.variance_value, -100 * R - 25 * R);
    let posted = w.be.post_stock_take(&w.owner, &t.id).unwrap();
    assert_eq!(posted.status, "POSTED");
    assert_eq!(stock(&w, &w.tea), 17 * U, "20 - 1 sold - 2 short");
    assert_eq!(stock(&w, &w.soap), 19 * U);
    assert!(w.be.cancel_stock_take(&w.owner, &t.id, "x").is_err());
    assert_clean(&w);
    // Scope by category and cancel.
    let c =
        w.be.save_category(
            &w.owner,
            Category {
                name: "Drinks".into(),
                ..Default::default()
            },
        )
        .unwrap();
    let t3 =
        w.be.create_stock_take(
            &w.owner,
            StockTakeInput {
                scope: "CATEGORY".into(),
                scope_value: c.id,
                ..Default::default()
            },
        )
        .unwrap();
    let t3 = w.be.start_stock_take(&w.owner, &t3.id).unwrap();
    assert_eq!(t3.line_count, 0);
    assert_eq!(
        w.be.cancel_stock_take(&w.owner, &t3.id, "wrong scope")
            .unwrap()
            .status,
        "CANCELLED"
    );
    assert_eq!(w.be.stock_takes(&w.owner, "", 10).unwrap().len(), 2);
}

// ---------- Purchase orders ----------

#[test]
fn reorder_and_purchase_order_receive() {
    let w = world("po");
    let mut tea = w.tea.clone();
    tea.reorder_level = 30 * U;
    w.be.save_product(&w.owner, tea).unwrap();
    let s = w.be.reorder_suggestions(&w.owner).unwrap();
    assert_eq!(s.len(), 1);
    // Rule: max(2 x 30, sold 0) - stock 20 - on order 0 = 40.
    assert_eq!(s[0].suggested_qty, 40 * U);
    assert_eq!(s[0].supplier_id.as_deref(), Some(w.supplier.id.as_str()));
    assert_eq!(s[0].last_rate, 50 * R);
    let pos =
        w.be.create_purchase_orders(
            &w.owner,
            vec![ReorderPick {
                product_id: w.tea.id.clone(),
                supplier_id: w.supplier.id.clone(),
                qty: 40 * U,
                rate: 50 * R,
            }],
        )
        .unwrap();
    assert_eq!(pos.len(), 1);
    let po = &pos[0];
    assert_eq!((po.status.as_str(), po.total), ("DRAFT", 2000 * R));
    assert!(
        w.be.reorder_suggestions(&w.owner).unwrap().is_empty(),
        "the open order covers the need"
    );
    let po =
        w.be.set_purchase_order_status(&w.owner, &po.id, "SENT")
            .unwrap();
    let text =
        w.be.purchase_order_document(&w.owner, &po.id, "text")
            .unwrap();
    assert!(text.contains(&po.po_no) && text.contains("Tea 250g"));
    assert!(w
        .be
        .purchase_order_document(&w.owner, &po.id, "html")
        .unwrap()
        .contains("<table>"));
    let mut input = w.be.purchase_order_receipt_input(&w.owner, &po.id).unwrap();
    assert_eq!(input.lines[0].qty, 40 * U);
    input.lines[0].qty = 25 * U;
    input.invoice_no = "INV-2".into();
    let po =
        w.be.receive_purchase_order(&w.owner, &po.id, input)
            .unwrap();
    assert_eq!(
        (po.status.as_str(), po.lines[0].received_qty),
        ("PARTIAL", 25 * U)
    );
    assert_eq!(stock(&w, &w.tea), 45 * U);
    let mut input = w.be.purchase_order_receipt_input(&w.owner, &po.id).unwrap();
    assert_eq!(input.lines[0].qty, 15 * U);
    input.invoice_no = "INV-3".into();
    let po =
        w.be.receive_purchase_order(&w.owner, &po.id, input)
            .unwrap();
    assert_eq!((po.status.as_str(), po.purchase_ids.len()), ("RECEIVED", 2));
    assert!(w
        .be
        .set_purchase_order_status(&w.owner, &po.id, "CANCELLED")
        .is_err());
    let wrong = PurchaseInput {
        supplier_id: None,
        ..Default::default()
    };
    assert!(w
        .be
        .receive_purchase_order(&w.owner, &po.id, wrong)
        .is_err());
    assert_clean(&w);
}

// ---------- Expiry returns ----------

#[test]
fn expiry_return_several_lots_and_credit() {
    let w = world("expiry");
    let today =
        w.be.dashboard(&w.owner, None)
            .unwrap()
            .week_sales
            .last()
            .map(|x| x.0.clone())
            .unwrap();
    let soon = {
        // 10 days after today, with SQLite date math.
        let c = Connection::open(&w.path).unwrap();
        let s: String = c
            .query_row("SELECT date(?1, '+10 days')", [&today], |r| r.get(0))
            .unwrap();
        let e: String = c
            .query_row("SELECT date(?1, '-3 days')", [&today], |r| r.get(0))
            .unwrap();
        (s, e)
    };
    w.be.save_purchase(
        &w.owner,
        PurchaseInput {
            supplier_id: Some(w.supplier.id.clone()),
            invoice_no: "INV-EXP".into(),
            invoice_date: today.clone(),
            lines: vec![
                PurchaseLineInput {
                    product_id: w.tea.id.clone(),
                    batch_no: "T1".into(),
                    expiry: soon.0.clone(),
                    qty: 4 * U,
                    rate: 50 * R,
                    ..Default::default()
                },
                PurchaseLineInput {
                    product_id: w.soap.id.clone(),
                    batch_no: "S1".into(),
                    expiry: soon.1.clone(),
                    qty: 6 * U,
                    rate: 25 * R,
                    ..Default::default()
                },
            ],
            ..Default::default()
        },
    )
    .unwrap();
    let lots = w.be.expiry_lots(&w.owner, 30, true).unwrap();
    assert_eq!(lots.len(), 2);
    assert!(lots
        .iter()
        .all(|l| l.supplier_name == "Agency" && l.purchase_invoice_no == "INV-EXP"));
    assert_eq!(w.be.expiry_lots(&w.owner, 30, false).unwrap().len(), 1);
    let before = w.be.search_suppliers("Agency", 1).unwrap()[0].balance;
    let ret =
        w.be.create_supplier_return(
            &w.owner,
            &w.supplier.id,
            lots.iter().map(|l| (l.lot_id.clone(), l.qty)).collect(),
            "",
        )
        .unwrap();
    assert_eq!(ret.lines.len(), 2);
    // 4 x 50 + 6 x 25 = 350, plus 18% GST = 413.
    assert_eq!(ret.total, 413 * R);
    assert_eq!(ret.status, "OPEN");
    assert_eq!(
        w.be.search_suppliers("Agency", 1).unwrap()[0].balance,
        before - 413 * R
    );
    assert!(w.be.expiry_lots(&w.owner, 30, true).unwrap().is_empty());
    let credit = |mode: &str, amount| SupplierCreditInput {
        purchase_return_id: ret.id.clone(),
        amount,
        mode: mode.into(),
        ..Default::default()
    };
    let r =
        w.be.record_supplier_credit(&w.owner, credit("REFUND", 100 * R))
            .unwrap();
    assert_eq!((r.credit_received, r.status.as_str()), (100 * R, "OPEN"));
    assert_eq!(
        w.be.search_suppliers("Agency", 1).unwrap()[0].balance,
        before - 313 * R,
        "a refund uses up the debit note"
    );
    assert!(w
        .be
        .record_supplier_credit(&w.owner, credit("CREDIT_NOTE", 400 * R))
        .is_err());
    let r =
        w.be.record_supplier_credit(&w.owner, credit("CREDIT_NOTE", 313 * R))
            .unwrap();
    assert_eq!(r.status, "SETTLED");
    assert_eq!(
        w.be.supplier_returns(&w.owner, Some(w.supplier.id.clone()), 10)
            .unwrap()
            .len(),
        1
    );
    assert_clean(&w);
}

// ---------- Bill edit ----------

fn edit_of(w: &W, ctx: &Ctx, sale: &Sale) -> SaleEditInput {
    w.be.sale_edit_input(ctx, &sale.id).unwrap()
}

fn sales_qty(w: &W, p: &Product) -> String {
    let t =
        w.be.run_report(
            &w.owner,
            &ReportQuery {
                key: "sales_by_product".into(),
                ..Default::default()
            },
        )
        .unwrap();
    t.rows
        .iter()
        .find(|r| r[0] == p.name)
        .map(|r| r[2].clone())
        .unwrap_or_default()
}

#[test]
fn bill_edit_quantity_lines_and_payments() {
    let w = world("edit");
    let sale = sell(
        &w,
        &w.owner,
        &[(&w.tea, 2 * U)],
        None,
        vec![cash(236 * R)],
        "b1",
    );
    assert_eq!(sale.preview.grand_total, 236 * R);
    let cash0 = cash_expected(&w, &w.owner);

    // Quantity up: 2 -> 3, collect 118 in cash with 2 rupees change.
    let mut e = edit_of(&w, &w.owner, &sale);
    assert_eq!(e.expected_version, 1);
    e.lines[0].qty = 3 * U;
    let pv = w.be.sale_edit_preview(&w.owner, &e).unwrap();
    assert_eq!(
        (pv.delta, pv.blockers.len()),
        (118 * R, 1),
        "{:?}",
        pv.blockers
    );
    assert_eq!(pv.suggested_settlement[0].amount, 118 * R);
    e.settlement = vec![SettlementLine {
        mode: PaymentMode::Cash,
        amount: 120 * R,
        ..Default::default()
    }];
    let r = w.be.sale_edit_commit(&w.owner, e.clone(), "k1").unwrap();
    assert_eq!(
        (r.revision.version, r.change_due, r.sale.preview.grand_total),
        (2, 2 * R, 354 * R)
    );
    assert_eq!(r.sale.bill_no, sale.bill_no);
    assert_eq!(stock(&w, &w.tea), 17 * U);
    assert_eq!(cash_expected(&w, &w.owner), cash0 + 118 * R);
    // Same key again: same revision, no second stock or payment row.
    let again = w.be.sale_edit_commit(&w.owner, e.clone(), "k1").unwrap();
    assert_eq!(again.revision.id, r.revision.id);
    assert_eq!(stock(&w, &w.tea), 17 * U);
    assert_eq!(cash_expected(&w, &w.owner), cash0 + 118 * R);
    // The old version is stale now.
    assert!(matches!(
        w.be.sale_edit_commit(&w.owner, e, "k2"),
        Err(ApiError::Conflict(_))
    ));
    assert_eq!(sales_qty(&w, &w.tea), "3");

    // Remove the tea line, add soap x 2, and tea x 1 as a new line: 59 x 2 + 118 = 236. Refund 118 in cash.
    let mut e = edit_of(&w, &w.owner, &sale);
    assert_eq!(e.expected_version, 2);
    e.lines = vec![
        SaleEditLineInput {
            product_id: w.soap.id.clone(),
            qty: 2 * U,
            ..Default::default()
        },
        SaleEditLineInput {
            product_id: w.tea.id.clone(),
            qty: U,
            ..Default::default()
        },
    ];
    let pv = w.be.sale_edit_preview(&w.owner, &e).unwrap();
    assert_eq!(pv.delta, -118 * R);
    e.settlement = pv.suggested_settlement.clone();
    assert_eq!(e.settlement[0].mode, PaymentMode::Cash);
    let r = w.be.sale_edit_commit(&w.owner, e, "k3").unwrap();
    assert_eq!(r.sale.preview.lines.len(), 2);
    assert_eq!(stock(&w, &w.tea), 19 * U);
    assert_eq!(stock(&w, &w.soap), 18 * U);
    assert_eq!(cash_expected(&w, &w.owner), cash0);
    assert_eq!(sales_qty(&w, &w.tea), "1");
    assert_eq!(sales_qty(&w, &w.soap), "2");
    let shift = w.be.current_shift(&w.owner).unwrap().unwrap();
    assert_eq!((shift.sales_total, shift.bill_count), (236 * R, 1));
    let revs = w.be.sale_revisions(&w.owner, &sale.id).unwrap();
    assert_eq!(revs.len(), 2);
    assert!(
        revs[1].changes.iter().any(|c| c.starts_with("Removed Tea")),
        "{:?}",
        revs[1].changes
    );
    assert!(revs[1].changes.iter().any(|c| c.starts_with("Added Soap")));
    assert_clean(&w);

    // A void after the edits gives back the net: stock and cash return to the start.
    w.be.void_sale(&w.owner, &sale.id, "test").unwrap();
    assert_eq!(stock(&w, &w.tea), 20 * U);
    assert_eq!(stock(&w, &w.soap), 20 * U);
    assert_eq!(cash_expected(&w, &w.owner), cash0 - 236 * R);
    assert_clean(&w);
    let mut e = SaleEditInput {
        sale_id: sale.id.clone(),
        expected_version: 3,
        ..Default::default()
    };
    e.lines = vec![SaleEditLineInput {
        product_id: w.tea.id.clone(),
        qty: U,
        ..Default::default()
    }];
    assert!(
        w.be.sale_edit_commit(&w.owner, e, "k4").is_err(),
        "a cancelled bill cannot change"
    );
}

#[test]
fn bill_edit_khata_refund_and_blocked_cases() {
    let w = world("edit2");
    let cust =
        w.be.save_customer(
            &w.owner,
            Customer {
                name: "Ravi".into(),
                phone: "9848022338".into(),
                credit_limit: 1000 * R,
                ..Default::default()
            },
        )
        .unwrap();
    let sale = sell(
        &w,
        &w.owner,
        &[(&w.tea, 2 * U)],
        Some(cust.id.clone()),
        vec![PaymentInput {
            mode: PaymentMode::Khata,
            amount: 236 * R,
            reference: String::new(),
        }],
        "kh",
    );
    let mut e = edit_of(&w, &w.owner, &sale);
    e.lines[0].qty = U;
    // UPI cannot get a refund; the amounts must add up.
    e.settlement = vec![SettlementLine {
        mode: PaymentMode::Upi,
        amount: -118 * R,
        ..Default::default()
    }];
    let pv = w.be.sale_edit_preview(&w.owner, &e).unwrap();
    assert!(
        pv.blockers.iter().any(|b| b.contains("UPI")),
        "{:?}",
        pv.blockers
    );
    e.settlement = vec![SettlementLine {
        mode: PaymentMode::Cash,
        amount: -100 * R,
        ..Default::default()
    }];
    assert!(!w
        .be
        .sale_edit_preview(&w.owner, &e)
        .unwrap()
        .blockers
        .is_empty());
    // The suggestion refunds to khata first.
    let pv =
        w.be.sale_edit_preview(&w.owner, &{
            let mut x = e.clone();
            x.settlement.clear();
            x
        })
        .unwrap();
    assert_eq!(pv.suggested_settlement[0].mode, PaymentMode::Khata);
    e.settlement = pv.suggested_settlement.clone();
    // The customer cannot change on a khata bill.
    let other =
        w.be.save_customer(
            &w.owner,
            Customer {
                name: "Other".into(),
                ..Default::default()
            },
        )
        .unwrap();
    let mut bad = e.clone();
    bad.customer_id = Some(other.id);
    assert!(w.be.sale_edit_commit(&w.owner, bad, "x").is_err());
    w.be.sale_edit_commit(&w.owner, e, "k1").unwrap();
    assert_eq!(w.be.customer(&cust.id).unwrap().khata_balance, 118 * R);
    assert_clean(&w);

    // A cashier cannot edit the bill of the owner. A manager path needs a reason.
    let cashier =
        w.be.save_user(
            &w.owner,
            UserInput {
                name: "Cashier".into(),
                username: "cash1".into(),
                role: RoleKind::Cashier,
                store_ids: vec![w.owner.store_id.clone()],
                password: Some("secret1".into()),
                is_active: true,
                ..Default::default()
            },
        )
        .unwrap();
    let reg2 =
        w.be.save_register(
            &w.owner,
            Register {
                store_id: w.owner.store_id.clone(),
                name: "Counter 2".into(),
                is_active: true,
                ..Default::default()
            },
        )
        .unwrap();
    let cctx = Ctx {
        user_id: cashier.id.clone(),
        store_id: w.owner.store_id.clone(),
        register_id: Some(reg2.id),
    };
    let e = edit_of(&w, &w.owner, &sale);
    let mut e2 = e.clone();
    e2.lines[0].qty = 3 * U;
    e2.settlement = vec![SettlementLine {
        mode: PaymentMode::Cash,
        amount: 236 * R,
        ..Default::default()
    }];
    let pv = w.be.sale_edit_preview(&cctx, &e2).unwrap();
    assert!(
        pv.blockers.iter().any(|b| b.contains("own bills")),
        "{:?}",
        pv.blockers
    );
    // The cashier edits an own bill of the open shift without a reason.
    w.be.open_shift(&cctx, 0).unwrap();
    let own = sell(&w, &cctx, &[(&w.soap, U)], None, vec![cash(59 * R)], "c1");
    let mut oe = edit_of(&w, &cctx, &own);
    oe.lines[0].qty = 2 * U;
    oe.settlement = vec![SettlementLine {
        mode: PaymentMode::Cash,
        amount: 59 * R,
        ..Default::default()
    }];
    let pv = w.be.sale_edit_preview(&cctx, &oe).unwrap();
    assert!(
        !pv.requires_reason && pv.blockers.is_empty(),
        "{:?}",
        pv.blockers
    );
    w.be.sale_edit_commit(&cctx, oe, "c-edit").unwrap();
    // The owner edits the cashier's bill: a reason is required.
    let mut me = edit_of(&w, &w.owner, &own);
    me.lines[0].qty = U;
    me.settlement = vec![SettlementLine {
        mode: PaymentMode::Cash,
        amount: -59 * R,
        ..Default::default()
    }];
    let pv = w.be.sale_edit_preview(&w.owner, &me).unwrap();
    assert!(pv.requires_reason && pv.blockers.iter().any(|b| b.contains("reason")));
    me.reason = "Customer took one".into();
    w.be.sale_edit_commit(&w.owner, me, "o-edit").unwrap();
    // No change at all is blocked.
    let same = edit_of(&w, &w.owner, &own);
    assert!(w
        .be
        .sale_edit_preview(&w.owner, &same)
        .unwrap()
        .blockers
        .iter()
        .any(|b| b.contains("Nothing")));

    // A bill with a return cannot change.
    let key = w.be.sale(&own.id).unwrap().preview.lines[0].key.clone();
    w.be.return_sale(
        &w.owner,
        ReturnInput {
            sale_id: own.id.clone(),
            lines: vec![ReturnLineInput {
                sale_line_key: key,
                qty: U,
                to_damage: false,
            }],
            refund_mode: PaymentMode::Cash,
            reason: "r".into(),
        },
    )
    .unwrap();
    let mut re = edit_of(&w, &w.owner, &own);
    re.reason = "x".into();
    re.lines[0].qty = 2 * U;
    assert!(w
        .be
        .sale_edit_preview(&w.owner, &re)
        .unwrap()
        .blockers
        .iter()
        .any(|b| b.contains("return")));

    // Books lock: only the owner sets it, and it blocks older bills.
    assert!(w
        .be
        .set_books_lock(&cctx, Some("2099-01-01".into()))
        .is_err());
    w.be.set_books_lock(&w.owner, Some("2099-01-01".into()))
        .unwrap();
    assert_eq!(w.be.books_lock().unwrap().as_deref(), Some("2099-01-01"));
    let mut le = edit_of(&w, &w.owner, &sale);
    le.lines[0].qty = 2 * U;
    assert!(w
        .be
        .sale_edit_preview(&w.owner, &le)
        .unwrap()
        .blockers
        .iter()
        .any(|b| b.contains("locked")));
    w.be.set_books_lock(&w.owner, None).unwrap();
    assert_clean(&w);
}

#[test]
fn bill_edit_keeps_old_price_and_new_line_gets_today_price() {
    let w = world("clock");
    let sale = sell(
        &w,
        &w.owner,
        &[(&w.tea, U)],
        None,
        vec![cash(118 * R)],
        "p1",
    );
    // The catalog price goes up after the bill.
    let mut tea = w.be.product(&w.owner, &w.tea.id).unwrap();
    tea.price = 130 * R;
    tea.mrp = 130 * R;
    w.be.save_product(&w.owner, tea).unwrap();
    let mut e = edit_of(&w, &w.owner, &sale);
    e.lines[0].qty = 2 * U;
    let pv = w.be.sale_edit_preview(&w.owner, &e).unwrap();
    assert_eq!(pv.new_total, 236 * R, "the retained line keeps 118");
    e.lines.push(SaleEditLineInput {
        product_id: w.tea.id.clone(),
        qty: U,
        ..Default::default()
    });
    let pv = w.be.sale_edit_preview(&w.owner, &e).unwrap();
    // A new line gets the price that a new bill gets today (S1 pricing: lot price, then product price).
    let cart = CartInput {
        lines: vec![CartLineInput {
            key: "n".into(),
            product_id: w.tea.id.clone(),
            qty: U,
            ..Default::default()
        }],
        ..Default::default()
    };
    let today_price = w.be.preview_cart(&w.owner, &cart).unwrap().grand_total;
    assert_eq!(
        pv.new_total,
        236 * R + today_price,
        "a new line gets the price of today"
    );
}

// ---------- Small items ----------

#[test]
fn gstr3b_ageing_customer_bills_and_negative_stock_setting() {
    let w = world("small");
    let cust =
        w.be.save_customer(
            &w.owner,
            Customer {
                name: "Ravi".into(),
                phone: "9848022338".into(),
                credit_limit: 1000 * R,
                ..Default::default()
            },
        )
        .unwrap();
    let sale = sell(
        &w,
        &w.owner,
        &[(&w.tea, 2 * U)],
        Some(cust.id.clone()),
        vec![PaymentInput {
            mode: PaymentMode::Khata,
            amount: 236 * R,
            reference: String::new(),
        }],
        "g1",
    );
    let key = sale.preview.lines[0].key.clone();
    w.be.return_sale(
        &w.owner,
        ReturnInput {
            sale_id: sale.id.clone(),
            lines: vec![ReturnLineInput {
                sale_line_key: key,
                qty: U,
                to_damage: false,
            }],
            refund_mode: PaymentMode::Cash,
            reason: "r".into(),
        },
    )
    .unwrap();
    // GST reports are net of the credit note: 1 unit, taxable 100.
    let t =
        w.be.run_report(
            &w.owner,
            &ReportQuery {
                key: "gst_by_rate".into(),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(t.rows.len(), 1);
    assert_eq!(
        (t.rows[0][1].as_str(), t.rows[0][2].as_str()),
        ("1", "₹100.00")
    );
    let csv = w.dir.join("3b.csv");
    w.be.export_gstr3b_csv(&w.owner, "", "", csv.to_str().unwrap())
        .unwrap();
    let text = std::fs::read_to_string(&csv).unwrap();
    assert!(text.contains("3.1(a),\"Outward taxable supplies"), "{text}");
    assert!(text.contains(",100.00,0.00,9.00,9.00,0.00"), "{text}");
    // ITC: 20 x 50 + 20 x 25 = 1500 taxable, 270 tax, intra-state.
    assert!(
        text.contains("4(A)(5),All other ITC (purchases),,1500.00,0.00,135.00,135.00,0.00"),
        "{text}"
    );
    let ageing = w.be.khata_ageing(&w.owner).unwrap();
    assert_eq!(ageing.len(), 1);
    assert_eq!(ageing[0].total, ageing[0].days_0_30);
    assert_eq!(
        w.be.customer_sales(&w.owner, &cust.id, 10).unwrap().len(),
        1
    );
    // A negative lot is a problem only when negative stock is not allowed.
    let lot = w.be.lots(&w.owner, &w.soap.id).unwrap()[0].id.clone();
    let mut s = w.be.settings().unwrap();
    s.allow_negative_stock = true;
    w.be.save_settings(&w.owner, s.clone()).unwrap();
    w.be.adjust_stock(&w.owner, &lot, -25 * U, "test").unwrap();
    assert_clean(&w);
    s.allow_negative_stock = false;
    w.be.save_settings(&w.owner, s).unwrap();
    assert!(w
        .be
        .integrity_check()
        .unwrap()
        .iter()
        .any(|p| p.contains("negative stock")));
}

#[test]
fn upgrade_from_version_2_database() {
    let dir = std::env::temp_dir().join(format!("rasidu_b2_upgrade_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("old.sqlite");
    {
        let c = Connection::open(&path).unwrap();
        c.execute_batch(include_str!("../src/schema.sql")).unwrap();
        c.execute_batch(include_str!("../src/schema_v2.sql"))
            .unwrap();
        c.execute_batch("PRAGMA user_version = 2").unwrap();
    }
    let be = SqliteBackend::open(&path).unwrap();
    assert!(!be.is_onboarded().unwrap());
    drop(be);
    let c = Connection::open(&path).unwrap();
    let v: i64 = c
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert!(v >= 4);
    for t in [
        "stock_take",
        "stock_take_line",
        "purchase_order",
        "purchase_order_line",
        "purchase_order_receipt",
        "supplier_credit",
        "sale_revision",
    ] {
        let n: i64 = c
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
                [t],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1, "{t}");
        let trig: i64 = c
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'trigger' AND name = ?1",
                [format!("cl_{t}_ai")],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(trig, 1, "change_log trigger of {t}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
