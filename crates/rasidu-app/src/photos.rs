//! Product photos in the app: the decoded thumbnail cache, the native file and folder dialogs,
//! and the `--import-photos` command line.
//!
//! Speed on the software renderer: lists and the checkout show only the 96 px thumbnails. A worker thread decodes
//! them one time; the cache keeps the pixels. Only the photo dialog decodes a full photo.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use rasidu_api::{Backend, Ctx, PhotoImportResult, RoleKind};
use slint::{Image, Rgb8Pixel, SharedPixelBuffer};

/// Pixels of a decoded image. The type is `Send`, so a worker thread can make it.
pub type Pixels = SharedPixelBuffer<Rgb8Pixel>;

/// The cache keeps at most this many thumbnails. Then it starts again (a thumbnail is about 27 kB).
const CACHE_MAX: usize = 3000;
/// The photo dialog shows a photo at most this size on the long side.
const VIEW_MAX_SIDE: u32 = 1280;

fn cache() -> &'static Mutex<HashMap<String, Pixels>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Pixels>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Decodes an image file to pixels. A transparent pixel becomes white. `max_side` = 0 keeps the size.
pub fn decode_file(path: &Path, max_side: u32) -> Option<Pixels> {
    let mut decoder = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .into_decoder()
        .ok()?;
    let orientation = image::ImageDecoder::orientation(&mut decoder)
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut img = image::DynamicImage::from_decoder(decoder).ok()?;
    img.apply_orientation(orientation);
    if max_side > 0 && img.width().max(img.height()) > max_side {
        img = img.resize(max_side, max_side, image::imageops::FilterType::Triangle);
    }
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    if w == 0 || h == 0 {
        return None;
    }
    let mut buf = Pixels::new(w, h);
    for (dst, src) in buf.make_mut_slice().iter_mut().zip(rgba.pixels()) {
        let [r, g, b, a] = src.0;
        let a = u32::from(a);
        let mix = |c: u8| ((u32::from(c) * a + 255 * (255 - a)) / 255) as u8;
        *dst = Rgb8Pixel {
            r: mix(r),
            g: mix(g),
            b: mix(b),
        };
    }
    Some(buf)
}

/// The pixels of a thumbnail file, from the cache or from the file. Call it on a worker thread.
/// An empty path or a bad file gives `None`.
pub fn thumb_pixels(path: &str) -> Option<Pixels> {
    if path.is_empty() {
        return None;
    }
    if let Some(p) = cache().lock().ok().and_then(|c| c.get(path).cloned()) {
        return Some(p);
    }
    let pixels = decode_file(Path::new(path), rasidu_api::PHOTO_THUMB_SIDE)?;
    if let Ok(mut c) = cache().lock() {
        if c.len() >= CACHE_MAX {
            c.clear();
        }
        c.insert(path.to_string(), pixels.clone());
    }
    Some(pixels)
}

/// The main photo thumbnails of products: (product id, pixels). Call it on a worker thread.
pub fn main_thumbs(b: &dyn Backend, ids: Vec<String>) -> Vec<(String, Option<Pixels>)> {
    if ids.is_empty() {
        return Vec::new();
    }
    match b.main_photo_thumbs(ids.clone()) {
        Ok(list) => list
            .into_iter()
            .map(|(id, path)| (id, thumb_pixels(&path)))
            .collect(),
        Err(_) => ids.into_iter().map(|id| (id, None)).collect(),
    }
}

/// Pixels of a full photo for the photo dialog. Call it on a worker thread.
pub fn view_pixels(path: &str) -> Option<Pixels> {
    decode_file(Path::new(path), VIEW_MAX_SIDE)
}

/// Makes a Slint image (on the UI thread). No pixels give an empty image.
pub fn image(pixels: Option<&Pixels>) -> Image {
    pixels
        .map(|p| Image::from_rgb8(p.clone()))
        .unwrap_or_default()
}

/// Removes a thumbnail from the cache (after a photo is removed).
pub fn forget(path: &str) {
    if let Ok(mut c) = cache().lock() {
        c.remove(path);
    }
}

/// The native "open file" dialog for a JPG or PNG photo. Call it on the UI thread. `None` = cancelled.
pub fn pick_photo_file() -> Option<PathBuf> {
    rfd::FileDialog::new()
        .set_title("Choose a product photo")
        .add_filter(
            "Photo (JPG or PNG)",
            &["jpg", "jpeg", "png", "JPG", "JPEG", "PNG"],
        )
        .pick_file()
}

/// The native "choose folder" dialog. Call it on the UI thread. `None` = cancelled.
pub fn pick_folder(title: &str) -> Option<PathBuf> {
    rfd::FileDialog::new().set_title(title).pick_folder()
}

// ---------- Command line ----------

/// The value of `--import-photos <dir>` (or `--import-photos=<dir>`) in the program arguments.
/// `Some("")` = the option without a folder.
pub fn import_arg(args: &[String]) -> Option<String> {
    let mut it = args.iter().skip(1);
    while let Some(a) = it.next() {
        if a == "--import-photos" {
            return Some(it.next().cloned().unwrap_or_default());
        }
        if let Some(v) = a.strip_prefix("--import-photos=") {
            return Some(v.to_string());
        }
    }
    None
}

/// The user for a command line import: the first active owner, and the first active store.
pub fn owner_ctx(b: &dyn Backend) -> Result<Ctx, String> {
    let users = b.users().map_err(|e| e.to_string())?;
    let owner = users
        .iter()
        .find(|u| u.is_active && u.role == RoleKind::Owner)
        .ok_or("The database has no active owner. Open Rasidu and finish the setup first.")?;
    let stores = b.stores().map_err(|e| e.to_string())?;
    let store = stores
        .iter()
        .find(|s| s.is_active)
        .or(stores.first())
        .ok_or("The database has no store.")?;
    Ok(Ctx {
        user_id: owner.id.clone(),
        store_id: store.id.clone(),
        register_id: None,
    })
}

/// The lines that the command line prints after an import.
pub fn report_lines(r: &PhotoImportResult) -> Vec<String> {
    let mut lines = vec![
        format!("Item files read:          {}", r.items),
        format!("Photos added:             {}", r.added),
        format!("Products with new photos: {}", r.products),
        format!("Skipped (imported before): {}", r.skipped),
        format!("Unknown SKU (items):      {}", r.unknown_sku),
        format!("Missing photo files:      {}", r.missing),
        format!("Bad files:                {}", r.bad_file),
        format!(
            "Above the limit of {} photos: {}",
            rasidu_api::MAX_PRODUCT_PHOTOS,
            r.over_limit
        ),
    ];
    if !r.problems.is_empty() {
        lines.push("First problems:".into());
        lines.extend(r.problems.iter().take(20).map(|p| format!("  {p}")));
    }
    lines
}

/// Runs `rasidu --import-photos <dir>`: opens the database of the data folder, imports the photos, prints the
/// counts, and writes them to `<data dir>/photo-import.log`. Returns the exit code (0 = good).
pub fn run_cli_import(data_dir: &Path, stocktake_dir: &str) -> i32 {
    attach_console();
    let out = cli_import(data_dir, stocktake_dir);
    let (code, lines) = match out {
        Ok(lines) => (0, lines),
        Err(e) => (1, vec![format!("The photo import failed: {e}")]),
    };
    let text = lines.join("\n");
    println!("{text}");
    let log = format!(
        "[{}] rasidu --import-photos {stocktake_dir}\n{text}\n",
        chrono::Local::now().format("%Y-%m-%d %H:%M:%S")
    );
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(data_dir.join("photo-import.log"))
    {
        let _ = f.write_all(log.as_bytes());
    }
    code
}

fn cli_import(data_dir: &Path, stocktake_dir: &str) -> Result<Vec<String>, String> {
    if stocktake_dir.trim().is_empty() {
        return Err(
            "Give the stock-take data folder. Example: rasidu --import-photos D:\\stocktake\\data"
                .into(),
        );
    }
    std::fs::create_dir_all(data_dir)
        .map_err(|e| format!("cannot make the data folder {}: {e}", data_dir.display()))?;
    let db_path = data_dir.join("rasidu.db");
    if !db_path.is_file() {
        return Err(format!("there is no database at {}", db_path.display()));
    }
    let backend = rasidu_store::SqliteBackend::open(&db_path).map_err(|e| e.to_string())?;
    let ctx = owner_ctx(&backend)?;
    let start = std::time::Instant::now();
    let r = backend
        .import_photos_from_stocktake(&ctx, stocktake_dir)
        .map_err(|e| e.to_string())?;
    let mut lines = vec![
        format!("Database: {}", db_path.display()),
        format!("Stock-take folder: {stocktake_dir}"),
        format!(
            "Photo folder: {}",
            backend
                .photo_dir()
                .map(|d| d.display().to_string())
                .unwrap_or_default()
        ),
    ];
    lines.extend(report_lines(&r));
    lines.push(format!("Time: {} ms", start.elapsed().as_millis()));
    Ok(lines)
}

/// On Windows the release program has no console window. This connects the output to the console of the
/// command prompt that started the program, so that the counts show there.
#[cfg(windows)]
fn attach_console() {
    extern "system" {
        fn AttachConsole(process_id: u32) -> i32;
    }
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    // SAFETY: AttachConsole has no pointer arguments. A failure (no parent console) is harmless.
    unsafe {
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

#[cfg(not(windows))]
fn attach_console() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_argument_forms() {
        let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(import_arg(&args(&["rasidu.exe"])), None);
        assert_eq!(
            import_arg(&args(&[
                "rasidu.exe",
                "--import-photos",
                "D:\\stocktake\\data"
            ])),
            Some("D:\\stocktake\\data".into())
        );
        assert_eq!(
            import_arg(&args(&["rasidu", "--import-photos=/srv/st"])),
            Some("/srv/st".into())
        );
        assert_eq!(
            import_arg(&args(&["rasidu", "--import-photos"])),
            Some(String::new())
        );
    }

    #[test]
    fn thumbnails_decode_once_and_a_bad_file_gives_none() {
        let dir = std::env::temp_dir().join(format!("rasidu-app-photos-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let good = dir.join("t.jpg");
        image::RgbImage::from_pixel(96, 72, image::Rgb([200, 10, 10]))
            .save(&good)
            .unwrap();
        let p = thumb_pixels(&good.display().to_string()).unwrap();
        assert_eq!((p.width(), p.height()), (96, 72));
        // The second read comes from the cache, also after the file is gone.
        std::fs::remove_file(&good).unwrap();
        assert!(thumb_pixels(&good.display().to_string()).is_some());
        forget(&good.display().to_string());
        assert!(thumb_pixels(&good.display().to_string()).is_none());
        let bad = dir.join("bad.jpg");
        std::fs::write(&bad, b"no").unwrap();
        assert!(thumb_pixels(&bad.display().to_string()).is_none());
        assert!(thumb_pixels("").is_none());
        // A transparent PNG pixel becomes white.
        let png = dir.join("a.png");
        image::RgbaImage::from_pixel(4, 4, image::Rgba([0, 0, 0, 0]))
            .save(&png)
            .unwrap();
        let px = decode_file(&png, 0).unwrap();
        assert_eq!(
            px.as_slice()[0],
            Rgb8Pixel {
                r: 255,
                g: 255,
                b: 255
            }
        );
    }

    #[test]
    fn main_thumbs_give_pixels_only_for_products_with_a_photo() {
        let dir =
            std::env::temp_dir().join(format!("rasidu-app-main-thumbs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let be = rasidu_store::SqliteBackend::open(&dir.join("rasidu.db")).unwrap();
        be.onboard(rasidu_api::OnboardingInput {
            org_name: "Shop".into(),
            store: rasidu_api::Store {
                name: "Main".into(),
                state_code: "36".into(),
                ..Default::default()
            },
            owner_name: "Asha".into(),
            owner_username: "asha".into(),
            owner_password: "secret1".into(),
            owner_pin: "1234".into(),
            ..Default::default()
        })
        .unwrap();
        let ctx = owner_ctx(&be).unwrap();
        let mk = |name: &str, sku: &str| {
            be.save_product(
                &ctx,
                rasidu_api::Product {
                    name: name.into(),
                    sku: sku.into(),
                    base_unit: "pc".into(),
                    price: 1_000_000,
                    is_active: true,
                    ..Default::default()
                },
            )
            .unwrap()
        };
        let (with, without) = (mk("Soap", "S1"), mk("Oil", "O1"));
        let src = dir.join("src.png");
        image::RgbImage::from_pixel(400, 300, image::Rgb([9, 9, 9]))
            .save(&src)
            .unwrap();
        be.add_product_photo(&ctx, &with.id, &src.display().to_string())
            .unwrap();
        let list = main_thumbs(&be, vec![without.id.clone(), with.id.clone()]);
        assert_eq!(list[0].0, without.id);
        assert!(list[0].1.is_none());
        let px = list[1].1.as_ref().unwrap();
        assert_eq!((px.width(), px.height()), (96, 72));
        assert!(main_thumbs(&be, vec![]).is_empty());
    }

    #[test]
    fn command_line_import_uses_the_owner_and_reports_the_counts() {
        let dir = std::env::temp_dir().join(format!("rasidu-app-cli-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("st/items")).unwrap();
        std::fs::create_dir_all(dir.join("st/photos")).unwrap();
        // No database yet: an error, exit code 1.
        assert_eq!(
            run_cli_import(&dir.join("data"), &dir.join("st").display().to_string()),
            1
        );
        let data = dir.join("data");
        let be = rasidu_store::SqliteBackend::open(&data.join("rasidu.db")).unwrap();
        let session = be
            .onboard(rasidu_api::OnboardingInput {
                org_name: "Shop".into(),
                store: rasidu_api::Store {
                    name: "Main".into(),
                    state_code: "36".into(),
                    ..Default::default()
                },
                owner_name: "Asha".into(),
                owner_username: "asha".into(),
                owner_password: "secret1".into(),
                owner_pin: "1234".into(),
                ..Default::default()
            })
            .unwrap();
        let ctx = owner_ctx(&be).unwrap();
        assert_eq!(ctx.user_id, session.user.id);
        be.save_product(
            &ctx,
            rasidu_api::Product {
                name: "Amlip".into(),
                sku: "266".into(),
                base_unit: "tab".into(),
                price: 1_000_000,
                is_active: true,
                ..Default::default()
            },
        )
        .unwrap();
        std::fs::write(
            dir.join("st/items/266.json"),
            r#"{"sku":"266","photos":["a","b"]}"#,
        )
        .unwrap();
        image::RgbImage::from_pixel(300, 200, image::Rgb([1, 2, 3]))
            .save(dir.join("st/photos/a.jpg"))
            .unwrap();
        drop(be);
        assert_eq!(
            run_cli_import(&data, &dir.join("st").display().to_string()),
            0
        );
        let log = std::fs::read_to_string(data.join("photo-import.log")).unwrap();
        assert!(log.contains("Photos added:             1"), "{log}");
        assert!(log.contains("Missing photo files:      1"), "{log}");
        assert_eq!(
            std::fs::read_dir(data.join("photos/thumb"))
                .unwrap()
                .count(),
            1
        );
        assert_eq!(run_cli_import(&data, ""), 1);
    }
}
