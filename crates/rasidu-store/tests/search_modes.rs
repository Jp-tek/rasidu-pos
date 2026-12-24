//! Checkout search modes and the exact match of a code (task 2, part A).
//! The fixture is like the real pharmacy data: drug codes 145 and 1452 to 1459, old SKUs 14500 to 14599,
//! and a product name with "145". The drug code 145 must come first for the text "145".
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
}

fn fx(name: &str) -> Fx {
    let dir = std::env::temp_dir().join(format!("rasidu_sm_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("db.sqlite");
    let be = SqliteBackend::open(&path).unwrap();
    let session = be
        .onboard(OnboardingInput {
            org_name: "Jan Aushadhi".into(),
            profile: BusinessProfile::Pharmacy,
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
    }
}

impl Fx {
    fn product(&self, name: &str, sku: &str, barcodes: &[&str], generic: &str) -> Product {
        self.be
            .save_product(
                &self.ctx,
                Product {
                    name: name.into(),
                    sku: sku.into(),
                    generic_name: generic.into(),
                    barcodes: barcodes.iter().map(|b| b.to_string()).collect(),
                    base_unit: "pcs".into(),
                    mrp: 10 * R,
                    price: 10 * R,
                    is_active: true,
                    ..Product::default()
                },
            )
            .unwrap()
    }

    fn field(&self, label: &str, key: &str, t: CustomFieldType) -> CustomFieldDef {
        self.be
            .create_custom_field(
                &self.ctx,
                CustomFieldDef {
                    key: key.into(),
                    label: label.into(),
                    field_type: t,
                    searchable: t.can_search(),
                    show_in_pick: true,
                    ..CustomFieldDef::default()
                },
            )
            .unwrap()
    }

    fn set(&self, pid: &str, field: &CustomFieldDef, value: &str) {
        self.be
            .set_product_custom_values(
                &self.ctx,
                &pid.to_string(),
                vec![CustomValueInput {
                    field_id: field.id.clone(),
                    value: value.into(),
                }],
            )
            .unwrap();
    }

    fn mode(&self, text: &str, mode: SearchMode) -> ScanResult {
        self.be.scan_mode(&self.ctx, text, mode).unwrap()
    }

    fn names(&self, text: &str, mode: SearchMode) -> Vec<String> {
        self.mode(text, mode)
            .products
            .into_iter()
            .map(|p| p.name)
            .collect()
    }

    fn set_code_setting(&self, value: Option<&str>) {
        let mut s = self.be.settings().unwrap();
        s.search_code_field = value.map(str::to_string);
        self.be.save_settings(&self.ctx, s).unwrap();
    }
}

/// Drug codes that start with "145", and the product names of the real data.
const CODES: [(&str, &str); 7] = [
    ("1452", "Pyridoxine tablets 100mg"),
    ("1453", "Levetiracetam oral solution"),
    ("1454", "Terbutaline syrup"),
    ("1455", "L-Arginine granules 3g"),
    ("1456", "Itraconazole capsules 200 mg"),
    ("1457", "Luliconazole cream"),
    ("1459", "Poshan malt food"),
];

/// The pharmacy fixture. Returns (fixture, drug code field, product with the drug code 145).
fn pharmacy(name: &str) -> (Fx, CustomFieldDef, Product) {
    let f = fx(name);
    let code = f.field("Drug code", "", CustomFieldType::Text);
    assert_eq!(code.key, "custom.drug_code");
    let metformin = f.product(
        "Metformin Hydrochloride Tablets IP 500mg",
        "14043",
        &["08906072255190"],
        "",
    );
    f.set(&metformin.id, &code, "145");
    for (i, (n, name)) in CODES.iter().enumerate() {
        let p = f.product(name, &format!("139{i:02}"), &[], "");
        f.set(&p.id, &code, n);
    }
    for i in 0..100 {
        f.product(
            &format!("Old stock item {i}"),
            &format!("145{i:02}"),
            &[],
            "",
        );
    }
    f.product("Vitamin 145 Plus", "V-1", &[], "");
    (f, code, metformin)
}

#[test]
fn drug_code_145_comes_first_with_a_chip() {
    let (f, _code, metformin) = pharmacy("first");
    let r = f.be.scan(&f.ctx, "145").unwrap();
    assert_eq!(r.products[0].id, metformin.id, "drug code 145 is first");
    assert!(
        !r.is_exact,
        "Enter adds the selected row, not a scanner add"
    );
    assert_eq!(r.products.len(), 20);
    assert_eq!(
        r.exact,
        vec![ExactHit {
            product_id: metformin.id.clone(),
            kind: ExactKind::CodeField,
            chip: "Drug code 145".into()
        }]
    );
    let mut ids: Vec<&str> = r.products.iter().map(|p| p.id.as_str()).collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), r.products.len(), "no duplicates");
    // The universal input with a quantity keeps the order.
    let r2 = f.be.scan(&f.ctx, "3*145").unwrap();
    assert_eq!(
        (r2.products[0].id.as_str(), r2.qty),
        (metformin.id.as_str(), 3000)
    );
    // scan is scan_mode(All).
    assert_eq!(f.mode("145", SearchMode::All), r);
    // The barcode of the product still gives the scanner add.
    let scan = f.be.scan(&f.ctx, "08906072255190").unwrap();
    assert!(scan.is_exact);
    assert_eq!(scan.products.len(), 1);
    assert_eq!(scan.exact[0].kind, ExactKind::Barcode);
}

#[test]
fn exact_matches_come_in_order_code_barcode_sku() {
    let f = fx("order");
    let code = f.field("Drug code", "", CustomFieldType::Text);
    let by_sku = f.product("Cough syrup", "777", &[], "");
    let by_barcode = f.product("Bandage roll", "B-1", &["777"], "");
    let by_code = f.product("Zinc tablets", "Z-1", &[], "");
    f.set(&by_code.id, &code, "777");
    let other = f.product("Antacid gel", "7771", &[], "");
    let r = f.be.scan(&f.ctx, "777").unwrap();
    let ids: Vec<&str> = r.products.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(
        &ids[..4],
        &[
            by_code.id.as_str(),
            by_barcode.id.as_str(),
            by_sku.id.as_str(),
            other.id.as_str()
        ]
    );
    let kinds: Vec<ExactKind> = r.exact.iter().map(|h| h.kind).collect();
    assert_eq!(
        kinds,
        vec![ExactKind::CodeField, ExactKind::Barcode, ExactKind::Sku]
    );
    assert_eq!(r.exact[1].chip, "Barcode 777");
    assert_eq!(r.exact[2].chip, "SKU 777");
    assert!(!r.is_exact);
    // An inactive product is never an exact match.
    let mut p = by_code.clone();
    p.is_active = false;
    f.be.save_product(&f.ctx, p).unwrap();
    let r = f.be.scan(&f.ctx, "777").unwrap();
    assert!(r.products.iter().all(|p| p.id != by_code.id));
    // No code match now: the scanner flow of the barcode comes back.
    assert!(r.is_exact);
    assert_eq!(r.products[0].id, by_barcode.id);
}

/// Review finding search-1 and search-2. In the real data, AMLIP 2.5MG has the SKU 266 and no barcode,
/// so its label prints "266". Atorvastatin 10mg has the drug code 266. A scan of "266" must not give
/// the Atorvastatin as a scanner add: the result is ambiguous, and `scanned()` gives the AMLIP.
#[test]
fn sku_label_that_is_another_drug_code_is_ambiguous() {
    let f = fx("sku266");
    let code = f.field("Drug code", "", CustomFieldType::Text);
    let amlip = f.product("AMLIP 2.5MG TABLET", "266", &[], "");
    let atorva = f.product("Atorvastatin Tablets IP 10mg", "14100", &[], "");
    f.set(&atorva.id, &code, "266");
    let r = f.be.scan(&f.ctx, "266").unwrap();
    let ids: Vec<&str> = r.products.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(&ids[..2], &[atorva.id.as_str(), amlip.id.as_str()]);
    assert!(!r.is_exact);
    assert!(r.is_ambiguous(), "a code hit and a SKU hit of two products");
    assert_eq!(r.scanned().map(|p| p.id.as_str()), Some(amlip.id.as_str()));
    // The same with a barcode that is equal to a drug code.
    let gauze = f.product("Gauze swab", "G-1", &["267"], "");
    let zinc = f.product("Zinc tablets", "Z-1", &[], "");
    f.set(&zinc.id, &code, "267");
    let r = f.be.scan(&f.ctx, "267").unwrap();
    assert!(r.is_ambiguous());
    assert_eq!(r.scanned().map(|p| p.id.as_str()), Some(gauze.id.as_str()));
    // A code hit alone is not ambiguous and is not a scan.
    let r = f.be.scan(&f.ctx, "14100").unwrap();
    assert!(r.is_exact, "SKU 14100 is not a drug code: scanner add");
    assert_eq!(r.scanned().map(|p| p.id.as_str()), Some(atorva.id.as_str()));
    let solo = f.product("Pantoprazole 40mg", "P-40", &[], "");
    f.set(&solo.id, &code, "300");
    let r = f.be.scan(&f.ctx, "300").unwrap();
    assert!(!r.is_ambiguous());
    assert_eq!(r.scanned(), None);
    assert_eq!(r.products[0].id, solo.id);
    // A product whose SKU is equal to its own drug code has one hit only: not ambiguous.
    let same = f.product("Cetirizine 10mg", "400", &[], "");
    f.set(&same.id, &code, "400");
    let r = f.be.scan(&f.ctx, "400").unwrap();
    assert!(!r.is_ambiguous());
    assert_eq!(r.products[0].id, same.id);
}

#[test]
fn scanner_flow_is_unchanged_without_a_code_match() {
    let (f, _code, _) = pharmacy("scanner");
    let soap = f.product("Bath soap", "ABC-1", &["8901234567890"], "");
    let r = f.be.scan(&f.ctx, "2*8901234567890").unwrap();
    assert!(r.is_exact);
    assert_eq!((r.products.len(), r.qty), (1, 2000));
    assert_eq!(r.products[0].id, soap.id);
    let r = f.be.scan(&f.ctx, "abc-1").unwrap();
    assert!(r.is_exact);
    assert_eq!(r.exact[0].kind, ExactKind::Sku);
    // An old SKU that is not a drug code: one product, scanner add.
    let r = f.be.scan(&f.ctx, "14500").unwrap();
    assert!(r.is_exact);
    assert_eq!(r.products[0].name, "Old stock item 0");
    // A scale barcode still gives the weight.
    let onion =
        f.be.save_product(
            &f.ctx,
            Product {
                name: "Onion".into(),
                base_unit: "kg".into(),
                is_weighed: true,
                plu: "123".into(),
                price: 91 * R,
                mrp: 91 * R,
                is_active: true,
                ..Product::default()
            },
        )
        .unwrap();
    let first12 = "210012301250";
    let code = format!(
        "{first12}{}",
        rasidu_core::scan::ean13_check_digit(first12).unwrap()
    );
    let r = f.be.scan(&f.ctx, &code).unwrap();
    assert!(r.is_exact);
    assert_eq!(
        (r.products[0].id.as_str(), r.qty),
        (onion.id.as_str(), 1250)
    );
    // A text that is not digits gives the same result as before.
    for text in ["metformin", "vitamin 145", "2*old stock", "pyrid"] {
        assert_eq!(
            f.be.scan(&f.ctx, text).unwrap(),
            f.mode(text, SearchMode::All),
            "{text}"
        );
        assert!(f.be.scan(&f.ctx, text).unwrap().exact.is_empty(), "{text}");
    }
}

#[test]
fn drug_code_mode_gives_the_exact_code_then_the_codes_that_start_with_the_text() {
    let (f, code, metformin) = pharmacy("drugcode");
    let r = f.mode("145", SearchMode::DrugCode);
    let names: Vec<&str> = r.products.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names[0], metformin.name);
    let expected: Vec<&str> = CODES.iter().map(|c| c.1).collect();
    assert_eq!(&names[1..], &expected[..]);
    assert_eq!(r.exact.len(), 1);
    assert_eq!(r.exact[0].chip, "Drug code 145");
    assert!(!r.is_exact);
    // One character is enough. Shorter codes come first.
    let one = f.names("1", SearchMode::DrugCode);
    assert_eq!(one[0], metformin.name);
    assert_eq!(one.len(), 8);
    // No exact code: only the codes that start with the text, no chip.
    let r = f.mode("14", SearchMode::DrugCode);
    assert_eq!(r.products.len(), 8);
    assert!(r.exact.is_empty());
    let r = f.mode("1455", SearchMode::DrugCode);
    assert_eq!(r.products.len(), 1);
    assert_eq!(r.exact[0].chip, "Drug code 1455");
    // The SKUs 14500 to 14599 and the name "Vitamin 145 Plus" are not codes.
    assert!(f
        .names("145", SearchMode::DrugCode)
        .iter()
        .all(|n| !n.starts_with("Old") && !n.starts_with("Vitamin")));
    // A code with letters: no case.
    let p = f.product("Iron syrup", "IR-1", &[], "");
    f.set(&p.id, &code, "AB12");
    assert_eq!(f.names("ab12", SearchMode::DrugCode), vec!["Iron syrup"]);
    assert_eq!(f.names("ab", SearchMode::DrugCode), vec!["Iron syrup"]);
    // A quantity before the code.
    let r = f.mode("2*145", SearchMode::DrugCode);
    assert_eq!(
        (r.products[0].id.as_str(), r.qty),
        (metformin.id.as_str(), 2000)
    );
    assert!(f.mode("999", SearchMode::DrugCode).products.is_empty());
}

#[test]
fn a_number_code_field_matches_the_canonical_number() {
    let f = fx("number");
    let code = f.field("Drug code", "", CustomFieldType::Number);
    let p = f.product("Metformin 500", "M-1", &[], "");
    f.set(&p.id, &code, "145");
    let r = f.be.scan(&f.ctx, "0145").unwrap();
    assert_eq!(r.products[0].id, p.id);
    assert_eq!(r.exact[0].kind, ExactKind::CodeField);
    assert_eq!(f.mode("145", SearchMode::DrugCode).exact.len(), 1);
    assert_eq!(f.names("14", SearchMode::DrugCode), vec!["Metformin 500"]);
}

#[test]
fn name_mode_searches_the_name_only() {
    let (f, _code, _) = pharmacy("name");
    assert_eq!(f.names("145", SearchMode::Name), vec!["Vitamin 145 Plus"]);
    f.product("Glucose powder", "PARA-9", &[], "Paracetamol");
    f.product("Paracetamol 650", "P-650", &[], "");
    assert_eq!(f.names("para", SearchMode::Name), vec!["Paracetamol 650"]);
    assert_eq!(
        f.names("metf hydro", SearchMode::Name),
        vec!["Metformin Hydrochloride Tablets IP 500mg"]
    );
    assert!(f.names("qqqq", SearchMode::Name).is_empty());
}

#[test]
fn salt_mode_searches_the_generic_name_and_the_salt_field() {
    let f = fx("salt");
    let salt = f.field("Salt name", "", CustomFieldType::Text);
    assert_eq!(salt.key, "custom.salt_name");
    let manufacturer = f.field("Manufacturer", "", CustomFieldType::Text);
    let atorva = f.product("Atorva F tablets", "A-1", &[], "");
    f.set(
        &atorva.id,
        &salt,
        "ATORVASTATIN 10 mg+ FENOFIBRATES 160 mg Tablets",
    );
    f.set(&atorva.id, &manufacturer, "Fenofab Labs");
    let other = f.product("Lipid care", "L-1", &[], "");
    f.set(&other.id, &manufacturer, "Fenofab Labs");
    let calpol = f.product("Calpol 650", "C-1", &[], "Paracetamol");
    let _ = calpol;
    f.product("Fenofibrate leaflet", "F-1", &[], "");
    assert_eq!(
        f.names("fenofib", SearchMode::Salt),
        vec!["Atorva F tablets"]
    );
    assert_eq!(
        f.names("atorv fenof", SearchMode::Salt),
        vec!["Atorva F tablets"]
    );
    assert_eq!(f.names("para", SearchMode::Salt), vec!["Calpol 650"]);
    // A word in the middle of a word is not a match.
    assert!(f.names("statin", SearchMode::Salt).is_empty());
    // The name mode does not find the salt.
    assert!(f.names("atorvastatin", SearchMode::Name).is_empty());
    assert_eq!(f.be.search_fields().unwrap().salt.unwrap().id, salt.id);
}

#[test]
fn salt_field_by_label_when_no_field_has_the_key() {
    let f = fx("saltlabel");
    let salt = f.field("Salt Name", "custom.salt", CustomFieldType::Text);
    let p = f.product("Aten 50", "AT-50", &[], "");
    f.set(&p.id, &salt, "Atenolol 50 mg");
    assert_eq!(
        f.be.search_fields().unwrap().salt.unwrap().key,
        "custom.salt"
    );
    assert_eq!(f.names("atenolol", SearchMode::Salt), vec!["Aten 50"]);
}

#[test]
fn barcode_sku_mode_searches_the_start_of_barcodes_and_skus() {
    let (f, _code, metformin) = pharmacy("barcode");
    f.product("Bath soap", "SOAP-1", &["8901234567890"], "");
    f.product("Soap dish", "DISH-1", &[], "");
    assert_eq!(f.names("890123", SearchMode::BarcodeSku), vec!["Bath soap"]);
    assert_eq!(f.names("soap", SearchMode::BarcodeSku), vec!["Bath soap"]);
    // The text "145": SKUs 14500 to 14599, no drug code and no name.
    let names = f.names("145", SearchMode::BarcodeSku);
    assert_eq!(names.len(), 20);
    assert!(names.iter().all(|n| n.starts_with("Old stock item")));
    // An exact SKU comes first with its chip.
    let r = f.mode("14043", SearchMode::BarcodeSku);
    assert_eq!(r.products[0].id, metformin.id);
    assert_eq!(r.exact[0].chip, "SKU 14043");
    assert!(!r.is_exact);
}

#[test]
fn code_field_setting_automatic_none_and_explicit() {
    let (f, code, metformin) = pharmacy("setting");
    let batch = f.field("Batch code", "", CustomFieldType::Text);
    let expiry = f.field("Launch date", "", CustomFieldType::Date);
    let iron = f.product("Iron syrup", "IR-1", &[], "");
    f.set(&iron.id, &batch, "145");
    // Automatic: the field custom.drug_code.
    assert_eq!(f.be.settings().unwrap().search_code_field, None);
    assert_eq!(f.be.search_fields().unwrap().code.unwrap().id, code.id);
    // None: no Drug code mode, and "145" is an ordinary search.
    f.set_code_setting(Some(""));
    assert!(f.be.search_fields().unwrap().code.is_none());
    assert!(f.mode("145", SearchMode::DrugCode).products.is_empty());
    let r = f.be.scan(&f.ctx, "145").unwrap();
    assert!(r.exact.is_empty());
    assert!(!r.is_exact);
    // Explicit: the batch code field.
    f.set_code_setting(Some(&batch.key));
    assert_eq!(f.be.search_fields().unwrap().code.unwrap().id, batch.id);
    let r = f.be.scan(&f.ctx, "145").unwrap();
    assert_eq!(r.products[0].id, iron.id);
    assert_eq!(r.exact[0].chip, "Batch code 145");
    assert_ne!(r.products[0].id, metformin.id);
    // A date field or an unknown key: no code field.
    f.set_code_setting(Some(&expiry.key));
    assert!(f.be.search_fields().unwrap().code.is_none());
    f.set_code_setting(Some("custom.nothing"));
    assert!(f.be.search_fields().unwrap().code.is_none());
    // An inactive field: no code field.
    f.set_code_setting(None);
    f.be.set_custom_field_active(&f.ctx, &code.id, false)
        .unwrap();
    assert!(f.be.search_fields().unwrap().code.is_none());
    f.be.set_custom_field_active(&f.ctx, &code.id, true)
        .unwrap();
    // Settings JSON from an older version (no key) reads as automatic.
    let json: String = f
        .conn
        .query_row("SELECT value FROM org_setting WHERE id='org'", [], |r| {
            r.get(0)
        })
        .unwrap();
    let mut v: serde_json::Value = serde_json::from_str(&json).unwrap();
    v.as_object_mut().unwrap().remove("search_code_field");
    f.conn
        .execute(
            "UPDATE org_setting SET value=?1 WHERE id='org'",
            params![v.to_string()],
        )
        .unwrap();
    assert_eq!(f.be.settings().unwrap().search_code_field, None);
    assert_eq!(f.be.search_fields().unwrap().code.unwrap().id, code.id);
}

#[test]
fn search_modes_are_fast_with_50k_products_and_a_code_field() {
    let f = fx("speed");
    let code = f.field("Drug code", "", CustomFieldType::Text);
    let salt = f.field("Salt name", "", CustomFieldType::Text);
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
             INSERT INTO product_barcode(id,product_id,barcode,created_at,updated_at) SELECT printf('b%06d',i), printf('p%06d',i), printf('8901%09d',i), '{T}', '{T}' FROM n;
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<50000)
             INSERT INTO product_custom_value(id,product_id,field_id,value,created_at,updated_at)
             SELECT printf('c%06d',i), printf('p%06d',i), '{c}', CAST(i AS TEXT), '{T}', '{T}' FROM n;
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<50000)
             INSERT INTO product_custom_value(id,product_id,field_id,value,created_at,updated_at)
             SELECT printf('s%06d',i), printf('p%06d',i), '{s}',
                    (CASE i%5 WHEN 0 THEN 'METFORMIN 500 mg' WHEN 1 THEN 'ATORVASTATIN 10 mg + FENOFIBRATE 160 mg' WHEN 2 THEN 'PARACETAMOL 650 mg'
                              WHEN 3 THEN 'AMOXICILLIN 500 mg' ELSE 'CETIRIZINE 10 mg' END), '{T}', '{T}' FROM n;
             COMMIT;",
            c = code.id,
            s = salt.id
        ))
        .unwrap();
    let limit_ms: u128 = if cfg!(debug_assertions) { 500 } else { 150 };
    let timed = |label: &str, text: &str, mode: SearchMode, expect: usize| -> ScanResult {
        let start = Instant::now();
        let r = f.be.scan_mode(&f.ctx, text, mode).unwrap();
        let ms = start.elapsed().as_millis();
        println!(
            "50k products with a code field: {label}: {} rows in {ms} ms",
            r.products.len()
        );
        assert_eq!(r.products.len(), expect, "{label}");
        assert!(ms <= limit_ms, "{label} took {ms} ms");
        r
    };
    let r = timed("All '145' (exact code first)", "145", SearchMode::All, 20);
    assert_eq!(r.products[0].id, "p000145");
    assert_eq!(r.exact[0].chip, "Drug code 145");
    let r = timed(
        "All '49999' (exact code, 1 prefix)",
        "49999",
        SearchMode::All,
        1,
    );
    assert_eq!(r.products[0].id, "p049999");
    let r = timed("All barcode scan", "8901000049999", SearchMode::All, 1);
    assert!(r.is_exact);
    timed("All 'para'", "para", SearchMode::All, 20);
    let r = timed(
        "Drug code '1' (11,111 matches)",
        "1",
        SearchMode::DrugCode,
        20,
    );
    assert_eq!(r.products[0].id, "p000001");
    let r = timed("Drug code '145'", "145", SearchMode::DrugCode, 20);
    assert_eq!(r.products[0].id, "p000145");
    timed("Drug code no match", "99999", SearchMode::DrugCode, 0);
    timed("Name 'para'", "para", SearchMode::Name, 20);
    timed("Name 'rice gold'", "rice gold", SearchMode::Name, 20);
    timed(
        "Salt 'acetam' (generic name)",
        "acetam",
        SearchMode::Salt,
        20,
    );
    timed(
        "Salt 'fenofib' (salt field, 10,000 matches)",
        "fenofib",
        SearchMode::Salt,
        20,
    );
    timed("Salt 'met 500'", "met 500", SearchMode::Salt, 20);
    timed("Salt no match", "qqqq", SearchMode::Salt, 0);
    timed(
        "Barcode/SKU 'SKU0499'",
        "SKU0499",
        SearchMode::BarcodeSku,
        20,
    );
    timed(
        "Barcode/SKU '89010000499'",
        "89010000499",
        SearchMode::BarcodeSku,
        20,
    );
    timed("Barcode/SKU no match", "qqqq", SearchMode::BarcodeSku, 0);
}

/// Manual check against a COPY of a real shop database. Set `RASIDU_SEED_COPY` to the path of the copy
/// (never the original file: the open can migrate it). Run:
/// `RASIDU_SEED_COPY=/path/copy.db cargo test -p rasidu-store --test search_modes -- --ignored --nocapture`
#[test]
#[ignore]
fn seed_copy_145_gives_drug_code_145_first() {
    let Ok(path) = std::env::var("RASIDU_SEED_COPY") else {
        println!("RASIDU_SEED_COPY is not set");
        return;
    };
    let be = SqliteBackend::open(std::path::Path::new(&path)).unwrap();
    let store = be.stores().unwrap().remove(0);
    let ctx = Ctx {
        user_id: String::new(),
        store_id: store.id,
        register_id: None,
    };
    let fields = be.search_fields().unwrap();
    println!("code field: {:?}", fields.code.as_ref().map(|f| &f.key));
    println!("salt field: {:?}", fields.salt.as_ref().map(|f| &f.key));
    for (text, mode) in [
        ("145", SearchMode::All),
        ("145", SearchMode::DrugCode),
        ("145", SearchMode::Name),
        ("metfor", SearchMode::Salt),
        ("1404", SearchMode::BarcodeSku),
    ] {
        let start = Instant::now();
        let r = be.scan_mode(&ctx, text, mode).unwrap();
        println!(
            "{mode:?} '{text}': {} rows in {} ms, exact {:?}",
            r.products.len(),
            start.elapsed().as_millis(),
            r.exact.iter().map(|h| h.chip.as_str()).collect::<Vec<_>>()
        );
        for p in r.products.iter().take(5) {
            println!("   {} | SKU {}", p.name, p.sku);
        }
    }
    let r = be.scan(&ctx, "145").unwrap();
    assert_eq!(r.products[0].sku, "14043");
    assert!(r.products[0].name.starts_with("Metformin"));
    assert_eq!(r.exact[0].chip, "Drug code 145");
    // Review finding search-1: the SKU 266 (AMLIP 2.5MG) is the drug code of Atorvastatin 10mg.
    let r = be.scan(&ctx, "266").unwrap();
    println!(
        "All '266': ambiguous {}, scanned {:?}, exact {:?}",
        r.is_ambiguous(),
        r.scanned().map(|p| p.name.as_str()),
        r.exact.iter().map(|h| h.chip.as_str()).collect::<Vec<_>>()
    );
    assert!(r.is_ambiguous());
    assert_eq!(r.scanned().map(|p| p.sku.as_str()), Some("266"));
}
