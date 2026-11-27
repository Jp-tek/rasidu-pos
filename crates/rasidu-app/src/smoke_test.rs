//! Smoke tests: the controller logic of the UI against the real SQLite back end.

use rasidu_api::*;

use crate::app::{err_text, Values};
use crate::cart::Cart;
use crate::purchases::{find_one, parse_line, Draft, DraftLine};

struct Shop {
    b: rasidu_store::SqliteBackend,
    ctx: Ctx,
    store: Store,
}

fn shop() -> Shop {
    let b = rasidu_store::SqliteBackend::open_in_memory().expect("open");
    let session = b
        .onboard(OnboardingInput {
            org_name: "Demo".into(),
            profile: BusinessProfile::General,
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
        user_id: session.user.id.clone(),
        store_id: store.id.clone(),
        register_id: register,
    };
    Shop { b, ctx, store }
}

/// A demo product that needs no prescription.
fn plain_product(s: &Shop) -> Product {
    let found = s.b.search_products(&s.ctx, "", 50, 0).expect("products");
    found
        .into_iter()
        .find(|p| p.schedule.is_empty() && p.stock > 0)
        .expect("a demo product")
}

fn cart_with(s: &Shop, p: &Product, qty: Milli) -> (Cart, CartPreview) {
    let mut cart = Cart::default();
    cart.add_product(p, qty);
    let preview = s.b.preview_cart(&s.ctx, &cart.to_input()).expect("preview");
    assert!(preview.blockers.is_empty(), "{:?}", preview.blockers);
    (cart, preview)
}

#[test]
fn demo_checkout_flow() {
    let s = shop();
    s.b.open_shift(&s.ctx, 500_000_000).expect("open shift");
    let product = plain_product(&s);
    let scan =
        s.b.scan(&s.ctx, &format!("2*{}", product.sku))
            .expect("scan");
    assert_eq!(scan.qty, 2000);
    let (cart, preview) = cart_with(&s, &scan.products[0], scan.qty);
    assert_eq!(preview.lines[0].key, cart.lines[0].key);

    let pay = vec![PaymentInput {
        mode: PaymentMode::Cash,
        amount: preview.grand_total + 10_000_000,
        reference: String::new(),
    }];
    let sale =
        s.b.complete_sale(&s.ctx, &cart.to_input(), pay, "smoke-1")
            .expect("complete");
    assert_eq!(sale.change_due, 10_000_000);
    let doc =
        crate::print_wiring::receipt_doc(&sale, &s.b.settings().expect("settings"), Some(&s.store));
    assert_eq!(doc.grand_total, preview.grand_total);
    assert!(s.b.current_shift(&s.ctx).expect("shift").is_some());
}

#[test]
fn purchase_entry_makes_stock_visible() {
    let s = shop();
    let supplier =
        s.b.save_supplier(
            &s.ctx,
            Supplier {
                name: "Sri Traders".into(),
                phone: "9000000001".into(),
                state_code: "36".into(),
                ..Supplier::default()
            },
        )
        .expect("supplier");
    let before = plain_product(&s);
    let product = find_one(&s.b, &s.ctx, &before.sku).expect("find by SKU");
    assert_eq!(product.id, before.id);

    // The same path as the line form of the purchase screen.
    let form = Values::from_pairs(&[
        ("batch", "T900"),
        ("expiry", "2030-01-31"),
        ("qty", "12"),
        ("free", "1"),
        ("rate", "10.00"),
        ("disc", "5%"),
        ("mrp", "20"),
        ("price", "18"),
    ]);
    let input = parse_line(&form, &product.id).expect("line");
    let rates = s.b.tax_rates().expect("tax rates");
    let tax_bps = rates
        .iter()
        .find(|t| Some(&t.id) == product.tax_rate_id.as_ref())
        .map(|t| t.rate_bps + t.cess_bps)
        .unwrap_or(0);
    let draft = Draft {
        is_opening: false,
        lines: vec![DraftLine {
            product_name: product.name.clone(),
            tax_bps,
            product_mrp: product.mrp,
            product_price: product.price,
            input,
        }],
    };
    let computed = draft.computed_total();
    assert_eq!(draft.mismatch(computed), None);
    assert!(draft.mismatch(computed + 5_000_000).is_some());

    let saved =
        s.b.save_purchase(
            &s.ctx,
            draft.to_input(
                Some(supplier.id.clone()),
                "INV-1",
                "2026-11-27",
                computed,
                0,
                true,
            ),
        )
        .expect("save purchase");
    // The UI computes the same total as the back end.
    assert_eq!(saved.total, computed);

    let after = s.b.product(&s.ctx, &product.id).expect("product");
    assert_eq!(after.stock, before.stock + 13_000);
    assert_eq!(after.price, 18_000_000);
    let lots = s.b.lots(&s.ctx, &product.id).expect("lots");
    assert!(lots.iter().any(|l| l.batch_no == "T900" && l.qty == 13_000));
    let detail = s.b.purchase(&s.ctx, &saved.id).expect("purchase detail");
    assert_eq!(detail.lines.len(), 1);

    // A bad line gives an error text, not a silent zero.
    let bad = Values::from_pairs(&[
        ("qty", "abc"),
        ("rate", "10"),
        ("mrp", "20"),
        ("price", "18"),
    ]);
    assert!(parse_line(&bad, &product.id).is_err());
    let bad_date = Values::from_pairs(&[
        ("qty", "1"),
        ("rate", "10"),
        ("mrp", "20"),
        ("price", "18"),
        ("expiry", "31/01/2030"),
    ]);
    assert!(parse_line(&bad_date, &product.id).is_err());
}

#[test]
fn split_payment_then_return() {
    let s = shop();
    s.b.open_shift(&s.ctx, 0).expect("open shift");
    let product = plain_product(&s);
    let (cart, preview) = cart_with(&s, &product, 3000);
    let card = preview.grand_total / 2;
    let pays = vec![
        PaymentInput {
            mode: PaymentMode::Card,
            amount: card,
            reference: "slip 1".into(),
        },
        PaymentInput {
            mode: PaymentMode::Cash,
            amount: preview.grand_total - card,
            reference: String::new(),
        },
    ];
    let sale =
        s.b.complete_sale(&s.ctx, &cart.to_input(), pays.clone(), "split-1")
            .expect("split sale");
    assert_eq!(sale.payments.len(), 2);
    assert_eq!(sale.change_due, 0);
    // A second press with the same key does not make a second bill.
    let again =
        s.b.complete_sale(&s.ctx, &cart.to_input(), pays, "split-1")
            .expect("retry");
    assert_eq!(again.id, sale.id);
    assert_eq!(
        s.b.search_sales(&s.ctx, "", "", "", 50)
            .expect("bills")
            .len(),
        1
    );

    // Return one unit. The key comes from the saved bill.
    let line = &sale.preview.lines[0];
    let ret =
        s.b.return_sale(
            &s.ctx,
            ReturnInput {
                sale_id: sale.id.clone(),
                lines: vec![ReturnLineInput {
                    sale_line_key: line.key.clone(),
                    qty: 1000,
                    to_damage: false,
                }],
                refund_mode: PaymentMode::Cash,
                reason: "wrong item".into(),
            },
        )
        .expect("return");
    assert!(ret.total > 0 && ret.total < sale.preview.grand_total);
    assert!(!ret.credit_note_no.is_empty());
    let refunded: Micros = ret.refunds.iter().map(|r| r.amount).sum();
    assert_eq!(refunded, ret.total);
    // More than the sold quantity gives an error.
    let too_many = s.b.return_sale(
        &s.ctx,
        ReturnInput {
            sale_id: sale.id,
            lines: vec![ReturnLineInput {
                sale_line_key: line.key.clone(),
                qty: 9000,
                to_damage: false,
            }],
            refund_mode: PaymentMode::Cash,
            reason: "x".into(),
        },
    );
    assert!(too_many.is_err());
}

#[test]
fn shift_close_shows_variance() {
    let s = shop();
    s.b.open_shift(&s.ctx, 100_000_000).expect("open shift");
    let product = plain_product(&s);
    let (cart, preview) = cart_with(&s, &product, 1000);
    s.b.complete_sale(
        &s.ctx,
        &cart.to_input(),
        vec![PaymentInput {
            mode: PaymentMode::Cash,
            amount: preview.grand_total,
            reference: String::new(),
        }],
        "shift-1",
    )
    .expect("sale");
    s.b.cash_movement(&s.ctx, 20_000_000, false, "tea")
        .expect("cash out");

    let shift = s.b.current_shift(&s.ctx).expect("shift").expect("open");
    let expected_cash = shift
        .totals
        .iter()
        .find(|t| t.mode == PaymentMode::Cash)
        .map(|t| t.expected)
        .expect("cash total");
    assert_eq!(
        expected_cash,
        100_000_000 + preview.grand_total - 20_000_000
    );
    // The cashier counts 7 rupees less.
    let counted = vec![ModeTotal {
        mode: PaymentMode::Cash,
        expected: expected_cash,
        counted: expected_cash - 7_000_000,
    }];
    let preview_shift =
        s.b.shift_close_preview(&s.ctx, counted.clone())
            .expect("close preview");
    assert_eq!(preview_shift.variance.abs(), 7_000_000);
    let approver = if preview_shift.needs_approval {
        Some(
            s.b.verify_manager_pin(&s.ctx.store_id, "1234")
                .expect("pin")
                .id,
        )
    } else {
        None
    };
    let closed = s.b.close_shift(&s.ctx, counted, approver).expect("close");
    assert!(closed.closed_at.is_some());
    assert_eq!(closed.variance.abs(), 7_000_000);
    assert!(s.b.current_shift(&s.ctx).expect("shift").is_none());
    // REG-04: no bill without an open shift.
    let no_shift = s.b.complete_sale(
        &s.ctx,
        &cart.to_input(),
        vec![PaymentInput {
            mode: PaymentMode::Cash,
            amount: preview.grand_total,
            reference: String::new(),
        }],
        "shift-2",
    );
    assert!(no_shift.is_err());
    // The Z-report prints from the closed shift.
    let dir = std::env::temp_dir().join(format!("rasidu-z-test-{}", std::process::id()));
    let msg =
        crate::print_wiring::print_z(&dir, &crate::prefs::Prefs::default(), &closed, "Main", "")
            .expect("z-report file");
    assert!(msg.contains("Saved"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn sync_rejects_invalid_schedule() {
    let dir = std::env::temp_dir().join(format!("rasidu-sync-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let data_db = dir.join("rasidu.db");
    drop(rasidu_store::SqliteBackend::open(&data_db).expect("data db"));
    let (sync, is_real) = crate::sync_wiring::make_sync(&data_db, &dir.join("rasidu-sync.db"));
    assert!(is_real);

    // The form rejects the schedule first.
    assert!(crate::pages::parse_schedule("Minutes", "2", "", "").is_err());
    // The engine rejects it too. The UI shows this text in the form.
    let bad = SyncConnection {
        name: "Office".into(),
        kind: SyncDbKind::Postgres,
        url: "postgres://u:p@localhost:5432/db".into(),
        schedule: SyncSchedule::EveryMinutes(2),
        has_consent: true,
        is_enabled: true,
        ..SyncConnection::default()
    };
    let err = sync.save_connection(bad).expect_err("invalid schedule");
    assert!(matches!(err, ApiError::Validation(_)), "{err:?}");
    assert!(!err_text(&err).is_empty());
    assert!(sync.connections().expect("connections").is_empty());
    crate::sync_wiring::stop();
    let _ = std::fs::remove_dir_all(&dir);
}
