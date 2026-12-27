//! Auto-update logic for Rasidu: versions, the GitHub release data, the file checks
//! (size, SHA-256 and ed25519 signature), the download flow, the database backup
//! before an install, and the start of the installer.
//!
//! The crate has no UI code. The app (`crates/rasidu-app/src/updater.rs`) calls it
//! from a background thread. The tests use a fake `Fetch` and do not use the network.

pub mod check;
pub mod install;
pub mod keys;
pub mod release;
pub mod verify;
pub mod version;

#[cfg(feature = "sqlite")]
pub mod backup;
#[cfg(feature = "http")]
pub mod http;

/// The GitHub repository that has the code and the releases.
pub const REPO: &str = "Jp-tek/rasidu-pos";
/// The GitHub API address of the newest stable release.
pub const LATEST_URL: &str = "https://api.github.com/repos/Jp-tek/rasidu-pos/releases/latest";
/// The releases page for people.
pub const RELEASES_PAGE: &str = "https://github.com/Jp-tek/rasidu-pos/releases";
/// The User-Agent of each request. GitHub refuses a request without one.
pub const USER_AGENT: &str = "rasidu-pos-updater";

/// The asset names of a release.
pub const INSTALLER_ASSET: &str = "Rasidu-Setup-x64.exe";
pub const SHA256_ASSET: &str = "Rasidu-Setup-x64.exe.sha256";
pub const SIG_ASSET: &str = "Rasidu-Setup-x64.exe.sig";

/// The ed25519 public key of the release signing key (base64 of the 32 key bytes).
/// The private key is the GitHub Actions secret `RASIDU_SIGNING_KEY`.
/// To change the key, see docs/RELEASING.md.
pub const RELEASE_PUBLIC_KEY: &str = "WRlcSytHqWMDmA5bGRuoAk0hTS0mfTXiIRXOnxpBYcQ=";

#[cfg(test)]
mod tests {
    #[test]
    fn embedded_public_key_is_valid() {
        assert!(crate::keys::parse_public_key(crate::RELEASE_PUBLIC_KEY).is_ok());
        assert!(crate::LATEST_URL.contains(crate::REPO));
        assert!(crate::RELEASES_PAGE.contains(crate::REPO));
    }
}
