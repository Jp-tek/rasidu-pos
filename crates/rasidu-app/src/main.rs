//! Rasidu local: desktop app entry point.
#![cfg_attr(
    all(not(debug_assertions), target_os = "windows"),
    windows_subsystem = "windows"
)]

slint::include_modules!();

mod admin;
mod ai_apps;
mod app;
mod auth;
mod cart;
mod checkout;
mod dates;
#[cfg(debug_assertions)]
mod dev;
#[cfg(test)]
mod flows_test;
mod forms;
mod money;
#[cfg(test)]
mod perm_test;
mod photos;
mod prefs;
mod print_wiring;
mod receipt_format;
mod screens;
mod shell;
mod shell_menu;
#[cfg(test)]
mod smoke_test;
mod sync_wiring;
mod updater;

use std::path::PathBuf;
use std::sync::Arc;

use rasidu_api::Backend;
use slint::ComponentHandle;

/// Finds the data directory. `RASIDU_DATA_DIR` overrides the OS app-data directory.
fn data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("RASIDU_DATA_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    directories::ProjectDirs::from("in", "Rasidu", "Rasidu")
        .map(|d| d.data_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from("rasidu-data"))
}

/// Writes each panic to `panic.log` in the data directory.
fn install_panic_hook(dir: PathBuf) {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("panic.log"))
        {
            let _ = writeln!(
                f,
                "[{}] {info}",
                chrono::Local::now().format("%Y-%m-%d %H:%M:%S")
            );
        }
        default(info);
    }));
}

fn main() {
    let dir = data_dir();
    // `rasidu --import-photos <stock-take data folder>`: import the photos, print the counts, and stop.
    let args: Vec<String> = std::env::args().collect();
    if let Some(stocktake) = photos::import_arg(&args) {
        std::process::exit(photos::run_cli_import(&dir, &stocktake));
    }
    let dir_error = std::fs::create_dir_all(&dir)
        .err()
        .map(|e| format!("Cannot make the data folder {}: {e}", dir.display()));
    install_panic_hook(dir.clone());

    let ui = match AppWindow::new() {
        Ok(ui) => ui,
        Err(e) => {
            eprintln!("Cannot start the window: {e}");
            std::process::exit(1);
        }
    };

    let db_path = dir.join("rasidu.db");
    let mut fatal = dir_error;
    let backend: Arc<dyn Backend> = match rasidu_store::SqliteBackend::open(&db_path) {
        Ok(b) => Arc::new(b),
        Err(e) => {
            fatal.get_or_insert(format!(
                "Cannot open the database {}: {e}",
                db_path.display()
            ));
            Arc::new(app::NullBackend)
        }
    };
    let (sync, sync_is_real) = sync_wiring::make_sync(&db_path, &dir.join("rasidu-sync.db"));
    app::init(backend, sync, sync_is_real, dir.clone(), ui.as_weak());

    let prefs = prefs::load(&dir);
    app::with(|s| s.prefs = prefs);
    shell::init(&ui);
    shell::apply_prefs(&ui);

    auth::wire(&ui);
    checkout::wire(&ui);
    forms::wire(&ui);
    screens::init_all(&ui);
    receipt_format::init(&ui);
    ai_apps::init(&ui);
    updater::init(&ui);

    let shell = ui.global::<Shell>();
    match fatal {
        Some(text) => {
            shell.set_fatal_text(text.into());
            shell.set_view("fatal".into());
        }
        None => auth::start(&ui),
    }

    if let Err(e) = ui.run() {
        eprintln!("Event loop error: {e}");
    }
    sync_wiring::stop();
    // A ready update installs now, when no bill is open. The installer starts the app again.
    updater::on_exit(&ui);
}
