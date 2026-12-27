//! Auto-update wiring: the background check, the update bar, the settings section
//! "About and updates", and the install (now, or when the app closes).
//!
//! The logic without UI is in the `rasidu-update` crate. The rules:
//! - The check runs 60 s after the start and then every 6 hours, on its own thread.
//!   The switch "Check for updates automatically" (`Prefs::auto_update`) stops the
//!   automatic checks. "Check now" always runs.
//! - Only a downloaded installer with a correct size, SHA-256 and signature is "ready".
//! - The app never installs while a bill has lines or the payment dialog is open
//!   (`rasidu_update::install::install_block`).
//! - Before the install, the app saves a backup of `rasidu.db` to
//!   `<data dir>/backups/rasidu-before-update-<version>-<time>.db` (the newest 5 stay).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use rasidu_update::check::{self, Config, Outcome, Ready};
use rasidu_update::install::{self, AppActivity, INSTALL_SUPPORTED};
use rasidu_update::version::Version;
use rasidu_update::{RELEASES_PAGE, RELEASE_PUBLIC_KEY};
use slint::ComponentHandle;

use crate::app::{bg, data_dir, globals, toast, with};
use crate::{dates, AppWindow, Shell, UpdateState};

/// The app version: the compile-time `RASIDU_VERSION` (the release workflow sets it
/// from the tag, without the leading "v"), else the Cargo package version.
pub const APP_VERSION: &str = app_version();

const fn app_version() -> &'static str {
    match option_env!("RASIDU_VERSION") {
        Some(v) if !v.is_empty() => v,
        _ => env!("CARGO_PKG_VERSION"),
    }
}

const FIRST_CHECK: Duration = Duration::from_secs(60);
const CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);

/// The state that the check thread and the UI thread share.
#[derive(Default)]
struct Shared {
    ready: Option<Ready>,
    /// A version that the app tried to install before, but the app version did not change.
    /// The automatic check skips it. "Check now" tries it again.
    failed: Option<String>,
}

static SHARED: Mutex<Shared> = Mutex::new(Shared {
    ready: None,
    failed: None,
});
static AUTO: AtomicBool = AtomicBool::new(true);
/// The app started the installer. The close must not start it again.
static LAUNCHED: AtomicBool = AtomicBool::new(false);
static TX: OnceLock<Mutex<Sender<()>>> = OnceLock::new();

fn shared<R>(f: impl FnOnce(&mut Shared) -> R) -> R {
    match SHARED.lock() {
        Ok(mut s) => f(&mut s),
        Err(p) => f(&mut p.into_inner()),
    }
}

fn updates_dir(data: &Path) -> PathBuf {
    data.join("updates")
}

fn now_rfc3339() -> String {
    chrono::Local::now().to_rfc3339()
}

fn log(line: &str) {
    check::log(
        &updates_dir(&data_dir()),
        &chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        line,
    );
}

fn current_version() -> Option<Version> {
    Version::parse(APP_VERSION)
}

// ---------- Pure helpers ----------

/// The result text for the settings page and the log.
pub fn outcome_text(o: &Outcome, can_install: bool) -> String {
    match o {
        Outcome::UpToDate { .. } => format!("Rasidu is up to date (v{APP_VERSION})."),
        Outcome::Available { version } if !can_install => {
            format!("Version {version} is available. The app installs updates only on Windows.")
        }
        Outcome::Available { version } => format!("Version {version} is available."),
        Outcome::Ready(r) => format!("Update v{} is downloaded and checked.", r.version),
        Outcome::Skipped { version } => format!(
            "The install of v{version} did not complete before. Click \"Check now\" to try again."
        ),
        Outcome::Failed(e) => format!("The check did not complete: {e}."),
    }
}

/// The failed install, if any: the attempt version is higher than the app version.
pub fn failed_attempt(attempt: Option<&str>, current: &Version) -> Option<String> {
    let v = Version::parse(attempt?)?;
    (v > *current).then(|| v.to_string())
}

// ---------- Start ----------

/// Sets the UI values and starts the check thread. Call it one time at the start.
pub fn init(ui: &AppWindow) {
    let st = ui.global::<UpdateState>();
    st.set_current_version(APP_VERSION.into());
    st.set_releases_url(RELEASES_PAGE.into());
    let auto = with(|s| s.prefs.auto_update);
    AUTO.store(auto, Ordering::SeqCst);
    st.set_auto_check(auto);
    fill_last_check(ui);

    let weak = ui.as_weak();
    st.on_install_now(move || {
        if let Some(ui) = weak.upgrade() {
            install_now(&ui);
        }
    });
    let weak = ui.as_weak();
    st.on_refresh(move || {
        if let Some(ui) = weak.upgrade() {
            refresh_block(&ui);
        }
    });
    st.on_check_now(check_now);
    let weak = ui.as_weak();
    st.on_auto_toggled(move |on| {
        if let Some(ui) = weak.upgrade() {
            set_auto(&ui, on);
        }
    });
    st.on_open_releases(|| open_url(RELEASES_PAGE));

    let Some(current) = current_version() else {
        log(&format!(
            "The app version {APP_VERSION:?} is not a semantic version. Updates are off."
        ));
        return;
    };
    let data = data_dir();
    let (tx, rx) = channel::<()>();
    let _ = TX.set(Mutex::new(tx));
    let _ = std::thread::Builder::new()
        .name("updater".into())
        .spawn(move || {
            let dir = updates_dir(&data);
            // An install that did not change the version: skip that version in the automatic checks.
            let attempt = install::read_attempt(&dir);
            match failed_attempt(attempt.as_deref(), &current) {
                Some(v) => {
                    check::log(
                        &dir,
                        &stamp(),
                        &format!("The install of v{v} did not complete. The app has v{current}."),
                    );
                    shared(|s| s.failed = Some(v));
                }
                None if attempt.is_some() => {
                    check::log(
                        &dir,
                        &stamp(),
                        &format!("The update to v{current} is installed."),
                    );
                    install::clear_attempt(&dir);
                }
                None => {}
            }
            // A verified installer from an earlier start.
            if let Some(r) = check::load_ready(&dir, &current, RELEASE_PUBLIC_KEY) {
                if shared(|s| s.failed.as_deref() != Some(r.version.as_str())) {
                    set_ready(Some(r));
                }
            }
            let mut wait = FIRST_CHECK;
            loop {
                let manual = match rx.recv_timeout(wait) {
                    Ok(()) => true,
                    Err(RecvTimeoutError::Timeout) => false,
                    Err(RecvTimeoutError::Disconnected) => return,
                };
                wait = CHECK_EVERY;
                if manual || AUTO.load(Ordering::SeqCst) {
                    run_check(&dir, &current, manual);
                }
            }
        });
}

fn stamp() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

/// One check on the updater thread. The result goes to the UI thread.
fn run_check(dir: &Path, current: &Version, manual: bool) {
    on_ui(|ui| ui.global::<UpdateState>().set_checking(true));
    let skip = if manual {
        None
    } else {
        shared(|s| s.failed.clone())
    };
    let cfg = Config {
        dir: dir.to_path_buf(),
        current: current.clone(),
        public_key: RELEASE_PUBLIC_KEY,
        download: INSTALL_SUPPORTED,
        skip_version: skip,
    };
    let fetch = rasidu_update::http::UreqFetch::new();
    let outcome = check::check(&fetch, &cfg);
    let text = outcome_text(&outcome, INSTALL_SUPPORTED);
    check::log(dir, &stamp(), &text);
    match &outcome {
        Outcome::Ready(r) => {
            if manual {
                shared(|s| s.failed = None);
            }
            set_ready(Some(r.clone()));
        }
        Outcome::UpToDate { .. } => set_ready(None),
        _ => {}
    }
    let at = now_rfc3339();
    on_ui(move |ui| {
        ui.global::<UpdateState>().set_checking(false);
        with(|s| {
            s.prefs.update_checked_at = at;
            s.prefs.update_result = text.clone();
        });
        crate::prefs::save(&data_dir(), &with(|s| s.prefs.clone()));
        fill_last_check(ui);
        if manual {
            toast(
                ui,
                &text,
                if matches!(outcome, Outcome::Failed(_)) {
                    2
                } else {
                    0
                },
            );
        }
    });
}

fn set_ready(r: Option<Ready>) {
    let version = r.as_ref().map(|r| r.version.clone()).unwrap_or_default();
    shared(|s| s.ready = r);
    on_ui(move |ui| {
        ui.global::<UpdateState>().set_ready_version(version.into());
        refresh_block(ui);
    });
}

fn on_ui(f: impl FnOnce(&AppWindow) + Send + 'static) {
    let Some(g) = globals() else { return };
    let weak = g.ui.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = weak.upgrade() {
            f(&ui);
        }
    });
}

// ---------- UI handlers ----------

/// Fills the settings section. The values are live in `UpdateState`.
pub fn show(ui: &AppWindow) {
    fill_last_check(ui);
    refresh_block(ui);
}

fn fill_last_check(ui: &AppWindow) {
    let (at, result) = with(|s| {
        (
            s.prefs.update_checked_at.clone(),
            s.prefs.update_result.clone(),
        )
    });
    let st = ui.global::<UpdateState>();
    st.set_last_check(if at.is_empty() {
        "Not yet".into()
    } else {
        dates::fmt_date_time(&at).into()
    });
    st.set_last_result(result.into());
}

fn check_now() {
    if let Some(tx) = TX.get().and_then(|t| t.lock().ok()) {
        let _ = tx.send(());
    }
}

/// The switch "Check for updates automatically". Only a user with the admin permission changes it.
fn set_auto(ui: &AppWindow, on: bool) {
    if !crate::app::can(rasidu_core::perm::ADMIN_MANAGE) {
        ui.global::<UpdateState>()
            .set_auto_check(AUTO.load(Ordering::SeqCst));
        return;
    }
    AUTO.store(on, Ordering::SeqCst);
    with(|s| s.prefs.auto_update = on);
    crate::prefs::save(&data_dir(), &with(|s| s.prefs.clone()));
    ui.global::<UpdateState>().set_auto_check(on);
}

/// The app state that can stop an install, read on the UI thread.
fn activity(ui: &AppWindow) -> AppActivity {
    AppActivity {
        cart_lines: with(|s| s.cart.lines.len()),
        saved_bill: data_dir().join("cart.json").exists(),
        payment_open: ui.global::<Shell>().get_modal() == "payment",
        unsaved_table: crate::screens::bulk_edit::has_unsaved_changes(),
    }
}

/// The reason why an install must wait now. Empty = it can start.
fn block_reason(ui: &AppWindow) -> &'static str {
    if !INSTALL_SUPPORTED {
        return "The app installs updates only on Windows.";
    }
    install::install_block(&activity(ui)).unwrap_or("")
}

fn refresh_block(ui: &AppWindow) {
    let st = ui.global::<UpdateState>();
    let reason = block_reason(ui);
    if st.get_block_reason() != reason {
        st.set_block_reason(reason.into());
    }
}

/// Checks the installer again, saves the backup and writes the attempt file.
/// It runs on the database worker thread, so no other database call runs at the same time.
fn prepare(data: &Path, ready: &Ready) -> Result<PathBuf, String> {
    let dir = updates_dir(data);
    let path = ready.path(&dir);
    rasidu_update::verify::verify_file(
        &path,
        Some(ready.size),
        &ready.sha256_text,
        &ready.sig_text,
        RELEASE_PUBLIC_KEY,
    )
    .map_err(|e| format!("The installer is not valid: {e}"))?;
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let backup = rasidu_update::backup::backup_database(
        &data.join("rasidu.db"),
        &data.join("backups"),
        &ready.version,
        &stamp,
    )
    .map_err(|e| format!("The backup did not complete, so the update did not start: {e}"))?;
    install::write_attempt(&dir, &ready.version).map_err(|e| e.to_string())?;
    check::log(
        &dir,
        &self::stamp(),
        &format!("Backup saved to {}.", backup.display()),
    );
    Ok(path)
}

fn launch(path: &Path, version: &str) -> Result<(), String> {
    let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
    match install::launch_installer(path) {
        Ok(()) => {
            LAUNCHED.store(true, Ordering::SeqCst);
            check::log(
                &dir,
                &stamp(),
                &format!("The installer for v{version} started."),
            );
            Ok(())
        }
        Err(e) => {
            install::clear_attempt(&dir);
            check::log(&dir, &stamp(), &format!("The installer did not start: {e}"));
            Err(format!("The installer did not start: {e}"))
        }
    }
}

fn install_now(ui: &AppWindow) {
    let reason = block_reason(ui);
    if !reason.is_empty() {
        toast(ui, reason, 2);
        return;
    }
    let Some(ready) = shared(|s| s.ready.clone()) else {
        return;
    };
    let st = ui.global::<UpdateState>();
    if st.get_installing() {
        return;
    }
    st.set_installing(true);
    let data = data_dir();
    bg(
        move |_b| prepare(&data, &ready).map(|p| (p, ready.version)),
        |ui, r| {
            let result = r.and_then(|(path, version)| launch(&path, &version));
            match result {
                Ok(()) => {
                    // The installer waits until this process stops, then starts the new version.
                    let _ = slint::quit_event_loop();
                }
                Err(e) => {
                    ui.global::<UpdateState>().set_installing(false);
                    toast(ui, &e, 2);
                }
            }
        },
    );
}

/// Installs a ready update when the window closes, if no bill is open.
/// Call it after the event loop stops.
pub fn on_exit(ui: &AppWindow) {
    if LAUNCHED.load(Ordering::SeqCst) || !INSTALL_SUPPORTED {
        return;
    }
    let Some(ready) = shared(|s| s.ready.clone()) else {
        return;
    };
    if let Some(reason) = install::install_block(&activity(ui)) {
        log(&format!("The update v{} waits: {reason}", ready.version));
        return;
    }
    let data = data_dir();
    let version = ready.version.clone();
    match crate::app::bg_blocking(move |_b| prepare(&data, &ready)) {
        Some(Ok(path)) => {
            let _ = launch(&path, &version);
        }
        Some(Err(e)) => log(&e),
        None => log("The database worker is not available. The update waits."),
    }
}

/// Opens a web page in the default browser.
fn open_url(url: &str) {
    #[cfg(windows)]
    let r = std::process::Command::new("rundll32")
        .args(["url.dll,FileProtocolHandler", url])
        .spawn();
    #[cfg(target_os = "macos")]
    let r = std::process::Command::new("open").arg(url).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let r = std::process::Command::new("xdg-open").arg(url).spawn();
    if let Err(e) = r {
        log(&format!("Cannot open {url}: {e}"));
    }
}

/// Debug step `update_ready:VERSION`: shows the update bar with a fake ready update.
#[cfg(debug_assertions)]
pub fn dev_ready(ui: &AppWindow, version: &str) {
    ui.global::<UpdateState>().set_ready_version(version.into());
    refresh_block(ui);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_version_is_a_semantic_version() {
        let v = current_version().expect("APP_VERSION must parse");
        assert_eq!(v.to_string(), APP_VERSION.trim_start_matches('v'));
    }

    #[test]
    fn a_failed_install_is_a_higher_attempt_version() {
        let cur = Version::parse("0.2.0").expect("v");
        assert_eq!(
            failed_attempt(Some("0.3.0"), &cur).as_deref(),
            Some("0.3.0")
        );
        assert_eq!(failed_attempt(Some("0.2.0"), &cur), None);
        assert_eq!(failed_attempt(Some("0.1.0"), &cur), None);
        assert_eq!(failed_attempt(Some("junk"), &cur), None);
        assert_eq!(failed_attempt(None, &cur), None);
    }

    #[test]
    fn outcome_texts_are_plain() {
        let up = outcome_text(
            &Outcome::UpToDate {
                latest: "0.1.0".into(),
            },
            true,
        );
        assert!(up.contains("up to date"));
        let mac = outcome_text(
            &Outcome::Available {
                version: "0.2.0".into(),
            },
            false,
        );
        assert!(mac.contains("only on Windows"));
        let fail = outcome_text(&Outcome::Failed("no connection (dns)".into()), true);
        assert_eq!(fail, "The check did not complete: no connection (dns).");
    }
}
