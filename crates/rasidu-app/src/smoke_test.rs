//! Smoke test: the checkout flow of the UI against the real SQLite back end.

use rasidu_api::*;

use crate::cart::Cart;

#[test]
fn demo_checkout_flow() {
    let b = rasidu_store::SqliteBackend::open_in_memory().expect("open");
    let session = b
        .onboard(OnboardingInput {
            org_name: "Demo".into(),
            profile: BusinessProfile::General,
            store: Store { name: "Main".into(), state_code: "36".into(), is_active: true, ..Store::default() },
            owner_name: "Asha".into(),
            owner_username: "owner".into(),
            owner_password: "secret1".into(),
            owner_pin: "1234".into(),
            load_demo_data: true,
        })
        .expect("onboard");
    let store = b.stores().expect("stores").remove(0);
    let register = b.registers(&store.id).expect("registers").into_iter().next().map(|r| r.id);
    let ctx = Ctx { user_id: session.user.id.clone(), store_id: store.id.clone(), register_id: register };
    b.open_shift(&ctx, 500_000_000).expect("open shift");

    let found = b.search_products(&ctx, "", 50, 0).expect("products");
    let product = found.iter().find(|p| p.schedule.is_empty() && p.stock > 0).expect("a demo product");
    let scan = b.scan(&ctx, &format!("2*{}", product.sku)).expect("scan");
    assert_eq!(scan.qty, 2000);
    let mut cart = Cart::default();
    cart.add_product(&scan.products[0], scan.qty);
    let preview = b.preview_cart(&ctx, &cart.to_input()).expect("preview");
    assert!(preview.blockers.is_empty(), "{:?}", preview.blockers);
    assert_eq!(preview.lines[0].key, cart.lines[0].key);

    let pay = vec![PaymentInput { mode: PaymentMode::Cash, amount: preview.grand_total + 10_000_000, reference: String::new() }];
    let sale = b.complete_sale(&ctx, &cart.to_input(), pay, "smoke-1").expect("complete");
    assert_eq!(sale.change_due, 10_000_000);
    let doc = crate::print_wiring::receipt_doc(&sale, &b.settings().expect("settings"), Some(&store));
    assert_eq!(doc.grand_total, preview.grand_total);
    assert!(b.current_shift(&ctx).expect("shift").is_some());
}
