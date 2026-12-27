//! Semantic versions (semver 2.0 precedence) for the update check.

use std::cmp::Ordering;
use std::fmt;

/// A version `MAJOR.MINOR.PATCH`, with an optional pre-release part (`-beta.1`).
/// Build metadata (`+abc`) is accepted and ignored, as semver says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    /// The dot-separated pre-release identifiers. Empty = a stable version.
    pub pre: Vec<String>,
}

impl Version {
    /// Parses "1.2.3", "v1.2.3", "1.2.3-beta.1" or "1.2.3+build". Returns `None` for other text.
    pub fn parse(text: &str) -> Option<Version> {
        let t = text.trim();
        let t = t
            .strip_prefix('v')
            .or_else(|| t.strip_prefix('V'))
            .unwrap_or(t);
        let t = t.split('+').next()?;
        let (core, pre) = match t.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (t, None),
        };
        let mut parts = core.split('.');
        let num = |p: Option<&str>| -> Option<u64> {
            let p = p?;
            if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            p.parse().ok()
        };
        let major = num(parts.next())?;
        let minor = num(parts.next())?;
        let patch = num(parts.next())?;
        if parts.next().is_some() {
            return None;
        }
        let pre = match pre {
            None => Vec::new(),
            Some(p) => {
                let ids: Vec<String> = p.split('.').map(str::to_string).collect();
                let valid = |id: &String| {
                    !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                };
                if !ids.iter().all(valid) {
                    return None;
                }
                ids
            }
        };
        Some(Version {
            major,
            minor,
            patch,
            pre,
        })
    }

    /// `true` when the version has no pre-release part.
    pub fn is_stable(&self) -> bool {
        self.pre.is_empty()
    }
}

fn cmp_ident(a: &str, b: &str) -> Ordering {
    let num = |s: &str| {
        if s.bytes().all(|c| c.is_ascii_digit()) {
            s.parse::<u64>().ok()
        } else {
            None
        }
    };
    match (num(a), num(b)) {
        (Some(x), Some(y)) => x.cmp(&y),
        // A numeric identifier is lower than an alphanumeric one.
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => a.cmp(b),
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (self.pre.is_empty(), other.pre.is_empty()) {
                (true, true) => Ordering::Equal,
                // A stable version is higher than its pre-releases.
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => {
                    for (a, b) in self.pre.iter().zip(other.pre.iter()) {
                        let o = cmp_ident(a, b);
                        if o != Ordering::Equal {
                            return o;
                        }
                    }
                    self.pre.len().cmp(&other.pre.len())
                }
            })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if !self.pre.is_empty() {
            write!(f, "-{}", self.pre.join("."))?;
        }
        Ok(())
    }
}

/// `true` when `remote` is a stable version and higher than `current`.
/// The stable check skips pre-release tags such as v0.3.0-beta.1.
pub fn is_update(remote: &Version, current: &Version) -> bool {
    remote.is_stable() && remote > current
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap_or_else(|| panic!("parse {s}"))
    }

    #[test]
    fn parses_tags_and_rejects_bad_text() {
        assert_eq!(v("v1.2.3"), v("1.2.3"));
        assert_eq!(v(" V0.10.0 ").to_string(), "0.10.0");
        assert_eq!(v("1.2.3-beta.1").pre, vec!["beta", "1"]);
        assert_eq!(v("1.2.3+build.5"), v("1.2.3"));
        for bad in [
            "",
            "1",
            "1.2",
            "1.2.3.4",
            "a.b.c",
            "1.2.x",
            "1.2.3-",
            "1.2.3-a..b",
            "-1.2.3",
            "1.2.-3",
            "v",
            "1.2.3 beta",
        ] {
            assert!(Version::parse(bad).is_none(), "{bad} must not parse");
        }
    }

    #[test]
    fn compares_numbers_not_text() {
        assert!(v("0.10.0") > v("0.9.9"));
        assert!(v("1.0.0") > v("0.99.99"));
        assert!(v("0.2.10") > v("0.2.9"));
        assert_eq!(v("0.2.0").cmp(&v("v0.2.0")), Ordering::Equal);
    }

    #[test]
    fn pre_release_precedence_follows_semver() {
        // The example list from semver.org, in order.
        let list = [
            "1.0.0-alpha",
            "1.0.0-alpha.1",
            "1.0.0-alpha.beta",
            "1.0.0-beta",
            "1.0.0-beta.2",
            "1.0.0-beta.11",
            "1.0.0-rc.1",
            "1.0.0",
        ];
        for pair in list.windows(2) {
            assert!(v(pair[0]) < v(pair[1]), "{} < {}", pair[0], pair[1]);
        }
    }

    #[test]
    fn update_needs_a_higher_stable_version() {
        assert!(is_update(&v("0.2.0"), &v("0.1.0")));
        assert!(!is_update(&v("0.1.0"), &v("0.1.0")));
        assert!(!is_update(&v("0.0.9"), &v("0.1.0")));
        // A pre-release tag is skipped, also when it is higher.
        assert!(!is_update(&v("0.3.0-beta.1"), &v("0.2.0")));
        // A stable release is an update for its own pre-release.
        assert!(is_update(&v("0.3.0"), &v("0.3.0-beta.1")));
    }
}
