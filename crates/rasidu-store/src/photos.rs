//! Product photos: the records, the image files, and the stock-take photo import.
//! The records are in `product_photo` (schema_v6.sql) and sync. The files are local only:
//! `<photo dir>/<file>` (at most `PHOTO_MAX_SIDE` px) and `<photo dir>/thumb/<file>` (at most `PHOTO_THUMB_SIDE` px).
//! The image work (decode, resize, encode) runs outside the database lock.
use crate::db::{audit, internal, new_id, now, opt, query_all, require_perm, Db};
use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, ImageDecoder, ImageReader, RgbImage};
use rasidu_api::*;
use rasidu_core::perm;
use rusqlite::{params, Connection};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Folder of the thumbnails in the photo folder.
pub const THUMB_DIR: &str = "thumb";
/// JPEG quality of the stored photos and thumbnails.
const JPEG_QUALITY: u8 = 80;
/// Prefix of `product_photo.source` for an imported photo.
const STOCKTAKE_PREFIX: &str = "stocktake:";
/// The import keeps only this many problem lines.
const MAX_PROBLEMS: usize = 50;
/// The orphan clean-up does not delete a file that is newer than this. An add can be between the file write and
/// the record insert.
const ORPHAN_MIN_AGE: std::time::Duration = std::time::Duration::from_secs(3600);

const COLS: &str = "id,product_id,file,sort_order,is_main,source";

fn photo_from_row(r: &rusqlite::Row, dir: Option<&Path>) -> rusqlite::Result<ProductPhoto> {
    let file: String = r.get(2)?;
    let (path, thumb_path) = match dir {
        Some(d) => (
            d.join(&file).display().to_string(),
            d.join(THUMB_DIR).join(&file).display().to_string(),
        ),
        None => (String::new(), String::new()),
    };
    Ok(ProductPhoto {
        id: r.get(0)?,
        product_id: r.get(1)?,
        file,
        sort_order: r.get(3)?,
        is_main: r.get(4)?,
        source: r.get(5)?,
        path,
        thumb_path,
    })
}

fn need_dir(dir: Option<&Path>) -> ApiResult<&Path> {
    dir.ok_or_else(|| ApiError::Validation("This database has no photo folder.".into()))
}

fn photos_of(
    conn: &Connection,
    dir: Option<&Path>,
    product_id: &str,
) -> ApiResult<Vec<ProductPhoto>> {
    query_all(
        conn,
        &format!("SELECT {COLS} FROM product_photo WHERE product_id=?1 ORDER BY sort_order, created_at, id"),
        [product_id],
        |r| photo_from_row(r, dir),
    )
}

fn photo_by_id(conn: &Connection, dir: Option<&Path>, id: &str) -> ApiResult<ProductPhoto> {
    opt(conn.query_row(
        &format!("SELECT {COLS} FROM product_photo WHERE id=?1"),
        [id],
        |r| photo_from_row(r, dir),
    ))?
    .ok_or_else(|| ApiError::NotFound(format!("photo {id}")))
}

fn need_product(conn: &Connection, product_id: &str) -> ApiResult<()> {
    let found: Option<i64> = opt(conn.query_row(
        "SELECT 1 FROM product WHERE id=?1",
        [product_id],
        |r| r.get(0),
    ))?;
    found
        .map(|_| ())
        .ok_or_else(|| ApiError::NotFound(format!("product {product_id}")))
}

fn photo_count(conn: &Connection, product_id: &str) -> ApiResult<usize> {
    conn.query_row(
        "SELECT COUNT(*) FROM product_photo WHERE product_id=?1",
        [product_id],
        |r| r.get::<_, i64>(0),
    )
    .map(|n| n as usize)
    .map_err(internal)
}

fn limit_text() -> String {
    format!("A product can have {MAX_PRODUCT_PHOTOS} photos at most. Remove a photo first.")
}

/// Writes `sort_order` = position for the photos in `ids`, in one pass.
fn write_order(tx: &Connection, ids: &[String]) -> ApiResult<()> {
    let at = now();
    for (i, id) in ids.iter().enumerate() {
        tx.execute(
            "UPDATE product_photo SET sort_order=?2, updated_at=?3 WHERE id=?1 AND sort_order<>?2",
            params![id, i as i64, at],
        )
        .map_err(internal)?;
    }
    Ok(())
}

fn to_json(photos: &[ProductPhoto]) -> String {
    serde_json::to_string(
        &photos
            .iter()
            .map(|p| (&p.id, p.sort_order, p.is_main))
            .collect::<Vec<_>>(),
    )
    .unwrap_or_default()
}

// ---------- Image files ----------

/// Reads a JPG or PNG file and turns it by its EXIF orientation.
/// Returns the turned image and true when the file is a JPEG that needs no turn.
fn decode(src: &Path) -> Result<(DynamicImage, bool), String> {
    let reader = ImageReader::open(src)
        .map_err(|e| format!("cannot open the file: {e}"))?
        .with_guessed_format()
        .map_err(|e| format!("cannot read the file: {e}"))?;
    let is_jpeg = reader.format() == Some(image::ImageFormat::Jpeg);
    let mut decoder = reader
        .into_decoder()
        .map_err(|e| format!("not a JPG or PNG image: {e}"))?;
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut img =
        DynamicImage::from_decoder(decoder).map_err(|e| format!("the image is damaged: {e}"))?;
    img.apply_orientation(orientation);
    if img.width() == 0 || img.height() == 0 {
        return Err("the image is empty".into());
    }
    Ok((
        img,
        is_jpeg && orientation == image::metadata::Orientation::NoTransforms,
    ))
}

/// The image without transparency: a transparent pixel becomes white (JPEG has no transparency).
fn flatten(img: &DynamicImage) -> RgbImage {
    if !img.color().has_alpha() {
        return img.to_rgb8();
    }
    let rgba = img.to_rgba8();
    RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let [r, g, b, a] = rgba.get_pixel(x, y).0;
        let a = u32::from(a);
        let mix = |c: u8| ((u32::from(c) * a + 255 * (255 - a)) / 255) as u8;
        image::Rgb([mix(r), mix(g), mix(b)])
    })
}

fn write_jpeg(img: &RgbImage, path: &Path) -> Result<(), String> {
    let file =
        std::fs::File::create(path).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    let mut out = std::io::BufWriter::new(file);
    JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY)
        .encode_image(img)
        .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    use std::io::Write;
    out.flush()
        .map_err(|e| format!("cannot write {}: {e}", path.display()))
}

/// Makes the photo and the thumbnail of `src` as `<dir>/<file>` and `<dir>/thumb/<file>`.
/// A JPEG that is small enough and needs no turn is copied as it is (no quality loss, less time).
/// On an error no file stays.
pub fn make_files(src: &Path, dir: &Path, file: &str) -> Result<(), String> {
    let (img, plain_jpeg) = decode(src)?;
    let fits = img.width().max(img.height()) <= PHOTO_MAX_SIDE;
    let big = if fits {
        img
    } else {
        img.resize(
            PHOTO_MAX_SIDE,
            PHOTO_MAX_SIDE,
            image::imageops::FilterType::Triangle,
        )
    };
    let thumb = if big.width().max(big.height()) > PHOTO_THUMB_SIDE {
        big.thumbnail(PHOTO_THUMB_SIDE, PHOTO_THUMB_SIDE)
    } else {
        big.clone()
    };
    let thumb_dir = dir.join(THUMB_DIR);
    std::fs::create_dir_all(&thumb_dir)
        .map_err(|e| format!("cannot make the folder {}: {e}", thumb_dir.display()))?;
    let target = dir.join(file);
    let written = if fits && plain_jpeg {
        std::fs::copy(src, &target)
            .map(|_| ())
            .map_err(|e| format!("cannot write {}: {e}", target.display()))
    } else {
        write_jpeg(&flatten(&big), &target)
    };
    let result = written.and_then(|_| write_jpeg(&flatten(&thumb), &thumb_dir.join(file)));
    if result.is_err() {
        remove_files(dir, file);
    }
    result
}

/// Deletes the photo and the thumbnail files. A missing file is not an error.
pub fn remove_files(dir: &Path, file: &str) {
    if file.is_empty() || file.contains(['/', '\\']) || file.contains("..") {
        return;
    }
    let _ = std::fs::remove_file(dir.join(file));
    let _ = std::fs::remove_file(dir.join(THUMB_DIR).join(file));
}

/// Deletes the photo files that no record uses (for example after a product delete). Files newer than one hour
/// stay. Returns the number of deleted files.
pub(crate) fn prune_orphan_files(db: &Db, dir: &Path) -> ApiResult<usize> {
    if !dir.is_dir() {
        return Ok(0);
    }
    let used: HashSet<String> = db
        .with_conn(|c| {
            query_all(c, "SELECT file FROM product_photo", [], |r| {
                r.get::<_, String>(0)
            })
        })?
        .into_iter()
        .collect();
    let mut deleted = 0;
    for folder in [dir.to_path_buf(), dir.join(THUMB_DIR)] {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let Ok(meta) = entry.metadata() else { continue };
            let old = meta
                .modified()
                .ok()
                .and_then(|m| m.elapsed().ok())
                .is_some_and(|age| age >= ORPHAN_MIN_AGE);
            if meta.is_file()
                && name.ends_with(".jpg")
                && !used.contains(&name)
                && old
                && std::fs::remove_file(entry.path()).is_ok()
            {
                deleted += 1;
            }
        }
    }
    Ok(deleted)
}

// ---------- Backend calls ----------

pub(crate) fn product_photos(
    db: &Db,
    dir: Option<&Path>,
    product_id: &Id,
) -> ApiResult<Vec<ProductPhoto>> {
    db.with_conn(|c| photos_of(c, dir, product_id))
}

pub(crate) fn add_product_photo(
    db: &Db,
    dir: Option<&Path>,
    ctx: &Ctx,
    product_id: &Id,
    source_path: &str,
) -> ApiResult<ProductPhoto> {
    let dir = need_dir(dir)?;
    db.with_conn(|c| {
        require_perm(c, ctx, perm::CATALOG_EDIT)?;
        need_product(c, product_id)?;
        if photo_count(c, product_id)? >= MAX_PRODUCT_PHOTOS {
            return Err(ApiError::Validation(limit_text()));
        }
        Ok(())
    })?;
    let src = PathBuf::from(source_path.trim().trim_matches('"'));
    if !src.is_file() {
        return Err(ApiError::Validation(format!(
            "The file {} is not there.",
            src.display()
        )));
    }
    let id = new_id();
    let file = format!("{id}.jpg");
    make_files(&src, dir, &file)
        .map_err(|e| ApiError::Validation(format!("The photo was not added: {e}.")))?;
    let saved = db.with_tx(|tx| {
        // Check the limit again in the transaction: a second add can be at the same time.
        if photo_count(tx, product_id)? >= MAX_PRODUCT_PHOTOS {
            return Err(ApiError::Validation(limit_text()));
        }
        let has_main: bool = tx
            .query_row("SELECT EXISTS(SELECT 1 FROM product_photo WHERE product_id=?1 AND is_main=1)", [product_id], |r| r.get(0))
            .map_err(internal)?;
        let next: i64 = tx
            .query_row("SELECT COALESCE(MAX(sort_order)+1, 0) FROM product_photo WHERE product_id=?1", [product_id], |r| r.get(0))
            .map_err(internal)?;
        let at = now();
        tx.execute(
            "INSERT INTO product_photo(id,product_id,file,sort_order,is_main,source,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,'',?6,?6)",
            params![id, product_id, file, next, !has_main, at],
        )
        .map_err(internal)?;
        let photo = photo_by_id(tx, Some(dir), &id)?;
        audit(tx, ctx, "product_photo", &id, "create", "", &to_json(std::slice::from_ref(&photo)))?;
        Ok(photo)
    });
    if saved.is_err() {
        remove_files(dir, &file);
    }
    saved
}

pub(crate) fn remove_product_photo(
    db: &Db,
    dir: Option<&Path>,
    ctx: &Ctx,
    photo_id: &Id,
) -> ApiResult<Vec<ProductPhoto>> {
    let (photo, list) = db.with_tx(|tx| {
        require_perm(tx, ctx, perm::CATALOG_EDIT)?;
        let photo = photo_by_id(tx, dir, photo_id)?;
        tx.execute("DELETE FROM product_photo WHERE id=?1", [photo_id])
            .map_err(internal)?;
        let rest = photos_of(tx, dir, &photo.product_id)?;
        let ids: Vec<String> = rest.iter().map(|p| p.id.clone()).collect();
        write_order(tx, &ids)?;
        if photo.is_main {
            if let Some(first) = ids.first() {
                tx.execute(
                    "UPDATE product_photo SET is_main=1, updated_at=?2 WHERE id=?1",
                    params![first, now()],
                )
                .map_err(internal)?;
            }
        }
        audit(
            tx,
            ctx,
            "product_photo",
            photo_id,
            "delete",
            &to_json(std::slice::from_ref(&photo)),
            "",
        )?;
        let list = photos_of(tx, dir, &photo.product_id)?;
        Ok((photo, list))
    })?;
    if let Some(d) = dir {
        remove_files(d, &photo.file);
    }
    Ok(list)
}

pub(crate) fn set_main_product_photo(
    db: &Db,
    dir: Option<&Path>,
    ctx: &Ctx,
    photo_id: &Id,
) -> ApiResult<Vec<ProductPhoto>> {
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::CATALOG_EDIT)?;
        let photo = photo_by_id(tx, dir, photo_id)?;
        let before = photos_of(tx, dir, &photo.product_id)?;
        let at = now();
        // Clear the old main photo first: the unique index allows one main photo.
        tx.execute(
            "UPDATE product_photo SET is_main=0, updated_at=?3 WHERE product_id=?1 AND is_main=1 AND id<>?2",
            params![photo.product_id, photo_id, at],
        )
        .map_err(internal)?;
        tx.execute("UPDATE product_photo SET is_main=1, updated_at=?2 WHERE id=?1 AND is_main=0", params![photo_id, at])
            .map_err(internal)?;
        let mut ids: Vec<String> = vec![photo.id.clone()];
        ids.extend(before.iter().filter(|p| p.id != photo.id).map(|p| p.id.clone()));
        write_order(tx, &ids)?;
        let after = photos_of(tx, dir, &photo.product_id)?;
        audit(tx, ctx, "product_photo", photo_id, "set_main", &to_json(&before), &to_json(&after))?;
        Ok(after)
    })
}

pub(crate) fn reorder_product_photos(
    db: &Db,
    dir: Option<&Path>,
    ctx: &Ctx,
    product_id: &Id,
    photo_ids: Vec<Id>,
) -> ApiResult<Vec<ProductPhoto>> {
    db.with_tx(|tx| {
        require_perm(tx, ctx, perm::CATALOG_EDIT)?;
        need_product(tx, product_id)?;
        let before = photos_of(tx, dir, product_id)?;
        let mut ids: Vec<String> = Vec::with_capacity(before.len());
        for id in &photo_ids {
            if !before.iter().any(|p| &p.id == id) {
                return Err(ApiError::Validation(format!(
                    "The photo {id} is not a photo of this product."
                )));
            }
            if !ids.contains(id) {
                ids.push(id.clone());
            }
        }
        ids.extend(
            before
                .iter()
                .filter(|p| !ids.contains(&p.id))
                .map(|p| p.id.clone())
                .collect::<Vec<_>>(),
        );
        write_order(tx, &ids)?;
        let after = photos_of(tx, dir, product_id)?;
        audit(
            tx,
            ctx,
            "product_photo",
            product_id,
            "reorder",
            &to_json(&before),
            &to_json(&after),
        )?;
        Ok(after)
    })
}

pub(crate) fn main_photo_thumbs(
    db: &Db,
    dir: Option<&Path>,
    product_ids: Vec<Id>,
) -> ApiResult<Vec<(Id, String)>> {
    if product_ids.is_empty() {
        return Ok(Vec::new());
    }
    let ids_json = serde_json::to_string(&product_ids).map_err(internal)?;
    let found: HashMap<String, String> = db.with_conn(|c| {
        query_all(
            c,
            "SELECT ph.product_id, ph.file FROM json_each(?1) j JOIN product_photo ph ON ph.product_id=j.value AND ph.is_main=1",
            [ids_json],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
    })?
    .into_iter()
    .collect();
    Ok(product_ids
        .into_iter()
        .map(|id| {
            let path = match (found.get(&id), dir) {
                (Some(file), Some(d)) => d.join(THUMB_DIR).join(file).display().to_string(),
                _ => String::new(),
            };
            (id, path)
        })
        .collect())
}

// ---------- Stock-take import ----------

/// One photo that the import adds.
struct Planned {
    product_id: String,
    source: String,
    src: PathBuf,
    id: String,
    file: String,
}

/// What a product has before the import.
#[derive(Default)]
struct Existing {
    count: usize,
    sources: HashSet<String>,
    has_main: bool,
    next_order: i64,
}

/// The SKU and the photo ids of one item file. `None` = not valid JSON.
fn read_item(path: &Path) -> Option<(String, Vec<String>)> {
    let text = std::fs::read_to_string(path).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    let sku = match &v["sku"] {
        serde_json::Value::String(s) => s.trim().to_string(),
        serde_json::Value::Number(n) => n.to_string(),
        _ => path
            .file_stem()
            .map(|s| s.to_string_lossy().trim().to_string())
            .unwrap_or_default(),
    };
    let photos = v["photos"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();
    Some((sku, photos))
}

/// A photo id is a file name part: no path separators.
fn safe_photo_id(id: &str) -> bool {
    !id.is_empty() && !id.contains(['/', '\\', ':']) && !id.contains("..")
}

/// Makes the files of each planned photo on all processor cores. One result for each photo, in the same order.
fn make_all(plan: &[Planned], dir: &Path) -> Vec<Result<(), String>> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(2)
        .clamp(1, 8);
    let next = AtomicUsize::new(0);
    let results: Mutex<Vec<Option<Result<(), String>>>> =
        Mutex::new((0..plan.len()).map(|_| None).collect());
    std::thread::scope(|s| {
        for _ in 0..threads.min(plan.len().max(1)) {
            s.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(p) = plan.get(i) else { break };
                let r = make_files(&p.src, dir, &p.file);
                if let Ok(mut all) = results.lock() {
                    all[i] = Some(r);
                }
            });
        }
    });
    results
        .into_inner()
        .unwrap_or_default()
        .into_iter()
        .map(|r| r.unwrap_or_else(|| Err("not processed".into())))
        .collect()
}

pub(crate) fn import_photos_from_stocktake(
    db: &Db,
    dir: Option<&Path>,
    ctx: &Ctx,
    data_dir: &str,
) -> ApiResult<PhotoImportResult> {
    let photo_dir = need_dir(dir)?;
    db.with_conn(|c| require_perm(c, ctx, perm::CATALOG_EDIT).map(|_| ()))?;
    let data = PathBuf::from(data_dir.trim().trim_matches('"'));
    let items_dir = data.join("items");
    let src_dir = data.join("photos");
    if !items_dir.is_dir() {
        return Err(ApiError::Validation(format!(
            "The folder {} has no items folder. Choose the stock-take data folder that has the folders items and photos.",
            data.display()
        )));
    }
    let _ = prune_orphan_files(db, photo_dir);
    let mut out = PhotoImportResult::default();
    fn problem(out: &mut PhotoImportResult, text: String) {
        if out.problems.len() < MAX_PROBLEMS {
            out.problems.push(text);
        }
    }
    let mut files: Vec<PathBuf> = std::fs::read_dir(&items_dir)
        .map_err(|e| {
            ApiError::Validation(format!(
                "Cannot read the folder {}: {e}",
                items_dir.display()
            ))
        })?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .is_some_and(|x| x.eq_ignore_ascii_case("json"))
        })
        .collect();
    files.sort();

    // Products by SKU and the photos that they have now: two queries.
    let (by_sku, mut existing) = db.with_conn(|c| {
        let skus: HashMap<String, String> = query_all(
            c,
            "SELECT sku, id FROM product WHERE sku<>'' ORDER BY is_active, id",
            [],
            |r| {
                Ok((
                    r.get::<_, String>(0)?.trim().to_string(),
                    r.get::<_, String>(1)?,
                ))
            },
        )?
        .into_iter()
        .collect();
        let mut existing: HashMap<String, Existing> = HashMap::new();
        for (product_id, source, is_main, order) in query_all(
            c,
            "SELECT product_id, source, is_main, sort_order FROM product_photo",
            [],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, bool>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            },
        )? {
            let e = existing.entry(product_id).or_default();
            e.count += 1;
            e.has_main |= is_main;
            e.next_order = e.next_order.max(order + 1);
            if !source.is_empty() {
                e.sources.insert(source);
            }
        }
        Ok((skus, existing))
    })?;

    // The plan: the photos to add, in the order of each item file.
    let mut plan: Vec<Planned> = Vec::new();
    let mut planned_count: HashMap<String, usize> = HashMap::new();
    for path in &files {
        out.items += 1;
        let name = format!(
            "items/{}",
            path.file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default()
        );
        let Some((sku, ids)) = read_item(path) else {
            out.bad_file += 1;
            problem(&mut out, format!("{name}: the file is not valid JSON"));
            continue;
        };
        if ids.is_empty() {
            continue;
        }
        let Some(product_id) = by_sku.get(&sku) else {
            out.unknown_sku += 1;
            problem(&mut out, format!("{name}: no product has the SKU {sku}"));
            continue;
        };
        let have = existing.get(product_id);
        for photo_id in ids {
            let source = format!("{STOCKTAKE_PREFIX}{photo_id}");
            if have.is_some_and(|e| e.sources.contains(&source))
                || plan
                    .iter()
                    .any(|p| &p.product_id == product_id && p.source == source)
            {
                out.skipped += 1;
                continue;
            }
            let src = src_dir.join(format!("{photo_id}.jpg"));
            if !safe_photo_id(&photo_id) || !src.is_file() {
                out.missing += 1;
                problem(
                    &mut out,
                    format!("{name}: the photo {photo_id}.jpg is not in the photos folder"),
                );
                continue;
            }
            let n = planned_count.entry(product_id.clone()).or_default();
            if have.map(|e| e.count).unwrap_or(0) + *n >= MAX_PRODUCT_PHOTOS {
                out.over_limit += 1;
                problem(&mut out, format!("{name}: the product has {MAX_PRODUCT_PHOTOS} photos, {photo_id}.jpg is not added"));
                continue;
            }
            *n += 1;
            let id = new_id();
            plan.push(Planned {
                product_id: product_id.clone(),
                source,
                src,
                file: format!("{id}.jpg"),
                id,
            });
        }
    }

    // The image files, on all cores, outside the database lock.
    let results = make_all(&plan, photo_dir);
    let mut good: Vec<&Planned> = Vec::with_capacity(plan.len());
    for (p, r) in plan.iter().zip(&results) {
        match r {
            Ok(()) => good.push(p),
            Err(e) => {
                out.bad_file += 1;
                problem(
                    &mut out,
                    format!(
                        "photos/{}: {e}",
                        p.src
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_default()
                    ),
                );
            }
        }
    }

    // The records, in one transaction.
    let saved = db.with_tx(|tx| {
        let at = now();
        let mut touched: Vec<String> = Vec::new();
        for p in &good {
            let e = existing.entry(p.product_id.clone()).or_default();
            let is_main = !e.has_main;
            let inserted = tx
                .execute(
                    "INSERT INTO product_photo(id,product_id,file,sort_order,is_main,source,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?7)
                     ON CONFLICT DO NOTHING",
                    params![p.id, p.product_id, p.file, e.next_order, is_main, p.source, at],
                )
                .map_err(internal)?;
            if inserted == 0 {
                continue;
            }
            e.has_main = true;
            e.next_order += 1;
            e.count += 1;
            if !touched.contains(&p.product_id) {
                touched.push(p.product_id.clone());
            }
        }
        for product_id in &touched {
            let photos = photos_of(tx, Some(photo_dir), product_id)?;
            audit(tx, ctx, "product_photo", product_id, "import", "", &to_json(&photos))?;
        }
        Ok(touched.len())
    });
    match saved {
        Ok(products) => {
            let in_db: HashSet<String> = db
                .with_conn(|c| {
                    query_all(c, "SELECT id FROM product_photo", [], |r| {
                        r.get::<_, String>(0)
                    })
                })?
                .into_iter()
                .collect();
            for p in &good {
                if in_db.contains(&p.id) {
                    out.added += 1;
                } else {
                    out.skipped += 1;
                    remove_files(photo_dir, &p.file);
                }
            }
            out.products = products as u32;
            Ok(out)
        }
        Err(e) => {
            for p in &good {
                remove_files(photo_dir, &p.file);
            }
            Err(e)
        }
    }
}
