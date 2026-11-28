//! Integration tests for store locations, the pick route, and the product filters (task B1).
use rasidu_api::*;
use rasidu_store::SqliteBackend;

const R: i64 = MICROS_PER_RUPEE;

struct Env {
    be: SqliteBackend,
    ctx: Ctx,
}

fn setup(profile: BusinessProfile, demo: bool) -> Env {
    let be = SqliteBackend::open_in_memory().unwrap();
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
    Env {
        ctx: Ctx {
            user_id: session.user.id,
            store_id: store.id,
            register_id: Some(register.id),
        },
        be,
    }
}

fn product(env: &Env, name: &str, sku: &str, rack: &str) -> Product {
    let p = Product {
        name: name.into(),
        sku: sku.into(),
        rack: rack.into(),
        mrp: 10 * R,
        price: 10 * R,
        is_active: true,
        ..Product::default()
    };
    env.be.save_product(&env.ctx, p).unwrap()
}

fn unit(env: &Env, name: &str, rows: u32, columns: u32) -> LocationUnit {
    env.be
        .save_location_unit(
            &env.ctx,
            LocationUnit {
                name: name.into(),
                rows,
                columns,
                ..LocationUnit::default()
            },
        )
        .unwrap()
}

fn bin<'a>(unit: &'a LocationUnit, code: &str) -> &'a LocationBin {
    unit.bins
        .iter()
        .find(|b| b.code == code)
        .unwrap_or_else(|| panic!("no bin {code}"))
}

fn codes(unit: &LocationUnit) -> String {
    unit.bins
        .iter()
        .map(|b| b.code.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

fn places(refs: &[LocationRef]) -> Vec<String> {
    refs.iter()
        .map(|r| {
            format!(
                "{}:{}{}",
                r.unit_short_code,
                r.bin_code,
                if r.is_primary { "*" } else { "" }
            )
        })
        .collect()
}

fn stock_in(env: &Env, product: &Product, qty: Milli, expiry: &str) {
    let lines = vec![PurchaseLineInput {
        product_id: product.id.clone(),
        qty,
        rate: 5 * R,
        expiry: expiry.into(),
        batch_no: "B".into(),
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

#[test]
fn unit_grid_create_resize_merge_split() {
    let env = setup(BusinessProfile::General, false);
    let be = &env.be;
    // Create makes the full grid.
    let cab = unit(&env, "Cabinet 3", 3, 4);
    assert_eq!(
        (
            cab.short_code.as_str(),
            cab.kind.as_str(),
            cab.pick_pattern.as_str(),
            cab.walk_order
        ),
        ("Cab 3", "CABINET", "ROW_MAJOR", 0)
    );
    assert_eq!(codes(&cab), "A1 A2 A3 A4 B1 B2 B3 B4 C1 C2 C3 C4");
    assert_eq!(bin(&cab, "B3").scan_code, "LOC:Cab 3:B3");
    assert_eq!(
        (
            bin(&cab, "B3").row,
            bin(&cab, "B3").col,
            bin(&cab, "B3").is_custom_code
        ),
        (1, 2, false)
    );
    // Short code rules.
    let same_code = LocationUnit {
        name: "Other".into(),
        short_code: "cab 3".into(),
        rows: 1,
        columns: 1,
        ..LocationUnit::default()
    };
    assert!(matches!(
        be.save_location_unit(&env.ctx, same_code),
        Err(ApiError::Conflict(_))
    ));
    let twin = unit(&env, "Cabinet 3", 1, 1);
    assert!(twin.short_code != cab.short_code && twin.short_code.len() <= 6);
    assert_eq!(twin.walk_order, 1);
    for (rows, columns) in [(0, 3), (27, 3), (3, 31)] {
        let bad = LocationUnit {
            name: "Bad".into(),
            rows,
            columns,
            ..LocationUnit::default()
        };
        assert!(matches!(
            be.save_location_unit(&env.ctx, bad),
            Err(ApiError::Validation(_))
        ));
    }
    let bad_kind = LocationUnit {
        name: "Bad".into(),
        kind: "BOX".into(),
        rows: 1,
        columns: 1,
        ..LocationUnit::default()
    };
    assert!(matches!(
        be.save_location_unit(&env.ctx, bad_kind),
        Err(ApiError::Validation(_))
    ));
    // Update changes the facts, not the size.
    let edited = be
        .save_location_unit(
            &env.ctx,
            LocationUnit {
                name: "Cold room".into(),
                kind: "fridge".into(),
                pick_pattern: "SERPENTINE".into(),
                is_locked: true,
                rows: 9,
                columns: 9,
                ..cab.clone()
            },
        )
        .unwrap();
    assert_eq!(
        (
            edited.name.as_str(),
            edited.kind.as_str(),
            edited.pick_pattern.as_str(),
            edited.is_locked
        ),
        ("Cold room", "FRIDGE", "SERPENTINE", true)
    );
    assert_eq!((edited.rows, edited.columns, edited.bins.len()), (3, 4, 12));

    // Grow.
    let grown = be
        .resize_location_unit(&env.ctx, &cab.id, 4, 5, None)
        .unwrap();
    assert_eq!((grown.rows, grown.columns, grown.bins.len()), (4, 5, 20));
    assert_eq!(bin(&grown, "D5").product_count, 0);
    // Shrink with a product in a bin that goes: blocked, then moved.
    let pen = product(&env, "Pen", "PEN", "");
    be.assign_product_location(&env.ctx, &pen.id, &bin(&grown, "C4").id, false)
        .unwrap();
    let blocked = be.resize_location_unit(&env.ctx, &cab.id, 2, 2, None);
    assert!(
        matches!(&blocked, Err(ApiError::Conflict(m)) if m.contains("C4")),
        "{blocked:?}"
    );
    let a1 = bin(&grown, "A1").id.clone();
    let small = be
        .resize_location_unit(&env.ctx, &cab.id, 2, 2, Some(a1.clone()))
        .unwrap();
    assert_eq!(codes(&small), "A1 A2 B1 B2");
    assert_eq!(bin(&small, "A1").id, a1, "a bin keeps its id");
    assert_eq!(
        places(
            &be.product_locations(&env.ctx, vec![pen.id.clone()])
                .unwrap()[0]
                .1
        ),
        vec!["Cab 3:A1*"]
    );

    // Merge four cells. The top-left bin stays and gets the products.
    let grid = be
        .resize_location_unit(&env.ctx, &cab.id, 3, 3, None)
        .unwrap();
    let ink = product(&env, "Ink", "INK", "");
    be.assign_product_location(&env.ctx, &ink.id, &bin(&grid, "B2").id, false)
        .unwrap();
    let ids = |u: &LocationUnit, names: &[&str]| {
        names
            .iter()
            .map(|n| bin(u, n).id.clone())
            .collect::<Vec<_>>()
    };
    assert!(matches!(
        be.merge_location_bins(&env.ctx, &cab.id, ids(&grid, &["A3", "B3", "C1"])),
        Err(ApiError::Validation(_))
    ));
    assert!(matches!(
        be.merge_location_bins(&env.ctx, &cab.id, ids(&grid, &["A1"])),
        Err(ApiError::Validation(_))
    ));
    let merged = be
        .merge_location_bins(&env.ctx, &cab.id, ids(&grid, &["B2", "A1", "A2", "B1"]))
        .unwrap();
    assert_eq!(codes(&merged), "A1 A3 B3 C1 C2 C3");
    let big = bin(&merged, "A1");
    assert_eq!(
        (
            big.id.as_str(),
            big.row_span,
            big.col_span,
            big.product_count
        ),
        (a1.as_str(), 2, 2, 2)
    );
    assert_eq!(
        places(
            &be.product_locations(&env.ctx, vec![ink.id.clone()])
                .unwrap()[0]
                .1
        ),
        vec!["Cab 3:A1*"]
    );
    // A merged bin and two cells make a larger rectangle.
    let wide = be
        .merge_location_bins(&env.ctx, &cab.id, ids(&merged, &["A1", "A3", "B3"]))
        .unwrap();
    assert_eq!(
        (codes(&wide).as_str(), bin(&wide, "A1").col_span),
        ("A1 C1 C2 C3", 3)
    );
    // Split gives 1×1 cells again. The products stay in the top-left bin.
    let split = be.split_location_bin(&env.ctx, &a1).unwrap();
    assert_eq!(codes(&split), "A1 A2 A3 B1 B2 B3 C1 C2 C3");
    assert_eq!(
        (
            bin(&split, "A1").product_count,
            bin(&split, "B2").product_count,
            bin(&split, "A1").row_span
        ),
        (2, 0, 1)
    );
    assert!(matches!(
        be.split_location_bin(&env.ctx, &a1),
        Err(ApiError::Validation(_))
    ));

    // Bin edit: code, label, disabled.
    let renamed = be
        .save_location_bin(
            &env.ctx,
            LocationBin {
                code: "TOP".into(),
                label: "Top right".into(),
                ..bin(&split, "A3").clone()
            },
        )
        .unwrap();
    let top = bin(&renamed, "TOP");
    assert_eq!(
        (
            top.is_custom_code,
            top.label.as_str(),
            top.scan_code.as_str()
        ),
        (true, "Top right", "LOC:Cab 3:TOP")
    );
    assert!(matches!(
        be.save_location_bin(
            &env.ctx,
            LocationBin {
                code: "top".into(),
                ..bin(&renamed, "B3").clone()
            }
        ),
        Err(ApiError::Conflict(_))
    ));
    assert!(matches!(
        be.save_location_bin(
            &env.ctx,
            LocationBin {
                code: "B 3".into(),
                ..bin(&renamed, "B3").clone()
            }
        ),
        Err(ApiError::Validation(_))
    ));
    assert!(matches!(
        be.save_location_bin(
            &env.ctx,
            LocationBin {
                is_disabled: true,
                ..bin(&renamed, "A1").clone()
            }
        ),
        Err(ApiError::Conflict(_))
    ));
    let disabled = be
        .save_location_bin(
            &env.ctx,
            LocationBin {
                is_disabled: true,
                ..bin(&renamed, "C3").clone()
            },
        )
        .unwrap();
    assert!(bin(&disabled, "C3").is_disabled);
    assert!(matches!(
        be.assign_product_location(&env.ctx, &pen.id, &bin(&disabled, "C3").id, false),
        Err(ApiError::Validation(_))
    ));
    // A merged bin that the new edge cuts is clipped. A custom code stays.
    let merged = be
        .merge_location_bins(&env.ctx, &cab.id, ids(&disabled, &["C1", "C2"]))
        .unwrap();
    assert_eq!(bin(&merged, "C1").col_span, 2);
    let narrow = be
        .resize_location_unit(&env.ctx, &cab.id, 3, 1, None)
        .unwrap();
    assert_eq!(
        (codes(&narrow).as_str(), bin(&narrow, "C1").col_span),
        ("A1 B1 C1", 1)
    );
    let wide = be
        .resize_location_unit(&env.ctx, &cab.id, 3, 3, None)
        .unwrap();
    assert_eq!(codes(&wide), "A1 A2 A3 B1 B2 B3 C1 C2 C3");
    assert_eq!(be.location_units(&env.ctx).unwrap().len(), 2);
    assert!(be.integrity_check().unwrap().is_empty());
}

#[test]
fn assignment_primary_rules_reorder_and_permissions() {
    let env = setup(BusinessProfile::General, false);
    let be = &env.be;
    let (u1, u2) = (unit(&env, "Shelf 1", 2, 2), unit(&env, "Shelf 2", 2, 2));
    let (pen, ink) = (
        product(&env, "Pen", "PEN", ""),
        product(&env, "Ink", "INK", ""),
    );
    let at = |u: &LocationUnit, code: &str| bin(u, code).id.clone();
    // The first bin of a product is its primary bin.
    assert_eq!(
        places(
            &be.assign_product_location(&env.ctx, &pen.id, &at(&u2, "B2"), false)
                .unwrap()
        ),
        vec!["She 2:B2*"]
    );
    // A second bin is overflow. The primary bin is first in the list.
    assert_eq!(
        places(
            &be.assign_product_location(&env.ctx, &pen.id, &at(&u1, "A1"), false)
                .unwrap()
        ),
        vec!["She 2:B2*", "She 1:A1"]
    );
    // make_primary moves the primary flag. The other bins follow in walking order.
    assert_eq!(
        places(
            &be.assign_product_location(&env.ctx, &pen.id, &at(&u1, "A2"), true)
                .unwrap()
        ),
        vec!["She 1:A2*", "She 1:A1", "She 2:B2"]
    );
    // The same bin again does not add a row.
    assert_eq!(
        be.assign_product_location(&env.ctx, &pen.id, &at(&u1, "A1"), false)
            .unwrap()
            .len(),
        3
    );
    assert_eq!(
        places(
            &be.set_primary_product_location(&env.ctx, &pen.id, &at(&u2, "B2"))
                .unwrap()
        ),
        vec!["She 2:B2*", "She 1:A1", "She 1:A2"]
    );
    assert!(matches!(
        be.set_primary_product_location(&env.ctx, &pen.id, &at(&u2, "A1")),
        Err(ApiError::NotFound(_))
    ));
    // Remove the primary bin: the first bin in walking order becomes primary.
    assert_eq!(
        places(
            &be.remove_product_location(&env.ctx, &pen.id, &at(&u2, "B2"))
                .unwrap()
        ),
        vec!["She 1:A1*", "She 1:A2"]
    );
    assert!(matches!(
        be.remove_product_location(&env.ctx, &pen.id, &at(&u2, "B2")),
        Err(ApiError::NotFound(_))
    ));
    assert!(matches!(
        be.assign_product_location(&env.ctx, &"missing".to_string(), &at(&u1, "A1"), false),
        Err(ApiError::NotFound(_))
    ));
    assert!(matches!(
        be.assign_product_location(&env.ctx, &pen.id, &"missing".to_string(), false),
        Err(ApiError::NotFound(_))
    ));

    // Batch lookup: one entry for each id, in the same order.
    let batch = be
        .product_locations(
            &env.ctx,
            vec![ink.id.clone(), pen.id.clone(), "missing".into()],
        )
        .unwrap();
    assert_eq!(
        batch
            .iter()
            .map(|(id, refs)| (id.as_str(), refs.len()))
            .collect::<Vec<_>>(),
        vec![(ink.id.as_str(), 0), (pen.id.as_str(), 2), ("missing", 0)]
    );
    assert!(be.product_locations(&env.ctx, vec![]).unwrap().is_empty());
    // Bin detail and counts.
    let detail = be.location_bin(&env.ctx, &at(&u1, "A1")).unwrap();
    assert_eq!(
        (
            detail.unit_name.as_str(),
            detail.bin.product_count,
            detail.products[0].name.as_str()
        ),
        ("Shelf 1", 1, "Pen")
    );
    assert_eq!(
        bin(&be.location_units(&env.ctx).unwrap()[0], "A1").product_count,
        1
    );

    // Reorder the walking order.
    let u3 = unit(&env, "Counter", 1, 2);
    let order = be
        .reorder_location_units(&env.ctx, vec![u3.id.clone(), u1.id.clone(), u2.id.clone()])
        .unwrap();
    assert_eq!(
        order
            .iter()
            .map(|u| (u.name.as_str(), u.walk_order))
            .collect::<Vec<_>>(),
        vec![("Counter", 0), ("Shelf 1", 1), ("Shelf 2", 2)]
    );
    assert!(matches!(
        be.reorder_location_units(&env.ctx, vec![u3.id.clone(), u1.id.clone()]),
        Err(ApiError::Validation(_))
    ));
    assert!(matches!(
        be.reorder_location_units(&env.ctx, vec![u3.id.clone(), u1.id.clone(), u1.id.clone()]),
        Err(ApiError::Validation(_))
    ));

    // Delete a unit: its products lose the location. A bin in a different unit becomes primary.
    be.assign_product_location(&env.ctx, &pen.id, &at(&u2, "A1"), false)
        .unwrap();
    be.assign_product_location(&env.ctx, &ink.id, &at(&u1, "B1"), false)
        .unwrap();
    be.delete_location_unit(&env.ctx, &u1.id).unwrap();
    let batch = be
        .product_locations(&env.ctx, vec![pen.id.clone(), ink.id.clone()])
        .unwrap();
    assert_eq!(
        (places(&batch[0].1), batch[1].1.len()),
        (vec!["She 2:A1*".to_string()], 0)
    );
    let left = be.location_units(&env.ctx).unwrap();
    assert_eq!(
        left.iter()
            .map(|u| (u.name.as_str(), u.walk_order))
            .collect::<Vec<_>>(),
        vec![("Counter", 0), ("Shelf 2", 1)]
    );
    assert!(matches!(
        be.delete_location_unit(&env.ctx, &u1.id),
        Err(ApiError::NotFound(_))
    ));
    assert!(matches!(
        be.location_bin(&env.ctx, &at(&u1, "A1")),
        Err(ApiError::NotFound(_))
    ));
    // The short code of a deleted unit is free again.
    assert_eq!(unit(&env, "Shelf 1", 1, 1).short_code, "She 1");

    // A cashier reads locations and the pick route. A cashier cannot change them.
    let u = UserInput {
        name: "Ravi".into(),
        username: "ravi".into(),
        role: RoleKind::Cashier,
        store_ids: vec![env.ctx.store_id.clone()],
        password: Some("pass1".into()),
        is_active: true,
        ..UserInput::default()
    };
    let cashier = Ctx {
        user_id: be.save_user(&env.ctx, u).unwrap().id,
        ..env.ctx.clone()
    };
    assert_eq!(be.location_units(&cashier).unwrap().len(), 3);
    assert_eq!(
        be.product_locations(&cashier, vec![pen.id.clone()])
            .unwrap()[0]
            .1
            .len(),
        1
    );
    assert!(matches!(
        be.save_location_unit(
            &cashier,
            LocationUnit {
                name: "X".into(),
                rows: 1,
                columns: 1,
                ..LocationUnit::default()
            }
        ),
        Err(ApiError::PermissionDenied(_))
    ));
    assert!(matches!(
        be.assign_product_location(&cashier, &ink.id, &at(&u2, "A1"), false),
        Err(ApiError::PermissionDenied(_))
    ));
    assert!(matches!(
        be.delete_location_unit(&cashier, &u2.id),
        Err(ApiError::PermissionDenied(_))
    ));
    assert!(matches!(
        be.create_units_from_rack_text(&cashier, true),
        Err(ApiError::PermissionDenied(_))
    ));
    assert!(be
        .login("ravi", "pass1")
        .unwrap()
        .permissions
        .iter()
        .all(|p| p != "location.manage"));
    assert!(be
        .login("asha", "secret1")
        .unwrap()
        .permissions
        .iter()
        .any(|p| p == "location.manage"));
    // The writes are in the audit log.
    let log = be.audit_log(&env.ctx, "location_unit", 50, 0).unwrap();
    assert!(
        log.iter().any(|e| e.action == "create")
            && log.iter().any(|e| e.action == "delete")
            && log.iter().any(|e| e.action == "reorder")
    );
}

#[test]
fn unmapped_list_filters_and_category_brand_delete() {
    let env = setup(BusinessProfile::General, false);
    let be = &env.be;
    let food = be
        .save_category(
            &env.ctx,
            Category {
                name: "Food".into(),
                ..Category::default()
            },
        )
        .unwrap();
    let spare = be
        .save_category(
            &env.ctx,
            Category {
                name: "Spare".into(),
                ..Category::default()
            },
        )
        .unwrap();
    let child = be
        .save_category(
            &env.ctx,
            Category {
                name: "Child".into(),
                parent_id: Some(spare.id.clone()),
                ..Category::default()
            },
        )
        .unwrap();
    let swad = be
        .save_brand(
            &env.ctx,
            Brand {
                name: "Swad".into(),
                ..Brand::default()
            },
        )
        .unwrap();
    let idle = be
        .save_brand(
            &env.ctx,
            Brand {
                name: "Idle".into(),
                ..Brand::default()
            },
        )
        .unwrap();
    let make = |name: &str,
                category: Option<&Category>,
                brand: Option<&Brand>,
                reorder: Milli,
                active: bool| {
        let p = Product {
            name: name.into(),
            sku: name.to_uppercase(),
            category_id: category.map(|c| c.id.clone()),
            brand_id: brand.map(|b| b.id.clone()),
            reorder_level: reorder,
            mrp: 10 * R,
            price: 10 * R,
            is_active: active,
            ..Product::default()
        };
        be.save_product(&env.ctx, p).unwrap()
    };
    let rice = make("Rice", Some(&food), None, 5_000, true);
    let chips = make("Chips", Some(&food), Some(&swad), 5_000, true);
    let soap = make("Soap", None, None, 0, true);
    let milk = make("Milk", Some(&food), None, 0, true);
    let curd = make("Curd", Some(&food), None, 0, true);
    make("Old item", None, None, 0, false);
    stock_in(&env, &rice, 3_000, ""); // low: 3 at or below the reorder level 5
    stock_in(&env, &chips, 9_000, ""); // in stock, not low
    stock_in(&env, &milk, 2_000, "2020-01-01"); // expired
    stock_in(&env, &curd, 2_000, &today_india()); // expires today: expiring

    let names = |filter: ProductFilter, query: &str| -> (Vec<String>, u32) {
        let (rows, total) = be
            .search_products_filtered(&env.ctx, query, &filter, 50, 0)
            .unwrap();
        (rows.into_iter().map(|p| p.name).collect(), total)
    };
    let with = |state: StockState| ProductFilter {
        stock_state: state,
        ..ProductFilter::default()
    };
    assert_eq!(
        names(ProductFilter::default(), ""),
        (
            vec![
                "Chips".into(),
                "Curd".into(),
                "Milk".into(),
                "Rice".into(),
                "Soap".into()
            ],
            5
        )
    );
    assert_eq!(
        names(
            ProductFilter {
                include_inactive: true,
                ..ProductFilter::default()
            },
            ""
        )
        .1,
        6
    );
    assert_eq!(
        names(
            ProductFilter {
                category_id: Some(food.id.clone()),
                ..ProductFilter::default()
            },
            ""
        )
        .1,
        4
    );
    assert_eq!(
        names(
            ProductFilter {
                brand_id: Some(swad.id.clone()),
                ..ProductFilter::default()
            },
            ""
        )
        .0,
        vec!["Chips"]
    );
    assert_eq!(
        names(with(StockState::InStock), "").0,
        vec!["Chips", "Curd", "Milk", "Rice"]
    );
    assert_eq!(names(with(StockState::Out), "").0, vec!["Soap"]);
    assert_eq!(names(with(StockState::Low), "").0, vec!["Rice"]);
    assert_eq!(names(with(StockState::Expired), "").0, vec!["Milk"]);
    assert_eq!(names(with(StockState::Expiring), "").0, vec!["Curd"]);
    // Text and filter together. The search matches the start of a word, the SKU, and the barcode.
    assert_eq!(names(with(StockState::InStock), "ri").0, vec!["Rice"]);
    assert_eq!(names(ProductFilter::default(), "CHIPS").0, vec!["Chips"]);
    assert_eq!(names(ProductFilter::default(), "zz"), (vec![], 0));
    // Paging keeps the total count.
    let (page, total) = be
        .search_products_filtered(&env.ctx, "", &ProductFilter::default(), 2, 2)
        .unwrap();
    assert_eq!(
        (
            page.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
            total
        ),
        (vec!["Milk", "Rice"], 5)
    );
    assert_eq!(page[1].stock, 3_000);

    // Unmapped products: active products without a bin in this store.
    let shelf = unit(&env, "Shelf 1", 1, 3);
    assert_eq!(be.unmapped_products(&env.ctx, "", 50, 0).unwrap().1, 5);
    be.assign_product_location(&env.ctx, &rice.id, &bin(&shelf, "A1").id, false)
        .unwrap();
    be.assign_product_location(&env.ctx, &soap.id, &bin(&shelf, "A2").id, false)
        .unwrap();
    let (rows, total) = be.unmapped_products(&env.ctx, "", 2, 0).unwrap();
    assert_eq!(
        (
            rows.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
            total
        ),
        (vec!["Chips", "Curd"], 3)
    );
    assert_eq!(
        be.unmapped_products(&env.ctx, "mil", 50, 0).unwrap().0[0].name,
        "Milk"
    );
    be.remove_product_location(&env.ctx, &soap.id, &bin(&shelf, "A2").id)
        .unwrap();
    assert_eq!(be.unmapped_products(&env.ctx, "", 50, 0).unwrap().1, 4);

    // Delete of a category or a brand is blocked while it is in use.
    assert!(matches!(
        be.delete_category(&env.ctx, &food.id),
        Err(ApiError::Conflict(_))
    ));
    assert!(matches!(
        be.delete_category(&env.ctx, &spare.id),
        Err(ApiError::Conflict(_))
    ));
    be.delete_category(&env.ctx, &child.id).unwrap();
    be.delete_category(&env.ctx, &spare.id).unwrap();
    assert!(matches!(
        be.delete_category(&env.ctx, &spare.id),
        Err(ApiError::NotFound(_))
    ));
    assert_eq!(be.categories().unwrap().len(), 1);
    assert!(matches!(
        be.delete_brand(&env.ctx, &swad.id),
        Err(ApiError::Conflict(_))
    ));
    be.delete_brand(&env.ctx, &idle.id).unwrap();
    assert_eq!(be.brands().unwrap().len(), 1);
}

/// Today in India time (UTC + 05:30). The settings of a new org use Asia/Kolkata.
fn today_india() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
        + 330 * 60;
    let days = secs.div_euclid(86_400) + 719_468;
    let (era, doe) = (days.div_euclid(146_097), days.rem_euclid(146_097));
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (
        doy - (153 * mp + 2) / 5 + 1,
        if mp < 10 { mp + 3 } else { mp - 9 },
    );
    format!("{:04}-{m:02}-{d:02}", yoe + era * 400 + i64::from(m <= 2))
}

#[test]
fn rack_text_dry_run_apply_scan_and_csv_import() {
    let env = setup(BusinessProfile::General, false);
    let be = &env.be;
    let p1 = product(&env, "Alpha", "ALPHA", "A1");
    let p3 = product(&env, "Beta", "BETA", "a-3");
    product(&env, "Gamma", "GAMMA", "Rack B 2");
    product(&env, "Delta", "DELTA", "D1 (locked)");
    product(&env, "Epsilon", "EPS", "Top shelf");
    product(&env, "Zeta", "ZETA", "");
    // Dry run: the full result, no write.
    let preview = be.create_units_from_rack_text(&env.ctx, true).unwrap();
    assert!(!preview.is_applied);
    assert_eq!((preview.assigned, preview.skipped), (4, 1));
    assert_eq!(
        preview.skipped_samples,
        vec![("Epsilon".to_string(), "Top shelf".to_string())]
    );
    let plan: Vec<(&str, &str, u32, bool, bool, u32)> = preview
        .units
        .iter()
        .map(|u| {
            (
                u.name.as_str(),
                u.short_code.as_str(),
                u.rows,
                u.is_locked,
                u.is_new,
                u.product_count,
            )
        })
        .collect();
    assert_eq!(
        plan,
        vec![
            ("Rack A", "A", 3, false, true, 2),
            ("Rack B", "B", 2, false, true, 1),
            ("Rack D", "D", 1, true, true, 1)
        ]
    );
    assert!(be.location_units(&env.ctx).unwrap().is_empty());
    assert_eq!(be.unmapped_products(&env.ctx, "", 50, 0).unwrap().1, 6);
    // Apply: the same result, now written.
    let applied = be.create_units_from_rack_text(&env.ctx, false).unwrap();
    assert!(applied.is_applied);
    assert_eq!(
        (applied.units.clone(), applied.assigned, applied.skipped),
        (preview.units, 4, 1)
    );
    let units = be.location_units(&env.ctx).unwrap();
    assert_eq!(
        units
            .iter()
            .map(|u| (u.short_code.as_str(), u.rows, u.columns, u.is_locked))
            .collect::<Vec<_>>(),
        vec![("A", 3, 1, false), ("B", 2, 1, false), ("D", 1, 1, true)]
    );
    assert_eq!(codes(&units[0]), "A1 A2 A3");
    assert_eq!(
        (
            bin(&units[0], "A1").product_count,
            bin(&units[0], "A2").product_count,
            bin(&units[0], "A3").product_count
        ),
        (1, 0, 1)
    );
    assert_eq!(
        places(&be.product_locations(&env.ctx, vec![p3.id.clone()]).unwrap()[0].1),
        vec!["A:A3*"]
    );
    assert_eq!(be.unmapped_products(&env.ctx, "", 50, 0).unwrap().1, 2);
    // A second run changes nothing.
    let again = be.create_units_from_rack_text(&env.ctx, false).unwrap();
    assert_eq!(
        (again.units.len(), again.assigned, again.skipped),
        (0, 0, 1)
    );
    // A new product with a higher slot uses the same unit, and the unit grows.
    let p5 = product(&env, "Eta", "ETA", "A5");
    let grown = be.create_units_from_rack_text(&env.ctx, false).unwrap();
    assert_eq!(
        (grown.units[0].is_new, grown.units[0].rows, grown.assigned),
        (false, 5, 1)
    );
    assert_eq!(
        codes(&be.location_units(&env.ctx).unwrap()[0]),
        "A1 A2 A3 A4 A5"
    );
    assert_eq!(
        places(&be.product_locations(&env.ctx, vec![p5.id]).unwrap()[0].1),
        vec!["A:A5*"]
    );

    // A product barcode cannot look like a bin label.
    let clash = Product {
        name: "Clash".into(),
        barcodes: vec!["loc:A:A1".into()],
        is_active: true,
        ..Product::default()
    };
    assert!(matches!(
        be.save_product(&env.ctx, clash),
        Err(ApiError::Validation(_))
    ));
    // Scan of a bin label.
    let found = be.find_bin_by_scan(&env.ctx, "LOC:A:A3").unwrap().unwrap();
    assert_eq!(
        (
            found.bin.code.as_str(),
            found.unit_name.as_str(),
            found.products[0].name.as_str()
        ),
        ("A3", "Rack A", "Beta")
    );
    assert!(
        be.find_bin_by_scan(&env.ctx, " loc:d:d1 ")
            .unwrap()
            .unwrap()
            .is_locked
    );
    assert!(be.find_bin_by_scan(&env.ctx, "LOC:Z:Z1").unwrap().is_none());
    assert!(be
        .find_bin_by_scan(&env.ctx, "8901000000035")
        .unwrap()
        .is_none());

    // CSV import with a dry run.
    let dir = std::env::temp_dir().join(format!("rasidu-s1-{}-loc-csv", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("locations.csv");
    std::fs::write(&path, "SKU,Unit,Bin,Primary\nALPHA,B,B1,yes\nzeta,Rack B,b2,\nNOPE,B,B1,\nBETA,Cab 9,A1,\nBETA,B,B9,\n\nALPHA,A,A1,\n").unwrap();
    let path = path.to_string_lossy().to_string();
    let dry = be.import_product_locations(&env.ctx, &path, true).unwrap();
    assert_eq!((dry.imported, dry.skipped), (2, 4));
    assert_eq!(
        dry.errors.iter().map(|e| e.0).collect::<Vec<_>>(),
        vec![4, 5, 6]
    );
    assert!(dry.errors[1].1.contains("Create unit 'Cab 9' first"));
    assert_eq!(
        places(&be.product_locations(&env.ctx, vec![p1.id.clone()]).unwrap()[0].1),
        vec!["A:A1*"]
    );
    let real = be.import_product_locations(&env.ctx, &path, false).unwrap();
    assert_eq!((real.imported, real.skipped, real.errors.len()), (2, 4, 3));
    assert_eq!(
        places(&be.product_locations(&env.ctx, vec![p1.id.clone()]).unwrap()[0].1),
        vec!["B:B1*", "A:A1"]
    );
    assert_eq!(be.unmapped_products(&env.ctx, "", 50, 0).unwrap().1, 1);
    assert!(matches!(
        be.import_product_locations(&env.ctx, "/no/such/file.csv", true),
        Err(ApiError::Validation(_))
    ));
    let bad = dir.join("bad.csv");
    std::fs::write(&bad, "name,shelf\nx,y\n").unwrap();
    assert!(matches!(
        be.import_product_locations(&env.ctx, &bad.to_string_lossy(), true),
        Err(ApiError::Validation(_))
    ));
}

#[test]
fn demo_data_has_locations_and_the_pick_route_follows_the_walk() {
    let env = setup(BusinessProfile::Pharmacy, true);
    let be = &env.be;
    // Demo catalog quality: HSN, MRP above the price, categories, brands.
    let all = be.search_products(&env.ctx, "", 100, 0).unwrap();
    assert_eq!(all.len(), 30);
    assert!(all
        .iter()
        .all(|p| p.hsn.len() == 4 && p.category_id.is_some() && p.brand_id.is_some()));
    assert!(all.iter().all(|p| p.mrp > p.price && p.mrp <= p.price * 2));
    assert!(be.categories().unwrap().len() >= 6);
    assert!(be.brands().unwrap().len() >= 5);
    // Demo units.
    let units = be.location_units(&env.ctx).unwrap();
    assert_eq!(
        units
            .iter()
            .map(|u| (
                u.name.as_str(),
                u.short_code.as_str(),
                u.rows,
                u.columns,
                u.is_locked
            ))
            .collect::<Vec<_>>(),
        vec![
            ("Cabinet 1", "Cab 1", 4, 5, false),
            ("Cabinet 2", "Cab 2", 4, 5, false),
            ("Fridge", "Fri", 2, 3, false)
        ]
    );
    // Most products have a bin. Some do not.
    let (unmapped, unmapped_total) = be.unmapped_products(&env.ctx, "", 50, 0).unwrap();
    assert!((3..=8).contains(&unmapped_total), "{unmapped_total}");
    let mapped: u32 = units
        .iter()
        .flat_map(|u| u.bins.iter())
        .map(|b| b.product_count)
        .sum();
    assert_eq!(mapped + unmapped_total, 30);
    let by_name = |name: &str| all.iter().find(|p| p.name == name).unwrap().clone();
    let insulin = by_name("Insulin Injection 10 ml");
    assert_eq!(
        places(
            &be.product_locations(&env.ctx, vec![insulin.id.clone()])
                .unwrap()[0]
                .1
        ),
        vec!["Fri:A1*"]
    );

    // A cart in a mixed order: fridge item, unmapped item, and items of the two cabinets.
    let located: Vec<&Product> = all
        .iter()
        .filter(|p| !unmapped.iter().any(|u| u.id == p.id) && p.id != insulin.id)
        .collect();
    let picks = [
        &insulin,
        &unmapped[0],
        located[located.len() - 1],
        located[0],
        located[located.len() / 2],
        located[1],
    ];
    let lines: Vec<CartLineInput> = picks
        .iter()
        .enumerate()
        .map(|(i, p)| CartLineInput {
            key: format!("k{i}"),
            product_id: p.id.clone(),
            qty: 2_000,
            ..CartLineInput::default()
        })
        .collect();
    let route = be
        .pick_route(
            &env.ctx,
            &CartInput {
                lines,
                ..CartInput::default()
            },
        )
        .unwrap();
    // Each line is in one stop. Stop numbers are 1..n.
    let mut keys: Vec<&str> = route
        .stops
        .iter()
        .flat_map(|s| s.lines.iter().map(|l| l.key.as_str()))
        .collect();
    keys.sort_unstable();
    assert_eq!(keys, vec!["k0", "k1", "k2", "k3", "k4", "k5"]);
    assert!(route
        .stops
        .iter()
        .enumerate()
        .all(|(i, s)| s.stop_number as usize == i + 1));
    // The last stop has no location and holds the unmapped product.
    let last = route.stops.last().unwrap();
    assert!(last.location.is_none());
    assert_eq!(
        last.lines
            .iter()
            .map(|l| l.product_id.as_str())
            .collect::<Vec<_>>(),
        vec![unmapped[0].id.as_str()]
    );
    assert!(route
        .stops
        .iter()
        .rev()
        .skip(1)
        .all(|s| s.location.is_some()));
    // The stops follow the walking order of the units, then the pick pattern in the unit.
    let position = |stop: &PickStop| -> (u32, i64) {
        let place = stop.location.as_ref().unwrap();
        let unit = units.iter().find(|u| u.id == place.unit_id).unwrap();
        let b = unit.bins.iter().find(|b| b.id == place.bin_id).unwrap();
        (
            unit.walk_order,
            rasidu_core::locations::cell_index(
                rasidu_core::locations::PickPattern::parse(&unit.pick_pattern).unwrap(),
                unit.rows,
                unit.columns,
                b.row,
                b.col,
            ),
        )
    };
    let walk: Vec<(u32, i64)> = route
        .stops
        .iter()
        .filter(|s| s.location.is_some())
        .map(position)
        .collect();
    assert!(walk.windows(2).all(|w| w[0] < w[1]), "{walk:?}");
    // The fridge is the last unit, so the insulin is the last stop with a location.
    let fridge_stop = &route.stops[route.stops.len() - 2];
    assert_eq!(
        (
            fridge_stop.location.as_ref().unwrap().unit_name.as_str(),
            fridge_stop.lines[0].product_name.as_str(),
            fridge_stop.lines[0].qty
        ),
        ("Fridge", "Insulin Injection 10 ml", 2_000)
    );
    assert_eq!(fridge_stop.lines[0].unit, "pcs");
    // The route lists only the units with a stop, in walking order, with their bins.
    assert!(route
        .units
        .windows(2)
        .all(|w| w[0].walk_order < w[1].walk_order));
    assert!(route.units.iter().all(|u| !u.bins.is_empty()
        && route
            .stops
            .iter()
            .any(|s| s.location.as_ref().is_some_and(|l| l.unit_id == u.id))));

    // A new walking order changes the route: the fridge first.
    let fridge = units.iter().find(|u| u.name == "Fridge").unwrap();
    let mut order: Vec<Id> = vec![fridge.id.clone()];
    order.extend(
        units
            .iter()
            .filter(|u| u.id != fridge.id)
            .map(|u| u.id.clone()),
    );
    be.reorder_location_units(&env.ctx, order).unwrap();
    let two = vec![
        CartLineInput {
            key: "a".into(),
            product_id: located[0].id.clone(),
            qty: 1_000,
            ..CartLineInput::default()
        },
        CartLineInput {
            key: "b".into(),
            product_id: insulin.id.clone(),
            qty: 1_000,
            ..CartLineInput::default()
        },
    ];
    let route = be
        .pick_route(
            &env.ctx,
            &CartInput {
                lines: two,
                ..CartInput::default()
            },
        )
        .unwrap();
    assert_eq!(route.stops[0].lines[0].key, "b");
    // Two products in one bin make one stop. The overflow bin is a hint.
    let shared = route.stops[1].location.clone().unwrap();
    be.assign_product_location(&env.ctx, &insulin.id, &shared.bin_id, true)
        .unwrap();
    let two = vec![
        CartLineInput {
            key: "a".into(),
            product_id: located[0].id.clone(),
            qty: 1_000,
            ..CartLineInput::default()
        },
        CartLineInput {
            key: "b".into(),
            product_id: insulin.id.clone(),
            qty: 1_000,
            ..CartLineInput::default()
        },
    ];
    let route = be
        .pick_route(
            &env.ctx,
            &CartInput {
                lines: two,
                ..CartInput::default()
            },
        )
        .unwrap();
    assert_eq!((route.stops.len(), route.stops[0].lines.len()), (1, 2));
    let insulin_line = route.stops[0].lines.iter().find(|l| l.key == "b").unwrap();
    assert_eq!(places(&insulin_line.overflow), vec!["Fri:A1"]);
    // An empty cart gives an empty route. An unknown product gives an error.
    assert_eq!(
        be.pick_route(&env.ctx, &CartInput::default()).unwrap(),
        PickRoute::default()
    );
    let ghost = vec![CartLineInput {
        key: "x".into(),
        product_id: "missing".into(),
        qty: 1_000,
        ..CartLineInput::default()
    }];
    assert!(matches!(
        be.pick_route(
            &env.ctx,
            &CartInput {
                lines: ghost,
                ..CartInput::default()
            }
        ),
        Err(ApiError::NotFound(_))
    ));
    assert!(be.integrity_check().unwrap().is_empty());
}

#[test]
fn grocery_and_general_demo_units_and_rack_fallback() {
    for (profile, names) in [
        (
            BusinessProfile::Grocery,
            vec!["Shelf 1", "Shelf 2", "Fridge"],
        ),
        (BusinessProfile::General, vec!["Shelf 1", "Counter"]),
    ] {
        let env = setup(profile, true);
        let units = env.be.location_units(&env.ctx).unwrap();
        assert_eq!(
            units.iter().map(|u| u.name.as_str()).collect::<Vec<_>>(),
            names
        );
        let (_, unmapped) = env.be.unmapped_products(&env.ctx, "", 1, 0).unwrap();
        assert!(unmapped >= 2, "{profile:?} {unmapped}");
        let all = env.be.search_products(&env.ctx, "", 100, 0).unwrap();
        assert!(all
            .iter()
            .all(|p| !p.hsn.is_empty() && p.category_id.is_some()));
        // Loose weighed goods have no separate MRP. Packed goods have an MRP above the price.
        assert!(all.iter().all(|p| if p.is_weighed {
            p.mrp == p.price
        } else {
            p.mrp > p.price
        }));
    }
    // A product without a bin keeps its old rack text in the route.
    let env = setup(BusinessProfile::General, false);
    let pen = product(&env, "Pen", "PEN", "Top shelf");
    let lines = vec![CartLineInput {
        key: "a".into(),
        product_id: pen.id,
        qty: 1_000,
        ..CartLineInput::default()
    }];
    let route = env
        .be
        .pick_route(
            &env.ctx,
            &CartInput {
                lines,
                ..CartInput::default()
            },
        )
        .unwrap();
    assert_eq!(
        (
            route.stops.len(),
            route.stops[0].location.clone(),
            route.stops[0].lines[0].fallback_text.as_str()
        ),
        (1, None, "Top shelf")
    );
    assert!(route.units.is_empty());
}
