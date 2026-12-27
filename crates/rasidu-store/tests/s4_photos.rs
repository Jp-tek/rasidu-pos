//! Product photos: add, remove, main photo, order, the limit of 6, the files, the stock-take import,
//! the v5 to v6 migration, and the speed of the main photo lookup with 50k products.
use rasidu_api::*;
use rasidu_store::SqliteBackend;
use rusqlite::Connection;
use std::path::{Path, PathBuf};
use std::time::Instant;

const R: i64 = MICROS_PER_RUPEE;
const T: &str = "2026-01-01T00:00:00.000Z";

struct Fx {
    be: SqliteBackend,
    conn: Connection,
    ctx: Ctx,
    dir: PathBuf,
}

fn fx(name: &str) -> Fx {
    let dir = std::env::temp_dir().join(format!("rasidu_s4_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("rasidu.db");
    let be = SqliteBackend::open(&path).unwrap();
    let session = be
        .onboard(OnboardingInput {
            org_name: "Shop".into(),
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
        dir,
    }
}

impl Fx {
    fn product(&self, name: &str, sku: &str) -> Product {
        self.be
            .save_product(
                &self.ctx,
                Product {
                    name: name.into(),
                    sku: sku.into(),
                    base_unit: "tab".into(),
                    mrp: 10 * R,
                    price: 10 * R,
                    is_active: true,
                    ..Product::default()
                },
            )
            .unwrap()
    }

    fn photo_dir(&self) -> PathBuf {
        self.dir.join("photos")
    }

    /// Makes a test image file. `kind` = "jpg" or "png".
    fn image(&self, name: &str, w: u32, h: u32) -> String {
        let src = self.dir.join("src");
        std::fs::create_dir_all(&src).unwrap();
        let path = src.join(name);
        write_image(&path, w, h);
        path.display().to_string()
    }

    fn files_in(&self, sub: &str) -> usize {
        std::fs::read_dir(self.photo_dir().join(sub))
            .map(|d| d.flatten().filter(|e| e.path().is_file()).count())
            .unwrap_or(0)
    }
}

/// Writes a JPG or PNG test image (by the extension) with a colour gradient.
fn write_image(path: &Path, w: u32, h: u32) {
    let img = image::RgbImage::from_fn(w, h, |x, y| {
        image::Rgb([(x % 256) as u8, (y % 256) as u8, 120])
    });
    img.save(path).unwrap();
}

fn dims(path: &str) -> (u32, u32) {
    image::image_dimensions(path).unwrap()
}

#[test]
fn add_remove_main_and_order() {
    let f = fx("crud");
    let p = f.product("Amlip 2.5", "266");
    let a =
        f.be.add_product_photo(&f.ctx, &p.id, &f.image("a.jpg", 2000, 1500))
            .unwrap();
    // The first photo is the main photo. The files are in the photo folder, at the right sizes.
    assert!(a.is_main);
    assert_eq!(a.file, format!("{}.jpg", a.id));
    assert_eq!(dims(&a.path), (PHOTO_MAX_SIDE, 960));
    assert_eq!(dims(&a.thumb_path), (PHOTO_THUMB_SIDE, 72));
    // A PNG becomes a JPEG. A small image keeps its size.
    let b =
        f.be.add_product_photo(&f.ctx, &p.id, &f.image("b.png", 300, 400))
            .unwrap();
    assert!(!b.is_main);
    assert_eq!(dims(&b.path), (300, 400));
    assert_eq!(dims(&b.thumb_path), (72, PHOTO_THUMB_SIDE));
    assert_eq!(
        image::ImageFormat::from_path(&b.path).unwrap(),
        image::ImageFormat::Jpeg
    );
    let c =
        f.be.add_product_photo(&f.ctx, &p.id, &f.image("c.jpg", 50, 40))
            .unwrap();
    assert_eq!(dims(&c.thumb_path), (50, 40));
    let ids = |list: &[ProductPhoto]| list.iter().map(|x| x.id.clone()).collect::<Vec<_>>();
    let list = f.be.product_photos(&p.id).unwrap();
    assert_eq!(ids(&list), vec![a.id.clone(), b.id.clone(), c.id.clone()]);
    // Set as main: the photo becomes the main photo and moves to the first place.
    let list = f.be.set_main_product_photo(&f.ctx, &c.id).unwrap();
    assert_eq!(ids(&list), vec![c.id.clone(), a.id.clone(), b.id.clone()]);
    assert_eq!(
        list.iter()
            .filter(|x| x.is_main)
            .map(|x| x.id.clone())
            .collect::<Vec<_>>(),
        vec![c.id.clone()]
    );
    assert_eq!(
        list.iter().map(|x| x.sort_order).collect::<Vec<_>>(),
        vec![0, 1, 2]
    );
    // Reorder: the main photo does not change. Photos not in the list go after the listed ones.
    let list =
        f.be.reorder_product_photos(&f.ctx, &p.id, vec![b.id.clone()])
            .unwrap();
    assert_eq!(ids(&list), vec![b.id.clone(), c.id.clone(), a.id.clone()]);
    assert!(list[1].is_main);
    assert!(matches!(
        f.be.reorder_product_photos(&f.ctx, &p.id, vec!["other".into()]),
        Err(ApiError::Validation(_))
    ));
    // The main photo thumbnail for the lists: one entry for each id, in the same order.
    let other = f.product("Dolo 650", "300");
    let thumbs =
        f.be.main_photo_thumbs(vec![other.id.clone(), p.id.clone()])
            .unwrap();
    assert_eq!(
        thumbs,
        vec![
            (other.id.clone(), String::new()),
            (p.id.clone(), c.thumb_path.clone())
        ]
    );
    // Remove the main photo: its files go, and the next photo becomes the main photo.
    assert!(Path::new(&c.path).exists());
    let list = f.be.remove_product_photo(&f.ctx, &c.id).unwrap();
    assert_eq!(ids(&list), vec![b.id.clone(), a.id.clone()]);
    assert!(list[0].is_main);
    assert_eq!(
        list.iter().map(|x| x.sort_order).collect::<Vec<_>>(),
        vec![0, 1]
    );
    assert!(!Path::new(&c.path).exists());
    assert!(!Path::new(&c.thumb_path).exists());
    assert_eq!((f.files_in(""), f.files_in("thumb")), (2, 2));
    // The records sync through the change_log. The audit log has each change.
    let logged: i64 = f
        .conn
        .query_row(
            "SELECT COUNT(*) FROM change_log WHERE entity='product_photo'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(logged >= 6);
    let audited: i64 = f
        .conn
        .query_row(
            "SELECT COUNT(*) FROM audit_log WHERE entity='product_photo'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(audited, 6);
}

#[test]
fn six_photos_at_most_and_bad_files() {
    let f = fx("limit");
    let p = f.product("Amlip 2.5", "266");
    let src = f.image("a.jpg", 200, 100);
    for _ in 0..MAX_PRODUCT_PHOTOS {
        f.be.add_product_photo(&f.ctx, &p.id, &src).unwrap();
    }
    match f.be.add_product_photo(&f.ctx, &p.id, &src) {
        Err(ApiError::Validation(m)) => assert!(m.contains("6 photos"), "{m}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(f.be.product_photos(&p.id).unwrap().len(), 6);
    assert_eq!(f.files_in(""), 6);
    // A file that is not an image, a missing file, and an unknown product: no record and no file.
    let q = f.product("Dolo 650", "300");
    let bad = f.dir.join("src").join("bad.jpg");
    std::fs::write(&bad, b"not an image").unwrap();
    assert!(matches!(
        f.be.add_product_photo(&f.ctx, &q.id, &bad.display().to_string()),
        Err(ApiError::Validation(_))
    ));
    assert!(matches!(
        f.be.add_product_photo(&f.ctx, &q.id, "/no/such/file.jpg"),
        Err(ApiError::Validation(_))
    ));
    assert!(matches!(
        f.be.add_product_photo(&f.ctx, &"nope".to_string(), &src),
        Err(ApiError::NotFound(_))
    ));
    assert!(f.be.product_photos(&q.id).unwrap().is_empty());
    assert_eq!((f.files_in(""), f.files_in("thumb")), (6, 6));
    // A cashier cannot change photos.
    let cashier =
        f.be.save_user(
            &f.ctx,
            UserInput {
                name: "Ravi".into(),
                username: "ravi".into(),
                password: Some("secret1".into()),
                pin: Some("4321".into()),
                role: RoleKind::Cashier,
                store_ids: vec![f.ctx.store_id.clone()],
                is_active: true,
                ..UserInput::default()
            },
        )
        .unwrap();
    let cx = Ctx {
        user_id: cashier.id,
        ..f.ctx.clone()
    };
    assert!(matches!(
        f.be.add_product_photo(&cx, &q.id, &src),
        Err(ApiError::PermissionDenied(_))
    ));
    // An in-memory database without a photo folder cannot keep photos.
    let mem = SqliteBackend::open_in_memory().unwrap();
    assert!(matches!(
        mem.add_product_photo(&f.ctx, &q.id, &src),
        Err(ApiError::Validation(_))
    ));
}

/// Writes a stock-take data folder: items/<sku>.json and photos/<id>.jpg.
fn stocktake(dir: &Path, items: &[(&str, &[&str])], photos: &[&str]) {
    std::fs::create_dir_all(dir.join("items")).unwrap();
    std::fs::create_dir_all(dir.join("photos")).unwrap();
    for (sku, ids) in items {
        let json = serde_json::json!({ "sku": sku, "name": format!("Item {sku}"), "photos": ids });
        std::fs::write(
            dir.join("items").join(format!("{sku}.json")),
            json.to_string(),
        )
        .unwrap();
    }
    for id in photos {
        write_image(&dir.join("photos").join(format!("{id}.jpg")), 640, 480);
    }
}

#[test]
fn stocktake_import_matches_by_sku_and_skips_on_a_second_run() {
    let f = fx("import");
    let amlip = f.product("Amlip 2.5", "266");
    let dolo = f.product("Dolo 650", "300");
    let many = f.product("Many photos", "400");
    let data = f.dir.join("stocktake");
    stocktake(
        &data,
        &[
            ("266", &["a1", "a2"]),
            ("300", &["d1", "gone", "bad"]),
            ("400", &["m1", "m2", "m3", "m4", "m5", "m6", "m7"]),
            ("999", &["u1"]),
            ("500", &[]),
        ],
        &[
            "a1", "a2", "d1", "m1", "m2", "m3", "m4", "m5", "m6", "m7", "u1",
        ],
    );
    std::fs::write(data.join("photos").join("bad.jpg"), b"broken").unwrap();
    std::fs::write(data.join("items").join("broken.json"), b"{ not json").unwrap();
    // The product with SKU 300 has a photo already: the import adds after it, and the main photo stays.
    let own =
        f.be.add_product_photo(&f.ctx, &dolo.id, &f.image("own.jpg", 100, 100))
            .unwrap();
    let r =
        f.be.import_photos_from_stocktake(&f.ctx, &data.display().to_string())
            .unwrap();
    assert_eq!(r.items, 6);
    assert_eq!(r.added, 2 + 1 + 6);
    assert_eq!(r.products, 3);
    assert_eq!(r.skipped, 0);
    assert_eq!(r.unknown_sku, 1);
    assert_eq!(r.missing, 1);
    assert_eq!(r.bad_file, 2);
    assert_eq!(r.over_limit, 1);
    assert!(
        r.problems.iter().any(|p| p.contains("SKU 999")),
        "{:?}",
        r.problems
    );
    assert!(
        r.summary().contains("9 photos added to 3 products"),
        "{}",
        r.summary()
    );
    // The order of the item file stays, and the first photo is the main photo.
    let list = f.be.product_photos(&amlip.id).unwrap();
    assert_eq!(
        list.iter().map(|p| p.source.as_str()).collect::<Vec<_>>(),
        vec!["stocktake:a1", "stocktake:a2"]
    );
    assert!(list[0].is_main && !list[1].is_main);
    assert_eq!(dims(&list[0].thumb_path), (PHOTO_THUMB_SIDE, 72));
    let list = f.be.product_photos(&dolo.id).unwrap();
    assert_eq!(
        list.iter().map(|p| p.id.as_str()).collect::<Vec<_>>()[0],
        own.id
    );
    assert!(list[0].is_main);
    assert_eq!(list[1].source, "stocktake:d1");
    assert_eq!(
        f.be.product_photos(&many.id).unwrap().len(),
        MAX_PRODUCT_PHOTOS
    );
    // A second run adds nothing and makes no new file.
    let files = f.files_in("");
    let again =
        f.be.import_photos_from_stocktake(&f.ctx, &data.display().to_string())
            .unwrap();
    assert_eq!(again.added, 0);
    assert_eq!(again.skipped, 9);
    assert_eq!((again.unknown_sku, again.missing), (1, 1));
    assert_eq!(f.files_in(""), files);
    assert_eq!(f.files_in("thumb"), files);
    // A new run adds a removed imported photo again.
    let first = f.be.product_photos(&amlip.id).unwrap().remove(0);
    f.be.remove_product_photo(&f.ctx, &first.id).unwrap();
    let third =
        f.be.import_photos_from_stocktake(&f.ctx, &data.display().to_string())
            .unwrap();
    assert_eq!(third.added, 1);
    // A folder without "items" is not a stock-take folder.
    assert!(matches!(
        f.be.import_photos_from_stocktake(&f.ctx, &f.dir.display().to_string()),
        Err(ApiError::Validation(_))
    ));
}

#[test]
fn deleted_product_leaves_no_photo_record_or_file() {
    let f = fx("orphan");
    let p = f.product("Amlip 2.5", "266");
    let a =
        f.be.add_product_photo(&f.ctx, &p.id, &f.image("a.jpg", 300, 300))
            .unwrap();
    let keep = f.product("Dolo 650", "300");
    let k =
        f.be.add_product_photo(&f.ctx, &keep.id, &f.image("k.jpg", 300, 300))
            .unwrap();
    // A hard delete of the product (the app has no such action; sync or a support tool could do it).
    f.conn.execute_batch("PRAGMA foreign_keys=ON").unwrap();
    f.conn
        .execute("DELETE FROM product WHERE id=?1", [&p.id])
        .unwrap();
    let rows: i64 = f
        .conn
        .query_row(
            "SELECT COUNT(*) FROM product_photo WHERE product_id=?1",
            [&p.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(rows, 0);
    // The next start deletes the files that no record uses (files older than one hour).
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(2 * 3600);
    for path in [&a.path, &a.thumb_path, &k.path, &k.thumb_path] {
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(old)
            .unwrap();
    }
    drop(f.be);
    let be = SqliteBackend::open(&f.dir.join("rasidu.db")).unwrap();
    assert!(!Path::new(&a.path).exists());
    assert!(!Path::new(&a.thumb_path).exists());
    assert!(Path::new(&k.path).exists());
    assert!(Path::new(&k.thumb_path).exists());
    assert_eq!(be.product_photos(&keep.id).unwrap().len(), 1);
}

/// The main photo lookup of a list page stays fast with 50,000 products and 50,000 photos.
#[test]
fn main_photo_lookup_is_fast_with_50k_products() {
    let f = fx("speed");
    f.conn
        .execute_batch(&format!(
            "BEGIN;
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<50000)
             INSERT INTO product(id,name,sku,price,mrp,created_at,updated_at)
             SELECT printf('p%06d',i), 'Product ' || printf('%05d',i), printf('SKU%06d',i), 10000000, 10000000, '{T}', '{T}' FROM n;
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<50000)
             INSERT INTO product_photo(id,product_id,file,sort_order,is_main,created_at,updated_at)
             SELECT printf('f%06d',i), printf('p%06d',(i+1)/2), printf('f%06d.jpg',i), (i+1)%2, i%2, '{T}', '{T}' FROM n;
             COMMIT;"
        ))
        .unwrap();
    let limit_ms: u128 = if cfg!(debug_assertions) { 500 } else { 150 };
    let start = Instant::now();
    let (page, total) =
        f.be.search_products_filtered(&f.ctx, "product", &ProductFilter::default(), 50, 0)
            .unwrap();
    assert_eq!((page.len(), total), (50, 50000));
    let ids: Vec<Id> = page.iter().map(|p| p.id.clone()).collect();
    let thumbs = f.be.main_photo_thumbs(ids.clone()).unwrap();
    let ms = start.elapsed().as_millis();
    println!("50k products with photos: list page and main photos in {ms} ms");
    assert_eq!(thumbs.len(), 50);
    assert!(ms <= limit_ms * 2, "list page took {ms} ms");
    // The lookup alone, for a search panel of 50 results.
    let far: Vec<Id> = (0..50).map(|i| format!("p{:06}", 20_000 + i * 7)).collect();
    let start = Instant::now();
    let thumbs = f.be.main_photo_thumbs(far).unwrap();
    let ms = start.elapsed().as_millis();
    println!("50k products with photos: 50 main photos in {ms} ms");
    assert!(thumbs.iter().all(|(_, p)| !p.is_empty()));
    assert!(ms <= limit_ms / 5, "main photo lookup took {ms} ms");
}

/// Manual check against COPIES of the real shop data. It copies the database to a temporary folder, opens it
/// (the v5 to v6 migration), imports the stock-take photos two times and prints the counts.
/// `RASIDU_SEED_COPY=/path/rasidu.db RASIDU_STOCKTAKE_DIR=/path/data cargo test -p rasidu-store --test s4_photos -- --ignored --nocapture`
/// `RASIDU_STOCKTAKE_DIR` is the folder with `items/` and `photos/`.
#[test]
#[ignore]
fn seed_copy_migrates_and_imports_the_stocktake_photos() {
    let (Ok(seed), Ok(data)) = (
        std::env::var("RASIDU_SEED_COPY"),
        std::env::var("RASIDU_STOCKTAKE_DIR"),
    ) else {
        println!("RASIDU_SEED_COPY or RASIDU_STOCKTAKE_DIR is not set");
        return;
    };
    let dir = std::env::temp_dir().join(format!("rasidu_s4_seed_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("rasidu.db");
    std::fs::copy(&seed, &path).unwrap();
    let before: (i64, i64) = {
        let c = Connection::open(&path).unwrap();
        (
            c.query_row("PRAGMA user_version", [], |r| r.get(0))
                .unwrap(),
            c.query_row("SELECT COUNT(*) FROM product", [], |r| r.get(0))
                .unwrap(),
        )
    };
    println!("before: schema v{}, {} products", before.0, before.1);
    let be = SqliteBackend::open(&path).unwrap();
    let c = Connection::open(&path).unwrap();
    let version: i64 = c
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    let products: i64 = c
        .query_row("SELECT COUNT(*) FROM product", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, 6);
    assert_eq!(products, before.1);
    let check: String = c.query_row("PRAGMA quick_check", [], |r| r.get(0)).unwrap();
    assert_eq!(check, "ok");
    let owner: String = c
        .query_row(
            "SELECT id FROM user WHERE role='Owner' AND is_active=1 ORDER BY created_at LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let store: String = c
        .query_row(
            "SELECT id FROM store ORDER BY created_at LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let ctx = Ctx {
        user_id: owner,
        store_id: store,
        register_id: None,
    };
    let start = Instant::now();
    let first = be.import_photos_from_stocktake(&ctx, &data).unwrap();
    println!(
        "first run in {} ms: {}",
        start.elapsed().as_millis(),
        first.summary()
    );
    for p in first.problems.iter().take(10) {
        println!("  {p}");
    }
    let second = be.import_photos_from_stocktake(&ctx, &data).unwrap();
    println!("second run: {}", second.summary());
    assert!(first.added > 0);
    assert_eq!(second.added, 0);
    assert_eq!(second.skipped, first.added);
    let rows: i64 = c
        .query_row("SELECT COUNT(*) FROM product_photo", [], |r| r.get(0))
        .unwrap();
    assert_eq!(rows as u32, first.added);
    let mains: i64 = c
        .query_row(
            "SELECT COUNT(*) FROM product_photo WHERE is_main=1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(mains as u32, first.products);
    println!("photo folder: {}", be.photo_dir().unwrap().display());
}
