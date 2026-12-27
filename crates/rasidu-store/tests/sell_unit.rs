//! Default sell unit: the product setting, the shop setting, and the sale lines in a pack unit.
use rasidu_api::*;
use rasidu_core::units::sell_unit;
use rasidu_store::SqliteBackend;

const R: i64 = MICROS_PER_RUPEE;

struct Env {
    be: SqliteBackend,
    ctx: Ctx,
}

fn setup() -> Env {
    let be = SqliteBackend::open_in_memory().unwrap();
    let session = be
        .onboard(OnboardingInput {
            org_name: "Sri Medicals".into(),
            profile: BusinessProfile::General,
            store: Store {
                name: "Main".into(),
                state_code: "36".into(),
                bill_prefix: "MED".into(),
                ..Store::default()
            },
            owner_name: "Asha".into(),
            owner_username: "asha".into(),
            owner_password: "secret1".into(),
            owner_pin: "1234".into(),
            load_demo_data: false,
        })
        .unwrap();
    let store = be.stores().unwrap().remove(0);
    let register = be.registers(&store.id).unwrap().remove(0);
    let ctx = Ctx {
        user_id: session.user.id.clone(),
        store_id: store.id,
        register_id: Some(register.id),
    };
    Env { be, ctx }
}

fn conv(unit: &str, base_qty: Milli) -> UnitConversion {
    UnitConversion {
        unit: unit.into(),
        base_qty,
    }
}

/// Vitamin E capsules: 5 rupees for one capsule, 1 strip = 10 capsules.
fn capsules(env: &Env, default_unit: &str) -> ApiResult<Product> {
    env.be.save_product(
        &env.ctx,
        Product {
            name: "Vitamin E Capsules 600mg".into(),
            sku: "14932".into(),
            base_unit: "capsule".into(),
            conversions: vec![conv("strip", 10_000)],
            mrp: 5 * R,
            price: 5 * R,
            default_unit: default_unit.into(),
            is_active: true,
            ..Product::default()
        },
    )
}

fn stock_in(env: &Env, product: &Product, qty: Milli) {
    env.be
        .save_purchase(
            &env.ctx,
            PurchaseInput {
                lines: vec![PurchaseLineInput {
                    product_id: product.id.clone(),
                    qty,
                    rate: 3 * R,
                    ..PurchaseLineInput::default()
                }],
                ..PurchaseInput::default()
            },
        )
        .unwrap();
}

fn cash(amount: Micros) -> PaymentInput {
    PaymentInput {
        mode: PaymentMode::Cash,
        amount,
        reference: String::new(),
    }
}

#[test]
fn default_unit_saves_and_loads() {
    let env = setup();
    let p = capsules(&env, "STRIP").unwrap();
    // The stored value takes the spelling of the pack unit.
    assert_eq!(p.default_unit, "strip");
    assert_eq!(
        env.be.product(&env.ctx, &p.id).unwrap().default_unit,
        "strip"
    );
    let mut base = p.clone();
    base.default_unit = "capsule".into();
    let base = env.be.save_product(&env.ctx, base).unwrap();
    assert_eq!(base.default_unit, "capsule");
    let mut shop = base.clone();
    shop.default_unit = String::new();
    let shop = env.be.save_product(&env.ctx, shop).unwrap();
    assert_eq!(env.be.product(&env.ctx, &shop.id).unwrap().default_unit, "");
    // The search and the scan give the value too.
    let mut strip = shop.clone();
    strip.default_unit = "strip".into();
    env.be.save_product(&env.ctx, strip).unwrap();
    let scan = env.be.scan(&env.ctx, "14932").unwrap();
    assert_eq!(scan.products[0].default_unit, "strip");
    let found = env.be.search_products(&env.ctx, "vitamin", 10, 0).unwrap();
    assert_eq!(found[0].default_unit, "strip");
}

#[test]
fn a_unit_that_the_product_does_not_have_is_rejected() {
    let env = setup();
    match capsules(&env, "box") {
        Err(ApiError::Validation(m)) => {
            assert!(m.contains("\"box\""), "{m}");
            assert!(m.contains("not the base unit or a pack unit"), "{m}");
        }
        other => panic!("expected a validation error, got {other:?}"),
    }
    // A pack unit that the same save removes is also rejected.
    let p = capsules(&env, "strip").unwrap();
    let mut no_packs = p.clone();
    no_packs.conversions.clear();
    assert!(matches!(
        env.be.save_product(&env.ctx, no_packs),
        Err(ApiError::Validation(_))
    ));
    assert_eq!(
        env.be.product(&env.ctx, &p.id).unwrap().default_unit,
        "strip"
    );
}

#[test]
fn shop_setting_saves_and_old_settings_load() {
    let env = setup();
    let mut settings = env.be.settings().unwrap();
    assert!(!settings.start_in_pack_unit);
    settings.start_in_pack_unit = true;
    env.be.save_settings(&env.ctx, settings).unwrap();
    assert!(env.be.settings().unwrap().start_in_pack_unit);
    // Settings JSON from before this field loads with the setting off.
    let mut old = serde_json::to_value(env.be.settings().unwrap()).unwrap();
    old.as_object_mut().unwrap().remove("start_in_pack_unit");
    let s: OrgSettings = serde_json::from_value(old).unwrap();
    assert!(!s.start_in_pack_unit);
    // A product from before this field loads with an empty default unit.
    let p: Product = serde_json::from_str(r#"{"id":"p","name":"A","sku":"","barcodes":[],"category_id":null,"brand_id":null,"hsn":"","tax_rate_id":null,"base_unit":"tab","conversions":[],"mrp":0,"price":0,"is_weighed":false,"plu":"","reorder_level":0,"variant_of":null,"schedule":"","generic_name":"","manufacturer":"","rack":"","is_active":true,"stock":0}"#).unwrap();
    assert_eq!(p.default_unit, "");
}

#[test]
fn sale_in_a_pack_unit_keeps_base_quantities() {
    let env = setup();
    let p = capsules(&env, "").unwrap();
    stock_in(&env, &p, 50_000);
    assert_eq!(sell_unit(&p, true), "strip");
    env.be.open_shift(&env.ctx, 0).unwrap();
    // The checkout sends 1 strip as 10 capsules in base units, with the unit "strip".
    let cart = CartInput {
        lines: vec![CartLineInput {
            key: "L1".into(),
            product_id: p.id.clone(),
            qty: 10_000,
            unit: "strip".into(),
            ..CartLineInput::default()
        }],
        ..CartInput::default()
    };
    let preview = env.be.preview_cart(&env.ctx, &cart).unwrap();
    let l = &preview.lines[0];
    assert_eq!(
        (l.qty, l.unit.as_str(), l.unit_qty),
        (10_000, "strip", 10_000)
    );
    assert_eq!((l.shown_qty(), l.shown_unit()), (1_000, "strip"));
    assert_eq!((l.unit_price, l.shown_unit_price()), (5 * R, 50 * R));
    assert_eq!(preview.grand_total, 50 * R);
    // The stock check uses base units: 6 strips = 60 capsules, but the stock is 50.
    let too_many = CartInput {
        lines: vec![CartLineInput {
            qty: 60_000,
            ..cart.lines[0].clone()
        }],
        ..CartInput::default()
    };
    let blocked = env.be.preview_cart(&env.ctx, &too_many).unwrap();
    assert!(
        blocked
            .blockers
            .iter()
            .any(|b| b.contains("only 50 capsule")),
        "{:?}",
        blocked.blockers
    );

    let sale = env
        .be
        .complete_sale(&env.ctx, &cart, vec![cash(50 * R)], "k1")
        .unwrap();
    assert_eq!(sale.preview.lines[0].qty, 10_000);
    assert_eq!(sale.preview.lines[0].unit_qty, 10_000);
    assert_eq!(sale.preview.lines[0].base_unit, "capsule");
    assert_eq!(env.be.product(&env.ctx, &p.id).unwrap().stock, 40_000);
    // The saved sale line loads with the same unit and size.
    let again = env.be.sale(&sale.id).unwrap();
    let l = &again.preview.lines[0];
    assert_eq!(
        (l.qty, l.unit.as_str(), l.unit_qty),
        (10_000, "strip", 10_000)
    );
    assert_eq!((l.shown_qty(), l.shown_unit()), (1_000, "strip"));
    // A return is in base units: 3 capsules of the strip.
    let ret = env
        .be
        .return_sale(
            &env.ctx,
            ReturnInput {
                sale_id: sale.id.clone(),
                lines: vec![ReturnLineInput {
                    sale_line_key: l.key.clone(),
                    qty: 3_000,
                    to_damage: false,
                }],
                refund_mode: PaymentMode::Cash,
                reason: "Not needed".into(),
            },
        )
        .unwrap();
    assert_eq!(ret.total, 15 * R);
    assert_eq!(env.be.product(&env.ctx, &p.id).unwrap().stock, 43_000);
}

#[test]
fn sale_in_the_base_unit_has_no_pack_size() {
    let env = setup();
    let p = capsules(&env, "capsule").unwrap();
    stock_in(&env, &p, 50_000);
    env.be.open_shift(&env.ctx, 0).unwrap();
    let cart = CartInput {
        lines: vec![CartLineInput {
            key: "L1".into(),
            product_id: p.id.clone(),
            qty: 3_000,
            ..CartLineInput::default()
        }],
        ..CartInput::default()
    };
    let sale = env
        .be
        .complete_sale(&env.ctx, &cart, vec![cash(15 * R)], "k2")
        .unwrap();
    let l = &env.be.sale(&sale.id).unwrap().preview.lines[0];
    assert_eq!((l.unit.as_str(), l.unit_qty), ("capsule", 0));
    assert_eq!((l.shown_qty(), l.shown_unit()), (3_000, "capsule"));
}

/// Manual check against a COPY of a real shop database of schema version 5. Set `RASIDU_V5_COPY` to the path
/// of the copy (never the original file: the open migrates it to version 6). Run:
/// `RASIDU_V5_COPY=/path/copy.db cargo test -p rasidu-store --test sell_unit -- --ignored --nocapture`
#[test]
#[ignore]
fn v5_copy_migrates_to_v6() {
    let Ok(path) = std::env::var("RASIDU_V5_COPY") else {
        println!("RASIDU_V5_COPY is not set");
        return;
    };
    let path = std::path::Path::new(&path);
    let version = |p: &std::path::Path| -> i64 {
        rusqlite::Connection::open(p)
            .unwrap()
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap()
    };
    println!("version before: {}", version(path));
    let be = SqliteBackend::open(path).unwrap();
    assert_eq!(version(path), 6);
    let conn = rusqlite::Connection::open(path).unwrap();
    let (products, empty, strips): (i64, i64, i64) = conn
        .query_row(
            "SELECT COUNT(*), SUM(default_unit=''), (SELECT COUNT(DISTINCT product_id) FROM product_conversion WHERE unit='strip') FROM product",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    println!("products {products}, empty default unit {empty}, with a strip {strips}");
    assert_eq!(products, empty);
    let check: String = conn
        .query_row("PRAGMA quick_check", [], |r| r.get(0))
        .unwrap();
    assert_eq!(check, "ok");
    let store = be.stores().unwrap().remove(0);
    let ctx = Ctx {
        user_id: String::new(),
        store_id: store.id,
        register_id: None,
    };
    let p = be.scan(&ctx, "14932").unwrap().products.remove(0);
    println!("{} | base {} | {:?}", p.name, p.base_unit, p.conversions);
    assert!(p.name.starts_with("Vitamin E"));
    assert_eq!(sell_unit(&p, false), "");
    assert_eq!(sell_unit(&p, true), "strip");
    // Old sale lines have unit_qty 0 and load with the size of the pack unit of the product.
    let lines: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sale_line WHERE unit_qty<>0",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(lines, 0);
}
