//! S3 integration tests: custom fields on products, the bulk edit grid, the bulk edit history and revert,
//! and the product CSV import and export with custom fields.
//! The fixture onboards a file database, so the tests can also read and write rows with SQL.
use rasidu_api::*;
use rasidu_store::SqliteBackend;
use rusqlite::{params, Connection};
use std::time::Instant;

const R: i64 = MICROS_PER_RUPEE;
const T: &str = "2026-01-01T00:00:00.000Z";

struct Fx {
    be: SqliteBackend,
    conn: Connection,
    ctx: Ctx,
    dir: std::path::PathBuf,
}

fn fx(name: &str) -> Fx {
    let dir = std::env::temp_dir().join(format!("rasidu_s3_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("db.sqlite");
    let be = SqliteBackend::open(&path).unwrap();
    let session = be
        .onboard(OnboardingInput {
            org_name: "Sri Stores".into(),
            profile: BusinessProfile::General,
            store: Store {
                name: "Main".into(),
                state_code: "36".into(),
                bill_prefix: "M".into(),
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
    let conn = Connection::open(&path).unwrap();
    conn.busy_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    Fx {
        be,
        conn,
        ctx: Ctx {
            user_id: session.user.id,
            store_id: store.id,
            register_id: None,
        },
        dir,
    }
}

impl Fx {
    fn product(&self, name: &str, sku: &str, mrp: i64, price: i64) -> Product {
        self.be
            .save_product(
                &self.ctx,
                Product {
                    name: name.into(),
                    sku: sku.into(),
                    base_unit: "pcs".into(),
                    mrp,
                    price,
                    is_active: true,
                    ..Product::default()
                },
            )
            .unwrap()
    }

    fn field(
        &self,
        label: &str,
        t: CustomFieldType,
        searchable: bool,
        pick: bool,
    ) -> CustomFieldDef {
        self.be
            .create_custom_field(
                &self.ctx,
                CustomFieldDef {
                    label: label.into(),
                    field_type: t,
                    searchable,
                    show_in_pick: pick,
                    ..CustomFieldDef::default()
                },
            )
            .unwrap()
    }

    fn set(&self, pid: &str, field: &CustomFieldDef, value: &str) -> ApiResult<Vec<CustomValue>> {
        self.be.set_product_custom_values(
            &self.ctx,
            &pid.to_string(),
            vec![CustomValueInput {
                field_id: field.id.clone(),
                value: value.into(),
            }],
        )
    }

    fn value(&self, pid: &str, field: &CustomFieldDef) -> String {
        let v: Option<String> = self
            .conn
            .query_row(
                "SELECT value FROM product_custom_value WHERE product_id=?1 AND field_id=?2",
                params![pid, field.id],
                |r| r.get(0),
            )
            .ok();
        v.unwrap_or_default()
    }

    /// A lot with stock and its OPENING movement, so lot.qty equals the sum of the movements.
    fn lot(&self, id: &str, store: &str, pid: &str, qty: Milli, expiry: &str, created: &str) {
        self.conn
            .execute(
                "INSERT INTO lot(id,store_id,product_id,batch_no,expiry,cost,mrp,price,qty,created_at,updated_at)
                 VALUES(?1,?2,?3,?1,?4,0,0,0,?5,?6,?6)",
                params![id, store, pid, expiry, qty, created],
            )
            .unwrap();
        self.conn
            .execute(
                "INSERT INTO stock_movement(id,at,store_id,lot_id,product_id,reason,qty_delta,created_at,updated_at)
                 VALUES(?1,?2,?3,?4,?5,'OPENING',?6,?2,?2)",
                params![format!("m-{id}"), created, store, id, pid, qty],
            )
            .unwrap();
    }

    fn count(&self, sql: &str) -> i64 {
        self.conn.query_row(sql, [], |r| r.get(0)).unwrap()
    }

    fn lot_qty(&self, id: &str) -> i64 {
        self.conn
            .query_row("SELECT qty FROM lot WHERE id=?1", [id], |r| r.get(0))
            .unwrap()
    }

    fn user(&self, name: &str, role: RoleKind, stores: Vec<Id>) -> Ctx {
        let u = self
            .be
            .save_user(
                &self.ctx,
                UserInput {
                    name: name.into(),
                    username: name.to_lowercase(),
                    role,
                    store_ids: stores,
                    password: Some("secret1".into()),
                    pin: None,
                    is_active: true,
                    ..UserInput::default()
                },
            )
            .unwrap();
        Ctx {
            user_id: u.id,
            ..self.ctx.clone()
        }
    }

    fn csv(&self, name: &str, text: &str) -> String {
        let p = self.dir.join(name);
        std::fs::write(&p, text).unwrap();
        p.to_string_lossy().to_string()
    }

    fn names(&self, q: &str) -> Vec<String> {
        self.be
            .search_products(&self.ctx, q, 20, 0)
            .unwrap()
            .into_iter()
            .map(|p| p.name)
            .collect()
    }

    fn p(&self, id: &str) -> Product {
        self.be.product(&self.ctx, &id.to_string()).unwrap()
    }
}

fn change(pid: &str, col: BulkEditColumn, old: &str, new: &str) -> BulkCellChange {
    BulkCellChange {
        product_id: pid.into(),
        column: col,
        old_value: old.into(),
        new_value: new.into(),
    }
}

fn request(changes: Vec<BulkCellChange>) -> BulkEditRequest {
    BulkEditRequest {
        changes,
        ..BulkEditRequest::default()
    }
}

fn custom(f: &CustomFieldDef) -> BulkEditColumn {
    BulkEditColumn::Custom(f.key.clone())
}

// ---------- Custom fields ----------

#[test]
fn custom_field_rules_and_typed_values() {
    let f = fx("rules");
    let p = f.product("Hair Dryer", "HD-1", 0, 0);
    // The key comes from the label. Searchable is only for text and number.
    let launch = f.field("Launch Date", CustomFieldType::Date, false, false);
    assert_eq!(launch.key, "custom.launch_date");
    for t in [CustomFieldType::Date, CustomFieldType::YesNo] {
        let bad = f.be.create_custom_field(
            &f.ctx,
            CustomFieldDef {
                label: "Bad".into(),
                field_type: t,
                searchable: true,
                ..CustomFieldDef::default()
            },
        );
        assert!(matches!(bad, Err(ApiError::Validation(_))));
    }
    assert!(f
        .be
        .create_custom_field(
            &f.ctx,
            CustomFieldDef {
                label: "LAUNCH DATE".into(),
                ..CustomFieldDef::default()
            }
        )
        .is_err());
    let warranty =
        f.be.create_custom_field(
            &f.ctx,
            CustomFieldDef {
                label: "Warranty".into(),
                field_type: CustomFieldType::Number,
                unit: "months".into(),
                searchable: true,
                ..CustomFieldDef::default()
            },
        )
        .unwrap();
    let imported = f.field("Imported", CustomFieldType::YesNo, false, false);
    let note = f.field("Note", CustomFieldType::Text, false, false);
    // Typed values: each type has its check and its canonical form.
    assert_eq!(
        f.set(&p.id, &warranty, "12.5"),
        Err(ApiError::Validation(
            "Warranty: Must be a whole number.".into()
        ))
    );
    let values = f.set(&p.id, &warranty, "24").unwrap();
    assert_eq!(values[0].display, "24 months");
    assert_eq!(
        f.set(&p.id, &launch, "12/03/2026").unwrap()[0].value,
        "2026-03-12"
    );
    assert!(f.set(&p.id, &launch, "31/02/2026").is_err());
    let v = f.set(&p.id, &imported, "Y").unwrap();
    let yes = v.iter().find(|v| v.field_id == imported.id).unwrap();
    assert_eq!((yes.value.as_str(), yes.display.as_str()), ("1", "Yes"));
    assert!(f.set(&p.id, &note, &"x".repeat(201)).is_err());
    f.set(&p.id, &note, "  Gift box  ").unwrap();
    assert_eq!(f.value(&p.id, &note), "Gift box");
    // Empty text removes the row.
    f.set(&p.id, &note, "").unwrap();
    assert_eq!(
        f.count("SELECT COUNT(*) FROM product_custom_value WHERE value=''"),
        0
    );
    assert_eq!(f.value(&p.id, &note), "");
    // The type locks after a value. The label can change. The key never changes.
    let mut w =
        f.be.custom_fields(false)
            .unwrap()
            .into_iter()
            .find(|d| d.id == warranty.id)
            .unwrap();
    assert_eq!(w.used_by, 1);
    w.field_type = CustomFieldType::Text;
    assert!(matches!(
        f.be.update_custom_field(&f.ctx, w.clone()),
        Err(ApiError::Validation(_))
    ));
    w.field_type = CustomFieldType::Number;
    w.label = "Warranty period".into();
    w.key = "custom.changed".into();
    let w = f.be.update_custom_field(&f.ctx, w).unwrap();
    assert_eq!(w.key, "custom.warranty");
    // A field with no values can change its type.
    let mut n = note.clone();
    n.field_type = CustomFieldType::Number;
    assert_eq!(
        f.be.update_custom_field(&f.ctx, n).unwrap().field_type,
        CustomFieldType::Number
    );
    // An inactive field hides, keeps its values, and refuses new values.
    f.be.set_custom_field_active(&f.ctx, &imported.id, false)
        .unwrap();
    assert!(f
        .be
        .product_custom_values(&p.id)
        .unwrap()
        .iter()
        .all(|v| v.field_id != imported.id));
    assert_eq!(f.value(&p.id, &imported), "1");
    assert!(f.set(&p.id, &imported, "no").is_err());
    // A cashier cannot change fields or values.
    let cashier = f.user("Ravi", RoleKind::Cashier, vec![f.ctx.store_id.clone()]);
    assert!(matches!(
        f.be.set_product_custom_values(
            &cashier,
            &p.id,
            vec![CustomValueInput {
                field_id: launch.id.clone(),
                value: "".into()
            }]
        ),
        Err(ApiError::PermissionDenied(_))
    ));
    // Definitions and values go to the change_log for sync.
    assert!(f.count("SELECT COUNT(*) FROM change_log WHERE entity='custom_field_def'") >= 5);
    assert!(
        f.count(
            "SELECT COUNT(*) FROM change_log WHERE entity='product_custom_value' AND op='delete'"
        ) >= 1
    );
}

#[test]
fn search_ranking_pick_chips_and_products_list() {
    let f = fx("search");
    let oil = f.product("Ruby Hair Oil", "RHO", 100 * R, 90 * R);
    let lip = f.product("Lipstick Matte", "LIP-1", 300 * R, 250 * R);
    let gloss = f.product("Lip Gloss", "LIP-2", 200 * R, 200 * R);
    let colour = f.field("Colour", CustomFieldType::Text, true, false);
    let finish = f.field("Finish", CustomFieldType::Text, false, true);
    let warranty = f.field("Warranty", CustomFieldType::Number, true, false);
    let vegan = f.field("Vegan", CustomFieldType::YesNo, false, false);
    f.set(&lip.id, &colour, "Ruby Red").unwrap();
    f.set(&lip.id, &finish, "Matte").unwrap();
    f.set(&lip.id, &vegan, "yes").unwrap();
    f.set(&gloss.id, &finish, "Shiny").unwrap();
    f.set(&oil.id, &warranty, "36").unwrap();
    // A name match ranks before a custom match. Numbers are searchable as text.
    assert_eq!(f.names("ruby"), vec!["Ruby Hair Oil", "Lipstick Matte"]);
    assert_eq!(f.names("36"), vec!["Ruby Hair Oil"]);
    assert_eq!(f.names("lip ruby"), vec!["Lipstick Matte"]);
    // A value of a field that is not searchable is not in the index.
    assert!(f.names("shiny").is_empty());
    // Pick chips: the matched custom value first, then the show_in_pick fields.
    let chips =
        f.be.product_pick_chips(
            &f.ctx,
            "ruby",
            vec![oil.id.clone(), lip.id.clone(), gloss.id.clone()],
        )
        .unwrap();
    assert_eq!(chips.len(), 3);
    assert!(chips[0].chips.is_empty(), "the name explains the oil");
    assert_eq!(
        chips[1].chips,
        vec![
            PickChip {
                field_id: colour.id.clone(),
                label: "Colour".into(),
                value: "Ruby Red".into(),
                is_match: true
            },
            PickChip {
                field_id: finish.id.clone(),
                label: "Finish".into(),
                value: "Matte".into(),
                is_match: false
            },
        ]
    );
    assert_eq!(chips[2].chips[0].value, "Shiny");
    let chips =
        f.be.product_pick_chips(&f.ctx, "36", vec![oil.id.clone()])
            .unwrap();
    assert!(chips[0].chips[0].is_match);
    assert_eq!(chips[0].chips[0].label, "Warranty");
    // The index follows the searchable and active flags. A label change needs no index work.
    let mut c = colour.clone();
    c.searchable = false;
    f.be.update_custom_field(&f.ctx, c.clone()).unwrap();
    assert_eq!(f.names("ruby"), vec!["Ruby Hair Oil"]);
    c.searchable = true;
    c.label = "Shade".into();
    f.be.update_custom_field(&f.ctx, c).unwrap();
    assert_eq!(f.names("ruby"), vec!["Ruby Hair Oil", "Lipstick Matte"]);
    f.be.set_custom_field_active(&f.ctx, &colour.id, false)
        .unwrap();
    assert_eq!(f.names("ruby"), vec!["Ruby Hair Oil"]);
    f.be.set_custom_field_active(&f.ctx, &colour.id, true)
        .unwrap();
    // A product rename keeps the custom part of the index.
    let mut renamed = f.p(&lip.id);
    renamed.name = "Velvet Stick".into();
    f.be.save_product(&f.ctx, renamed).unwrap();
    assert_eq!(f.names("ruby"), vec!["Ruby Hair Oil", "Velvet Stick"]);
    assert_eq!(f.names("velvet"), vec!["Velvet Stick"]);
    // Products list: the search box matches searchable custom values, and the custom filter works.
    let list = |q: &str, custom: Option<CustomFieldFilter>| -> Vec<String> {
        f.be.search_products_filtered(
            &f.ctx,
            q,
            &ProductFilter {
                custom,
                ..ProductFilter::default()
            },
            50,
            0,
        )
        .unwrap()
        .0
        .into_iter()
        .map(|p| p.name)
        .collect()
    };
    assert_eq!(list("ruby", None), vec!["Ruby Hair Oil", "Velvet Stick"]);
    let filter = |field: &CustomFieldDef, op| {
        Some(CustomFieldFilter {
            field_id: field.id.clone(),
            op,
        })
    };
    assert_eq!(
        list("", filter(&finish, CustomFilterOp::Contains("shi".into()))),
        vec!["Lip Gloss"]
    );
    assert_eq!(
        list("", filter(&vegan, CustomFilterOp::IsYes)),
        vec!["Velvet Stick"]
    );
    assert_eq!(
        list("", filter(&vegan, CustomFilterOp::IsNo)),
        vec!["Lip Gloss", "Ruby Hair Oil"]
    );
    // Products list columns: values for many products in one call.
    let cols =
        f.be.custom_values_for_products(
            vec![gloss.id.clone(), lip.id.clone()],
            vec![finish.id.clone()],
        )
        .unwrap();
    assert_eq!(cols[0].1[0].display, "Shiny");
    assert_eq!(cols[1].1[0].display, "Matte");
}

// ---------- Bulk edit ----------

#[test]
fn select_all_matching_and_grid_rows() {
    let f = fx("rows");
    let cat =
        f.be.save_category(
            &f.ctx,
            Category {
                name: "Snacks".into(),
                ..Category::default()
            },
        )
        .unwrap();
    let colour = f.field("Colour", CustomFieldType::Text, true, false);
    let mut ids = Vec::new();
    for i in 0..5 {
        let mut p = f.product(&format!("Chips {i}"), &format!("CH-{i}"), 20 * R, 20 * R);
        if i < 3 {
            p.category_id = Some(cat.id.clone());
            p = f.be.save_product(&f.ctx, p).unwrap();
        }
        ids.push(p.id);
    }
    f.product("Soap", "SO-1", 30 * R, 30 * R);
    f.set(&ids[0], &colour, "Red").unwrap();
    f.lot("L1", &f.ctx.store_id, &ids[0], 7000, "", T);
    let (found, total) =
        f.be.product_ids_matching(&f.ctx, "chips", &ProductFilter::default(), 0)
            .unwrap();
    assert_eq!((found.len(), total), (5, 5));
    let by_cat = ProductFilter {
        category_id: Some(cat.id.clone()),
        ..ProductFilter::default()
    };
    let (found, total) = f.be.product_ids_matching(&f.ctx, "", &by_cat, 2).unwrap();
    assert_eq!((found.len(), total), (2, 3));
    assert_eq!(found, vec![ids[0].clone(), ids[1].clone()]);
    // A custom value matches in "Select all N matching" too.
    let (found, _) =
        f.be.product_ids_matching(&f.ctx, "red", &ProductFilter::default(), 0)
            .unwrap();
    assert_eq!(found, vec![ids[0].clone()]);
    // Grid rows in the given order, one value for each column.
    let cols = vec![
        BulkEditColumn::Sku,
        BulkEditColumn::Category,
        BulkEditColumn::Mrp,
        BulkEditColumn::Weighed,
        BulkEditColumn::OnHand,
        custom(&colour),
    ];
    let rows =
        f.be.bulk_edit_rows(
            &f.ctx,
            vec![ids[1].clone(), ids[0].clone()],
            cols.clone(),
            &String::new(),
        )
        .unwrap();
    assert_eq!(rows[0].name, "Chips 1");
    assert_eq!(
        rows[1].values,
        vec!["CH-0", cat.id.as_str(), "20000000", "0", "7000", "Red"]
    );
    assert_eq!(rows[0].values[5], "");
    // Limits and permissions.
    let many: Vec<Id> = (0..=BULK_EDIT_MAX_PRODUCTS)
        .map(|i| format!("x{i}"))
        .collect();
    assert!(matches!(
        f.be.bulk_edit_rows(&f.ctx, many, vec![BulkEditColumn::Sku], &String::new()),
        Err(ApiError::Validation(_))
    ));
    assert!(matches!(
        f.be.bulk_edit_rows(
            &f.ctx,
            ids.clone(),
            vec![BulkEditColumn::Created],
            &String::new()
        ),
        Err(ApiError::Validation(_))
    ));
    let cashier = f.user("Ravi", RoleKind::Cashier, vec![f.ctx.store_id.clone()]);
    assert!(matches!(
        f.be.bulk_edit_rows(
            &cashier,
            ids.clone(),
            vec![BulkEditColumn::Sku],
            &String::new()
        ),
        Err(ApiError::PermissionDenied(_))
    ));
    assert!(matches!(
        f.be.product_ids_matching(&cashier, "", &ProductFilter::default(), 0),
        Err(ApiError::PermissionDenied(_))
    ));
    // A manager sees On hand only for the stores of the manager.
    let other =
        f.be.save_store(
            &f.ctx,
            Store {
                name: "Branch".into(),
                state_code: "36".into(),
                bill_prefix: "B".into(),
                is_active: true,
                ..Store::default()
            },
        )
        .unwrap();
    f.lot("L2", &other.id, &ids[0], 2000, "", T);
    let manager = f.user("Mona", RoleKind::Manager, vec![f.ctx.store_id.clone()]);
    assert!(matches!(
        f.be.bulk_edit_rows(
            &manager,
            ids.clone(),
            vec![BulkEditColumn::OnHand],
            &other.id
        ),
        Err(ApiError::PermissionDenied(_))
    ));
    let rows =
        f.be.bulk_edit_rows(
            &f.ctx,
            vec![ids[0].clone()],
            vec![BulkEditColumn::OnHand],
            &other.id,
        )
        .unwrap();
    assert_eq!(rows[0].values, vec!["2000"]);
}

#[test]
fn validation_rules() {
    let f = fx("validate");
    let a = f.product("Apple Juice", "AJ-1", 100 * R, 90 * R);
    let b = f.product("Banana Chips", "BC-1", 50 * R, 50 * R);
    let c = f.product("Cashew", "CA-1", 0, 400 * R);
    let warranty = f.field("Warranty", CustomFieldType::Number, false, false);
    let old = f.field("Old", CustomFieldType::Text, false, false);
    f.be.set_custom_field_active(&f.ctx, &old.id, false)
        .unwrap();
    let check = |changes: Vec<BulkCellChange>| -> Vec<(String, BulkEditColumn, String)> {
        f.be.validate_bulk_changes(&f.ctx, &request(changes))
            .unwrap()
            .into_iter()
            .map(|e| (e.product_id, e.column, e.message))
            .collect()
    };
    let msg = |changes: Vec<BulkCellChange>| -> Vec<String> {
        check(changes).into_iter().map(|e| e.2).collect()
    };
    use BulkEditColumn as C;
    // Money: an integer of micros, not negative, at most 2 decimals.
    assert_eq!(
        msg(vec![change(&a.id, C::Price, "", "-1000000")]),
        vec!["The amount cannot be negative."]
    );
    assert_eq!(
        msg(vec![change(&a.id, C::Price, "", "1234567")]),
        vec!["Use 2 decimal places or fewer."]
    );
    assert_eq!(
        msg(vec![change(&a.id, C::Mrp, "", "abc")]),
        vec!["Must be an amount."]
    );
    // Price <= MRP with the new or the stored values. MRP 0 has no limit.
    assert_eq!(
        check(vec![change(&a.id, C::Price, "", "110000000")]),
        vec![(
            a.id.clone(),
            C::Price,
            "The price cannot be above the MRP.".into()
        )]
    );
    assert_eq!(
        check(vec![change(&a.id, C::Mrp, "", "80000000")]),
        vec![(
            a.id.clone(),
            C::Mrp,
            "The MRP cannot be below the price.".into()
        )]
    );
    assert!(check(vec![
        change(&a.id, C::Mrp, "", "120000000"),
        change(&a.id, C::Price, "", "110000000")
    ])
    .is_empty());
    assert!(check(vec![change(&c.id, C::Price, "", "999000000")]).is_empty());
    // SKU unique: in the database and in the changes. A swap is allowed.
    assert_eq!(
        msg(vec![change(&a.id, C::Sku, "", "bc-1")]),
        vec!["The SKU bc-1 is in use on Banana Chips."]
    );
    assert_eq!(
        check(vec![
            change(&a.id, C::Sku, "", "NEW"),
            change(&c.id, C::Sku, "", "new")
        ])
        .len(),
        2
    );
    assert!(check(vec![
        change(&a.id, C::Sku, "", "BC-1"),
        change(&b.id, C::Sku, "", "AJ-1")
    ])
    .is_empty());
    // HSN format, unit, flags, references, read-only columns.
    assert_eq!(
        msg(vec![change(&a.id, C::Hsn, "", "34A1")]),
        vec!["HSN must be 4, 6, or 8 digits."]
    );
    assert!(check(vec![change(&a.id, C::Hsn, "", "340111")]).is_empty());
    assert_eq!(
        msg(vec![change(&a.id, C::Unit, "", " ")]),
        vec!["Enter the unit."]
    );
    assert_eq!(
        msg(vec![change(&a.id, C::Active, "", "maybe")]),
        vec!["Must be yes or no."]
    );
    assert_eq!(
        msg(vec![change(&a.id, C::Category, "", "nope")]),
        vec!["The category is not found."]
    );
    assert_eq!(
        msg(vec![change(&a.id, C::Created, "", "1")]),
        vec!["This column cannot change."]
    );
    assert_eq!(
        msg(vec![change("missing", C::Sku, "", "X")]),
        vec!["The product is not found."]
    );
    // On hand: whole units, or 3 decimals for weighed products (also when the same save makes it weighed).
    assert_eq!(
        msg(vec![change(&a.id, C::OnHand, "0", "1500")]),
        vec!["Must be a whole number."]
    );
    assert_eq!(
        msg(vec![change(&a.id, C::OnHand, "0", "-1000")]),
        vec!["The quantity cannot be negative."]
    );
    assert!(check(vec![
        change(&a.id, C::Weighed, "0", "1"),
        change(&a.id, C::OnHand, "0", "1500")
    ])
    .is_empty());
    assert!(check(vec![change(&a.id, C::ReorderLevel, "0", "2500")]).is_empty());
    // Custom values match their type. An inactive or unknown field is an error.
    assert_eq!(
        msg(vec![change(&a.id, custom(&warranty), "", "abc")]),
        vec!["Must be a number."]
    );
    assert!(check(vec![change(&a.id, custom(&warranty), "", "24")]).is_empty());
    assert_eq!(
        msg(vec![change(&a.id, custom(&old), "", "x")]),
        vec!["The field is not active."]
    );
    assert_eq!(
        msg(vec![change(
            &a.id,
            C::Custom("custom.none".into()),
            "",
            "x"
        )]),
        vec!["The field is not found."]
    );
    // A save with an error writes nothing.
    let before = f.count("SELECT COUNT(*) FROM change_log");
    let err =
        f.be.save_bulk_changes(
            &f.ctx,
            request(vec![
                change(&b.id, C::Rack, "", "A1"),
                change(&a.id, C::Hsn, "", "12"),
            ]),
        )
        .unwrap_err();
    assert_eq!(
        err,
        ApiError::Validation(
            "1 cell has errors. Apple Juice, HSN: HSN must be 4, 6, or 8 digits.".into()
        )
    );
    assert_eq!(f.count("SELECT COUNT(*) FROM change_log"), before);
    assert_eq!(f.p(&b.id).rack, "");
    // Permissions: a cashier cannot validate or save. Above 1,000 products is refused.
    let cashier = f.user("Ravi", RoleKind::Cashier, vec![f.ctx.store_id.clone()]);
    assert!(matches!(
        f.be.validate_bulk_changes(&cashier, &request(vec![change(&a.id, C::Rack, "", "A1")])),
        Err(ApiError::PermissionDenied(_))
    ));
    let many = (0..=BULK_EDIT_MAX_PRODUCTS)
        .map(|i| change(&format!("x{i}"), C::Rack, "", "A"))
        .collect();
    assert!(matches!(
        f.be.save_bulk_changes(&f.ctx, request(many)),
        Err(ApiError::Validation(_))
    ));
}

#[test]
fn save_is_one_transaction_with_stock_audit_and_change_log() {
    let f = fx("save");
    let s = f.ctx.store_id.clone();
    let a = f.product("Atta 5kg", "AT-5", 300 * R, 280 * R);
    let b = f.product("Besan", "BE-1", 90 * R, 90 * R);
    let mut c = f.product("Loose Sugar", "SU-1", 50 * R, 48 * R);
    c.is_weighed = true;
    let c = f.be.save_product(&f.ctx, c).unwrap();
    let colour = f.field("Colour", CustomFieldType::Text, true, false);
    // Atta: two lots. FEFO takes the lot with the first expiry first.
    f.lot(
        "LA1",
        &s,
        &a.id,
        5000,
        "2027-06-01",
        "2026-01-01T00:00:00.000Z",
    );
    f.lot(
        "LA2",
        &s,
        &a.id,
        5000,
        "2027-01-01",
        "2026-02-01T00:00:00.000Z",
    );
    f.lot("LC1", &s, &c.id, 1000, "", T);
    use BulkEditColumn as C;
    let changes = vec![
        change(&a.id, C::Price, "280000000", "275000000"),
        change(&a.id, C::Sku, "AT-5", "ATTA-5"),
        change(&a.id, C::OnHand, "10000", "4000"),
        change(&b.id, C::OnHand, "0", "3000"),
        change(&b.id, custom(&colour), "", "Golden"),
        change(&c.id, C::OnHand, "1000", "1250"),
        // A cell with the stored value is not saved.
        change(&b.id, C::Rack, "", ""),
    ];
    let audits = f.count("SELECT COUNT(*) FROM audit_log WHERE action='bulk_edit'");
    // The number of the last row before the save. A time is not safe here: the save can cross a second.
    let seq = f.count("SELECT COALESCE(MAX(seq), 0) FROM change_log");
    let batch =
        f.be.save_bulk_changes(
            &f.ctx,
            BulkEditRequest {
                changes: changes.clone(),
                stock_store_id: String::new(),
                idempotency_key: "save-1".into(),
            },
        )
        .unwrap();
    assert_eq!(batch.kind, BulkBatchKind::BulkEdit);
    assert_eq!(batch.status, BulkBatchStatus::Applied);
    assert_eq!((batch.product_count, batch.cell_count), (3, 6));
    assert_eq!(batch.summary, "Price, SKU, On hand, Colour (6 cells)");
    assert_eq!(batch.user_name, "Asha");
    assert_eq!(batch.store_id, s);
    // Product rows, custom values, and the search index.
    let pa = f.p(&a.id);
    assert_eq!(
        (pa.price, pa.sku.as_str(), pa.stock),
        (275 * R, "ATTA-5", 4000)
    );
    assert_eq!(f.value(&b.id, &colour), "Golden");
    assert_eq!(f.names("atta-5"), vec!["Atta 5kg"]);
    assert_eq!(f.names("golden"), vec!["Besan"]);
    // Stock: -6 from Atta in FEFO order (LA2 first), +3 to a new lot of Besan, +0.25 to the newest lot of sugar.
    assert_eq!((f.lot_qty("LA2"), f.lot_qty("LA1")), (0, 4000));
    assert_eq!(f.p(&b.id).stock, 3000);
    assert_eq!(f.lot_qty("LC1"), 1250);
    let moves: Vec<(String, i64, String, String, String)> = {
        let mut st = f
            .conn
            .prepare("SELECT lot_id, qty_delta, reason, note, ref_no FROM stock_movement WHERE ref_id=?1 ORDER BY rowid")
            .unwrap();
        let rows = st
            .query_map([&batch.id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
            .unwrap();
        rows.collect::<Result<_, _>>().unwrap()
    };
    assert_eq!(moves.len(), 4);
    assert_eq!((moves[0].0.as_str(), moves[0].1), ("LA2", -5000));
    assert_eq!((moves[1].0.as_str(), moves[1].1), ("LA1", -1000));
    assert!(moves
        .iter()
        .all(|m| m.2 == "ADJUST" && m.3 == "Bulk edit" && m.4 == "BULK"));
    // lot.qty equals the sum of the movements for each lot.
    assert_eq!(
        f.count("SELECT COUNT(*) FROM lot l WHERE qty <> (SELECT COALESCE(SUM(qty_delta),0) FROM stock_movement m WHERE m.lot_id=l.id)"),
        0
    );
    // One audit row for each product. The batch and its cells, and every changed row, are in the change_log.
    assert_eq!(
        f.count("SELECT COUNT(*) FROM audit_log WHERE action='bulk_edit'") - audits,
        3
    );
    assert_eq!(
        f.count(&format!(
            "SELECT COUNT(*) FROM bulk_edit_change WHERE batch_id='{}'",
            batch.id
        )),
        6
    );
    for entity in [
        "product",
        "product_custom_value",
        "bulk_edit_batch",
        "bulk_edit_change",
        "stock_movement",
        "lot",
        "audit_log",
    ] {
        let n = f.count(&format!(
            "SELECT COUNT(*) FROM change_log WHERE entity='{entity}' AND seq > {seq}"
        ));
        assert!(n > 0, "{entity}");
    }
    assert_eq!(
        f.count(&format!(
            "SELECT COUNT(*) FROM change_log WHERE entity='bulk_edit_change' AND payload LIKE '%{}%'",
            batch.id
        )),
        6
    );
    // The same idempotency key returns the first batch and writes nothing.
    let again =
        f.be.save_bulk_changes(
            &f.ctx,
            BulkEditRequest {
                changes,
                stock_store_id: String::new(),
                idempotency_key: "save-1".into(),
            },
        )
        .unwrap();
    assert_eq!(again.id, batch.id);
    assert_eq!(f.count("SELECT COUNT(*) FROM bulk_edit_batch"), 1);
    // A stored value that is no longer the loaded value gives Conflict, and nothing is written.
    let stale = f.be.save_bulk_changes(
        &f.ctx,
        request(vec![
            change(&b.id, C::Rack, "", "R1"),
            change(&a.id, C::Price, "280000000", "270000000"),
        ]),
    );
    assert!(matches!(stale, Err(ApiError::Conflict(_))));
    assert_eq!(f.p(&b.id).rack, "");
    // A failure in the middle of the save rolls back all rows (products, stock, values).
    f.conn
        .execute_batch(
            "CREATE TRIGGER test_fail BEFORE INSERT ON bulk_edit_batch WHEN NEW.summary LIKE '%Rack%'
             BEGIN SELECT RAISE(ABORT, 'forced failure'); END;",
        )
        .unwrap();
    let moves_before = f.count("SELECT COUNT(*) FROM stock_movement");
    let failed = f.be.save_bulk_changes(
        &f.ctx,
        request(vec![
            change(&b.id, C::Rack, "", "R1"),
            change(&b.id, C::OnHand, "3000", "9000"),
            change(&a.id, custom(&colour), "", "Brown"),
        ]),
    );
    assert!(matches!(failed, Err(ApiError::Internal(_))));
    f.conn.execute_batch("DROP TRIGGER test_fail").unwrap();
    assert_eq!(f.p(&b.id).rack, "");
    assert_eq!(f.p(&b.id).stock, 3000);
    assert_eq!(f.value(&a.id, &colour), "");
    assert_eq!(f.count("SELECT COUNT(*) FROM stock_movement"), moves_before);
    // On hand cannot go below the stock of the lots when negative stock is off.
    let cashier = f.user("Ravi", RoleKind::Cashier, vec![s.clone()]);
    assert!(matches!(
        f.be.save_bulk_changes(&cashier, request(vec![change(&b.id, C::Rack, "", "R1")])),
        Err(ApiError::PermissionDenied(_))
    ));
    // Only the stored value counts: a list with no real change is refused.
    assert!(matches!(
        f.be.save_bulk_changes(&f.ctx, request(vec![change(&b.id, C::Rack, "", "")])),
        Err(ApiError::Validation(_))
    ));
}

#[test]
fn bulk_set_and_history() {
    let f = fx("set");
    let cat =
        f.be.save_category(
            &f.ctx,
            Category {
                name: "Dairy".into(),
                ..Category::default()
            },
        )
        .unwrap();
    let milk = f.product("Milk", "MI-1", 30 * R, 28 * R);
    let mut curd = f.product("Curd", "CU-1", 40 * R, 40 * R);
    curd.category_id = Some(cat.id.clone());
    let curd = f.be.save_product(&f.ctx, curd).unwrap();
    let ghee = f.product("Ghee", "GH-1", 600 * R, 550 * R);
    let ids = vec![milk.id.clone(), curd.id.clone(), ghee.id.clone()];
    let set = |column: BulkEditColumn, value: &str, key: &str| {
        f.be.bulk_set_value(
            &f.ctx,
            BulkSetRequest {
                product_ids: ids.clone(),
                column,
                value: value.into(),
                idempotency_key: key.into(),
            },
        )
    };
    // Curd has the category already, so it is not in the batch.
    let b1 = set(BulkEditColumn::Category, &cat.id, "").unwrap();
    assert_eq!((b1.product_count, b1.cell_count), (2, 2));
    assert_eq!(f.p(&milk.id).category_id, Some(cat.id.clone()));
    let b2 = set(BulkEditColumn::Active, "no", "k2").unwrap();
    assert_eq!(b2.cell_count, 3);
    assert!(!f.p(&ghee.id).is_active);
    assert_eq!(set(BulkEditColumn::Active, "no", "k2").unwrap().id, b2.id);
    assert!(matches!(
        set(BulkEditColumn::Active, "0", ""),
        Err(ApiError::Validation(_))
    ));
    assert!(matches!(
        set(BulkEditColumn::OnHand, "1000", ""),
        Err(ApiError::Validation(_))
    ));
    // 35 rupees is above the MRP of milk: nothing changes.
    assert!(matches!(
        set(BulkEditColumn::Price, "35000000", ""),
        Err(ApiError::Validation(_))
    ));
    assert_eq!(f.p(&curd.id).price, 40 * R);
    assert!(matches!(
        set(BulkEditColumn::Sku, "SAME", ""),
        Err(ApiError::Validation(_))
    ));
    // History: newest first. Detail: products in name order with old and new values.
    let list = f.be.bulk_edit_batches(&f.ctx, 0, 0).unwrap();
    assert_eq!(
        list.iter().map(|b| b.id.clone()).collect::<Vec<_>>(),
        vec![b2.id.clone(), b1.id.clone()]
    );
    assert_eq!(f.be.bulk_edit_batches(&f.ctx, 1, 1).unwrap()[0].id, b1.id);
    let d = f.be.bulk_edit_batch(&f.ctx, &b1.id).unwrap();
    assert_eq!(d.batch, b1);
    assert_eq!(
        d.products
            .iter()
            .map(|p| p.product_name.as_str())
            .collect::<Vec<_>>(),
        vec!["Ghee", "Milk"]
    );
    assert_eq!(d.products[1].changes[0].old_value, "");
    assert_eq!(d.products[1].changes[0].new_value, cat.id);
    assert!(matches!(
        f.be.bulk_edit_batch(&f.ctx, &"none".to_string()),
        Err(ApiError::NotFound(_))
    ));
    let cashier = f.user("Ravi", RoleKind::Cashier, vec![f.ctx.store_id.clone()]);
    assert!(matches!(
        f.be.bulk_edit_batches(&cashier, 0, 0),
        Err(ApiError::PermissionDenied(_))
    ));
}

#[test]
fn revert_only_unchanged_and_revert_all() {
    let f = fx("revert");
    let s = f.ctx.store_id.clone();
    let a = f.product("Almonds", "AL-1", 900 * R, 850 * R);
    let b = f.product("Raisins", "RA-1", 400 * R, 380 * R);
    let colour = f.field("Grade", CustomFieldType::Text, true, false);
    f.set(&a.id, &colour, "A").unwrap();
    f.lot("LA", &s, &a.id, 2000, "", T);
    use BulkEditColumn as C;
    let batch =
        f.be.save_bulk_changes(
            &f.ctx,
            request(vec![
                change(&a.id, C::Price, "850000000", "800000000"),
                change(&a.id, custom(&colour), "A", "Premium"),
                change(&a.id, C::OnHand, "2000", "7000"),
                change(&b.id, C::Price, "380000000", "350000000"),
            ]),
        )
        .unwrap();
    // Raisins change after the batch.
    let mut rb = f.p(&b.id);
    rb.price = 360 * R;
    f.be.save_product(&f.ctx, rb).unwrap();
    // Two units of almonds are sold (a movement that is not from the batch).
    f.conn
        .execute_batch(&format!(
            "INSERT INTO stock_movement(id,at,store_id,lot_id,product_id,reason,qty_delta,created_at,updated_at)
             VALUES('sold','{T}','{s}','LA','{}','SALE',-2000,'{T}','{T}');
             UPDATE lot SET qty=qty-2000 WHERE id='LA';",
            a.id
        ))
        .unwrap();
    let plan = f.be.plan_bulk_revert(&f.ctx, &batch.id).unwrap();
    assert_eq!(plan.product_count, 2);
    assert!(plan.can_revert && plan.has_stock);
    // Almonds: On hand is 5 now, not 7, so almonds changed after the batch too.
    assert_eq!(plan.changed_after.len(), 2);
    let raisins = plan
        .changed_after
        .iter()
        .find(|c| c.product_id == b.id)
        .unwrap();
    assert_eq!(
        (raisins.product_name.as_str(), raisins.columns.clone()),
        ("Raisins", vec![C::Price])
    );
    assert_eq!(plan.unchanged_count, 0);
    assert!(matches!(
        f.be.revert_bulk_batch(&f.ctx, &batch.id, RevertMode::OnlyUnchanged),
        Err(ApiError::Validation(_))
    ));
    // Put the sale back: now only the raisins changed after the batch.
    f.conn
        .execute_batch("DELETE FROM stock_movement WHERE id='sold'; UPDATE lot SET qty=qty+2000 WHERE id='LA';")
        .unwrap();
    let plan = f.be.plan_bulk_revert(&f.ctx, &batch.id).unwrap();
    assert_eq!((plan.changed_after.len(), plan.unchanged_count), (1, 1));
    // A cashier cannot revert.
    let cashier = f.user("Ravi", RoleKind::Cashier, vec![s.clone()]);
    assert!(matches!(
        f.be.revert_bulk_batch(&cashier, &batch.id, RevertMode::All),
        Err(ApiError::PermissionDenied(_))
    ));
    let revert =
        f.be.revert_bulk_batch(&f.ctx, &batch.id, RevertMode::OnlyUnchanged)
            .unwrap();
    assert_eq!(revert.kind, BulkBatchKind::Revert);
    assert_eq!(revert.revert_of, Some(batch.id.clone()));
    assert_eq!((revert.product_count, revert.cell_count), (1, 3));
    assert!(revert.summary.starts_with("Revert · "));
    // Almonds are back. Raisins keep their newer price.
    let pa = f.p(&a.id);
    assert_eq!((pa.price, pa.stock), (850 * R, 2000));
    assert_eq!(f.value(&a.id, &colour), "A");
    assert_eq!(f.names("premium"), Vec::<String>::new());
    assert_eq!(f.p(&b.id).price, 360 * R);
    // The stock goes back with a reverse movement on the same lot.
    let (lot, qty, note, ref_no): (String, i64, String, String) = f
        .conn
        .query_row(
            "SELECT lot_id, qty_delta, note, ref_no FROM stock_movement WHERE ref_id=?1",
            [&revert.id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap();
    assert_eq!(
        (lot.as_str(), qty, note.as_str(), ref_no.as_str()),
        ("LA", -5000, "Revert bulk edit", "BULK")
    );
    // The original batch is reverted. It cannot be reverted again; a revert cannot be reverted.
    let orig = f.be.bulk_edit_batch(&f.ctx, &batch.id).unwrap().batch;
    assert_eq!(orig.status, BulkBatchStatus::Reverted);
    assert_eq!(orig.reverted_by, Some(revert.id.clone()));
    assert!(orig.reverted_at.is_some());
    assert!(!f.be.plan_bulk_revert(&f.ctx, &batch.id).unwrap().can_revert);
    assert!(matches!(
        f.be.revert_bulk_batch(&f.ctx, &batch.id, RevertMode::All),
        Err(ApiError::Conflict(_))
    ));
    assert!(matches!(
        f.be.revert_bulk_batch(&f.ctx, &revert.id, RevertMode::All),
        Err(ApiError::Conflict(_))
    ));
    // The revert batch and the status change of the original go to the change_log.
    assert_eq!(
        f.count(&format!(
            "SELECT COUNT(*) FROM change_log WHERE entity='bulk_edit_batch' AND row_id='{}'",
            batch.id
        )),
        2
    );
    assert!(
        f.count(&format!(
            "SELECT COUNT(*) FROM change_log WHERE entity='bulk_edit_batch' AND row_id='{}'",
            revert.id
        )) == 1
    );
    let detail = f.be.bulk_edit_batch(&f.ctx, &revert.id).unwrap();
    let onhand = detail.products[0]
        .changes
        .iter()
        .find(|c| c.column == C::OnHand)
        .unwrap();
    assert_eq!(
        (onhand.old_value.as_str(), onhand.new_value.as_str()),
        ("7000", "2000")
    );
    assert_eq!(
        detail.custom_labels,
        vec![(colour.key.clone(), "Grade".to_string())]
    );
    // Revert all: the newer change is lost.
    let b2 =
        f.be.bulk_set_value(
            &f.ctx,
            BulkSetRequest {
                product_ids: vec![a.id.clone(), b.id.clone()],
                column: C::Rack,
                value: "Shelf 1".into(),
                idempotency_key: String::new(),
            },
        )
        .unwrap();
    let mut rb = f.p(&b.id);
    rb.rack = "Shelf 9".into();
    f.be.save_product(&f.ctx, rb).unwrap();
    assert_eq!(
        f.be.plan_bulk_revert(&f.ctx, &b2.id)
            .unwrap()
            .unchanged_count,
        1
    );
    let r2 =
        f.be.revert_bulk_batch(&f.ctx, &b2.id, RevertMode::All)
            .unwrap();
    assert_eq!(r2.product_count, 2);
    assert_eq!(
        (f.p(&a.id).rack, f.p(&b.id).rack),
        (String::new(), String::new())
    );
    let list = f.be.bulk_edit_batches(&f.ctx, 10, 0).unwrap();
    assert_eq!(list.len(), 4);
    assert_eq!(list[0].id, r2.id);
}

#[test]
fn revert_all_does_not_make_a_duplicate_sku_or_a_price_above_the_mrp() {
    let f = fx("revert-checks");
    let a = f.product("Cashews", "CA-1", 900 * R, 850 * R);
    let b = f.product("Dates", "DA-1", 400 * R, 380 * R);
    use BulkEditColumn as C;
    let batch =
        f.be.save_bulk_changes(
            &f.ctx,
            request(vec![
                change(&a.id, C::Sku, "CA-1", "CA-2"),
                change(&b.id, C::Price, "380000000", "300000000"),
            ]),
        )
        .unwrap();
    // After the batch, another product takes the old SKU "CA-1".
    let mut pb = f.p(&b.id);
    pb.sku = "ca-1".into();
    f.be.save_product(&f.ctx, pb).unwrap();
    let err =
        f.be.revert_bulk_batch(&f.ctx, &batch.id, RevertMode::All)
            .unwrap_err();
    assert!(
        matches!(&err, ApiError::Conflict(m) if m.contains("CA-1") && m.contains("Dates")),
        "{err:?}"
    );
    // Nothing changed: the revert is one transaction.
    assert_eq!(f.p(&a.id).sku, "CA-2");
    assert_eq!(
        f.be.bulk_edit_batch(&f.ctx, &batch.id)
            .unwrap()
            .batch
            .status,
        BulkBatchStatus::Applied
    );
    // Free the SKU, then lower the MRP of the dates below the old price.
    let mut pb = f.p(&b.id);
    pb.sku = "DA-1".into();
    pb.mrp = 350 * R;
    pb.price = 300 * R;
    f.be.save_product(&f.ctx, pb).unwrap();
    assert!(matches!(
        f.be.revert_bulk_batch(&f.ctx, &batch.id, RevertMode::All),
        Err(ApiError::Conflict(m)) if m.contains("MRP")
    ));
    // The price cell of the dates did not change after the batch, but the MRP did: the check still applies.
    assert!(matches!(
        f.be.revert_bulk_batch(&f.ctx, &batch.id, RevertMode::OnlyUnchanged),
        Err(ApiError::Conflict(m)) if m.contains("MRP")
    ));
    let mut pb = f.p(&b.id);
    pb.mrp = 400 * R;
    f.be.save_product(&f.ctx, pb).unwrap();
    f.be.revert_bulk_batch(&f.ctx, &batch.id, RevertMode::OnlyUnchanged)
        .unwrap();
    assert_eq!(f.p(&a.id).sku, "CA-1");
    assert_eq!(f.p(&b.id).price, 380 * R);
}

/// A sale of `qty` from one lot: a SALE movement and the lot quantity.
fn sell(f: &Fx, id: &str, lot: &str, pid: &str, qty: Milli) {
    let s = &f.ctx.store_id;
    f.conn
        .execute_batch(&format!(
            "INSERT INTO stock_movement(id,at,store_id,lot_id,product_id,reason,qty_delta,created_at,updated_at)
             VALUES('{id}','{T}','{s}','{lot}','{pid}','SALE',{},'{T}','{T}');
             UPDATE lot SET qty=qty-{qty} WHERE id='{lot}';",
            -qty
        ))
        .unwrap();
}

#[test]
fn revert_takes_added_stock_back_in_fefo_order_after_a_sale() {
    let f = fx("revert-fefo");
    let s = f.ctx.store_id.clone();
    use BulkEditColumn as C;
    let oil = f.product("Hair Oil", "HO-1", 200 * R, 180 * R);
    // L1 has 10 and a late expiry. L2 is newer, has 0 and an early expiry, so FEFO sells from L2 first.
    f.lot("L1", &s, &oil.id, 10_000, "2027-12-31", T);
    f.lot(
        "L2",
        &s,
        &oil.id,
        0,
        "2026-06-30",
        "2026-02-01T00:00:00.000Z",
    );
    let batch =
        f.be.save_bulk_changes(
            &f.ctx,
            request(vec![
                change(&oil.id, C::OnHand, "10000", "20000"),
                change(&oil.id, C::Price, "180000000", "170000000"),
            ]),
        )
        .unwrap();
    // The bulk edit put +10 on the newest lot.
    assert_eq!((f.lot_qty("L1"), f.lot_qty("L2")), (10_000, 10_000));
    // A sale of 8 comes off L2.
    sell(&f, "sale-1", "L2", &oil.id, 8_000);
    assert_eq!(f.p(&oil.id).stock, 12_000);
    let revert =
        f.be.revert_bulk_batch(&f.ctx, &batch.id, RevertMode::All)
            .unwrap();
    // 2 come off L2 (all that it has), 8 come off L1. No lot is negative.
    assert_eq!((f.lot_qty("L1"), f.lot_qty("L2")), (2_000, 0));
    let p = f.p(&oil.id);
    assert_eq!((p.stock, p.price), (2_000, 180 * R));
    let moved: i64 = f.count(&format!(
        "SELECT COALESCE(SUM(qty_delta),0) FROM stock_movement WHERE ref_id='{}' AND note='Revert bulk edit'",
        revert.id
    ));
    assert_eq!(moved, -10_000);

    // The store has less than the revert takes back: a clear Conflict, and nothing changes.
    let comb = f.product("Comb", "CO-1", 40 * R, 30 * R);
    f.lot("L3", &s, &comb.id, 5_000, "", T);
    let batch =
        f.be.save_bulk_changes(
            &f.ctx,
            request(vec![
                change(&comb.id, C::OnHand, "5000", "15000"),
                change(&comb.id, C::Price, "30000000", "25000000"),
            ]),
        )
        .unwrap();
    sell(&f, "sale-2", "L3", &comb.id, 12_000);
    let err =
        f.be.revert_bulk_batch(&f.ctx, &batch.id, RevertMode::All)
            .unwrap_err();
    assert!(
        matches!(&err, ApiError::Conflict(m) if m.contains("takes back 10") && m.contains("has 3")),
        "{err:?}"
    );
    let p = f.p(&comb.id);
    assert_eq!((p.stock, p.price), (3_000, 25 * R));
    assert_eq!(
        f.be.bulk_edit_batch(&f.ctx, &batch.id)
            .unwrap()
            .batch
            .status,
        BulkBatchStatus::Applied
    );
}

#[test]
fn revert_checks_custom_values_against_the_current_field() {
    let f = fx("revert-def");
    let size = f.field("Size", CustomFieldType::Text, false, false);
    let a = f.product("Shirt", "SH-1", 500 * R, 450 * R);
    f.set(&a.id, &size, "Large").unwrap();
    // The bulk edit clears the last value of Size, so the type can change.
    let batch =
        f.be.save_bulk_changes(
            &f.ctx,
            request(vec![change(&a.id, custom(&size), "Large", "")]),
        )
        .unwrap();
    let mut def = f.be.custom_fields(true).unwrap()[0].clone();
    assert_eq!(def.used_by, 0);
    def.field_type = CustomFieldType::Number;
    f.be.update_custom_field(&f.ctx, def).unwrap();
    // "Large" is not a number: the revert stops and writes nothing.
    let err =
        f.be.revert_bulk_batch(&f.ctx, &batch.id, RevertMode::All)
            .unwrap_err();
    assert!(
        matches!(&err, ApiError::Conflict(m) if m.contains("Large") && m.contains("number field")),
        "{err:?}"
    );
    assert_eq!(f.value(&a.id, &size), "");

    // A number field gets 1 decimal place after the batch. The stored "24" becomes "24.0".
    let warranty =
        f.be.create_custom_field(
            &f.ctx,
            CustomFieldDef {
                label: "Warranty".into(),
                field_type: CustomFieldType::Number,
                ..CustomFieldDef::default()
            },
        )
        .unwrap();
    let b = f.product("Kettle", "KE-1", 900 * R, 850 * R);
    f.set(&b.id, &warranty, "12").unwrap();
    let batch =
        f.be.save_bulk_changes(
            &f.ctx,
            request(vec![change(&b.id, custom(&warranty), "12", "24")]),
        )
        .unwrap();
    let mut w = warranty.clone();
    w.decimals = 1;
    f.be.update_custom_field(&f.ctx, w).unwrap();
    assert_eq!(f.value(&b.id, &warranty), "24.0");
    // The value did not change after the batch: "24.0" is "24".
    let plan = f.be.plan_bulk_revert(&f.ctx, &batch.id).unwrap();
    assert_eq!((plan.changed_after.len(), plan.unchanged_count), (0, 1));
    // The revert writes the old value in the form of the current field.
    f.be.revert_bulk_batch(&f.ctx, &batch.id, RevertMode::OnlyUnchanged)
        .unwrap();
    assert_eq!(f.value(&b.id, &warranty), "12.0");
    let num: Option<i64> = f
        .conn
        .query_row(
            "SELECT num_value FROM product_custom_value WHERE product_id=?1 AND field_id=?2",
            params![b.id, warranty.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(num, Some(12_000));
}

// ---------- Import and export ----------

#[test]
fn import_again_after_a_revert_makes_the_product_active() {
    let f = fx("reimport");
    let first = f.csv("first.csv", "name,sku,mrp,price\nComb,COMB-1,20,15\n");
    let preview = f.be.import_preview("products", &first).unwrap();
    let done =
        f.be.import_products_run(
            &f.ctx,
            &first,
            plan_from(&preview, vec![], ImportErrorMode::SkipRows),
        )
        .unwrap();
    f.be.revert_bulk_batch(&f.ctx, &done.batch_id.unwrap(), RevertMode::All)
        .unwrap();
    let id: String = f
        .conn
        .query_row("SELECT id FROM product WHERE sku='COMB-1'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(!f.p(&id).is_active);
    // Correct the file and import it again.
    let second = f.csv("second.csv", "name,sku,mrp,price\nComb,COMB-1,20,14\n");
    let preview = f.be.import_preview("products", &second).unwrap();
    let again =
        f.be.import_products_run(
            &f.ctx,
            &second,
            plan_from(&preview, vec![], ImportErrorMode::SkipRows),
        )
        .unwrap();
    assert_eq!((again.created, again.updated), (0, 1));
    let p = f.p(&id);
    assert!(p.is_active);
    assert_eq!(p.price, 14 * R);
    // The batch records the Active cell, so a revert makes the product inactive again.
    f.be.revert_bulk_batch(&f.ctx, &again.batch_id.unwrap(), RevertMode::All)
        .unwrap();
    assert!(!f.p(&id).is_active);
    // A product that a person made inactive stays inactive after an import.
    let mut brush = f.product("Brush", "BR-1", 30 * R, 25 * R);
    brush.is_active = false;
    f.be.save_product(&f.ctx, brush.clone()).unwrap();
    let third = f.csv("third.csv", "name,sku,mrp,price\nBrush,BR-1,30,24\n");
    let preview = f.be.import_preview("products", &third).unwrap();
    f.be.import_products_run(
        &f.ctx,
        &third,
        plan_from(&preview, vec![], ImportErrorMode::SkipRows),
    )
    .unwrap();
    let p = f.p(&brush.id);
    assert_eq!((p.is_active, p.price), (false, 24 * R));
}

#[test]
fn preview_keeps_custom_field_headers_out_of_the_standard_fields() {
    let f = fx("preview-prefix");
    let hindi = f.field("Name Hindi", CustomFieldType::Text, false, false);
    let band = f.field("Price band", CustomFieldType::Text, false, false);
    let csv = f.csv(
        "prefix.csv",
        "Name Hindi,name,sku,Price band,cf:extra\nकंघी,Comb,COMB-1,Low,x\n",
    );
    let preview = f.be.import_preview("products", &csv).unwrap();
    let map = |k: &str| {
        preview
            .suggested_mapping
            .iter()
            .find(|(f, _)| f == k)
            .and_then(|(_, i)| *i)
    };
    assert_eq!(map("name"), Some(1));
    assert_eq!(map("sku"), Some(2));
    assert_eq!(map("price"), None);
    let cols: Vec<(usize, ImportColumnAction)> = preview
        .custom_columns
        .iter()
        .map(|c| (c.column_index, c.suggested.clone()))
        .collect();
    assert_eq!(cols[0], (0, ImportColumnAction::Field(hindi.id.clone())));
    assert_eq!(cols[1], (3, ImportColumnAction::Field(band.id.clone())));
    assert_eq!(cols[2].0, 4);
    // A prefix still maps when no field claims the header: "Selling price" goes to price.
    let csv = f.csv(
        "loose.csv",
        "Product name,SKU code,Selling price\nComb,C-1,10\n",
    );
    let preview = f.be.import_preview("products", &csv).unwrap();
    let price = preview
        .suggested_mapping
        .iter()
        .find(|(k, _)| k == "price")
        .and_then(|(_, i)| *i);
    assert_eq!(price, Some(2));
}

#[test]
fn a_new_number_field_from_an_import_gets_the_decimals_of_its_values() {
    let f = fx("import-decimals");
    let csv = f.csv(
        "weights.csv",
        "name,sku,Weight\nComb,COMB-1,1.5\nBrush,BR-1,\"1,250.25\"\nGel,GEL-1,3\n",
    );
    let preview = f.be.import_preview("products", &csv).unwrap();
    let plan = plan_from(
        &preview,
        vec![(
            2,
            ImportColumnAction::NewField {
                label: "Weight".into(),
                field_type: CustomFieldType::Number,
                unit: "kg".into(),
                decimals: 0,
            },
        )],
        ImportErrorMode::Stop,
    );
    let check = f.be.check_product_import(&f.ctx, &csv, &plan).unwrap();
    assert_eq!(check.error_rows, vec![]);
    let done = f.be.import_products_run(&f.ctx, &csv, plan).unwrap();
    assert!(!done.stopped);
    let def =
        f.be.custom_fields(true)
            .unwrap()
            .into_iter()
            .find(|d| d.label == "Weight")
            .unwrap();
    assert_eq!(def.decimals, 2);
    let id: String = f
        .conn
        .query_row("SELECT id FROM product WHERE sku='COMB-1'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(f.value(&id, &def), "1.50");
}

#[test]
fn chips_fold_marks_and_the_products_list_finds_all_custom_values() {
    let f = fx("chips-marks");
    let shade = f.field("Shade", CustomFieldType::Text, true, false);
    let size = f.field("Size", CustomFieldType::Text, false, false);
    let cream = f.product("Face Cream", "FC-1", 300 * R, 280 * R);
    f.set(&cream.id, &shade, "Crème Brûlée").unwrap();
    f.set(&cream.id, &size, "XL").unwrap();
    assert_eq!(f.names("creme"), vec!["Face Cream"]);
    let chips =
        f.be.product_pick_chips(&f.ctx, "creme", vec![cream.id.clone()])
            .unwrap();
    assert!(
        chips[0]
            .chips
            .iter()
            .any(|c| c.is_match && c.value == "Crème Brûlée"),
        "{chips:?}"
    );
    // Billing search does not use Size. The products list finds it.
    assert_eq!(f.names("xl"), Vec::<String>::new());
    let (list, total) =
        f.be.search_products_filtered(&f.ctx, "xl", &ProductFilter::default(), 20, 0)
            .unwrap();
    assert_eq!(total, 1);
    assert_eq!(list[0].id, cream.id);
    // An inactive field does not count.
    f.be.set_custom_field_active(&f.ctx, &size.id, false)
        .unwrap();
    let (_, total) =
        f.be.search_products_filtered(&f.ctx, "xl", &ProductFilter::default(), 20, 0)
            .unwrap();
    assert_eq!(total, 0);
}

fn plan_from(
    preview: &ImportPreview,
    custom: Vec<(usize, ImportColumnAction)>,
    on_error: ImportErrorMode,
) -> ProductImportPlan {
    ProductImportPlan {
        mapping: preview.suggested_mapping.clone(),
        custom_columns: custom,
        on_error,
    }
}

#[test]
fn product_import_with_custom_fields_and_revert() {
    let f = fx("import");
    let colour = f.field("Colour", CustomFieldType::Text, true, false);
    let warranty =
        f.be.create_custom_field(
            &f.ctx,
            CustomFieldDef {
                label: "Warranty".into(),
                field_type: CustomFieldType::Number,
                unit: "months".into(),
                ..CustomFieldDef::default()
            },
        )
        .unwrap();
    let soap = f.product("Soap", "SOAP-1", 50 * R, 45 * R);
    f.set(&soap.id, &colour, "Red").unwrap();
    let mut shampoo = f.product("Shampoo", "", 120 * R, 110 * R);
    shampoo.barcodes = vec!["8901234".into()];
    let shampoo = f.be.save_product(&f.ctx, shampoo).unwrap();
    f.set(&shampoo.id, &colour, "Pink").unwrap();
    let csv = f.csv(
        "products_dec.csv",
        "name,sku,barcode,mrp,price,Colour,cf:warranty,Launch,Imported\n\
         Soap New Name,soap-1,,60,55,,24,12/03/2026,yes\n\
         Shampoo,,8901234,,,-,,2026-01-05,N\n\
         Comb,COMB-1,,20,25,,,,\n\
         Brush,BR-1,,abc,,,,,\n\
         Brush,BR-1,,10,,Blue,x,,maybe\n\
         Gel,GEL-1,,30,,Green,12,2026-02-30,1\n\
         Mask,MASK-1,,40,,Black,6,2026-02-28,TRUE\n\
         Mask Two,MASK-1,,40,38,,,,\n",
    );
    // Preview: label and cf: headers map to the fields; other headers become new text fields.
    let preview = f.be.import_preview("products", &csv).unwrap();
    let cols: Vec<(usize, ImportColumnAction)> = preview
        .custom_columns
        .iter()
        .map(|c| (c.column_index, c.suggested.clone()))
        .collect();
    assert_eq!(cols.len(), 4);
    assert_eq!(cols[0], (5, ImportColumnAction::Field(colour.id.clone())));
    assert_eq!(cols[1], (6, ImportColumnAction::Field(warranty.id.clone())));
    assert!(
        matches!(&cols[2].1, ImportColumnAction::NewField { label, field_type: CustomFieldType::Text, .. } if label == "Launch")
    );
    let w = &preview.custom_columns[1];
    assert_eq!(
        (w.valid_rows, w.empty_rows, w.sample.as_str()),
        (3, 4, "24")
    );
    assert_eq!(
        w.error_rows,
        vec![(6, "Warranty: Must be a number.".to_string())]
    );
    // The plan: Launch is a new date field, Imported a new yes/no field.
    let new_field = |label: &str, t| ImportColumnAction::NewField {
        label: label.into(),
        field_type: t,
        unit: String::new(),
        decimals: 0,
    };
    let custom_cols = vec![
        cols[0].clone(),
        cols[1].clone(),
        (7, new_field("Launch", CustomFieldType::Date)),
        (8, new_field("Imported", CustomFieldType::YesNo)),
    ];
    let fields_before = f.be.custom_fields(true).unwrap().len();
    let products_before = f.count("SELECT COUNT(*) FROM product");
    // Dry run: exact counts and each bad cell. Nothing is written.
    let check =
        f.be.check_product_import(
            &f.ctx,
            &csv,
            &plan_from(&preview, custom_cols.clone(), ImportErrorMode::SkipRows),
        )
        .unwrap();
    assert_eq!(check.total_rows, 8);
    assert_eq!((check.will_create, check.will_update), (1, 3));
    assert_eq!(
        check.error_rows,
        vec![
            (4, "Price: The price cannot be above the MRP.".to_string()),
            (5, "MRP: Must be an amount.".to_string()),
            (6, "Warranty: Must be a number.".to_string()),
            (6, "Imported: Must be yes or no.".to_string()),
            (
                7,
                "Launch: Must be a date (YYYY-MM-DD or DD/MM/YYYY).".to_string()
            ),
        ]
    );
    let launch_check = check
        .custom_columns
        .iter()
        .find(|c| c.column_index == 7)
        .unwrap();
    assert_eq!(launch_check.error_rows.len(), 1);
    assert_eq!(f.be.custom_fields(true).unwrap().len(), fields_before);
    assert_eq!(f.count("SELECT COUNT(*) FROM product"), products_before);
    // Stop mode: the errors stop the import and nothing is written (also no new fields).
    let stopped =
        f.be.import_products_run(
            &f.ctx,
            &csv,
            plan_from(&preview, custom_cols.clone(), ImportErrorMode::Stop),
        )
        .unwrap();
    assert!(stopped.stopped);
    assert_eq!((stopped.result.imported, stopped.result.skipped), (0, 4));
    assert_eq!(stopped.batch_id, None);
    assert_eq!(f.be.custom_fields(true).unwrap().len(), fields_before);
    assert_eq!(f.count("SELECT COUNT(*) FROM bulk_edit_batch"), 0);
    // Skip mode: the good rows go in. One import batch.
    let done =
        f.be.import_products_run(
            &f.ctx,
            &csv,
            plan_from(&preview, custom_cols, ImportErrorMode::SkipRows),
        )
        .unwrap();
    assert!(!done.stopped);
    assert_eq!((done.created, done.updated), (1, 3));
    assert_eq!((done.result.imported, done.result.skipped), (4, 4));
    assert_eq!(done.new_field_ids.len(), 2);
    let defs = f.be.custom_fields(true).unwrap();
    let launch = defs.iter().find(|d| d.label == "Launch").unwrap().clone();
    let imported = defs.iter().find(|d| d.label == "Imported").unwrap().clone();
    assert_eq!(launch.key, "custom.launch");
    // Soap: matched by SKU (no case). The name stays. An empty cell keeps the colour.
    let ps = f.p(&soap.id);
    assert_eq!(
        (ps.name.as_str(), ps.mrp, ps.price),
        ("Soap", 60 * R, 55 * R)
    );
    assert_eq!(f.value(&soap.id, &colour), "Red");
    assert_eq!(f.value(&soap.id, &warranty), "24");
    assert_eq!(f.value(&soap.id, &launch), "2026-03-12");
    assert_eq!(f.value(&soap.id, &imported), "1");
    // Shampoo: matched by barcode. "-" clears the colour.
    assert_eq!(f.value(&shampoo.id, &colour), "");
    assert_eq!(f.value(&shampoo.id, &imported), "0");
    assert_eq!(f.p(&shampoo.id).price, 110 * R);
    // Mask: made by the import (price = MRP), then updated by the second row with the same SKU.
    let mask_id: String = f
        .conn
        .query_row("SELECT id FROM product WHERE sku='MASK-1'", [], |r| {
            r.get(0)
        })
        .unwrap();
    let mask = f.p(&mask_id);
    assert_eq!(
        (mask.name.as_str(), mask.mrp, mask.price),
        ("Mask", 40 * R, 38 * R)
    );
    assert_eq!(f.value(&mask_id, &imported), "1");
    assert_eq!(f.names("black"), vec!["Mask"]);
    // The batch: Created for the new product, and each changed cell of the updated products.
    let batch_id = done.batch_id.clone().unwrap();
    let detail = f.be.bulk_edit_batch(&f.ctx, &batch_id).unwrap();
    assert_eq!(detail.batch.kind, BulkBatchKind::Import);
    assert_eq!(detail.batch.source, "products_dec.csv");
    assert_eq!(
        detail.batch.summary,
        "Import · products_dec.csv (1 new, 3 updated)"
    );
    let mask_cells = &detail
        .products
        .iter()
        .find(|p| p.product_id == mask_id)
        .unwrap()
        .changes;
    assert_eq!(mask_cells.len(), 1);
    assert_eq!(mask_cells[0].column, BulkEditColumn::Created);
    let soap_cells = &detail
        .products
        .iter()
        .find(|p| p.product_id == soap.id)
        .unwrap()
        .changes;
    assert_eq!(soap_cells.len(), 5);
    assert!(detail.custom_labels.iter().any(|(_, l)| l == "Launch"));
    // Revert the import: the new product becomes inactive, the old values come back, the new fields stay.
    let plan = f.be.plan_bulk_revert(&f.ctx, &batch_id).unwrap();
    assert_eq!(
        plan.kept_fields,
        vec!["Launch".to_string(), "Imported".to_string()]
    );
    assert_eq!(plan.unchanged_count, 3);
    f.be.revert_bulk_batch(&f.ctx, &batch_id, RevertMode::OnlyUnchanged)
        .unwrap();
    assert!(!f.p(&mask_id).is_active);
    let ps = f.p(&soap.id);
    assert_eq!((ps.mrp, ps.price), (50 * R, 45 * R));
    assert_eq!(f.value(&soap.id, &launch), "");
    assert_eq!(f.value(&shampoo.id, &colour), "Pink");
    assert_eq!(f.be.custom_fields(true).unwrap().len(), fields_before + 2);
}

#[test]
fn import_plan_errors_and_export_round_trip() {
    let f = fx("export");
    let colour = f.field("Colour", CustomFieldType::Text, false, false);
    let vegan = f.field("Vegan", CustomFieldType::YesNo, false, false);
    let old = f.field("Old", CustomFieldType::Text, false, false);
    let mut tea = f.product("Tea, Masala", "TEA-1", 150 * R, 140 * R);
    tea.barcodes = vec!["890111".into()];
    tea.reorder_level = 2500;
    tea.hsn = "0902".into();
    let tea = f.be.save_product(&f.ctx, tea).unwrap();
    f.product("Coffee", "COF-1", 300 * R, 300 * R);
    f.set(&tea.id, &colour, "Brown \"dark\"").unwrap();
    f.set(&tea.id, &vegan, "y").unwrap();
    f.be.set_custom_field_active(&f.ctx, &old.id, false)
        .unwrap();
    // The template: the standard columns and one cf: column for each active field.
    let path = f.dir.join("template.csv").to_string_lossy().to_string();
    assert_eq!(
        f.be.export_products_csv(&f.ctx, &path, vec![], true)
            .unwrap(),
        0
    );
    let text = std::fs::read_to_string(&path).unwrap();
    assert_eq!(
        text.trim_start_matches('\u{feff}').trim_end(),
        "name,sku,barcode,hsn,mrp,price,base_unit,reorder_level,cf:colour,cf:vegan"
    );
    // The export of all products, in name order.
    let path = f.dir.join("export.csv").to_string_lossy().to_string();
    assert_eq!(
        f.be.export_products_csv(&f.ctx, &path, vec![], false)
            .unwrap(),
        2
    );
    let text = std::fs::read_to_string(&path).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[1], "Coffee,COF-1,,,300.00,300.00,pcs,0,,");
    assert_eq!(
        lines[2],
        "\"Tea, Masala\",TEA-1,890111,0902,150.00,140.00,pcs,2.5,\"Brown \"\"dark\"\"\",yes"
    );
    assert_eq!(
        f.be.export_products_csv(&f.ctx, &path, vec![tea.id.clone()], false)
            .unwrap(),
        1
    );
    // A cashier cannot export.
    let cashier = f.user("Ravi", RoleKind::Cashier, vec![f.ctx.store_id.clone()]);
    assert!(matches!(
        f.be.export_products_csv(&cashier, &path, vec![], true),
        Err(ApiError::PermissionDenied(_))
    ));
    // Import of the export: the cf: columns map to their fields, and nothing changes.
    let path = f.dir.join("export.csv").to_string_lossy().to_string();
    f.be.export_products_csv(&f.ctx, &path, vec![], false)
        .unwrap();
    let preview = f.be.import_preview("products", &path).unwrap();
    let cols: Vec<(usize, ImportColumnAction)> = preview
        .custom_columns
        .iter()
        .map(|c| (c.column_index, c.suggested.clone()))
        .collect();
    assert_eq!(
        cols,
        vec![
            (8, ImportColumnAction::Field(colour.id.clone())),
            (9, ImportColumnAction::Field(vegan.id.clone()))
        ]
    );
    let again =
        f.be.import_products_run(
            &f.ctx,
            &path,
            plan_from(&preview, cols, ImportErrorMode::Stop),
        )
        .unwrap();
    assert_eq!(
        (again.created, again.updated, again.batch_id.clone()),
        (0, 2, None)
    );
    assert_eq!(f.value(&tea.id, &colour), "Brown \"dark\"");
    // Plan errors: an inactive field, a new field with a label in use, a column that is not in the file.
    let csv = f.csv("p.csv", "sku,Old,Extra\nTEA-1,x,y\n");
    let preview = f.be.import_preview("products", &csv).unwrap();
    assert_eq!(
        preview.custom_columns[0].suggested,
        ImportColumnAction::Skip
    );
    let run = |custom: Vec<(usize, ImportColumnAction)>| {
        f.be.import_products_run(
            &f.ctx,
            &csv,
            plan_from(&preview, custom, ImportErrorMode::SkipRows),
        )
    };
    assert!(matches!(
        run(vec![(1, ImportColumnAction::Field(old.id.clone()))]),
        Err(ApiError::Validation(_))
    ));
    let clash = ImportColumnAction::NewField {
        label: "colour".into(),
        field_type: CustomFieldType::Text,
        unit: String::new(),
        decimals: 0,
    };
    assert!(matches!(
        run(vec![(2, clash)]),
        Err(ApiError::Validation(_))
    ));
    assert!(matches!(
        run(vec![(9, ImportColumnAction::Skip)]),
        Err(ApiError::Validation(_))
    ));
    // Skipped columns change nothing. A row with no match and no name is an error.
    let r = run(vec![
        (1, ImportColumnAction::Skip),
        (2, ImportColumnAction::Skip),
    ])
    .unwrap();
    assert_eq!((r.updated, r.batch_id), (1, None));
    let csv = f.csv("q.csv", "sku,price\nNEW-9,10\n");
    let preview = f.be.import_preview("products", &csv).unwrap();
    let r =
        f.be.import_products_run(
            &f.ctx,
            &csv,
            plan_from(&preview, vec![], ImportErrorMode::SkipRows),
        )
        .unwrap();
    assert_eq!(r.result.errors[0].0, 2);
    assert!(r.result.errors[0].1.starts_with("Name:"));
    // A cashier cannot import.
    assert!(matches!(
        f.be.import_products_run(
            &cashier,
            &csv,
            plan_from(&preview, vec![], ImportErrorMode::SkipRows)
        ),
        Err(ApiError::PermissionDenied(_))
    ));
}

// ---------- Migration and speed ----------

#[test]
fn version_4_database_upgrades_with_data() {
    let dir = std::env::temp_dir().join(format!("rasidu_s3_v4_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("db.sqlite");
    {
        let conn = Connection::open(&path).unwrap();
        for sql in [
            include_str!("../src/schema.sql"),
            include_str!("../src/schema_v2.sql"),
            include_str!("../src/schema_v3.sql"),
            include_str!("../src/schema_v4.sql"),
        ] {
            conn.execute_batch(sql).unwrap();
        }
        conn.execute_batch(&format!(
            "PRAGMA user_version = 4;
             INSERT INTO store(id,name,created_at,updated_at) VALUES('S1','Main','{T}','{T}');
             INSERT INTO user(id,name,username,role,created_at,updated_at) VALUES('U1','Asha','asha','Owner','{T}','{T}');
             INSERT INTO org_setting(id,value,created_at,updated_at) VALUES('org','{{}}','{T}','{T}');
             INSERT INTO product(id,name,sku,price,mrp,created_at,updated_at) VALUES('P1','Lipstick Matte','LIP-1',100,100,'{T}','{T}');
             INSERT INTO product(id,name,sku,created_at,updated_at) VALUES('P2','Ruby Hair Oil','RHO','{T}','{T}');
             INSERT INTO lot(id,store_id,product_id,qty,created_at,updated_at) VALUES('L1','S1','P1',3000,'{T}','{T}');"
        ))
        .unwrap();
    }
    let be = SqliteBackend::open(&path).unwrap();
    let ctx = Ctx {
        user_id: "U1".into(),
        store_id: "S1".into(),
        register_id: None,
    };
    let conn = Connection::open(&path).unwrap();
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    // Version 5 or a later version: the open runs all the migrations.
    assert!(version >= 5, "{version}");
    // The old products are in the new search index, and the new features work on the old data.
    let names = |q: &str| -> Vec<String> {
        be.search_products(&ctx, q, 10, 0)
            .unwrap()
            .into_iter()
            .map(|p| p.name)
            .collect()
    };
    assert_eq!(names("lip"), vec!["Lipstick Matte"]);
    let colour = be
        .create_custom_field(
            &ctx,
            CustomFieldDef {
                label: "Colour".into(),
                searchable: true,
                ..CustomFieldDef::default()
            },
        )
        .unwrap();
    be.set_product_custom_values(
        &ctx,
        &"P1".to_string(),
        vec![CustomValueInput {
            field_id: colour.id.clone(),
            value: "Ruby Red".into(),
        }],
    )
    .unwrap();
    assert_eq!(names("ruby"), vec!["Ruby Hair Oil", "Lipstick Matte"]);
    let rows = be
        .bulk_edit_rows(
            &ctx,
            vec!["P1".into()],
            vec![
                BulkEditColumn::OnHand,
                BulkEditColumn::Custom(colour.key.clone()),
            ],
            &String::new(),
        )
        .unwrap();
    assert_eq!(rows[0].values, vec!["3000", "Ruby Red"]);
    let batch = be
        .save_bulk_changes(
            &ctx,
            request(vec![change("P1", BulkEditColumn::Rack, "", "A1")]),
        )
        .unwrap();
    for entity in [
        "custom_field_def",
        "product_custom_value",
        "bulk_edit_batch",
        "bulk_edit_change",
    ] {
        let n: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM change_log WHERE entity=?1",
                [entity],
                |r| r.get(0),
            )
            .unwrap();
        assert!(n > 0, "{entity}");
    }
    be.revert_bulk_batch(&ctx, &batch.id, RevertMode::All)
        .unwrap();
    let check: String = conn
        .query_row("PRAGMA quick_check", [], |r| r.get(0))
        .unwrap();
    assert_eq!(check, "ok");
}

/// Billing search stays fast with 50,000 products that all have searchable custom values.
#[test]
fn search_is_fast_with_50k_products_and_custom_values() {
    let f = fx("speed");
    let colour = f.field("Colour", CustomFieldType::Text, true, true);
    let size = f.field("Size", CustomFieldType::Number, true, false);
    let notes = f.field("Notes", CustomFieldType::Text, false, false);
    f.conn
        .execute_batch(&format!(
            "BEGIN;
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<50000)
             INSERT INTO product(id,name,sku,generic_name,price,mrp,created_at,updated_at)
             SELECT printf('p%06d',i),
                    (CASE i%8 WHEN 0 THEN 'Basmati Rice' WHEN 1 THEN 'Toor Dal' WHEN 2 THEN 'Bath Soap' WHEN 3 THEN 'Paracetamol Tablet'
                              WHEN 4 THEN 'Sunflower Oil' WHEN 5 THEN 'Tea Powder' WHEN 6 THEN 'Wheat Atta' ELSE 'Glucose Biscuit' END) || ' ' ||
                    (CASE (i/8)%5 WHEN 0 THEN 'Gold' WHEN 1 THEN 'Premium' WHEN 2 THEN 'Classic' WHEN 3 THEN 'Value' ELSE 'Family' END) || ' ' || printf('%05d',i),
                    printf('SKU%06d',i), (CASE i%8 WHEN 3 THEN 'Acetaminophen' ELSE '' END), 10000000, 10000000, '{T}', '{T}' FROM n;
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<50000)
             INSERT INTO product_custom_value(id,product_id,field_id,value,created_at,updated_at)
             SELECT printf('c%06d',i), printf('p%06d',i), '{c}',
                    (CASE i%6 WHEN 0 THEN 'Ruby Red' WHEN 1 THEN 'Ocean Blue' WHEN 2 THEN 'Forest Green' WHEN 3 THEN 'Gold Yellow'
                              WHEN 4 THEN 'Pearl White' ELSE 'Jet Black' END), '{T}', '{T}' FROM n;
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<50000)
             INSERT INTO product_custom_value(id,product_id,field_id,value,num_value,created_at,updated_at)
             SELECT printf('s%06d',i), printf('p%06d',i), '{s}', CAST(i%40 AS TEXT), (i%40)*1000, '{T}', '{T}' FROM n;
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<50000)
             INSERT INTO product_custom_value(id,product_id,field_id,value,created_at,updated_at)
             SELECT printf('n%06d',i), printf('p%06d',i), '{n}', 'zebra note', '{T}', '{T}' FROM n;
             INSERT INTO product(id,name,sku,created_at,updated_at) VALUES('x1','Zebra Crossing Tape','ZCT-1','{T}','{T}');
             INSERT INTO product(id,name,sku,created_at,updated_at) VALUES('x2','Ruby Pendant','RP-1','{T}','{T}');
             COMMIT;",
            c = colour.id,
            s = size.id,
            n = notes.id
        ))
        .unwrap();
    let limit_ms: u128 = if cfg!(debug_assertions) { 500 } else { 150 };
    let timed = |label: &str, q: &str, limit: u32, expect: usize| -> Vec<Product> {
        let start = Instant::now();
        let found = f.be.search_products(&f.ctx, q, limit, 0).unwrap();
        let ms = start.elapsed().as_millis();
        println!(
            "50k products with custom values: {label}: {} rows in {ms} ms",
            found.len()
        );
        assert_eq!(found.len(), expect, "{label}");
        assert!(ms <= limit_ms, "{label} took {ms} ms");
        found
    };
    // A field that is not searchable is not in the index: "zebra" finds only the product name.
    assert_eq!(timed("rare word 'zebra'", "zebra", 20, 1)[0].id, "x1");
    // A name match ranks before 8,334 custom matches.
    assert_eq!(
        timed("custom value 'ruby' (8,335 matches)", "ruby", 20, 20)[0].id,
        "x2"
    );
    timed("custom and name 'rice ruby'", "rice ruby", 20, 20);
    timed("common prefix 'para'", "para", 20, 20);
    timed("one letter 'b'", "b", 20, 20);
    timed("number value '17'", "17", 20, 20);
    timed("no match", "qqqq", 20, 0);
    // The products list search and the pick chips stay fast too.
    let start = Instant::now();
    let (page, total) =
        f.be.search_products_filtered(&f.ctx, "blue", &ProductFilter::default(), 50, 0)
            .unwrap();
    assert_eq!((page.len(), total), (50, 8334));
    let ids: Vec<Id> = page.iter().map(|p| p.id.clone()).collect();
    let chips = f.be.product_pick_chips(&f.ctx, "blue", ids).unwrap();
    assert!(chips
        .iter()
        .all(|c| c.chips[0].is_match && c.chips[0].value == "Ocean Blue"));
    let ms = start.elapsed().as_millis();
    println!("50k products with custom values: list search and chips in {ms} ms");
    assert!(ms <= limit_ms * 2, "list search took {ms} ms");
    let (all, total) =
        f.be.product_ids_matching(&f.ctx, "gold", &ProductFilter::default(), 0)
            .unwrap();
    assert_eq!(all.len(), BULK_EDIT_MAX_PRODUCTS);
    assert!(total > 10_000);
}
