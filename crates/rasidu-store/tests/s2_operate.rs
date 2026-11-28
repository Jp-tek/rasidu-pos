//! S2 integration tests: parties, promo, transfers, reports, admin.
//! The fixtures write store, user, product, lot, and sale rows with SQL,
//! because these tests must not depend on the work of other modules.
use rasidu_api::*;
use rasidu_store::SqliteBackend;
use rusqlite::{params, Connection};

const T: &str = "2026-01-01T00:00:00.000Z";
const R: i64 = MICROS_PER_RUPEE;

struct Fx {
    be: SqliteBackend,
    conn: Connection,
    ctx: Ctx,
    _dir: std::path::PathBuf,
}

fn fx(name: &str) -> Fx {
    let dir = std::env::temp_dir().join(format!("rasidu_s2_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("db.sqlite");
    let be = SqliteBackend::open(&path).unwrap();
    let conn = Connection::open(&path).unwrap();
    conn.busy_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    for (id, prefix) in [("S1", "A"), ("S2", "B")] {
        conn.execute(
            "INSERT INTO store(id, name, state_code, bill_prefix, created_at, updated_at) VALUES (?1, ?1, '36', ?2, ?3, ?3)",
            params![id, prefix, T],
        )
        .unwrap();
    }
    conn.execute(
        "INSERT INTO user(id, name, username, role, created_at, updated_at) VALUES ('U1', 'Owner One', 'owner', 'Owner', ?1, ?1)",
        params![T],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO product(id, name, hsn, mrp, price, reorder_level, created_at, updated_at) VALUES ('P1', 'Soap', '3401', ?1, ?1, 20000, ?2, ?2)",
        params![50 * R, T],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO lot(id, store_id, product_id, batch_no, expiry, cost, mrp, price, qty, created_at, updated_at)
         VALUES ('L1', 'S1', 'P1', 'B1', '2030-01-01', ?1, ?2, ?2, 10000, ?3, ?3)",
        params![30 * R, 50 * R, T],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO stock_movement(id, at, store_id, lot_id, product_id, reason, qty_delta, created_at, updated_at)
         VALUES ('M1', ?1, 'S1', 'L1', 'P1', 'OPENING', 10000, ?1, ?1)",
        params![T],
    )
    .unwrap();
    let ctx = Ctx {
        user_id: "U1".into(),
        store_id: "S1".into(),
        register_id: None,
    };
    Fx {
        be,
        conn,
        ctx,
        _dir: dir,
    }
}

fn cash(amount: Micros) -> PaymentInput {
    PaymentInput {
        mode: PaymentMode::Cash,
        amount,
        reference: String::new(),
    }
}

#[test]
fn customer_quick_add_khata_and_statement() {
    let f = fx("khata");
    let c =
        f.be.save_customer(
            &f.ctx,
            Customer {
                phone: "+91 98480 22338".into(),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(c.phone, "9848022338");
    assert_eq!(c.name, "9848022338");
    let dup = f.be.save_customer(
        &f.ctx,
        Customer {
            name: "X".into(),
            phone: "9848022338".into(),
            ..Default::default()
        },
    );
    assert!(matches!(dup, Err(ApiError::Conflict(_))));
    assert!(matches!(
        f.be.save_customer(
            &f.ctx,
            Customer {
                name: "Y".into(),
                phone: "123".into(),
                ..Default::default()
            }
        ),
        Err(ApiError::Validation(_))
    ));
    f.conn
        .execute(
            "INSERT INTO khata_entry(id, customer_id, store_id, at, kind, ref_no, debit, credit, created_at, updated_at)
             VALUES ('K1', ?1, 'S1', '2025-12-01T10:00:00.000Z', 'SALE', 'A1', ?2, 0, ?3, ?3)",
            params![c.id, 500 * R, T],
        )
        .unwrap();
    let found = f.be.search_customers("98480", 10).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].khata_balance, 500 * R);
    assert!(matches!(
        f.be.collect_khata(&f.ctx, &c.id, cash(0), ""),
        Err(ApiError::Validation(_))
    ));
    let e =
        f.be.collect_khata(&f.ctx, &c.id, cash(200 * R), "part")
            .unwrap();
    assert_eq!(e.credit, 200 * R);
    assert_eq!(e.balance, 300 * R);
    let led = f.be.customer_ledger(&c.id, "", "").unwrap();
    assert_eq!(led.len(), 3);
    assert_eq!(led[0].kind, "OPENING");
    assert_eq!(led[1].balance, 500 * R);
    assert_eq!(led[2].balance, 300 * R);
    // A range after the sale: the opening row carries the sale.
    let led = f.be.customer_ledger(&c.id, "2026-01-01", "").unwrap();
    assert_eq!(led[0].balance, 500 * R);
    let audit = f.be.audit_log(&f.ctx, "customer", 10, 0).unwrap();
    assert_eq!(audit.len(), 1);
    assert_eq!(audit[0].actor_name, "Owner One");
    let ageing =
        f.be.run_report(
            &f.ctx,
            &ReportQuery {
                key: "customer_ageing".into(),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(ageing.rows.len(), 1);
    assert_eq!(ageing.rows[0][6], "₹300.00");
}

#[test]
fn supplier_ledger_and_payment() {
    let f = fx("supplier");
    assert!(f
        .be
        .save_supplier(
            &f.ctx,
            Supplier {
                name: "A".into(),
                gstin: "BAD".into(),
                ..Default::default()
            }
        )
        .is_err());
    let s =
        f.be.save_supplier(
            &f.ctx,
            Supplier {
                name: "Agency".into(),
                gstin: "36aaaca1234a1z5".into(),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(s.state_code, "36");
    f.conn
        .execute(
            "INSERT INTO supplier_ledger_entry(id, supplier_id, at, kind, ref_no, debit, credit, created_at, updated_at)
             VALUES ('E1', ?1, ?2, 'PURCHASE', 'INV1', 0, ?3, ?2, ?2)",
            params![s.id, T, 1000 * R],
        )
        .unwrap();
    let p = f.be.pay_supplier(&f.ctx, &s.id, cash(400 * R), "").unwrap();
    assert_eq!(p.balance, 600 * R);
    let list = f.be.search_suppliers("agen", 10).unwrap();
    assert_eq!(list[0].balance, 600 * R);
    let led = f.be.supplier_ledger(&s.id, "", "").unwrap();
    assert_eq!(led.last().map(|e| e.balance), Some(600 * R));
    let dues =
        f.be.run_report(
            &f.ctx,
            &ReportQuery {
                key: "supplier_dues".into(),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(dues.rows[0][3], "₹600.00");
}

#[test]
fn promo_crud_and_validation() {
    let f = fx("promo");
    let c =
        f.be.save_coupon(
            &f.ctx,
            Coupon {
                code: "diwali10".into(),
                discount: Discount::Percent(1000),
                is_active: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(c.code, "DIWALI10");
    let dup = f.be.save_coupon(
        &f.ctx,
        Coupon {
            code: "DIWALI10".into(),
            discount: Discount::Amount(R),
            ..Default::default()
        },
    );
    assert!(matches!(dup, Err(ApiError::Conflict(_))));
    assert!(f
        .be
        .save_coupon(
            &f.ctx,
            Coupon {
                code: "X".into(),
                ..Default::default()
            }
        )
        .is_err());
    assert_eq!(f.be.coupons().unwrap().len(), 1);

    let v = f.be.issue_gift_voucher(&f.ctx, "GV1", 500 * R).unwrap();
    assert_eq!(v.balance, 500 * R);
    assert!(f.be.issue_gift_voucher(&f.ctx, "gv1", R).is_err());
    assert_eq!(f.be.gift_vouchers().unwrap()[0].balance, 500 * R);

    let bad = Offer {
        name: "x".into(),
        kind: "PERCENT".into(),
        scope: "PRODUCT".into(),
        value_bps: 500,
        ..Default::default()
    };
    assert!(f.be.save_offer(&f.ctx, bad.clone()).is_err());
    let o =
        f.be.save_offer(
            &f.ctx,
            Offer {
                scope_id: Some("P1".into()),
                is_active: true,
                ..bad
            },
        )
        .unwrap();
    let o2 =
        f.be.save_offer(
            &f.ctx,
            Offer {
                name: "Renamed".into(),
                ..o.clone()
            },
        )
        .unwrap();
    assert_eq!(o2.id, o.id);
    assert_eq!(f.be.offers().unwrap().len(), 1);

    let pl =
        f.be.save_price_list(
            &f.ctx,
            PriceList {
                name: "Wholesale".into(),
                is_active: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert!(f
        .be
        .set_price_list_item(&f.ctx, &pl.id, &"P1".into(), Some(60 * R))
        .is_err());
    f.be.set_price_list_item(&f.ctx, &pl.id, &"P1".into(), Some(45 * R))
        .unwrap();
    assert_eq!(f.be.price_list_items(&pl.id).unwrap()[0].price, 45 * R);
    f.be.set_price_list_item(&f.ctx, &pl.id, &"P1".into(), None)
        .unwrap();
    assert!(f.be.price_list_items(&pl.id).unwrap().is_empty());

    let ls = LoyaltySettings {
        is_enabled: true,
        points_per_100: 1,
        point_value: R / 4,
        min_redeem_points: 100,
    };
    f.be.save_loyalty_settings(&f.ctx, ls.clone()).unwrap();
    assert_eq!(f.be.loyalty_settings().unwrap(), ls);
}

#[test]
fn transfer_dispatch_and_partial_receive() {
    let f = fx("transfer");
    assert!(f
        .be
        .create_transfer(&f.ctx, &"S2".into(), vec![("L1".into(), 20_000)], "")
        .is_err());
    let t =
        f.be.create_transfer(&f.ctx, &"S2".into(), vec![("L1".into(), 4000)], "weekly")
            .unwrap();
    assert_eq!(t.status, "IN_TRANSIT");
    let lot_qty = |id: &str| -> i64 {
        f.conn
            .query_row("SELECT qty FROM lot WHERE id = ?1", [id], |r| r.get(0))
            .unwrap()
    };
    assert_eq!(lot_qty("L1"), 6000);
    // The sending store cannot receive.
    assert!(f.be.receive_transfer(&f.ctx, &t.id, vec![], "").is_err());
    let ctx2 = Ctx {
        store_id: "S2".into(),
        ..f.ctx.clone()
    };
    let r =
        f.be.receive_transfer(&ctx2, &t.id, vec![("L1".into(), 3000)], "one broken")
            .unwrap();
    assert_eq!(r.status, "RECEIVED");
    assert_eq!(r.lines[0].received_qty, 3000);
    assert!(r.note.contains("short by 1"));
    let dest: i64 = f
        .conn
        .query_row(
            "SELECT qty FROM lot WHERE store_id = 'S2' AND product_id = 'P1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(dest, 3000);
    assert!(f.be.receive_transfer(&ctx2, &t.id, vec![], "").is_err());
    assert_eq!(f.be.transfers(&ctx2, 10).unwrap().len(), 1);
    assert!(f.be.integrity_check().unwrap().is_empty());
}

#[test]
fn reports_run_and_format() {
    let f = fx("reports");
    f.conn
        .execute(
            "INSERT INTO sale(id, store_id, bill_no, fy, at, bill_date, user_id, cashier_name, invoice_type, subtotal, taxable_total, tax_total, grand_total, created_at, updated_at)
             VALUES ('SA1', 'S1', 'A2526-1', '2526', ?1, '2026-01-01', 'U1', 'Owner One', 'TAX_INVOICE', ?2, ?3, ?4, ?2, ?1, ?1)",
            params![T, 123_456_780_000i64, 104_624_390_000i64, 18_832_390_000i64],
        )
        .unwrap();
    f.conn
        .execute(
            "INSERT INTO sale_line(id, sale_id, line_no, line_key, product_id, lot_id, name, hsn, schedule, qty, unit_price, cost, taxable, tax_rate_bps, cgst, sgst, total, created_at, updated_at)
             VALUES ('SL1', 'SA1', 1, 'k', 'P1', 'L1', 'Soap', '3401', 'H1', 1000, ?1, ?2, ?3, 1800, ?4, ?4, ?1, ?5, ?5)",
            params![123_456_780_000i64, 30 * R, 104_624_390_000i64, 9_416_195_000i64, T],
        )
        .unwrap();
    let list = f.be.report_list().unwrap();
    assert!(list.len() >= 25);
    for info in &list {
        let q = ReportQuery {
            key: info.key.clone(),
            product_id: Some("P1".into()),
            ..Default::default()
        };
        let t =
            f.be.run_report(&f.ctx, &q)
                .unwrap_or_else(|e| panic!("{}: {e}", info.key));
        assert_eq!(
            t.columns.len(),
            t.rows.first().map(|r| r.len()).unwrap_or(t.columns.len()),
            "{}",
            info.key
        );
    }
    let q = ReportQuery {
        key: "sales_by_day".into(),
        from: "2026-01-01".into(),
        to: "2026-01-01".into(),
        ..Default::default()
    };
    let t = f.be.run_report(&f.ctx, &q).unwrap();
    assert_eq!(t.rows.len(), 1);
    assert_eq!(t.rows[0][3], "₹1,23,456.78");
    assert_eq!(t.totals[0], "Total");
    let h1 =
        f.be.run_report(
            &f.ctx,
            &ReportQuery {
                key: "h1_register".into(),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(h1.rows.len(), 1);
    let stock =
        f.be.run_report(
            &f.ctx,
            &ReportQuery {
                key: "stock_on_hand".into(),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(stock.rows[0][2], "10");
    assert_eq!(stock.rows[0][3], "₹300.00");
    assert!(f
        .be
        .run_report(
            &f.ctx,
            &ReportQuery {
                key: "nope".into(),
                ..Default::default()
            }
        )
        .is_err());
    let path = f._dir.join("r.csv");
    f.be.export_report_csv(&f.ctx, &q, path.to_str().unwrap())
        .unwrap();
    let csv = std::fs::read_to_string(&path).unwrap();
    assert!(csv.contains("\"₹1,23,456.78\""));
    let d = f.be.dashboard(&f.ctx, None).unwrap();
    assert_eq!(d.week_sales.len(), 7);
    let bk = f._dir.join("backup.sqlite");
    f.be.backup_to(&f.ctx, bk.to_str().unwrap()).unwrap();
    let n: i64 = Connection::open(&bk)
        .unwrap()
        .query_row("SELECT COUNT(*) FROM sale", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 1);
}

#[test]
fn csv_import_customers_with_row_errors() {
    let f = fx("import");
    let path = f._dir.join("c.csv");
    std::fs::write(&path, "Name,Mobile,Credit Limit\r\n\"Rao, K\",9848022338,\"1,500.50\"\r\nBad,12,0\r\nRavi,9000000001,abc\r\n").unwrap();
    let p = path.to_str().unwrap();
    let pre = f.be.import_preview("customers", p).unwrap();
    assert_eq!(pre.sample_rows.len(), 3);
    let m = pre.suggested_mapping.clone();
    assert_eq!(
        m.iter().find(|(k, _)| k == "phone").and_then(|(_, i)| *i),
        Some(1)
    );
    assert_eq!(
        m.iter()
            .find(|(k, _)| k == "credit_limit")
            .and_then(|(_, i)| *i),
        Some(2)
    );
    let r = f.be.import_run(&f.ctx, "customers", p, m).unwrap();
    assert_eq!(r.imported, 1);
    assert_eq!(r.skipped, 2);
    assert_eq!(r.errors[0].0, 3);
    let c = f.be.search_customers("Rao", 5).unwrap();
    assert_eq!(c[0].credit_limit, 1_500_500_000);
    assert!(f.be.import_preview("bogus", p).is_err());
}

/// Inserts a posted sale of 2 units of P1 (18% GST, intra-state) and a return of 1 unit.
/// It also inserts a VOIDED sale that reports must not count.
fn sale_with_return(f: &Fx, buyer_gstin: &str) {
    let c = &f.conn;
    c.execute(
        "INSERT INTO customer(id, name, created_at, updated_at) VALUES ('C9', 'Rao & Sons <B2B>', ?1, ?1)",
        params![T],
    )
    .unwrap();
    for (id, bill, status) in [
        ("SA1", "A/2526/000001", "POSTED"),
        ("SA2", "A/2526/000002", "VOIDED"),
    ] {
        c.execute(
            "INSERT INTO sale(id, store_id, bill_no, fy, at, bill_date, user_id, cashier_name, customer_id, customer_name, invoice_type, status,
             buyer_gstin, place_of_supply, subtotal, taxable_total, tax_total, grand_total, created_at, updated_at)
             VALUES (?1, 'S1', ?2, '2526', ?3, '2026-01-01', 'U1', 'Owner One', 'C9', 'Rao & Sons <B2B>', 'TAX_INVOICE', ?4, ?5, '36', ?6, ?7, ?8, ?6, ?3, ?3)",
            params![id, bill, T, status, buyer_gstin, 236 * R, 200 * R, 36 * R],
        )
        .unwrap();
        c.execute(
            "INSERT INTO sale_line(id, sale_id, line_no, line_key, product_id, lot_id, name, hsn, qty, unit_price, cost, taxable, tax_rate_bps, cgst, sgst, total, created_at, updated_at)
             VALUES (?1, ?2, 1, 'k', 'P1', 'L1', 'Soap', '3401', 2000, ?3, ?4, ?5, 1800, ?6, ?6, ?7, ?8, ?8)",
            params![format!("L{id}"), id, 118 * R, 30 * R, 200 * R, 18 * R, 236 * R, T],
        )
        .unwrap();
    }
    c.execute(
        "INSERT INTO sale_return(id, sale_id, store_id, credit_note_no, at, return_date, refund_mode, total, created_at, updated_at)
         VALUES ('RT1', 'SA1', 'S1', 'CN/2526/000001', '2026-01-02T05:00:00.000Z', '2026-01-02', 'Cash', ?1, ?2, ?2)",
        params![118 * R, T],
    )
    .unwrap();
    c.execute(
        "INSERT INTO sale_return_line(id, sale_return_id, sale_line_id, product_id, lot_id, qty, taxable, cgst, sgst, total, created_at, updated_at)
         VALUES ('RL1', 'RT1', 'LSA1', 'P1', 'L1', 1000, ?1, ?2, ?2, ?3, ?4, ?4)",
        params![100 * R, 9 * R, 118 * R, T],
    )
    .unwrap();
}

#[test]
fn sales_reports_are_net_of_returns_and_skip_voided() {
    let f = fx("netret");
    sale_with_return(&f, "");
    let q = ReportQuery {
        key: "sales_by_product".into(),
        from: "2026-01-01".into(),
        to: "2026-01-31".into(),
        ..Default::default()
    };
    let t = f.be.run_report(&f.ctx, &q).unwrap();
    assert_eq!(t.rows.len(), 1);
    // Group, Bills, Qty, Gross, Discount, Tax, Net, Cost, Margin
    assert_eq!(t.rows[0][1], "1");
    assert_eq!(t.rows[0][2], "1");
    assert_eq!(t.rows[0][3], "₹118.00");
    assert_eq!(t.rows[0][5], "₹18.00");
    assert_eq!(t.rows[0][6], "₹100.00");
    assert_eq!(t.rows[0][7], "₹30.00");
    assert_eq!(t.rows[0][8], "₹70.00");
}

#[test]
fn gstr1_json_and_tally_xml() {
    let f = fx("exports");
    sale_with_return(&f, "36AAACR5055K1Z5");
    let j = f._dir.join("g.json");
    f.be.export_gstr1_json(&f.ctx, "2026-01-01", "2026-01-31", j.to_str().unwrap())
        .unwrap();
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&j).unwrap()).unwrap();
    assert_eq!(v["fp"], "012026");
    assert_eq!(v["b2b"][0]["ctin"], "36AAACR5055K1Z5");
    let inv = &v["b2b"][0]["inv"];
    assert_eq!(
        inv.as_array().map(|a| a.len()),
        Some(1),
        "the voided bill is not in GSTR-1"
    );
    assert_eq!(inv[0]["idt"], "01-01-2026");
    assert_eq!(inv[0]["val"].as_f64(), Some(236.0));
    assert_eq!(inv[0]["itms"][0]["itm_det"]["rt"].as_f64(), Some(18.0));
    assert_eq!(inv[0]["itms"][0]["itm_det"]["camt"].as_f64(), Some(18.0));
    assert_eq!(v["cdnr"][0]["nt"][0]["nt_num"], "CN/2526/000001");
    let hsn = &v["hsn"]["data"][0];
    assert_eq!(hsn["hsn_sc"], "3401");
    assert_eq!(
        hsn["txval"].as_f64(),
        Some(100.0),
        "HSN is net of the credit note"
    );
    assert_eq!(hsn["uqc"], "NOS");
    assert!(v["b2cs"].as_array().map(|a| a.is_empty()).unwrap_or(false));

    let x = f._dir.join("t.xml");
    f.be.export_tally_xml(&f.ctx, "2026-01-01", "2026-01-31", x.to_str().unwrap())
        .unwrap();
    let xml = std::fs::read_to_string(&x).unwrap();
    assert!(xml.contains("<VOUCHER VCHTYPE=\"Sales\" ACTION=\"Create\">"));
    assert!(xml.contains("Rao &amp; Sons &lt;B2B&gt;"));
    assert!(!xml.contains("Rao & Sons"));
    assert!(xml.contains("<DATE>20260101</DATE>"));
    assert_eq!(
        xml.matches("<VOUCHER ").count(),
        2,
        "the sale and its credit note are exported; the voided bill is not"
    );
    assert_eq!(xml.matches("VCHTYPE=\"Credit Note\"").count(), 1);
    assert!(xml.contains("<AMOUNT>-236.00</AMOUNT>"));
}

/// End-to-end through the `Backend` trait only.
/// Steps that S1 has not built yet (NotImplemented) are skipped with a note.
#[test]
fn end_to_end_onboard_purchase_sale_reports() {
    let dir = std::env::temp_dir().join(format!("rasidu_s2_e2e_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let be = SqliteBackend::open(&dir.join("db.sqlite")).unwrap();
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
    let ctx = Ctx {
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
    let product = be
        .save_product(
            &ctx,
            Product {
                name: "Tea 250g".into(),
                sku: "TEA250".into(),
                hsn: "0902".into(),
                tax_rate_id: rate,
                base_unit: "pcs".into(),
                mrp: 100 * R,
                price: 100 * R,
                is_active: true,
                ..Default::default()
            },
        )
        .unwrap();
    let supplier = be
        .save_supplier(
            &ctx,
            Supplier {
                name: "Agency".into(),
                ..Default::default()
            },
        )
        .unwrap();
    // Purchase: 10 units at 50 rupees + 18% = 590 rupees.
    be.save_purchase(
        &ctx,
        PurchaseInput {
            supplier_id: Some(supplier.id.clone()),
            invoice_no: "INV-1".into(),
            invoice_date: "2026-01-01".into(),
            lines: vec![PurchaseLineInput {
                product_id: product.id.clone(),
                qty: 10_000,
                rate: 50 * R,
                mrp: 100 * R,
                price: 100 * R,
                ..Default::default()
            }],
            entered_total: 590 * R,
            ..Default::default()
        },
    )
    .unwrap();
    // Opening stock through the import: 5 units at 40 rupees.
    let csv = dir.join("open.csv");
    std::fs::write(&csv, "SKU,Qty,Cost\nTEA250,5,40\nNOPE,1,1\n").unwrap();
    let pre = be
        .import_preview("opening_stock", csv.to_str().unwrap())
        .unwrap();
    let mut mapping = pre.suggested_mapping.clone();
    for m in mapping.iter_mut() {
        if m.0 == "product" {
            m.1 = Some(0);
        }
    }
    let r = be
        .import_run(&ctx, "opening_stock", csv.to_str().unwrap(), mapping)
        .unwrap();
    assert_eq!((r.imported, r.skipped), (1, 1), "{:?}", r.errors);
    assert_eq!(r.errors[0].0, 3);

    let mut sold = false;
    match be.open_shift(&ctx, 1000 * R) {
        Ok(_) => {}
        Err(ApiError::NotImplemented) => {
            eprintln!("NOTE: open_shift is NotImplemented; step skipped")
        }
        Err(e) => panic!("open_shift: {e}"),
    }
    let cart = CartInput {
        lines: vec![CartLineInput {
            key: "1".into(),
            product_id: product.id.clone(),
            qty: 2000,
            ..Default::default()
        }],
        ..Default::default()
    };
    match be.complete_sale(&ctx, &cart, vec![cash(200 * R)], "e2e-1") {
        Ok(sale) => {
            sold = true;
            let key = sale.preview.lines[0].key.clone();
            match be.return_sale(
                &ctx,
                ReturnInput {
                    sale_id: sale.id.clone(),
                    lines: vec![ReturnLineInput {
                        sale_line_key: key,
                        qty: 1000,
                        to_damage: false,
                    }],
                    refund_mode: PaymentMode::Cash,
                    reason: "test".into(),
                },
            ) {
                Ok(_) | Err(ApiError::NotImplemented) => {}
                Err(e) => panic!("return_sale: {e}"),
            }
        }
        Err(ApiError::NotImplemented) => {
            eprintln!("NOTE: complete_sale is NotImplemented; sale and return steps skipped")
        }
        Err(e) => panic!("complete_sale: {e}"),
    }

    for info in be.report_list().unwrap() {
        let q = ReportQuery {
            key: info.key.clone(),
            product_id: Some(product.id.clone()),
            ..Default::default()
        };
        be.run_report(&ctx, &q)
            .unwrap_or_else(|e| panic!("{}: {e}", info.key));
    }
    let stock = be
        .run_report(
            &ctx,
            &ReportQuery {
                key: "stock_on_hand".into(),
                ..Default::default()
            },
        )
        .unwrap();
    if !sold {
        // 10 purchased + 5 opening; cost 500 + 200.
        assert_eq!(stock.totals[2], "15");
        assert_eq!(stock.totals[3], "₹700.00");
    } else {
        // 2 sold and 1 returned to stock.
        assert_eq!(stock.totals[2], "14");
        let sales = be
            .run_report(
                &ctx,
                &ReportQuery {
                    key: "sales_by_product".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(sales.rows.len(), 1);
        assert_eq!(sales.totals[2], "1", "net quantity after the return");
        assert_eq!(sales.totals[3], "₹100.00", "net gross after the return");
        let d = be.dashboard(&ctx, None).unwrap();
        assert_eq!(d.bill_count, 1);
    }
    let dues = be
        .run_report(
            &ctx,
            &ReportQuery {
                key: "supplier_dues".into(),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(dues.totals[3], "₹590.00");
    let problems = be.integrity_check().unwrap();
    assert!(problems.is_empty(), "{problems:?}");
    let _ = std::fs::remove_dir_all(&dir);
}
