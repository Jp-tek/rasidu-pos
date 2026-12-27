//! One update check: read the latest release, download the installer, verify it,
//! and mark it ready. The network calls go through the `Fetch` trait, so the tests
//! use a fake and do not use the internet.
//!
//! Files in the updates folder:
//! - `Rasidu-Setup-x64-<version>.exe`: the verified installer (only the newest one).
//! - `<name>.part`: a download that is not complete. A check deletes it.
//! - `ready.json`: the data of the verified installer (`Ready`).
//! - `attempt.json`: the version of the last install that the app started.
//! - `update.log`: the log of the checks.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::release::{parse_latest, Candidate};
use crate::verify::{parse_sha256_file, verify_file};
use crate::version::{is_update, Version};
use crate::LATEST_URL;

/// The largest `.sha256` or `.sig` file (bytes).
const MAX_SMALL_FILE: u64 = 4096;
/// The largest release JSON (bytes).
const MAX_JSON: u64 = 2 * 1024 * 1024;
const READY_FILE: &str = "ready.json";
const LOG_FILE: &str = "update.log";
pub(crate) const ATTEMPT_FILE: &str = "attempt.json";

/// A network error. The app logs it and does not show it as an alarm.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchError {
    /// No connection, or the name does not resolve.
    Offline(String),
    Timeout,
    /// HTTP 403 or 429 from GitHub (the limit for requests without a token).
    RateLimited,
    /// HTTP 404: the repository or the release does not exist (yet).
    NotFound,
    Status(u16),
    /// The response is larger than the limit.
    TooLarge,
    Io(String),
}

impl std::fmt::Display for FetchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FetchError::Offline(e) => write!(f, "no connection ({e})"),
            FetchError::Timeout => write!(f, "the server did not answer in time"),
            FetchError::RateLimited => write!(f, "GitHub refused the request (rate limit)"),
            FetchError::NotFound => write!(f, "no release found"),
            FetchError::Status(s) => write!(f, "the server sent HTTP {s}"),
            FetchError::TooLarge => write!(f, "the response is too large"),
            FetchError::Io(e) => write!(f, "file error ({e})"),
        }
    }
}

/// The network access of the updater.
pub trait Fetch {
    /// Gets a text resource. `accept` is the HTTP Accept header. `max` is the size limit in bytes.
    fn get_text(&self, url: &str, accept: &str, max: u64) -> Result<String, FetchError>;
    /// Downloads a file to `dest` (the caller deletes it on error). Returns the byte count.
    fn download(&self, url: &str, dest: &Path, max: u64) -> Result<u64, FetchError>;
}

/// A verified installer in the updates folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ready {
    pub version: String,
    /// The file name in the updates folder.
    pub file: String,
    pub size: u64,
    /// The text of the `.sha256` file.
    pub sha256_text: String,
    /// The text of the `.sig` file.
    pub sig_text: String,
    pub page_url: String,
}

impl Ready {
    pub fn path(&self, dir: &Path) -> PathBuf {
        dir.join(&self.file)
    }
}

/// The result of one check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The app has the newest stable version. `latest` is the release version.
    UpToDate { latest: String },
    /// A newer version exists. The check did not download it (`download` is off).
    Available { version: String },
    /// A newer version is downloaded and verified.
    Ready(Ready),
    /// A newer version exists, but the check skips it (an install of it failed before).
    Skipped { version: String },
    /// The check failed. The text is for the log and the settings page.
    Failed(String),
}

/// The settings of a check.
pub struct Config<'a> {
    pub dir: PathBuf,
    pub current: Version,
    pub public_key: &'a str,
    /// Off: report a newer version but do not download it (a computer that cannot install).
    pub download: bool,
    /// A version to skip: an install of it did not change the app version.
    pub skip_version: Option<String>,
}

/// The installer file name for a version.
pub fn installer_file_name(version: &str) -> String {
    format!("Rasidu-Setup-x64-{version}.exe")
}

/// Runs one check. Errors do not panic; they give `Outcome::Failed`.
pub fn check(fetch: &dyn Fetch, cfg: &Config) -> Outcome {
    if let Err(e) = std::fs::create_dir_all(&cfg.dir) {
        return Outcome::Failed(format!("cannot make the updates folder: {e}"));
    }
    let json = match fetch.get_text(LATEST_URL, "application/vnd.github+json", MAX_JSON) {
        Ok(j) => j,
        Err(e) => return Outcome::Failed(e.to_string()),
    };
    let (version, cand) = match parse_latest(&json) {
        Ok(x) => x,
        Err(e) => return Outcome::Failed(e.to_string()),
    };
    if !is_update(&version, &cfg.current) {
        // Remove the installer of the current (or an older) version.
        clean(&cfg.dir, None);
        return Outcome::UpToDate {
            latest: cand.version,
        };
    }
    if cfg.skip_version.as_deref() == Some(cand.version.as_str()) {
        return Outcome::Skipped {
            version: cand.version,
        };
    }
    if let Some(r) = load_ready(&cfg.dir, &cfg.current, cfg.public_key) {
        if r.version == cand.version {
            return Outcome::Ready(r);
        }
    }
    if !cfg.download {
        return Outcome::Available {
            version: cand.version,
        };
    }
    match download_and_verify(fetch, cfg, &cand) {
        Ok(r) => Outcome::Ready(r),
        Err(e) => Outcome::Failed(e),
    }
}

fn download_and_verify(fetch: &dyn Fetch, cfg: &Config, cand: &Candidate) -> Result<Ready, String> {
    let sha256_text = fetch
        .get_text(&cand.sha256_url, "application/octet-stream", MAX_SMALL_FILE)
        .map_err(|e| format!("cannot get the .sha256 file: {e}"))?;
    parse_sha256_file(&sha256_text).map_err(|e| e.to_string())?;
    let sig_text = fetch
        .get_text(&cand.sig_url, "application/octet-stream", MAX_SMALL_FILE)
        .map_err(|e| format!("cannot get the .sig file: {e}"))?;
    let file = installer_file_name(&cand.version);
    let part = cfg.dir.join(format!("{file}.part"));
    let _ = std::fs::remove_file(&part);
    if let Err(e) = fetch.download(&cand.installer_url, &part, cand.installer_size) {
        let _ = std::fs::remove_file(&part);
        return Err(format!("the download failed: {e}"));
    }
    if let Err(e) = verify_file(
        &part,
        Some(cand.installer_size),
        &sha256_text,
        &sig_text,
        cfg.public_key,
    ) {
        // A bad file never stays on the disk.
        let _ = std::fs::remove_file(&part);
        return Err(format!("the downloaded installer is not valid: {e}"));
    }
    let path = cfg.dir.join(&file);
    if let Err(e) = std::fs::rename(&part, &path) {
        let _ = std::fs::remove_file(&part);
        return Err(format!("cannot keep the installer: {e}"));
    }
    let ready = Ready {
        version: cand.version.clone(),
        file: file.clone(),
        size: cand.installer_size,
        sha256_text,
        sig_text,
        page_url: cand.page_url.clone(),
    };
    write_json(&cfg.dir.join(READY_FILE), &ready)
        .map_err(|e| format!("cannot save ready.json: {e}"))?;
    clean(&cfg.dir, Some(&file));
    Ok(ready)
}

fn write_json<T: Serialize>(path: &Path, value: &T) -> std::io::Result<()> {
    let text = serde_json::to_string_pretty(value).map_err(std::io::Error::other)?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(tmp, path)
}

/// The ready installer, when it is newer than `current` and it passes the checks again.
/// A file that fails the checks is deleted.
pub fn load_ready(dir: &Path, current: &Version, public_key: &str) -> Option<Ready> {
    let text = std::fs::read_to_string(dir.join(READY_FILE)).ok()?;
    let ready: Ready = serde_json::from_str(&text).ok()?;
    let version = Version::parse(&ready.version)?;
    // The file name must be the plain name that the updater writes.
    if !is_update(&version, current) || ready.file != installer_file_name(&ready.version) {
        return None;
    }
    let path = ready.path(dir);
    match verify_file(
        &path,
        Some(ready.size),
        &ready.sha256_text,
        &ready.sig_text,
        public_key,
    ) {
        Ok(()) => Some(ready),
        Err(_) => {
            let _ = std::fs::remove_file(&path);
            let _ = std::fs::remove_file(dir.join(READY_FILE));
            None
        }
    }
}

/// Deletes the downloads in the updates folder. `keep` is the installer to keep
/// (with `ready.json`). The log and the attempt file stay.
pub fn clean(dir: &Path, keep: Option<&str>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let keep_it = name == LOG_FILE
            || name == ATTEMPT_FILE
            || (keep.is_some() && (Some(name.as_str()) == keep || name == READY_FILE));
        if !keep_it && e.path().is_file() {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Adds one line to `update.log`. The log restarts when it is larger than 256 KB.
pub fn log(dir: &Path, stamp: &str, line: &str) {
    use std::io::Write;
    let path = dir.join(LOG_FILE);
    if std::fs::metadata(&path)
        .map(|m| m.len() > 256 * 1024)
        .unwrap_or(false)
    {
        let _ = std::fs::remove_file(&path);
    }
    let _ = std::fs::create_dir_all(dir);
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = writeln!(f, "[{stamp}] {line}");
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::keys::{public_key_b64, sign_text};
    use crate::release::tests::sample_json;
    use crate::verify::sha256_file_text;
    use ed25519_dalek::SigningKey;
    use std::cell::RefCell;
    use std::collections::HashMap;

    /// A fake network: a map from URL to a response. It counts the calls.
    pub struct FakeFetch {
        pub texts: HashMap<String, Result<String, FetchError>>,
        pub files: HashMap<String, Vec<u8>>,
        pub calls: RefCell<Vec<String>>,
    }

    impl Fetch for FakeFetch {
        fn get_text(&self, url: &str, _accept: &str, _max: u64) -> Result<String, FetchError> {
            self.calls.borrow_mut().push(url.to_string());
            self.texts
                .get(url)
                .cloned()
                .unwrap_or(Err(FetchError::NotFound))
        }
        fn download(&self, url: &str, dest: &Path, max: u64) -> Result<u64, FetchError> {
            self.calls.borrow_mut().push(url.to_string());
            let data = self.files.get(url).ok_or(FetchError::NotFound)?;
            // Like the real client: write at most `max` bytes, then stop.
            let n = data.len().min(max as usize);
            std::fs::write(dest, &data[..n]).map_err(|e| FetchError::Io(e.to_string()))?;
            if data.len() as u64 > max {
                return Err(FetchError::TooLarge);
            }
            Ok(n as u64)
        }
    }

    pub fn key() -> SigningKey {
        SigningKey::from_bytes(&[11u8; 32])
    }

    /// A fake GitHub with a release `tag` and a signed installer.
    pub fn fake(tag: &str, installer: &[u8]) -> FakeFetch {
        let mut texts = HashMap::new();
        texts.insert(
            LATEST_URL.to_string(),
            Ok(sample_json(tag, installer.len() as u64)),
        );
        texts.insert(
            "https://example.invalid/sha".to_string(),
            Ok(sha256_file_text(installer, "Rasidu-Setup-x64.exe")),
        );
        texts.insert(
            "https://example.invalid/sig".to_string(),
            Ok(sign_text(&key(), installer)),
        );
        let mut files = HashMap::new();
        files.insert(
            "https://example.invalid/exe".to_string(),
            installer.to_vec(),
        );
        FakeFetch {
            texts,
            files,
            calls: RefCell::new(Vec::new()),
        }
    }

    fn cfg(dir: &Path, current: &str, pk: &str) -> Config<'static> {
        Config {
            dir: dir.to_path_buf(),
            current: Version::parse(current).expect("v"),
            public_key: Box::leak(pk.to_string().into_boxed_str()),
            download: true,
            skip_version: None,
        }
    }

    fn files(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir)
            .expect("dir")
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        v.sort();
        v
    }

    #[test]
    fn newer_release_downloads_verifies_and_is_ready() {
        let dir = tempfile::tempdir().expect("dir");
        let installer = b"MZ fake installer bytes".repeat(100);
        let f = fake("v0.2.0", &installer);
        // An old download of a different version and a broken part file.
        std::fs::write(dir.path().join("Rasidu-Setup-x64-0.1.5.exe"), b"old").expect("w");
        std::fs::write(dir.path().join("x.part"), b"part").expect("w");
        let out = check(&f, &cfg(dir.path(), "0.1.0", &public_key_b64(&key())));
        let Outcome::Ready(r) = out else {
            panic!("{out:?}")
        };
        assert_eq!(r.version, "0.2.0");
        assert_eq!(std::fs::read(r.path(dir.path())).expect("read"), installer);
        // Only the newest download stays.
        assert_eq!(
            files(dir.path()),
            vec!["Rasidu-Setup-x64-0.2.0.exe", "ready.json"]
        );
        // A second check uses the file on disk and does not download again.
        f.calls.borrow_mut().clear();
        let again = check(&f, &cfg(dir.path(), "0.1.0", &public_key_b64(&key())));
        assert_eq!(again, Outcome::Ready(r.clone()));
        assert_eq!(f.calls.borrow().as_slice(), &[LATEST_URL.to_string()]);
        // At the next start, load_ready checks the file again.
        let cur = Version::parse("0.1.0").expect("v");
        assert_eq!(
            load_ready(dir.path(), &cur, &public_key_b64(&key())),
            Some(r)
        );
    }

    #[test]
    fn same_or_older_release_is_up_to_date_and_cleans() {
        let dir = tempfile::tempdir().expect("dir");
        std::fs::write(dir.path().join("Rasidu-Setup-x64-0.2.0.exe"), b"done").expect("w");
        std::fs::write(dir.path().join("update.log"), b"log").expect("w");
        let f = fake("v0.2.0", b"x");
        let out = check(&f, &cfg(dir.path(), "0.2.0", &public_key_b64(&key())));
        assert_eq!(
            out,
            Outcome::UpToDate {
                latest: "0.2.0".into()
            }
        );
        assert_eq!(files(dir.path()), vec!["update.log"]);
        let out = check(&f, &cfg(dir.path(), "0.3.0", &public_key_b64(&key())));
        assert!(matches!(out, Outcome::UpToDate { .. }));
    }

    #[test]
    fn bad_signature_or_size_deletes_the_file() {
        let dir = tempfile::tempdir().expect("dir");
        let installer = b"real installer".repeat(50);
        // Signed with a different key than the app key.
        let f = fake("v0.2.0", &installer);
        let other = public_key_b64(&SigningKey::from_bytes(&[12u8; 32]));
        let out = check(&f, &cfg(dir.path(), "0.1.0", &other));
        assert!(
            matches!(&out, Outcome::Failed(t) if t.contains("signature")),
            "{out:?}"
        );
        assert!(files(dir.path()).is_empty());

        // The server sends a shorter file than the release says.
        let mut f = fake("v0.2.0", &installer);
        f.files.insert(
            "https://example.invalid/exe".into(),
            installer[..installer.len() - 3].to_vec(),
        );
        let out = check(&f, &cfg(dir.path(), "0.1.0", &public_key_b64(&key())));
        assert!(
            matches!(&out, Outcome::Failed(t) if t.contains("bytes")),
            "{out:?}"
        );
        assert!(files(dir.path()).is_empty());

        // The server sends a larger file: the download stops at the limit.
        let mut f = fake("v0.2.0", &installer);
        let mut big = installer.clone();
        big.extend_from_slice(b"extra");
        f.files.insert("https://example.invalid/exe".into(), big);
        let out = check(&f, &cfg(dir.path(), "0.1.0", &public_key_b64(&key())));
        assert!(
            matches!(&out, Outcome::Failed(t) if t.contains("too large")),
            "{out:?}"
        );
        assert!(files(dir.path()).is_empty());
    }

    #[test]
    fn network_errors_are_quiet_failures() {
        let dir = tempfile::tempdir().expect("dir");
        for err in [
            FetchError::RateLimited,
            FetchError::Timeout,
            FetchError::Offline("dns".into()),
            FetchError::NotFound,
        ] {
            let mut f = fake("v0.2.0", b"x");
            f.texts.insert(LATEST_URL.into(), Err(err.clone()));
            let out = check(&f, &cfg(dir.path(), "0.1.0", &public_key_b64(&key())));
            assert_eq!(out, Outcome::Failed(err.to_string()));
        }
        let mut f = fake("v0.2.0", b"x");
        f.texts.insert(LATEST_URL.into(), Ok("<html>".into()));
        assert!(matches!(
            check(&f, &cfg(dir.path(), "0.1.0", &public_key_b64(&key()))),
            Outcome::Failed(_)
        ));
    }

    #[test]
    fn skip_and_no_download_modes() {
        let dir = tempfile::tempdir().expect("dir");
        let f = fake("v0.2.0", b"installer");
        let mut c = cfg(dir.path(), "0.1.0", &public_key_b64(&key()));
        c.download = false;
        assert_eq!(
            check(&f, &c),
            Outcome::Available {
                version: "0.2.0".into()
            }
        );
        assert!(files(dir.path()).is_empty());
        c.download = true;
        c.skip_version = Some("0.2.0".into());
        assert_eq!(
            check(&f, &c),
            Outcome::Skipped {
                version: "0.2.0".into()
            }
        );
        // A pre-release is never an update.
        let f = fake("v0.3.0-beta.1", b"installer");
        assert!(matches!(check(&f, &c), Outcome::Failed(t) if t.contains("pre-release")));
    }

    #[test]
    fn changed_file_on_disk_is_not_ready() {
        let dir = tempfile::tempdir().expect("dir");
        let installer = b"installer".repeat(10);
        let f = fake("v0.2.0", &installer);
        let pk = public_key_b64(&key());
        let Outcome::Ready(r) = check(&f, &cfg(dir.path(), "0.1.0", &pk)) else {
            panic!("ready")
        };
        std::fs::write(r.path(dir.path()), b"changed by a virus").expect("w");
        let cur = Version::parse("0.1.0").expect("v");
        assert_eq!(load_ready(dir.path(), &cur, &pk), None);
        assert!(files(dir.path()).is_empty());
    }
}
