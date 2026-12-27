//! The install rules and the start of the installer.

use std::path::Path;

use crate::check::ATTEMPT_FILE;

/// `true` on the operating systems where the app can install an update (Windows).
pub const INSTALL_SUPPORTED: bool = cfg!(windows);

/// The installer arguments: `/S` = silent, `/RELAUNCH` = start rasidu.exe after the install.
pub const INSTALLER_ARGS: [&str; 2] = ["/S", "/RELAUNCH"];

/// The app state that can stop an install.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AppActivity {
    /// The lines of the bill on the checkout screen.
    pub cart_lines: usize,
    /// A saved open bill (`cart.json`) exists, for example of a user that signed out.
    pub saved_bill: bool,
    /// The payment dialog is open.
    pub payment_open: bool,
    /// The product table (bulk edit) has changes that are not saved.
    pub unsaved_table: bool,
}

/// The reason why an install must wait, or `None` when an install is safe now.
/// The rule: never install while a bill has lines or a payment is open.
pub fn install_block(a: &AppActivity) -> Option<&'static str> {
    if a.payment_open {
        Some("Finish the payment first.")
    } else if a.cart_lines > 0 || a.saved_bill {
        Some("Complete or hold the open bill first.")
    } else if a.unsaved_table {
        Some("Save or discard the product table changes first.")
    } else {
        None
    }
}

/// Saves the version of an install that the app starts now.
/// At the next start, a lower app version means that the install failed.
pub fn write_attempt(dir: &Path, version: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::write(
        dir.join(ATTEMPT_FILE),
        serde_json::json!({ "version": version }).to_string(),
    )
}

/// The version of the last install that the app started, if any.
pub fn read_attempt(dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(dir.join(ATTEMPT_FILE)).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    v.get("version")?.as_str().map(str::to_string)
}

pub fn clear_attempt(dir: &Path) {
    let _ = std::fs::remove_file(dir.join(ATTEMPT_FILE));
}

/// Starts the installer as a separate process (silent, then it starts the app again).
/// The installer waits until rasidu.exe stops. The caller must stop the app next.
#[cfg(windows)]
pub fn launch_installer(path: &Path) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    std::process::Command::new(path)
        .args(INSTALLER_ARGS)
        .current_dir(path.parent().unwrap_or(Path::new(".")))
        .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
}

/// Other operating systems cannot run the Windows installer.
#[cfg(not(windows))]
pub fn launch_installer(_path: &Path) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "the update installs only on Windows",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_install_while_a_bill_is_open() {
        let idle = AppActivity::default();
        assert_eq!(install_block(&idle), None);
        let cart = AppActivity {
            cart_lines: 1,
            ..idle
        };
        assert!(install_block(&cart).expect("block").contains("bill"));
        let saved = AppActivity {
            saved_bill: true,
            ..idle
        };
        assert!(install_block(&saved).is_some());
        let pay = AppActivity {
            payment_open: true,
            cart_lines: 2,
            ..idle
        };
        assert!(install_block(&pay).expect("block").contains("payment"));
        let table = AppActivity {
            unsaved_table: true,
            ..idle
        };
        assert!(install_block(&table).is_some());
    }

    #[test]
    fn attempt_file_round_trips() {
        let dir = tempfile::tempdir().expect("dir");
        assert_eq!(read_attempt(dir.path()), None);
        write_attempt(dir.path(), "0.2.0").expect("write");
        assert_eq!(read_attempt(dir.path()).as_deref(), Some("0.2.0"));
        clear_attempt(dir.path());
        assert_eq!(read_attempt(dir.path()), None);
    }

    #[cfg(not(windows))]
    #[test]
    fn launch_is_refused_outside_windows() {
        let e = launch_installer(Path::new("x.exe")).expect_err("refused");
        assert_eq!(e.kind(), std::io::ErrorKind::Unsupported);
    }
}
