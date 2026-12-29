//! Purchase import: product match, saved column mapping, duplicate invoice, and the atomic save.
use rasidu_api::*;
use rasidu_store::SqliteBackend;

const R: i64 = MICROS_PER_RUPEE;

fn shop() -> (SqliteBackend, Ctx) {
    let be = SqliteBackend::open_in_memory().unwrap();
    let session = be
        .onboard(OnboardingInput {
            org_name: "Demo".into(),
            profile: BusinessProfile::Pharmacy,
            store: Store {
                name: "Main".into(),
                state_code: "36".into(),
                ..Store::default()
            },
            owner_name: "Owner".into(),
            owner_username: "owner".into(),
            owner_password: "secret1".into(),
            owner_pin: "1234".into(),
            load_demo_data: false,
        })
        .unwrap();
    let store = be.stores().unwrap().remove(0);
    let ctx = Ctx {
        user_id: session.user.id,
        store_id: store.id,
        register_id: None,
    };
    (be, ctx)
}

fn supplier(be: &SqliteBackend, ctx: &Ctx, name: &str) -> Id {
    be.save_supplier(
        ctx,
        Supplier {
            name: name.into(),
            state_code: "36".into(),
            ..Supplier::default()
        },
    )
    .unwrap()
    .id
}

fn product(name: &str, barcode: &str) -> Product {
    Product {
        name: name.into(),
        barcodes: if barcode.is_empty() {
            vec![]
        } else {
            vec![barcode.into()]
        },
        base_unit: "tab".into(),
        conversions: vec![UnitConversion {
            unit: "strip".into(),
            base_qty: 10_000,
        }],
        mrp: 5 * R,
        price: 5 * R,
        is_active: true,
        ..Product::default()
    }
}

fn temp(id: &str, name: &str, barcode: &str) -> Product {
    Product {
        id: id.into(),
        ..product(name, barcode)
    }
}

fn line(product_id: &str) -> PurchaseLineInput {
    PurchaseLineInput {
        product_id: product_id.into(),
        batch_no: "B1".into(),
        expiry: "2029-11-30".into(),
        qty: 100_000,
        free_qty: 0,
        rate: 2_735_000,
        discount_bps: 0,
        mrp: 5 * R,
        price: 5 * R,
    }
}

fn bill(supplier: &Id, no: &str, date: &str, lines: Vec<PurchaseLineInput>) -> PurchaseInput {
    PurchaseInput {
        supplier_id: Some(supplier.clone()),
        invoice_no: no.into(),
        invoice_date: date.into(),
        lines,
        ..PurchaseInput::default()
    }
}

fn count_products(be: &SqliteBackend, ctx: &Ctx) -> usize {
    be.search_products(ctx, "", 1000, 0).unwrap().len()
}

fn q(code: &str, name: &str) -> PurchaseProductQuery {
    PurchaseProductQuery {
        code: code.into(),
        name: name.into(),
    }
}

#[test]
fn finds_products_by_code_then_by_exact_name() {
    let (be, ctx) = shop();
    let a = be
        .save_product(&ctx, product("Demodol 500", "8900000000011"))
        .unwrap();
    be.save_product(&ctx, product("Twin", "")).unwrap();
    be.save_product(&ctx, product("Twin", "")).unwrap();
    let r = be
        .match_purchase_products(
            &ctx,
            &[
                q("8900000000011", "Other"),
                q("999", "DEMODOL 500"),
                q("", "Demodol"),
                q("", "Twin"),
                q("", ""),
            ],
        )
        .unwrap();
    assert_eq!(r.len(), 5);
    let first = r[0].as_ref().unwrap();
    assert!(first.by_code && first.product.id == a.id);
    assert_eq!(first.product.conversions[0].base_qty, 10_000);
    let second = r[1].as_ref().unwrap();
    assert!(!second.by_code && second.product.id == a.id);
    // Part of a name, a name of two products, and an empty item find nothing.
    assert!(r[2].is_none() && r[3].is_none() && r[4].is_none());
}

#[test]
fn mapping_is_saved_for_each_supplier() {
    let (be, ctx) = shop();
    let (a, b) = (
        supplier(&be, &ctx, "Demo Alpha"),
        supplier(&be, &ctx, "Demo Beta"),
    );
    assert_eq!(be.purchase_import_map(&ctx, &a).unwrap(), None);
    let mut map = PurchaseImportMap {
        columns: vec![("Item".into(), "name".into()), ("Qty".into(), "qty".into())],
        qty_per_pack: true,
        rate_per_pack: false,
    };
    be.save_purchase_import_map(&ctx, &a, map.clone()).unwrap();
    assert_eq!(be.purchase_import_map(&ctx, &a).unwrap(), Some(map.clone()));
    assert_eq!(be.purchase_import_map(&ctx, &b).unwrap(), None);
    map.rate_per_pack = true;
    be.save_purchase_import_map(&ctx, &a, map.clone()).unwrap();
    be.save_purchase_import_map(&ctx, &a, map.clone()).unwrap();
    assert_eq!(be.purchase_import_map(&ctx, &a).unwrap(), Some(map.clone()));
    assert!(be
        .save_purchase_import_map(&ctx, &"none".to_string(), map)
        .is_err());
    // The shop settings do not change.
    assert_eq!(be.settings().unwrap().org_name, "Demo");
}

#[test]
fn import_makes_the_products_and_the_stock_together() {
    let (be, ctx) = shop();
    let s = supplier(&be, &ctx, "Demo Alpha");
    let old = be.save_product(&ctx, product("Oldcin", "")).unwrap();
    let saved = be
        .import_purchase(
            &ctx,
            bill(
                &s,
                "D-1",
                "2026-12-01",
                vec![line(&old.id), line("new:1"), line("new:1")],
            ),
            // No line uses the second product: Rasidu does not make it.
            vec![
                temp("new:1", "Newcin", "8900000000028"),
                temp("new:2", "Unused", ""),
            ],
        )
        .unwrap();
    assert_eq!(saved.line_count, 3);
    let made = be
        .match_purchase_products(&ctx, &[q("", "Newcin")])
        .unwrap()[0]
        .clone()
        .unwrap()
        .product;
    assert!(!made.id.starts_with("new:"));
    assert_eq!(made.stock, 200_000);
    assert_eq!(made.conversions.len(), 1);
    assert_eq!(count_products(&be, &ctx), 2);
    // 100 tab x 2.735, for 3 lines. The products have no tax rate.
    assert_eq!(saved.total, 3 * 273_500_000);
    assert!(be.integrity_check().unwrap().is_empty());
}

#[test]
fn an_error_in_one_part_saves_nothing() {
    let (be, ctx) = shop();
    let s = supplier(&be, &ctx, "Demo Alpha");
    let old = be
        .save_product(&ctx, product("Oldcin", "8900000000011"))
        .unwrap();
    let new = || vec![temp("new:1", "Newcin", "")];
    let mut bad_line = line("new:1");
    bad_line.qty = 0;
    let cases: Vec<(&str, PurchaseInput, Vec<Product>)> = vec![
        // The last line is not valid: the products and the lines before it must go too.
        (
            "bad line",
            bill(
                &s,
                "D-1",
                "2026-12-01",
                vec![line(&old.id), line("new:1"), bad_line],
            ),
            new(),
        ),
        // The second new product has the barcode of a different product.
        (
            "barcode in use",
            bill(&s, "D-1", "2026-12-01", vec![line("new:1"), line("new:2")]),
            vec![
                temp("new:1", "Newcin", ""),
                temp("new:2", "Copycin", "8900000000011"),
            ],
        ),
        (
            "unknown product",
            bill(&s, "D-1", "2026-12-01", vec![line("new:1"), line("new:9")]),
            new(),
        ),
        (
            "no invoice number",
            bill(&s, " ", "2026-12-01", vec![line("new:1")]),
            new(),
        ),
        (
            "wrong total",
            PurchaseInput {
                entered_total: 10 * R,
                ..bill(&s, "D-1", "2026-12-01", vec![line("new:1")])
            },
            new(),
        ),
        (
            "no supplier",
            PurchaseInput {
                supplier_id: None,
                ..bill(&s, "D-1", "2026-12-01", vec![line("new:1")])
            },
            new(),
        ),
        (
            "same temporary id",
            bill(&s, "D-1", "2026-12-01", vec![line("new:1")]),
            vec![temp("new:1", "One", ""), temp("new:1", "Two", "")],
        ),
    ];
    let ledger = be.supplier_ledger(&s, "", "").unwrap();
    for (name, purchase, products) in cases {
        assert!(
            be.import_purchase(&ctx, purchase, products).is_err(),
            "{name}"
        );
        assert_eq!(count_products(&be, &ctx), 1, "{name}: a product stays");
        assert_eq!(be.product(&ctx, &old.id).unwrap().stock, 0, "{name}");
        assert!(be.purchases(&ctx, "", "", 10).unwrap().is_empty(), "{name}");
        assert!(be.lots(&ctx, &old.id).unwrap().is_empty(), "{name}");
        assert_eq!(be.supplier_ledger(&s, "", "").unwrap(), ledger, "{name}");
    }
    // The same purchase without the error saves.
    be.import_purchase(
        &ctx,
        bill(&s, "D-1", "2026-12-01", vec![line(&old.id), line("new:1")]),
        new(),
    )
    .unwrap();
    assert_eq!(count_products(&be, &ctx), 2);
}

#[test]
fn a_saved_invoice_is_not_imported_again() {
    let (be, ctx) = shop();
    let (a, b) = (
        supplier(&be, &ctx, "Demo Alpha"),
        supplier(&be, &ctx, "Demo Beta"),
    );
    let p = be.save_product(&ctx, product("Oldcin", "")).unwrap();
    let import = |s: &Id, no: &str, date: &str| {
        be.import_purchase(&ctx, bill(s, no, date, vec![line(&p.id)]), vec![])
    };
    // A bill from the normal purchase form counts too.
    be.save_purchase(&ctx, bill(&a, "INV 7", "2026-06-01", vec![line(&p.id)]))
        .unwrap();
    let find = |s: &Id, no: &str, date: &str| be.saved_purchase_invoice(&ctx, s, no, date).unwrap();
    assert_eq!(find(&a, "inv7", "2026-12-01"), Some("2026-06-01".into()));
    assert_eq!(find(&a, "INV 8", "2026-12-01"), None);
    assert_eq!(find(&b, "INV 7", "2026-12-01"), None);
    assert_eq!(find(&a, "", "2026-12-01"), None);
    // The next financial year starts on 1 April: a supplier can use the number again.
    assert_eq!(find(&a, "INV 7", "2027-03-31"), Some("2026-06-01".into()));
    assert_eq!(find(&a, "INV 7", "2027-04-01"), None);

    let e = import(&a, " inv 7 ", "2026-12-01").unwrap_err();
    assert!(matches!(e, ApiError::Conflict(_)), "{e:?}");
    assert_eq!(be.product(&ctx, &p.id).unwrap().stock, 100_000);
    import(&b, "INV 7", "2026-12-01").unwrap();
    import(&a, "INV 7", "2027-04-02").unwrap();
    assert!(import(&b, "INV 7", "2026-12-01").is_err());
    assert_eq!(be.product(&ctx, &p.id).unwrap().stock, 300_000);
}

#[test]
fn a_cashier_cannot_import() {
    let (be, ctx) = shop();
    let s = supplier(&be, &ctx, "Demo Alpha");
    let p = be.save_product(&ctx, product("Oldcin", "")).unwrap();
    let user = be
        .save_user(
            &ctx,
            UserInput {
                name: "Till".into(),
                username: "till".into(),
                role: RoleKind::Cashier,
                store_ids: vec![ctx.store_id.clone()],
                password: Some("secret2".into()),
                is_active: true,
                ..UserInput::default()
            },
        )
        .unwrap();
    let cashier = Ctx {
        user_id: user.id,
        ..ctx.clone()
    };
    let r = be.import_purchase(
        &cashier,
        bill(&s, "D-1", "2026-12-01", vec![line(&p.id)]),
        vec![],
    );
    assert!(matches!(r, Err(ApiError::PermissionDenied(_))), "{r:?}");
    assert!(be
        .save_purchase_import_map(&cashier, &s, PurchaseImportMap::default())
        .is_err());
    assert!(be
        .match_purchase_products(&cashier, &[q("", "Oldcin")])
        .is_err());
    assert_eq!(be.product(&ctx, &p.id).unwrap().stock, 0);
}
