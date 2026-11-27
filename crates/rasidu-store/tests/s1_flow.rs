//! Integration tests for the S1 modules: foundation, catalog, inventory, purchase, shift, checkout.
use rasidu_api::*;
use rasidu_store::SqliteBackend;

const R: i64 = MICROS_PER_RUPEE;

struct Env {
    be: SqliteBackend,
    ctx: Ctx,
    owner: User,
}

fn setup(profile: BusinessProfile, demo: bool) -> Env {
    let be = SqliteBackend::open_in_memory().unwrap();
    assert!(!be.is_onboarded().unwrap());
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
    assert!(be.is_onboarded().unwrap());
    let store = be.stores().unwrap().remove(0);
    let register = be.registers(&store.id).unwrap().remove(0);
    assert_eq!(register.name, "Counter 1");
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

fn add_product(env: &Env, name: &str, price: i64, rate_bps: u32, barcode: &str) -> Product {
    let rate = env
        .be
        .tax_rates()
        .unwrap()
        .into_iter()
        .find(|t| t.rate_bps == rate_bps)
        .unwrap();
    env.be
        .save_product(
            &env.ctx,
            Product {
                name: name.into(),
                barcodes: vec![barcode.into()],
                tax_rate_id: Some(rate.id),
                base_unit: "pcs".into(),
                mrp: price,
                price,
                is_active: true,
                ..Product::default()
            },
        )
        .unwrap()
}

fn stock_in(env: &Env, product: &Product, qty: Milli, rate: i64) {
    env.be
        .save_purchase(
            &env.ctx,
            PurchaseInput {
                lines: vec![PurchaseLineInput {
                    product_id: product.id.clone(),
                    qty,
                    rate,
                    ..PurchaseLineInput::default()
                }],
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

fn pay(mode: PaymentMode, amount: i64) -> PaymentInput {
    PaymentInput {
        mode,
        amount,
        reference: String::new(),
    }
}

/// INV-02: the quantity of the lots equals the sum of the movements.
fn assert_stock_consistent(env: &Env, product: &Product) -> Milli {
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
    assert_eq!(env.be.product(&env.ctx, &product.id).unwrap().stock, lots);
    lots
}

#[test]
fn full_flow_purchase_sale_return_void_close() {
    let env = setup(BusinessProfile::General, false);
    let be = &env.be;
    let soap = add_product(&env, "Bath Soap", 118 * R, 1800, "8901000000035");
    let rice = add_product(&env, "Rice Bag", 105 * R, 500, "8901000000042");

    // Purchase with a supplier-less opening stock and a totals check.
    let bad = be.save_purchase(
        &env.ctx,
        PurchaseInput {
            lines: vec![PurchaseLineInput {
                product_id: soap.id.clone(),
                qty: 10_000,
                rate: 80 * R,
                ..PurchaseLineInput::default()
            }],
            entered_total: 500 * R,
            ..PurchaseInput::default()
        },
    );
    assert!(matches!(bad, Err(ApiError::Validation(_))));
    let summary = be
        .save_purchase(
            &env.ctx,
            PurchaseInput {
                lines: vec![
                    PurchaseLineInput {
                        product_id: soap.id.clone(),
                        qty: 10_000,
                        rate: 80 * R,
                        batch_no: "B1".into(),
                        ..PurchaseLineInput::default()
                    },
                    PurchaseLineInput {
                        product_id: rice.id.clone(),
                        qty: 5_000,
                        free_qty: 1_000,
                        rate: 60 * R,
                        ..PurchaseLineInput::default()
                    },
                ],
                entered_total: 1259 * R,
                ..PurchaseInput::default()
            },
        )
        .unwrap();
    assert!(summary.is_opening_stock);
    assert_eq!(summary.line_count, 2);
    assert_eq!(assert_stock_consistent(&env, &soap), 10_000);
    assert_eq!(assert_stock_consistent(&env, &rice), 6_000);
    assert_eq!(be.purchases(&env.ctx, "", "", 10).unwrap().len(), 1);

    // A sale needs an open shift (REG-04).
    let cart = CartInput {
        lines: vec![line("a", &soap, 2_000), line("b", &rice, 1_000)],
        ..CartInput::default()
    };
    let no_shift = be.complete_sale(&env.ctx, &cart, vec![pay(PaymentMode::Cash, 341 * R)], "k0");
    assert!(matches!(no_shift, Err(ApiError::Validation(_))));
    let shift = be.open_shift(&env.ctx, 1000 * R).unwrap();
    assert!(matches!(
        be.open_shift(&env.ctx, 0),
        Err(ApiError::Conflict(_))
    ));
    assert_eq!(be.current_shift(&env.ctx).unwrap().unwrap().id, shift.id);

    // Preview and sale use the same engine.
    let preview = be.preview_cart(&env.ctx, &cart).unwrap();
    assert!(preview.blockers.is_empty(), "{:?}", preview.blockers);
    assert_eq!(preview.grand_total, 341 * R);
    assert_eq!(preview.lines[0].taxable, 200 * R);
    assert_eq!(preview.lines[0].cgst, 18 * R);
    assert_eq!(preview.lines[1].taxable, 100 * R);
    assert!(!preview.is_inter_state);

    // Payments must cover the total.
    assert!(matches!(
        be.complete_sale(&env.ctx, &cart, vec![pay(PaymentMode::Cash, 300 * R)], "k1"),
        Err(ApiError::Validation(_))
    ));
    // Split payment with cash change.
    let sale = be
        .complete_sale(
            &env.ctx,
            &cart,
            vec![
                pay(PaymentMode::Upi, 141 * R),
                pay(PaymentMode::Cash, 500 * R),
            ],
            "k1",
        )
        .unwrap();
    assert_eq!(sale.bill_no.len(), "HYD/2627/000001".len());
    assert!(sale.bill_no.starts_with("HYD/") && sale.bill_no.ends_with("/000001"));
    assert!(sale.bill_no.len() <= 16);
    assert_eq!(sale.change_due, 300 * R);
    assert_eq!(sale.status, "POSTED");
    assert_eq!(sale.invoice_type, "TAX_INVOICE");
    assert_eq!(
        sale.preview,
        CartPreview {
            blockers: vec![],
            ..preview.clone()
        }
    );
    assert_eq!(assert_stock_consistent(&env, &soap), 8_000);
    assert_eq!(assert_stock_consistent(&env, &rice), 5_000);

    // Idempotent retry gives the first result and does not move stock again.
    let again = be
        .complete_sale(&env.ctx, &cart, vec![pay(PaymentMode::Cash, 341 * R)], "k1")
        .unwrap();
    assert_eq!(again, sale);
    assert_eq!(assert_stock_consistent(&env, &soap), 8_000);

    // Partial return to cash: one soap of two.
    let ret = be
        .return_sale(
            &env.ctx,
            ReturnInput {
                sale_id: sale.id.clone(),
                lines: vec![ReturnLineInput {
                    sale_line_key: "a".into(),
                    qty: 1_000,
                    to_damage: false,
                }],
                refund_mode: PaymentMode::Cash,
                reason: "Wrong item".into(),
            },
        )
        .unwrap();
    assert_eq!(ret.total, 118 * R);
    assert!(ret.credit_note_no.starts_with("CN/") && ret.credit_note_no.len() <= 16);
    assert_eq!(
        ret.lines[0].taxable + ret.lines[0].cgst + ret.lines[0].sgst,
        118 * R
    );
    assert_eq!(assert_stock_consistent(&env, &soap), 9_000);
    // More than the remaining quantity is refused.
    let too_much = be.return_sale(
        &env.ctx,
        ReturnInput {
            sale_id: sale.id.clone(),
            lines: vec![ReturnLineInput {
                sale_line_key: "a".into(),
                qty: 2_000,
                to_damage: false,
            }],
            refund_mode: PaymentMode::Cash,
            reason: String::new(),
        },
    );
    assert!(matches!(too_much, Err(ApiError::Validation(_))));
    // Return to damage: the stock on hand does not change.
    be.return_sale(
        &env.ctx,
        ReturnInput {
            sale_id: sale.id.clone(),
            lines: vec![ReturnLineInput {
                sale_line_key: "b".into(),
                qty: 1_000,
                to_damage: true,
            }],
            refund_mode: PaymentMode::Upi,
            reason: "Torn bag".into(),
        },
    )
    .unwrap();
    assert_eq!(assert_stock_consistent(&env, &rice), 5_000);
    // A bill with a return cannot be cancelled.
    assert!(matches!(
        be.void_sale(&env.ctx, &sale.id, "x"),
        Err(ApiError::Conflict(_))
    ));

    // Second sale, then void in the same shift.
    let cart2 = CartInput {
        lines: vec![line("a", &soap, 3_000)],
        ..CartInput::default()
    };
    let sale2 = be
        .complete_sale(
            &env.ctx,
            &cart2,
            vec![pay(PaymentMode::Card, 354 * R)],
            "k2",
        )
        .unwrap();
    assert!(sale2.bill_no.ends_with("/000002"));
    assert_eq!(assert_stock_consistent(&env, &soap), 6_000);
    let voided = be.void_sale(&env.ctx, &sale2.id, "Customer left").unwrap();
    assert_eq!(voided.status, "VOIDED");
    assert_eq!(assert_stock_consistent(&env, &soap), 9_000);
    assert!(matches!(
        be.void_sale(&env.ctx, &sale2.id, "again"),
        Err(ApiError::Conflict(_))
    ));
    // The series has no gap: the next bill is number 3.
    let sale3 = be
        .complete_sale(
            &env.ctx,
            &CartInput {
                lines: vec![line("a", &rice, 1_000)],
                ..CartInput::default()
            },
            vec![pay(PaymentMode::Cash, 105 * R)],
            "k3",
        )
        .unwrap();
    assert!(sale3.bill_no.ends_with("/000003"));
    assert_eq!(be.search_sales(&env.ctx, "", "", "", 10).unwrap().len(), 3);
    assert_eq!(
        be.search_sales(&env.ctx, "000002", "", "", 10).unwrap()[0].status,
        "VOIDED"
    );
    assert_eq!(be.sale(&sale.id).unwrap(), sale);

    // Cash in and out, then close with expected against counted.
    be.cash_movement(&env.ctx, 50 * R, false, "Tea").unwrap();
    let open = be
        .cash_movement(&env.ctx, 20 * R, true, "Change from bank")
        .unwrap();
    let expected = |m: PaymentMode| {
        open.totals
            .iter()
            .find(|t| t.mode == m)
            .map(|t| t.expected)
            .unwrap_or(0)
    };
    // Cash: 1000 opening + 200 (sale 1 net) - 118 refund + 105 (sale 3) - 50 + 20.
    assert_eq!(expected(PaymentMode::Cash), 1157 * R);
    // UPI: 141 - 105 refund. Card: 354 - 354 void.
    assert_eq!(expected(PaymentMode::Upi), 36 * R);
    assert_eq!(expected(PaymentMode::Card), 0);
    assert_eq!(open.bill_count, 2);
    assert_eq!(open.sales_total, 446 * R);
    assert_eq!(open.returns_total, 223 * R);
    let closed = be
        .close_shift(
            &env.ctx,
            vec![
                ModeTotal {
                    mode: PaymentMode::Cash,
                    expected: 0,
                    counted: 1150 * R,
                },
                ModeTotal {
                    mode: PaymentMode::Upi,
                    expected: 0,
                    counted: 36 * R,
                },
            ],
            None,
        )
        .unwrap();
    assert_eq!(closed.variance, -7 * R);
    assert!(closed.closed_at.is_some());
    assert!(be.current_shift(&env.ctx).unwrap().is_none());
    assert_eq!(be.shifts(&env.ctx, 10).unwrap().len(), 1);
    assert_stock_consistent(&env, &soap);
    assert_stock_consistent(&env, &rice);
}

#[test]
fn last_unit_gives_out_of_stock_on_second_sale() {
    let env = setup(BusinessProfile::General, false);
    let pen = add_product(&env, "Pen", 10 * R, 1800, "111");
    stock_in(&env, &pen, 1_000, 5 * R);
    env.be.open_shift(&env.ctx, 0).unwrap();
    let cart = CartInput {
        lines: vec![line("a", &pen, 1_000)],
        ..CartInput::default()
    };
    env.be
        .complete_sale(&env.ctx, &cart, vec![pay(PaymentMode::Cash, 10 * R)], "a")
        .unwrap();
    let second = env
        .be
        .complete_sale(&env.ctx, &cart, vec![pay(PaymentMode::Cash, 10 * R)], "b");
    assert!(matches!(second, Err(ApiError::OutOfStock(_))), "{second:?}");
    assert_eq!(assert_stock_consistent(&env, &pen), 0);
    // The failed sale did not use a bill number.
    stock_in(&env, &pen, 1_000, 5 * R);
    let third = env
        .be
        .complete_sale(&env.ctx, &cart, vec![pay(PaymentMode::Cash, 10 * R)], "c")
        .unwrap();
    assert!(third.bill_no.ends_with("/000002"));
    // Two cart lines of the same product cannot take more than the stock.
    stock_in(&env, &pen, 1_000, 5 * R);
    let double = CartInput {
        lines: vec![line("a", &pen, 1_000), line("b", &pen, 1_000)],
        ..CartInput::default()
    };
    assert!(!env
        .be
        .preview_cart(&env.ctx, &double)
        .unwrap()
        .blockers
        .is_empty());
}

#[test]
fn fefo_expiry_and_adjustment() {
    let env = setup(BusinessProfile::Grocery, false);
    let milk = add_product(&env, "Milk", 30 * R, 0, "222");
    let buy = |batch: &str, expiry: &str, qty: Milli| {
        env.be
            .save_purchase(
                &env.ctx,
                PurchaseInput {
                    lines: vec![PurchaseLineInput {
                        product_id: milk.id.clone(),
                        batch_no: batch.into(),
                        expiry: expiry.into(),
                        qty,
                        rate: 20 * R,
                        ..PurchaseLineInput::default()
                    }],
                    ..PurchaseInput::default()
                },
            )
            .unwrap();
    };
    buy("OLD", "2020-01-01", 5_000);
    buy("LATE", "2099-12-31", 5_000);
    buy("SOON", "2099-01-31", 2_000);
    let lots = env.be.lots(&env.ctx, &milk.id).unwrap();
    assert_eq!(
        lots.iter().map(|l| l.batch_no.as_str()).collect::<Vec<_>>(),
        vec!["OLD", "SOON", "LATE"]
    );
    // FEFO skips the expired lot and divides the line between two lots.
    let cart = CartInput {
        lines: vec![line("a", &milk, 3_000)],
        ..CartInput::default()
    };
    let p = env.be.preview_cart(&env.ctx, &cart).unwrap();
    assert!(p.blockers.is_empty(), "{:?}", p.blockers);
    assert_eq!(
        p.lines
            .iter()
            .map(|l| (l.batch_no.as_str(), l.qty, l.key.as_str()))
            .collect::<Vec<_>>(),
        vec![("SOON", 2_000, "a"), ("LATE", 1_000, "a#2")]
    );
    assert_eq!(p.grand_total, 90 * R);
    // An expired lot that the user selects is blocked.
    let expired = CartInput {
        lines: vec![CartLineInput {
            lot_id: Some(lots[0].id.clone()),
            ..line("a", &milk, 1_000)
        }],
        ..CartInput::default()
    };
    assert!(env.be.preview_cart(&env.ctx, &expired).unwrap().blockers[0].contains("expired"));
    // Adjustment writes a movement. Negative stock is blocked.
    let lot = env
        .be
        .adjust_stock(&env.ctx, &lots[0].id, -5_000, "Expired stock removed")
        .unwrap();
    assert_eq!(lot.qty, 0);
    assert!(matches!(
        env.be.adjust_stock(&env.ctx, &lots[0].id, -1, "x"),
        Err(ApiError::OutOfStock(_))
    ));
    assert!(matches!(
        env.be.adjust_stock(&env.ctx, &lots[0].id, 5, ""),
        Err(ApiError::Validation(_))
    ));
    assert_eq!(assert_stock_consistent(&env, &milk), 7_000);
}

#[test]
fn login_users_and_permissions() {
    let env = setup(BusinessProfile::General, false);
    let be = &env.be;
    assert_eq!(be.login("ASHA", "secret1").unwrap().user.id, env.owner.id);
    assert!(matches!(
        be.login("asha", "wrong"),
        Err(ApiError::PermissionDenied(_))
    ));
    assert!(be.login_pin(&env.owner.id, "1234").is_ok());
    assert!(be.login_pin(&env.owner.id, "0000").is_err());
    assert_eq!(
        be.verify_manager_pin(&env.ctx.store_id, "1234").unwrap().id,
        env.owner.id
    );
    assert!(be.verify_manager_pin(&env.ctx.store_id, "9999").is_err());
    assert!(matches!(
        be.onboard(OnboardingInput {
            org_name: "X".into(),
            store: Store {
                name: "Y".into(),
                ..Store::default()
            },
            owner_username: "o".into(),
            owner_password: "pppp".into(),
            ..OnboardingInput::default()
        }),
        Err(ApiError::Conflict(_))
    ));

    let cashier = be
        .save_user(
            &env.ctx,
            UserInput {
                name: "Ravi".into(),
                username: "ravi".into(),
                role: RoleKind::Cashier,
                store_ids: vec![env.ctx.store_id.clone()],
                password: Some("pass1".into()),
                pin: Some("4321".into()),
                is_active: true,
                ..UserInput::default()
            },
        )
        .unwrap();
    assert!(cashier.has_pin);
    assert_eq!(be.users().unwrap().len(), 2);
    assert!(matches!(
        be.save_user(
            &env.ctx,
            UserInput {
                name: "Dup".into(),
                username: "RAVI".into(),
                password: Some("pass1".into()),
                is_active: true,
                ..UserInput::default()
            }
        ),
        Err(ApiError::Conflict(_))
    ));
    // The last owner cannot lose the owner role.
    let demote = UserInput {
        id: Some(env.owner.id.clone()),
        name: "Asha".into(),
        username: "asha".into(),
        role: RoleKind::Cashier,
        is_active: true,
        ..UserInput::default()
    };
    assert!(matches!(
        be.save_user(&env.ctx, demote),
        Err(ApiError::Validation(_))
    ));
    let session = be.login("ravi", "pass1").unwrap();
    assert!(session.permissions.contains(&"sale.create".to_string()));
    assert!(!session.permissions.contains(&"sale.void".to_string()));
    // The cashier PIN is not a manager PIN.
    assert!(be.verify_manager_pin(&env.ctx.store_id, "4321").is_err());

    let cashier_ctx = Ctx {
        user_id: cashier.id.clone(),
        ..env.ctx.clone()
    };
    assert!(matches!(
        be.save_product(
            &cashier_ctx,
            Product {
                name: "X".into(),
                ..Product::default()
            }
        ),
        Err(ApiError::PermissionDenied(_))
    ));
    assert!(matches!(
        be.save_settings(&cashier_ctx, be.settings().unwrap()),
        Err(ApiError::PermissionDenied(_))
    ));
    let mut settings = be.settings().unwrap();
    assert_eq!(settings.fy_start_month, 4);
    assert!(settings.flags.mrp_enforced);
    settings.upi_vpa = "sri@upi".into();
    be.save_settings(&env.ctx, settings).unwrap();
    assert!(be
        .upi_uri(&env.ctx, 10 * R, "Bill 1")
        .unwrap()
        .starts_with("upi://pay?pa=sri@upi&pn=Sri%20Stores&am=10.00&cu=INR"));

    // Cashier discount limit (5 %) and manager approval. Cashier cannot void.
    let pen = add_product(&env, "Pen", 100 * R, 1800, "333");
    stock_in(&env, &pen, 10_000, 50 * R);
    be.open_shift(&cashier_ctx, 0).unwrap();
    let mut cart = CartInput {
        lines: vec![line("a", &pen, 1_000)],
        bill_discount: Discount::Percent(1000),
        ..CartInput::default()
    };
    assert_eq!(
        be.preview_cart(&cashier_ctx, &cart).unwrap().blockers.len(),
        1
    );
    assert!(be
        .complete_sale(
            &cashier_ctx,
            &cart,
            vec![pay(PaymentMode::Cash, 90 * R)],
            "d1"
        )
        .is_err());
    cart.approver_id = Some(env.owner.id.clone());
    let sale = be
        .complete_sale(
            &cashier_ctx,
            &cart,
            vec![pay(PaymentMode::Cash, 90 * R)],
            "d1",
        )
        .unwrap();
    assert_eq!(sale.preview.grand_total, 90 * R);
    assert_eq!(sale.cashier_name, "Ravi");
    assert!(matches!(
        be.void_sale(&cashier_ctx, &sale.id, "no"),
        Err(ApiError::PermissionDenied(_))
    ));
    assert!(be.void_sale(&env.ctx, &sale.id, "Manager cancel").is_ok());
    // MRP rule and barcode conflict.
    assert!(matches!(
        be.save_product(
            &env.ctx,
            Product {
                name: "Y".into(),
                mrp: 10 * R,
                price: 11 * R,
                is_active: true,
                ..Product::default()
            }
        ),
        Err(ApiError::Validation(_))
    ));
    assert!(matches!(
        be.save_product(
            &env.ctx,
            Product {
                name: "Z".into(),
                barcodes: vec!["333".into()],
                is_active: true,
                ..Product::default()
            }
        ),
        Err(ApiError::Conflict(_))
    ));
}

#[test]
fn demo_data_scan_hold_and_prescription() {
    let env = setup(BusinessProfile::Pharmacy, true);
    let be = &env.be;
    let all = be.search_products(&env.ctx, "", 100, 0).unwrap();
    assert_eq!(all.len(), 30);
    assert!(all.iter().all(|p| p.stock == 100_000));
    // Search by generic name, name, and barcode.
    assert_eq!(
        be.search_products(&env.ctx, "paracet", 10, 0).unwrap()[0].name,
        "Paracetamol 500 mg"
    );
    assert_eq!(
        be.search_products(&env.ctx, "Human Ins", 10, 0)
            .unwrap()
            .len(),
        1
    );
    // Universal input: quantity and exact barcode.
    let scan = be.scan(&env.ctx, "3*8903000000019").unwrap();
    assert!(scan.is_exact);
    assert_eq!(
        (scan.qty, scan.products[0].name.as_str()),
        (3_000, "Paracetamol 500 mg")
    );
    assert_eq!(
        scan.products[0].conversions[0],
        UnitConversion {
            unit: "strip".into(),
            base_qty: 10_000
        }
    );
    let fuzzy = be.scan(&env.ctx, "syrup").unwrap();
    assert!(!fuzzy.is_exact && fuzzy.products.len() == 1 && fuzzy.qty == 1_000);

    be.open_shift(&env.ctx, 0).unwrap();
    // Schedule H needs prescription data. Schedule H1 also needs a customer.
    let amox = be
        .scan(&env.ctx, "8903000000033")
        .unwrap()
        .products
        .remove(0);
    let alpra = be
        .scan(&env.ctx, "8903000000095")
        .unwrap()
        .products
        .remove(0);
    let mut cart = CartInput {
        lines: vec![line("a", &amox, 10_000)],
        ..CartInput::default()
    };
    let p = be.preview_cart(&env.ctx, &cart).unwrap();
    assert!(p.needs_prescription && !p.needs_customer && p.blockers.len() == 1);
    assert!(matches!(
        be.complete_sale(&env.ctx, &cart, vec![pay(PaymentMode::Cash, 80 * R)], "p1"),
        Err(ApiError::Validation(_))
    ));
    cart.prescription = Some(Prescription {
        patient_name: "Kiran".into(),
        doctor_name: "Dr Rao".into(),
        doctor_reg_no: "TS123".into(),
    });
    let held = be.hold_sale(&env.ctx, "Kiran", &cart).unwrap();
    assert_eq!(held.total, 80 * R);
    assert_eq!(be.held_sales(&env.ctx).unwrap().len(), 1);
    let resumed = be.resume_sale(&env.ctx, &held.id).unwrap();
    assert_eq!(resumed, cart);
    assert!(be.held_sales(&env.ctx).unwrap().is_empty());
    let sale = be
        .complete_sale(
            &env.ctx,
            &resumed,
            vec![pay(PaymentMode::Cash, 80 * R)],
            "p1",
        )
        .unwrap();
    assert_eq!(sale.prescription.unwrap().doctor_name, "Dr Rao");
    assert_eq!(sale.preview.lines[0].batch_no, "B001");
    let h1 = CartInput {
        lines: vec![line("a", &alpra, 1_000)],
        prescription: cart.prescription.clone(),
        ..CartInput::default()
    };
    let p = be.preview_cart(&env.ctx, &h1).unwrap();
    assert!(p.needs_customer && p.blockers.len() == 1);
    // Inter-state B2B: IGST.
    let soap = be
        .scan(&env.ctx, "8901000000035")
        .unwrap()
        .products
        .remove(0);
    let b2b = CartInput {
        lines: vec![line("a", &soap, 1_000)],
        buyer_gstin: "29ABCDE1234F1Z5".into(),
        ..CartInput::default()
    };
    let p = be.preview_cart(&env.ctx, &b2b).unwrap();
    assert!(p.is_inter_state);
    assert!(p.lines[0].igst > 0 && p.lines[0].cgst == 0);
    assert_eq!(p.lines[0].taxable + p.lines[0].igst, p.lines[0].total);
}

#[test]
fn khata_voucher_loyalty_coupon_offer_and_credit_note() {
    let env = setup(BusinessProfile::General, false);
    let be = &env.be;
    let pen = add_product(&env, "Pen", 100 * R, 1800, "444");
    stock_in(&env, &pen, 50_000, 50 * R);
    be.open_shift(&env.ctx, 0).unwrap();
    let customer = be
        .save_customer(
            &env.ctx,
            Customer {
                name: "Kiran".into(),
                phone: "9000000001".into(),
                credit_limit: 150 * R,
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
    let voucher = be.issue_gift_voucher(&env.ctx, "GV100", 100 * R).unwrap();
    be.save_coupon(
        &env.ctx,
        Coupon {
            code: "SAVE10".into(),
            discount: Discount::Percent(1000),
            max_uses: 1,
            is_active: true,
            ..Coupon::default()
        },
    )
    .unwrap();
    be.save_offer(
        &env.ctx,
        Offer {
            name: "Buy 2 get 1".into(),
            kind: "BUY_X_GET_Y".into(),
            scope: "PRODUCT".into(),
            scope_id: Some(pen.id.clone()),
            buy_qty: 2_000,
            get_qty: 1_000,
            is_active: true,
            ..Offer::default()
        },
    )
    .unwrap();

    // 3 pens: one is free (200). Coupon 10 % gives 180. Khata 100 + voucher 80.
    let cart = CartInput {
        lines: vec![line("a", &pen, 3_000)],
        customer_id: Some(customer.id.clone()),
        coupon_code: "save10".into(),
        ..CartInput::default()
    };
    let p = be.preview_cart(&env.ctx, &cart).unwrap();
    assert!(p.blockers.is_empty(), "{:?}", p.blockers);
    assert_eq!(p.grand_total, 180 * R);
    assert_eq!(p.applied_offers.len(), 2);
    let voucher_pay = PaymentInput {
        mode: PaymentMode::Voucher,
        amount: 80 * R,
        reference: voucher.code.clone(),
    };
    let sale = be
        .complete_sale(
            &env.ctx,
            &cart,
            vec![pay(PaymentMode::Khata, 100 * R), voucher_pay.clone()],
            "s1",
        )
        .unwrap();
    let c = be.search_customers("Kiran", 5).unwrap().remove(0);
    assert_eq!(c.khata_balance, 100 * R);
    assert_eq!(c.loyalty_points, 18);
    assert_eq!(be.gift_vouchers().unwrap()[0].balance, 20 * R);
    // The coupon has one use only.
    assert!(!be
        .preview_cart(&env.ctx, &cart)
        .unwrap()
        .blockers
        .is_empty());
    // The credit limit blocks the next khata sale. The voucher balance blocks an overdraw.
    let plain = CartInput {
        lines: vec![line("a", &pen, 1_000)],
        customer_id: Some(customer.id.clone()),
        ..CartInput::default()
    };
    assert!(matches!(
        be.complete_sale(
            &env.ctx,
            &plain,
            vec![pay(PaymentMode::Khata, 100 * R)],
            "s2"
        ),
        Err(ApiError::Validation(_))
    ));
    assert!(matches!(
        be.complete_sale(
            &env.ctx,
            &plain,
            vec![PaymentInput {
                amount: 100 * R,
                ..voucher_pay.clone()
            }],
            "s3"
        ),
        Err(ApiError::Validation(_))
    ));
    assert_eq!(assert_stock_consistent(&env, &pen), 47_000);
    // Loyalty redeem: 10 points pay 10 rupees.
    let sale2 = be
        .complete_sale(
            &env.ctx,
            &plain,
            vec![
                pay(PaymentMode::Loyalty, 10 * R),
                pay(PaymentMode::Cash, 90 * R),
            ],
            "s4",
        )
        .unwrap();
    assert_eq!(
        be.search_customers("Kiran", 5).unwrap()[0].loyalty_points,
        18 - 10 + 9
    );
    // Return to a credit note, then pay a new bill with the credit note.
    let ret = be
        .return_sale(
            &env.ctx,
            ReturnInput {
                sale_id: sale2.id.clone(),
                lines: vec![ReturnLineInput {
                    sale_line_key: "a".into(),
                    qty: 1_000,
                    to_damage: false,
                }],
                refund_mode: PaymentMode::CreditNote,
                reason: "Exchange".into(),
            },
        )
        .unwrap();
    assert_eq!(ret.total, 100 * R);
    // The 10 rupees paid with points go back as points. The credit note holds the remaining 90.
    assert_eq!(
        ret.refunds
            .iter()
            .map(|r| (r.mode, r.amount))
            .collect::<Vec<_>>(),
        vec![
            (PaymentMode::Loyalty, 10 * R),
            (PaymentMode::CreditNote, 90 * R)
        ]
    );
    assert_eq!(
        be.search_customers("Kiran", 5).unwrap()[0].loyalty_points,
        17 + 10 - 9
    );
    let no_customer = CartInput {
        lines: vec![line("a", &pen, 1_000)],
        ..CartInput::default()
    };
    let cn = |amount: i64| PaymentInput {
        mode: PaymentMode::CreditNote,
        amount,
        reference: ret.credit_note_no.clone(),
    };
    assert!(matches!(
        be.complete_sale(&env.ctx, &no_customer, vec![cn(100 * R)], "s5"),
        Err(ApiError::Validation(_))
    ));
    be.complete_sale(
        &env.ctx,
        &no_customer,
        vec![cn(90 * R), pay(PaymentMode::Cash, 10 * R)],
        "s5",
    )
    .unwrap();
    assert!(matches!(
        be.complete_sale(
            &env.ctx,
            &no_customer,
            vec![cn(90 * R), pay(PaymentMode::Cash, 10 * R)],
            "s6"
        ),
        Err(ApiError::Validation(_))
    ));
    // Void of the first sale reverses the khata, the voucher, the points, and the coupon use.
    be.void_sale(&env.ctx, &sale.id, "Test cancel").unwrap();
    let c = be.search_customers("Kiran", 5).unwrap().remove(0);
    assert_eq!(c.khata_balance, 0);
    assert_eq!(c.loyalty_points, 18 - 18);
    assert_eq!(be.gift_vouchers().unwrap()[0].balance, 100 * R);
    assert!(be
        .preview_cart(&env.ctx, &cart)
        .unwrap()
        .blockers
        .is_empty());
    assert_eq!(assert_stock_consistent(&env, &pen), 49_000);
    assert!(be.integrity_check().unwrap().is_empty());
}
