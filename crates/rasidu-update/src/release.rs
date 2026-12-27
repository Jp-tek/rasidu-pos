//! The GitHub "latest release" JSON, and the choice of the three update assets.

use serde::{Deserialize, Serialize};

use crate::version::Version;
use crate::{INSTALLER_ASSET, SHA256_ASSET, SIG_ASSET};

/// The largest installer that the updater accepts (bytes).
pub const MAX_INSTALLER_BYTES: u64 = 300 * 1024 * 1024;

#[derive(Deserialize)]
struct ApiRelease {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    assets: Vec<ApiAsset>,
}

#[derive(Deserialize)]
struct ApiAsset {
    name: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    browser_download_url: String,
}

/// A release that has the three update assets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Candidate {
    /// The version without the leading "v". Example: "0.2.0".
    pub version: String,
    pub tag: String,
    /// The release page on GitHub.
    pub page_url: String,
    pub installer_url: String,
    pub installer_size: u64,
    pub sha256_url: String,
    pub sig_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReleaseError {
    Json(String),
    Draft,
    PreRelease,
    BadTag(String),
    MissingAsset(&'static str),
    BadSize(u64),
}

impl std::fmt::Display for ReleaseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReleaseError::Json(e) => write!(f, "the release data is not valid JSON ({e})"),
            ReleaseError::Draft => write!(f, "the release is a draft"),
            ReleaseError::PreRelease => write!(f, "the release is a pre-release"),
            ReleaseError::BadTag(t) => write!(f, "the tag {t:?} is not a version vX.Y.Z"),
            ReleaseError::MissingAsset(n) => write!(f, "the release has no file {n}"),
            ReleaseError::BadSize(s) => write!(f, "the installer size {s} is not valid"),
        }
    }
}

/// Reads the release JSON and finds the installer, the SHA-256 file and the signature file.
/// A draft, a pre-release, or a tag that is not a version gives an error.
/// The version can still be lower than the app version: the caller compares.
pub fn parse_latest(json: &str) -> Result<(Version, Candidate), ReleaseError> {
    let r: ApiRelease =
        serde_json::from_str(json).map_err(|e| ReleaseError::Json(e.to_string()))?;
    if r.draft {
        return Err(ReleaseError::Draft);
    }
    let version =
        Version::parse(&r.tag_name).ok_or_else(|| ReleaseError::BadTag(r.tag_name.clone()))?;
    if r.prerelease || !version.is_stable() {
        return Err(ReleaseError::PreRelease);
    }
    let find = |name: &'static str| {
        r.assets
            .iter()
            .find(|a| a.name == name && !a.browser_download_url.is_empty())
            .ok_or(ReleaseError::MissingAsset(name))
    };
    let installer = find(INSTALLER_ASSET)?;
    let sha = find(SHA256_ASSET)?;
    let sig = find(SIG_ASSET)?;
    if installer.size == 0 || installer.size > MAX_INSTALLER_BYTES {
        return Err(ReleaseError::BadSize(installer.size));
    }
    let candidate = Candidate {
        version: version.to_string(),
        tag: r.tag_name.clone(),
        page_url: r.html_url.clone(),
        installer_url: installer.browser_download_url.clone(),
        installer_size: installer.size,
        sha256_url: sha.browser_download_url.clone(),
        sig_url: sig.browser_download_url.clone(),
    };
    Ok((version, candidate))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A release JSON in the GitHub form, with extra fields and extra assets.
    pub fn sample_json(tag: &str, size: u64) -> String {
        format!(
            r#"{{
  "url": "https://api.github.com/repos/Jp-tek/rasidu-pos/releases/1",
  "html_url": "https://github.com/Jp-tek/rasidu-pos/releases/tag/{tag}",
  "id": 1, "tag_name": "{tag}", "name": "Rasidu {tag}", "draft": false, "prerelease": false,
  "published_at": "2026-12-27T10:00:00Z", "body": "Notes",
  "assets": [
    {{"name": "rasidu-arm64.exe", "size": 5, "browser_download_url": "https://example.invalid/arm"}},
    {{"name": "Rasidu-Setup-x64.exe.sig", "size": 89, "browser_download_url": "https://example.invalid/sig"}},
    {{"name": "Rasidu-Setup-x64.exe", "size": {size}, "content_type": "application/x-msdownload", "browser_download_url": "https://example.invalid/exe"}},
    {{"name": "Rasidu-Setup-x64.exe.sha256", "size": 87, "browser_download_url": "https://example.invalid/sha"}}
  ]
}}"#
        )
    }

    #[test]
    fn picks_the_three_assets() {
        let (v, c) = parse_latest(&sample_json("v0.2.0", 1234)).expect("parse");
        assert_eq!(v, Version::parse("0.2.0").expect("v"));
        assert_eq!(c.version, "0.2.0");
        assert_eq!(c.tag, "v0.2.0");
        assert_eq!(c.installer_url, "https://example.invalid/exe");
        assert_eq!(c.installer_size, 1234);
        assert_eq!(c.sha256_url, "https://example.invalid/sha");
        assert_eq!(c.sig_url, "https://example.invalid/sig");
        assert!(c.page_url.ends_with("/tag/v0.2.0"));
    }

    #[test]
    fn rejects_bad_releases() {
        assert!(matches!(
            parse_latest("not json"),
            Err(ReleaseError::Json(_))
        ));
        assert_eq!(
            parse_latest(&sample_json("v0.3.0-beta.1", 10)),
            Err(ReleaseError::PreRelease)
        );
        assert_eq!(
            parse_latest(&sample_json("nightly", 10)),
            Err(ReleaseError::BadTag("nightly".into()))
        );
        assert_eq!(
            parse_latest(&sample_json("v0.2.0", 0)),
            Err(ReleaseError::BadSize(0))
        );
        let draft = sample_json("v0.2.0", 10).replace("\"draft\": false", "\"draft\": true");
        assert_eq!(parse_latest(&draft), Err(ReleaseError::Draft));
        let pre =
            sample_json("v0.2.0", 10).replace("\"prerelease\": false", "\"prerelease\": true");
        assert_eq!(parse_latest(&pre), Err(ReleaseError::PreRelease));
        let no_sig = sample_json("v0.2.0", 10).replace("Rasidu-Setup-x64.exe.sig", "other.sig");
        assert_eq!(
            parse_latest(&no_sig),
            Err(ReleaseError::MissingAsset(SIG_ASSET))
        );
        let no_exe = sample_json("v0.2.0", 10).replace("\"Rasidu-Setup-x64.exe\"", "\"x.exe\"");
        assert_eq!(
            parse_latest(&no_exe),
            Err(ReleaseError::MissingAsset(INSTALLER_ASSET))
        );
    }
}
