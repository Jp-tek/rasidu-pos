//! Owner: agent S1. Onboarding, login, settings, stores, registers, and users.
use crate::db::{self, audit, internal, new_id, now, opt, query_all, require_perm, Db};
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::{Algorithm, Argon2, Params, Version};
use rasidu_api::*;
use rasidu_core::perm;
use rusqlite::{params, Connection};

fn hasher() -> ApiResult<Argon2<'static>> {
    // Debug builds use a low cost so the tests are fast. The hash text holds its parameters.
    let p = if cfg!(debug_assertions) {
        Params::new(64, 1, 1, None)
    } else {
        Params::new(19_456, 2, 1, None)
    };
    Ok(Argon2::new(
        Algorithm::Argon2id,
        Version::V0x13,
        p.map_err(internal)?,
    ))
}

/// Makes an argon2 hash of a password or PIN.
pub(crate) fn hash_secret(secret: &str) -> ApiResult<String> {
    let salt = SaltString::encode_b64(uuid::Uuid::new_v4().as_bytes()).map_err(internal)?;
    Ok(hasher()?
        .hash_password(secret.as_bytes(), &salt)
        .map_err(internal)?
        .to_string())
}

/// Checks a secret against a stored hash. An empty or bad hash gives false.
pub(crate) fn verify_secret(hash: &str, secret: &str) -> bool {
    match PasswordHash::new(hash) {
        Ok(parsed) => Argon2::default()
            .verify_password(secret.as_bytes(), &parsed)
            .is_ok(),
        Err(_) => false,
    }
}

fn load_user(conn: &Connection, id: &str) -> ApiResult<User> {
    let row = opt(conn.query_row(
        "SELECT id,name,username,role,pin_hash<>'',is_active FROM user WHERE id=?1",
        [id],
        |r| {
            Ok(User {
                id: r.get(0)?,
                name: r.get(1)?,
                username: r.get(2)?,
                role: perm::parse_role(&r.get::<_, String>(3)?),
                store_ids: Vec::new(),
                has_pin: r.get(4)?,
                is_active: r.get(5)?,
            })
        },
    ))?;
    let mut user = row.ok_or_else(|| ApiError::NotFound(format!("user {id}")))?;
    user.store_ids = query_all(
        conn,
        "SELECT store_id FROM user_store WHERE user_id=?1 ORDER BY created_at",
        [id],
        |r| r.get(0),
    )?;
    Ok(user)
}

fn session(user: User) -> Session {
    let permissions = perm::permissions(user.role)
        .iter()
        .map(|p| p.to_string())
        .collect();
    Session { user, permissions }
}

pub(crate) fn is_onboarded(db: &Db) -> ApiResult<bool> {
    db.with_conn(|c| {
        c.query_row(
            "SELECT EXISTS(SELECT 1 FROM org_setting WHERE id='org')",
            [],
            |r| r.get(0),
        )
        .map_err(internal)
    })
}

fn profile_flags(profile: BusinessProfile) -> FeatureFlags {
    match profile {
        BusinessProfile::General => FeatureFlags {
            mrp_enforced: true,
            ..FeatureFlags::default()
        },
        BusinessProfile::Grocery => FeatureFlags {
            expiry_tracking: true,
            weighed_items: true,
            pack_unit_conversion: true,
            mrp_enforced: true,
            ..FeatureFlags::default()
        },
        BusinessProfile::Pharmacy => FeatureFlags {
            batch_tracking: true,
            expiry_tracking: true,
            weighed_items: false,
            pack_unit_conversion: true,
            prescription_control: true,
            mrp_enforced: true,
        },
    }
}

fn valid_pin(pin: &str) -> bool {
    (4..=6).contains(&pin.len()) && pin.chars().all(|c| c.is_ascii_digit())
}

pub(crate) fn onboard(db: &Db, input: OnboardingInput) -> ApiResult<Session> {
    if input.org_name.trim().is_empty() || input.store.name.trim().is_empty() {
        return Err(ApiError::Validation(
            "Enter the business name and the store name.".into(),
        ));
    }
    if input.owner_username.trim().is_empty() || input.owner_password.len() < 4 {
        return Err(ApiError::Validation(
            "Enter a user name and a password of 4 characters or more.".into(),
        ));
    }
    if !input.owner_pin.is_empty() && !valid_pin(&input.owner_pin) {
        return Err(ApiError::Validation(
            "The PIN must have 4 to 6 digits.".into(),
        ));
    }
    let password_hash = hash_secret(&input.owner_password)?;
    let pin_hash = if input.owner_pin.is_empty() {
        String::new()
    } else {
        hash_secret(&input.owner_pin)?
    };
    db.with_tx(|tx| {
        let exists: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM org_setting WHERE id='org')", [], |r| r.get(0)).map_err(internal)?;
        if exists {
            return Err(ApiError::Conflict("The application is already set up.".into()));
        }
        let at = now();
        let settings = OrgSettings {
            org_name: input.org_name.trim().to_string(),
            profile: input.profile,
            flags: profile_flags(input.profile),
            currency_code: "INR".into(),
            timezone: "Asia/Kolkata".into(),
            fy_start_month: 4,
            rounding_step_micros: MICROS_PER_RUPEE,
            is_composition: false,
            hsn_digits: 4,
            near_expiry_days: if input.profile == BusinessProfile::Pharmacy { 90 } else { 30 },
            cashier_discount_limit_bps: 500,
            allow_negative_stock: false,
            shift_variance_threshold_micros: 100 * MICROS_PER_RUPEE,
            receipt_header: String::new(),
            receipt_footer: "Thank you. Visit again.".into(),
            upi_vpa: String::new(),
            color_scheme: "system".into(),
            search_code_field: None,
            start_in_pack_unit: false,
            search_hidden_modes: Vec::new(),
        };
        let json = serde_json::to_string(&settings).map_err(internal)?;
        tx.execute("INSERT INTO org_setting(id,value,created_at,updated_at) VALUES('org',?1,?2,?2)", params![json, at]).map_err(internal)?;

        let mut store = input.store.clone();
        if store.id.is_empty() {
            store.id = new_id();
        }
        if store.bill_prefix.trim().is_empty() {
            store.bill_prefix = store.name.chars().filter(|c| c.is_ascii_alphanumeric()).take(3).collect::<String>().to_uppercase();
        }
        store.is_active = true;
        write_store(tx, &store, true)?;
        let register_id = new_id();
        tx.execute(
            "INSERT INTO register(id,store_id,name,is_active,created_at,updated_at) VALUES(?1,?2,'Counter 1',1,?3,?3)",
            params![register_id, store.id, at],
        )
        .map_err(internal)?;
        let user_id = new_id();
        tx.execute(
            "INSERT INTO user(id,name,username,password_hash,pin_hash,role,is_active,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,'Owner',1,?6,?6)",
            params![user_id, input.owner_name.trim(), input.owner_username.trim(), password_hash, pin_hash, at],
        )
        .map_err(internal)?;
        tx.execute(
            "INSERT INTO user_store(id,user_id,store_id,created_at,updated_at) VALUES(?1,?2,?3,?4,?4)",
            params![new_id(), user_id, store.id, at],
        )
        .map_err(internal)?;
        for (name, bps) in [("GST 0%", 0), ("GST 5%", 500), ("GST 18%", 1800), ("GST 40%", 4000)] {
            tx.execute(
                "INSERT INTO tax_rate(id,name,rate_bps,cess_bps,is_active,created_at,updated_at) VALUES(?1,?2,?3,0,1,?4,?4)",
                params![new_id(), name, bps, at],
            )
            .map_err(internal)?;
        }
        for unit in ["pcs", "kg", "g", "l", "ml", "tab", "strip", "box", "pack"] {
            tx.execute("INSERT INTO unit(id,name,created_at,updated_at) VALUES(?1,?2,?3,?3)", params![new_id(), unit, at]).map_err(internal)?;
        }
        let ctx = Ctx { user_id: user_id.clone(), store_id: store.id.clone(), register_id: Some(register_id) };
        if input.load_demo_data {
            load_demo_data(tx, &ctx, &settings)?;
        }
        audit(tx, &ctx, "org", "org", "onboard", "", &json)?;
        Ok(session(load_user(tx, &user_id)?))
    })
}

/// Demo row: name, price in rupees, GST bps, unit, is weighed, schedule, barcode, generic name.
type DemoRow = (
    &'static str,
    i64,
    u32,
    &'static str,
    bool,
    &'static str,
    &'static str,
    &'static str,
);

const DEMO_GENERAL: &[DemoRow] = &[
    (
        "Ball Pen Blue",
        10,
        1800,
        "pcs",
        false,
        "",
        "8901000000011",
        "",
    ),
    (
        "Notebook 200 Pages",
        60,
        1800,
        "pcs",
        false,
        "",
        "8901000000028",
        "",
    ),
    (
        "Bath Soap 100 g",
        35,
        1800,
        "pcs",
        false,
        "",
        "8901000000035",
        "",
    ),
    (
        "Toothpaste 150 g",
        95,
        1800,
        "pcs",
        false,
        "",
        "8901000000042",
        "",
    ),
    (
        "Shampoo 180 ml",
        180,
        1800,
        "pcs",
        false,
        "",
        "8901000000059",
        "",
    ),
    (
        "Hand Wash 200 ml",
        99,
        1800,
        "pcs",
        false,
        "",
        "8901000000066",
        "",
    ),
    (
        "Battery AA Pack of 4",
        120,
        1800,
        "pack",
        false,
        "",
        "8901000000073",
        "",
    ),
    (
        "LED Bulb 9 W",
        110,
        1800,
        "pcs",
        false,
        "",
        "8901000000080",
        "",
    ),
    (
        "Detergent Powder 1 kg",
        140,
        1800,
        "pcs",
        false,
        "",
        "8901000000097",
        "",
    ),
    (
        "Dish Wash Bar",
        20,
        1800,
        "pcs",
        false,
        "",
        "8901000000103",
        "",
    ),
];
const DEMO_GROCERY: &[DemoRow] = &[
    ("Sona Masoori Rice", 62, 0, "kg", true, "", "", ""),
    ("Toor Dal", 160, 0, "kg", true, "", "", ""),
    ("Sugar", 46, 0, "kg", true, "", "", ""),
    ("Onion", 40, 0, "kg", true, "", "", ""),
    ("Potato", 32, 0, "kg", true, "", "", ""),
    ("Tomato", 30, 0, "kg", true, "", "", ""),
    (
        "Sunflower Oil 1 l",
        155,
        500,
        "pcs",
        false,
        "",
        "8902000000010",
        "",
    ),
    (
        "Wheat Atta 5 kg",
        260,
        0,
        "pcs",
        false,
        "",
        "8902000000027",
        "",
    ),
    ("Salt 1 kg", 28, 0, "pcs", false, "", "8902000000034", ""),
    ("Tea 250 g", 140, 500, "pcs", false, "", "8902000000041", ""),
    ("Milk 500 ml", 30, 0, "pcs", false, "", "8902000000058", ""),
    (
        "Butter 100 g",
        60,
        500,
        "pcs",
        false,
        "",
        "8902000000065",
        "",
    ),
    (
        "Biscuits 100 g",
        20,
        500,
        "pcs",
        false,
        "",
        "8902000000072",
        "",
    ),
    (
        "Instant Noodles 70 g",
        14,
        500,
        "pcs",
        false,
        "",
        "8902000000089",
        "",
    ),
    (
        "Cola 750 ml",
        45,
        4000,
        "pcs",
        false,
        "",
        "8902000000096",
        "",
    ),
    (
        "Turmeric Powder 100 g",
        38,
        500,
        "pcs",
        false,
        "",
        "8902000000102",
        "",
    ),
    (
        "Ghee 500 ml",
        340,
        500,
        "pcs",
        false,
        "",
        "8902000000119",
        "",
    ),
    (
        "Namkeen 200 g",
        55,
        500,
        "pcs",
        false,
        "",
        "8902000000126",
        "",
    ),
    ("Jaggery", 70, 0, "kg", true, "", "", ""),
    ("Groundnut", 150, 0, "kg", true, "", "", ""),
];
const DEMO_PHARMACY: &[DemoRow] = &[
    (
        "Paracetamol 500 mg",
        2,
        500,
        "tab",
        false,
        "",
        "8903000000019",
        "Paracetamol",
    ),
    (
        "Cetirizine 10 mg",
        3,
        500,
        "tab",
        false,
        "",
        "8903000000026",
        "Cetirizine",
    ),
    (
        "Amoxicillin 500 mg",
        8,
        500,
        "tab",
        false,
        "H",
        "8903000000033",
        "Amoxicillin",
    ),
    (
        "Azithromycin 500 mg",
        24,
        500,
        "tab",
        false,
        "H",
        "8903000000040",
        "Azithromycin",
    ),
    (
        "Pantoprazole 40 mg",
        9,
        500,
        "tab",
        false,
        "H",
        "8903000000057",
        "Pantoprazole",
    ),
    (
        "Metformin 500 mg",
        3,
        500,
        "tab",
        false,
        "H",
        "8903000000064",
        "Metformin",
    ),
    (
        "Amlodipine 5 mg",
        4,
        500,
        "tab",
        false,
        "H",
        "8903000000071",
        "Amlodipine",
    ),
    (
        "Atorvastatin 10 mg",
        7,
        500,
        "tab",
        false,
        "H",
        "8903000000088",
        "Atorvastatin",
    ),
    (
        "Alprazolam 0.25 mg",
        3,
        500,
        "tab",
        false,
        "H1",
        "8903000000095",
        "Alprazolam",
    ),
    (
        "Tramadol 50 mg",
        9,
        500,
        "tab",
        false,
        "H1",
        "8903000000101",
        "Tramadol",
    ),
    (
        "ORS Sachet",
        22,
        500,
        "pcs",
        false,
        "",
        "8903000000118",
        "Oral Rehydration Salts",
    ),
    (
        "Cough Syrup 100 ml",
        110,
        500,
        "pcs",
        false,
        "",
        "8903000000125",
        "Dextromethorphan",
    ),
    (
        "Vitamin C 500 mg",
        3,
        500,
        "tab",
        false,
        "",
        "8903000000132",
        "Ascorbic Acid",
    ),
    (
        "Antiseptic Liquid 100 ml",
        75,
        1800,
        "pcs",
        false,
        "",
        "8903000000149",
        "Chloroxylenol",
    ),
    (
        "Bandage Roll",
        30,
        500,
        "pcs",
        false,
        "",
        "8903000000156",
        "",
    ),
    (
        "Digital Thermometer",
        220,
        500,
        "pcs",
        false,
        "",
        "8903000000163",
        "",
    ),
    (
        "Ibuprofen 400 mg",
        2,
        500,
        "tab",
        false,
        "",
        "8903000000170",
        "Ibuprofen",
    ),
    (
        "Insulin Injection 10 ml",
        160,
        500,
        "pcs",
        false,
        "H",
        "8903000000187",
        "Human Insulin",
    ),
    (
        "Eye Drops 10 ml",
        85,
        500,
        "pcs",
        false,
        "H",
        "8903000000194",
        "Moxifloxacin",
    ),
    (
        "Pain Relief Gel 30 g",
        120,
        500,
        "pcs",
        false,
        "",
        "8903000000200",
        "Diclofenac",
    ),
];

fn load_demo_data(tx: &Connection, ctx: &Ctx, settings: &OrgSettings) -> ApiResult<()> {
    let at = now();
    let today = db::local_date(&settings.timezone);
    let next_year: i32 = today
        .get(..4)
        .and_then(|y| y.parse::<i32>().ok())
        .unwrap_or(2026)
        + 1;
    let expiry = format!("{next_year}{}", today.get(4..).unwrap_or("-12-31"));
    let (rows, category): (&[DemoRow], &str) = match settings.profile {
        BusinessProfile::General => (&[], "General"),
        BusinessProfile::Grocery => (DEMO_GROCERY, "Grocery"),
        BusinessProfile::Pharmacy => (DEMO_PHARMACY, "Medicines"),
    };
    let mut plu = 100;
    for (rows, category) in [(rows, category), (DEMO_GENERAL, "General")] {
        if rows.is_empty() {
            continue;
        }
        for &(name, rupees, rate_bps, unit, is_weighed, schedule, barcode, generic) in rows {
            let (hsn, brand, group) = demo_meta(name, unit, category);
            let category_id = demo_named_row(tx, "category", group, &at)?;
            let brand_id = if brand.is_empty() {
                None
            } else {
                Some(demo_named_row(tx, "brand", brand, &at)?)
            };
            let tax_rate_id: Option<String> = opt(tx.query_row(
                "SELECT id FROM tax_rate WHERE rate_bps=?1 AND cess_bps=0 LIMIT 1",
                [rate_bps],
                |r| r.get(0),
            ))?;
            let product_id = new_id();
            let price = rupees * MICROS_PER_RUPEE;
            plu += 1;
            // Packed goods have an MRP above the selling price. Loose weighed goods have no separate MRP.
            let mrp = if is_weighed {
                price
            } else {
                let percent = [5, 8, 10, 12, 15][plu as usize % 5];
                (rupees + (rupees * percent + 99) / 100) * MICROS_PER_RUPEE
            };
            tx.execute(
                "INSERT INTO product(id,name,sku,category_id,hsn,tax_rate_id,base_unit,mrp,price,is_weighed,plu,reorder_level,schedule,generic_name,is_active,created_at,updated_at,brand_id,manufacturer)
                 VALUES(?1,?2,?3,?4,?13,?5,?6,?14,?7,?8,?9,10000,?10,?11,1,?12,?12,?15,?16)",
                params![product_id, name, format!("D{plu}"), category_id, tax_rate_id, unit, price, is_weighed,
                    if is_weighed { format!("{plu:05}") } else { String::new() }, schedule, generic, at, hsn, mrp, brand_id,
                    if category == "Medicines" { brand } else { "" }],
            )
            .map_err(internal)?;
            if !barcode.is_empty() {
                tx.execute(
                    "INSERT INTO product_barcode(id,product_id,barcode,created_at,updated_at) VALUES(?1,?2,?3,?4,?4)",
                    params![new_id(), product_id, barcode, at],
                )
                .map_err(internal)?;
            }
            if unit == "tab" {
                tx.execute(
                    "INSERT INTO product_conversion(id,product_id,unit,base_qty,created_at,updated_at) VALUES(?1,?2,'strip',10000,?3,?3)",
                    params![new_id(), product_id, at],
                )
                .map_err(internal)?;
            }
            let tracked = settings.flags.expiry_tracking && !is_weighed && category != "General";
            let lot_id = new_id();
            let cost =
                rasidu_core::money::mul_div_round(price, 8_000, 10_000 + i64::from(rate_bps));
            tx.execute(
                "INSERT INTO lot(id,store_id,product_id,batch_no,expiry,cost,mrp,price,qty,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?9,?7,0,?8,?8)",
                params![lot_id, ctx.store_id, product_id, if tracked { "B001" } else { "" }, if tracked { expiry.as_str() } else { "" }, cost, price, at, mrp],
            )
            .map_err(internal)?;
            db::move_stock(
                tx,
                ctx,
                &lot_id,
                100_000,
                "OPENING",
                "",
                "DEMO",
                "Demo data",
            )?;
        }
    }
    crate::locations::seed_demo(tx, &ctx.store_id, settings.profile)
}

/// Finds or makes a category or a brand by name. Returns the id.
fn demo_named_row(tx: &Connection, table: &str, name: &str, at: &str) -> ApiResult<String> {
    let found: Option<String> = opt(tx.query_row(
        &format!("SELECT id FROM {table} WHERE name=?1"),
        [name],
        |r| r.get(0),
    ))?;
    if let Some(id) = found {
        return Ok(id);
    }
    let id = new_id();
    tx.execute(
        &format!("INSERT INTO {table}(id,name,created_at,updated_at) VALUES(?1,?2,?3,?3)"),
        params![id, name, at],
    )
    .map_err(internal)?;
    Ok(id)
}

/// HSN code, brand, and category of a demo product. `list` is the name of the demo list.
fn demo_meta(name: &str, unit: &str, list: &str) -> (&'static str, &'static str, &'static str) {
    let has = |words: &[&str]| words.iter().any(|w| name.contains(w));
    match list {
        "Medicines" => {
            if unit == "tab" {
                let brand = ["Medwell", "Aarogya Labs", "Jeevan Pharma"][name.len() % 3];
                ("3004", brand, "Tablets")
            } else if has(&["Thermometer"]) {
                ("9025", "Medwell", "Devices")
            } else if has(&["Bandage"]) {
                ("3005", "Jeevan Pharma", "First aid")
            } else if has(&["Antiseptic"]) {
                ("3808", "Jeevan Pharma", "First aid")
            } else if has(&["Gel"]) {
                ("3004", "Medwell", "First aid")
            } else if has(&["Insulin"]) {
                ("3004", "Aarogya Labs", "Injections")
            } else {
                ("3004", "Aarogya Labs", "Syrups and drops")
            }
        }
        "Grocery" => {
            if has(&["Onion", "Potato", "Tomato"]) {
                (
                    if has(&["Onion"]) {
                        "0703"
                    } else if has(&["Potato"]) {
                        "0701"
                    } else {
                        "0702"
                    },
                    "",
                    "Vegetables",
                )
            } else if has(&["Milk", "Butter", "Ghee"]) {
                (
                    if has(&["Milk"]) { "0401" } else { "0405" },
                    "Gokul Dairy",
                    "Dairy",
                )
            } else if has(&["Biscuits", "Noodles", "Namkeen"]) {
                (
                    if has(&["Biscuits"]) {
                        "1905"
                    } else if has(&["Noodles"]) {
                        "1902"
                    } else {
                        "2106"
                    },
                    "Swad",
                    "Snacks",
                )
            } else if has(&["Cola"]) {
                ("2202", "Fizzo", "Drinks")
            } else if has(&["Tea"]) {
                ("0902", "Chai Bagan", "Drinks")
            } else if has(&["Turmeric"]) {
                ("0910", "Dhanya", "Spices")
            } else if has(&["Oil"]) {
                ("1512", "Dhanya", "Staples")
            } else if has(&["Atta"]) {
                ("1101", "Dhanya", "Staples")
            } else if has(&["Salt"]) {
                ("2501", "Dhanya", "Staples")
            } else if has(&["Rice"]) {
                ("1006", "", "Staples")
            } else if has(&["Dal"]) {
                ("0713", "", "Staples")
            } else if has(&["Groundnut"]) {
                ("1202", "", "Staples")
            } else {
                ("1701", "", "Staples")
            }
        }
        _ => {
            if has(&["Pen"]) {
                ("9608", "Likho", "Stationery")
            } else if has(&["Notebook"]) {
                ("4820", "Likho", "Stationery")
            } else if has(&["Toothpaste"]) {
                ("3306", "Nirmal Care", "Personal care")
            } else if has(&["Shampoo"]) {
                ("3305", "Nirmal Care", "Personal care")
            } else if has(&["Bath Soap", "Hand Wash"]) {
                ("3401", "Nirmal Care", "Personal care")
            } else if has(&["Battery"]) {
                ("8506", "Urja", "Electricals")
            } else if has(&["Bulb"]) {
                ("8539", "Urja", "Electricals")
            } else if has(&["Detergent"]) {
                ("3402", "Swachh Home", "Home care")
            } else {
                ("3401", "Swachh Home", "Home care")
            }
        }
    }
}

fn active_user_by(
    conn: &Connection,
    column: &str,
    value: &str,
) -> ApiResult<Option<(String, String, String)>> {
    let sql =
        format!("SELECT id,password_hash,pin_hash FROM user WHERE {column}=?1 AND is_active=1");
    opt(conn.query_row(&sql, [value], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))))
}

pub(crate) fn login(db: &Db, username: &str, password: &str) -> ApiResult<Session> {
    db.with_conn(|c| {
        let row = active_user_by(c, "username", username.trim())?;
        match row {
            Some((id, hash, _)) if verify_secret(&hash, password) => {
                Ok(session(load_user(c, &id)?))
            }
            _ => Err(ApiError::PermissionDenied(
                "Wrong user name or password.".into(),
            )),
        }
    })
}

pub(crate) fn login_pin(db: &Db, user_id: &Id, pin: &str) -> ApiResult<Session> {
    db.with_conn(|c| {
        let row = active_user_by(c, "id", user_id)?;
        match row {
            Some((id, _, pin_hash)) if !pin_hash.is_empty() && verify_secret(&pin_hash, pin) => {
                Ok(session(load_user(c, &id)?))
            }
            _ => Err(ApiError::PermissionDenied("Wrong PIN.".into())),
        }
    })
}

pub(crate) fn verify_manager_pin(db: &Db, store_id: &Id, pin: &str) -> ApiResult<User> {
    db.with_conn(|c| {
        let candidates: Vec<(String, String)> = query_all(
            c,
            "SELECT u.id,u.pin_hash FROM user u WHERE u.is_active=1 AND u.pin_hash<>'' AND u.role IN ('Owner','Manager')
             AND (u.role='Owner' OR EXISTS(SELECT 1 FROM user_store us WHERE us.user_id=u.id AND us.store_id=?1))",
            [store_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        for (id, hash) in candidates {
            if verify_secret(&hash, pin) {
                return load_user(c, &id);
            }
        }
        Err(ApiError::PermissionDenied("Wrong manager PIN.".into()))
    })
}

pub(crate) fn settings(db: &Db) -> ApiResult<OrgSettings> {
    db.with_conn(|c| db::org_settings(c))
}

pub(crate) fn save_settings(db: &Db, ctx: &Ctx, settings: OrgSettings) -> ApiResult<()> {
    if settings.org_name.trim().is_empty() {
        return Err(ApiError::Validation("Enter the business name.".into()));
    }
    if !(1..=12).contains(&settings.fy_start_month)
        || settings.rounding_step_micros < 0
        || settings.cashier_discount_limit_bps > 10_000
    {
        return Err(ApiError::Validation(
            "A setting value is out of range.".into(),
        ));
    }
    if db::tz_offset_minutes(&settings.timezone).is_none() {
        return Err(ApiError::Validation(
            "This timezone is not supported. Use Asia/Kolkata, UTC, or a fixed offset such as +05:30.".into(),
        ));
    }
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::ADMIN_MANAGE)?;
        let before: String = tx
            .query_row("SELECT value FROM org_setting WHERE id='org'", [], |r| {
                r.get(0)
            })
            .map_err(internal)?;
        let after = serde_json::to_string(&settings).map_err(internal)?;
        tx.execute(
            "UPDATE org_setting SET value=?1, updated_at=?2 WHERE id='org'",
            params![after, now()],
        )
        .map_err(internal)?;
        audit(tx, ctx, "org", "org", "update", &before, &after)
    })
}

pub(crate) fn store_from_row(r: &rusqlite::Row) -> rusqlite::Result<Store> {
    Ok(Store {
        id: r.get(0)?,
        name: r.get(1)?,
        address: r.get(2)?,
        state_code: r.get(3)?,
        gstin: r.get(4)?,
        drug_licence_nos: r.get(5)?,
        phone: r.get(6)?,
        bill_prefix: r.get(7)?,
        is_active: r.get(8)?,
    })
}
pub(crate) const STORE_COLS: &str =
    "id,name,address,state_code,gstin,drug_licence_nos,phone,bill_prefix,is_active";

pub(crate) fn load_store(conn: &Connection, id: &str) -> ApiResult<Store> {
    opt(conn.query_row(
        &format!("SELECT {STORE_COLS} FROM store WHERE id=?1"),
        [id],
        store_from_row,
    ))?
    .ok_or_else(|| ApiError::NotFound(format!("store {id}")))
}

fn write_store(tx: &Connection, s: &Store, is_new: bool) -> ApiResult<()> {
    let at = now();
    let p = params![
        s.id,
        s.name.trim(),
        s.address,
        s.state_code.trim(),
        s.gstin.trim(),
        s.drug_licence_nos,
        s.phone,
        s.bill_prefix.trim(),
        s.is_active,
        at
    ];
    let sql = if is_new {
        "INSERT INTO store(id,name,address,state_code,gstin,drug_licence_nos,phone,bill_prefix,is_active,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?10)"
    } else {
        "UPDATE store SET name=?2,address=?3,state_code=?4,gstin=?5,drug_licence_nos=?6,phone=?7,bill_prefix=?8,is_active=?9,updated_at=?10 WHERE id=?1"
    };
    tx.execute(sql, p).map_err(internal)?;
    Ok(())
}

pub(crate) fn stores(db: &Db) -> ApiResult<Vec<Store>> {
    db.with_conn(|c| {
        query_all(
            c,
            &format!("SELECT {STORE_COLS} FROM store ORDER BY created_at"),
            [],
            store_from_row,
        )
    })
}

pub(crate) fn save_store(db: &Db, ctx: &Ctx, mut store: Store) -> ApiResult<Store> {
    if store.name.trim().is_empty() {
        return Err(ApiError::Validation("Enter the store name.".into()));
    }
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::ADMIN_MANAGE)?;
        let before = if store.id.is_empty() { None } else { load_store(tx, &store.id).ok() };
        if store.id.is_empty() {
            store.id = new_id();
        }
        write_store(tx, &store, before.is_none())?;
        if before.is_none() {
            tx.execute(
                "INSERT INTO register(id,store_id,name,is_active,created_at,updated_at) VALUES(?1,?2,'Counter 1',1,?3,?3)",
                params![new_id(), store.id, now()],
            )
            .map_err(internal)?;
        }
        let after = load_store(tx, &store.id)?;
        let action = if before.is_some() { "update" } else { "create" };
        audit(tx, ctx, "store", &after.id, action, &before.map(|b| serde_json::to_string(&b).unwrap_or_default()).unwrap_or_default(), &serde_json::to_string(&after).map_err(internal)?)?;
        Ok(after)
    })
}

pub(crate) fn registers(db: &Db, store_id: &Id) -> ApiResult<Vec<Register>> {
    db.with_conn(|c| {
        query_all(
            c,
            "SELECT id,store_id,name,is_active FROM register WHERE store_id=?1 ORDER BY created_at",
            [store_id],
            |r| {
                Ok(Register {
                    id: r.get(0)?,
                    store_id: r.get(1)?,
                    name: r.get(2)?,
                    is_active: r.get(3)?,
                })
            },
        )
    })
}

pub(crate) fn save_register(db: &Db, ctx: &Ctx, mut register: Register) -> ApiResult<Register> {
    if register.name.trim().is_empty() || register.store_id.is_empty() {
        return Err(ApiError::Validation(
            "Enter the register name and the store.".into(),
        ));
    }
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::ADMIN_MANAGE)?;
        load_store(tx, &register.store_id)?;
        let at = now();
        let exists = !register.id.is_empty()
            && tx.query_row("SELECT EXISTS(SELECT 1 FROM register WHERE id=?1)", [&register.id], |r| r.get::<_, bool>(0)).map_err(internal)?;
        if register.id.is_empty() {
            register.id = new_id();
        }
        if exists {
            tx.execute("UPDATE register SET name=?2,is_active=?3,updated_at=?4 WHERE id=?1", params![register.id, register.name.trim(), register.is_active, at])
                .map_err(internal)?;
        } else {
            tx.execute(
                "INSERT INTO register(id,store_id,name,is_active,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?5)",
                params![register.id, register.store_id, register.name.trim(), register.is_active, at],
            )
            .map_err(internal)?;
        }
        audit(tx, ctx, "register", &register.id, if exists { "update" } else { "create" }, "", &serde_json::to_string(&register).map_err(internal)?)?;
        Ok(register)
    })
}

pub(crate) fn users(db: &Db) -> ApiResult<Vec<User>> {
    db.with_conn(|c| {
        let ids: Vec<String> = query_all(c, "SELECT id FROM user ORDER BY created_at", [], |r| {
            r.get(0)
        })?;
        ids.iter().map(|id| load_user(c, id)).collect()
    })
}

pub(crate) fn save_user(db: &Db, ctx: &Ctx, input: UserInput) -> ApiResult<User> {
    if input.name.trim().is_empty() || input.username.trim().is_empty() {
        return Err(ApiError::Validation(
            "Enter the name and the user name.".into(),
        ));
    }
    if let Some(p) = &input.password {
        if p.len() < 4 {
            return Err(ApiError::Validation(
                "The password must have 4 characters or more.".into(),
            ));
        }
    }
    if let Some(p) = &input.pin {
        if !p.is_empty() && !valid_pin(p) {
            return Err(ApiError::Validation(
                "The PIN must have 4 to 6 digits.".into(),
            ));
        }
    }
    let password_hash = input.password.as_deref().map(hash_secret).transpose()?;
    let pin_hash = match input.pin.as_deref() {
        Some("") => Some(String::new()),
        Some(p) => Some(hash_secret(p)?),
        None => None,
    };
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::ADMIN_MANAGE)?;
        let at = now();
        let before = match &input.id {
            Some(id) if !id.is_empty() => load_user(tx, id).ok(),
            _ => None,
        };
        let id = input.id.clone().filter(|i| !i.is_empty()).unwrap_or_else(new_id);
        let taken: bool = tx
            .query_row("SELECT EXISTS(SELECT 1 FROM user WHERE username=?1 AND id<>?2)", params![input.username.trim(), id], |r| r.get(0))
            .map_err(internal)?;
        if taken {
            return Err(ApiError::Conflict("This user name is in use.".into()));
        }
        let role = perm::role_name(input.role);
        match &before {
            Some(old) => {
                if old.role == RoleKind::Owner && old.is_active && (input.role != RoleKind::Owner || !input.is_active) {
                    let owners: i64 = tx
                        .query_row("SELECT COUNT(*) FROM user WHERE role='Owner' AND is_active=1 AND id<>?1", [&id], |r| r.get(0))
                        .map_err(internal)?;
                    if owners == 0 {
                        return Err(ApiError::Validation("The business must have one active owner.".into()));
                    }
                }
                tx.execute(
                    "UPDATE user SET name=?2,username=?3,role=?4,is_active=?5,password_hash=COALESCE(?6,password_hash),pin_hash=COALESCE(?7,pin_hash),updated_at=?8 WHERE id=?1",
                    params![id, input.name.trim(), input.username.trim(), role, input.is_active, password_hash, pin_hash, at],
                )
                .map_err(internal)?;
            }
            None => {
                let Some(hash) = &password_hash else {
                    return Err(ApiError::Validation("Enter a password for the new user.".into()));
                };
                tx.execute(
                    "INSERT INTO user(id,name,username,password_hash,pin_hash,role,is_active,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?8)",
                    params![id, input.name.trim(), input.username.trim(), hash, pin_hash.clone().unwrap_or_default(), role, input.is_active, at],
                )
                .map_err(internal)?;
            }
        }
        tx.execute("DELETE FROM user_store WHERE user_id=?1", [&id]).map_err(internal)?;
        for store_id in &input.store_ids {
            tx.execute(
                "INSERT OR IGNORE INTO user_store(id,user_id,store_id,created_at,updated_at) VALUES(?1,?2,?3,?4,?4)",
                params![new_id(), id, store_id, at],
            )
            .map_err(internal)?;
        }
        let after = load_user(tx, &id)?;
        let action = if before.is_some() { "update" } else { "create" };
        audit(tx, ctx, "user", &id, action, &before.map(|b| serde_json::to_string(&b).unwrap_or_default()).unwrap_or_default(), &serde_json::to_string(&after).map_err(internal)?)?;
        Ok(after)
    })
}
