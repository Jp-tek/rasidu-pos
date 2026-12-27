//! The checks of a downloaded installer: size, SHA-256 and ed25519 signature.

use std::path::Path;

use sha2::{Digest, Sha256};

use crate::keys::{self, KeyError};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VerifyError {
    Size { expected: u64, actual: u64 },
    Sha256Format,
    Sha256Mismatch,
    Key(KeyError),
    Signature(KeyError),
    BadSignature,
    Io(String),
}

impl std::fmt::Display for VerifyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            VerifyError::Size { expected, actual } => {
                write!(
                    f,
                    "the file has {actual} bytes, the release says {expected}"
                )
            }
            VerifyError::Sha256Format => write!(f, "the .sha256 file has no SHA-256 value"),
            VerifyError::Sha256Mismatch => write!(f, "the SHA-256 of the file is not correct"),
            VerifyError::Key(e) => write!(f, "{e}"),
            VerifyError::Signature(e) => write!(f, "{e}"),
            VerifyError::BadSignature => write!(f, "the signature is not valid for this file"),
            VerifyError::Io(e) => write!(f, "cannot read the file: {e}"),
        }
    }
}

/// The SHA-256 of `data` as 64 lowercase hex characters.
pub fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// The text of a `.sha256` file: `<hex>  <file name>` and one newline.
pub fn sha256_file_text(data: &[u8], file_name: &str) -> String {
    format!("{}  {}\n", sha256_hex(data), file_name)
}

/// Reads the SHA-256 value from the text of a `.sha256` file. The first word is the value.
/// Upper case hex is accepted.
pub fn parse_sha256_file(text: &str) -> Result<String, VerifyError> {
    let word = text
        .split_whitespace()
        .next()
        .ok_or(VerifyError::Sha256Format)?;
    if word.len() != 64 || !word.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(VerifyError::Sha256Format);
    }
    Ok(word.to_ascii_lowercase())
}

/// Checks the size (when `expected_size` is given), the SHA-256 and the signature of `data`.
pub fn verify_bytes(
    data: &[u8],
    expected_size: Option<u64>,
    sha256_text: &str,
    sig_text: &str,
    public_key_b64: &str,
) -> Result<(), VerifyError> {
    if let Some(expected) = expected_size {
        let actual = data.len() as u64;
        if actual != expected {
            return Err(VerifyError::Size { expected, actual });
        }
    }
    let want = parse_sha256_file(sha256_text)?;
    if sha256_hex(data) != want {
        return Err(VerifyError::Sha256Mismatch);
    }
    let key = keys::parse_public_key(public_key_b64).map_err(VerifyError::Key)?;
    let sig = keys::parse_signature(sig_text).map_err(VerifyError::Signature)?;
    key.verify_strict(data, &sig)
        .map_err(|_| VerifyError::BadSignature)
}

/// Reads the file and calls `verify_bytes`.
pub fn verify_file(
    path: &Path,
    expected_size: Option<u64>,
    sha256_text: &str,
    sig_text: &str,
    public_key_b64: &str,
) -> Result<(), VerifyError> {
    let data = std::fs::read(path).map_err(|e| VerifyError::Io(e.to_string()))?;
    verify_bytes(&data, expected_size, sha256_text, sig_text, public_key_b64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::{public_key_b64, sign_text};
    use ed25519_dalek::SigningKey;

    fn setup() -> (Vec<u8>, String, String, String) {
        let key = SigningKey::from_bytes(&[3u8; 32]);
        let data: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
        let sha = sha256_file_text(&data, "Rasidu-Setup-x64.exe");
        let sig = sign_text(&key, &data);
        (data, sha, sig, public_key_b64(&key))
    }

    #[test]
    fn sha256_matches_a_known_value() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let text = sha256_file_text(b"abc", "x.exe");
        assert_eq!(parse_sha256_file(&text).expect("parse"), sha256_hex(b"abc"));
        assert_eq!(
            parse_sha256_file(&text.to_uppercase()).expect("upper"),
            sha256_hex(b"abc")
        );
        assert_eq!(parse_sha256_file(""), Err(VerifyError::Sha256Format));
        assert_eq!(
            parse_sha256_file("xyz  file"),
            Err(VerifyError::Sha256Format)
        );
    }

    #[test]
    fn good_file_passes() {
        let (data, sha, sig, pk) = setup();
        assert_eq!(
            verify_bytes(&data, Some(data.len() as u64), &sha, &sig, &pk),
            Ok(())
        );
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("a.exe");
        std::fs::write(&path, &data).expect("write");
        assert_eq!(verify_file(&path, None, &sha, &sig, &pk), Ok(()));
    }

    #[test]
    fn bad_signature_fails() {
        let (data, sha, sig, pk) = setup();
        // Change one character of the signature, but keep valid base64.
        let mut chars: Vec<char> = sig.chars().collect();
        chars[10] = if chars[10] == 'A' { 'B' } else { 'A' };
        let bad: String = chars.into_iter().collect();
        assert_eq!(
            verify_bytes(&data, None, &sha, &bad, &pk),
            Err(VerifyError::BadSignature)
        );
        assert!(matches!(
            verify_bytes(&data, None, &sha, "not base64!", &pk),
            Err(VerifyError::Signature(_))
        ));
    }

    #[test]
    fn wrong_key_fails() {
        let (data, sha, sig, _) = setup();
        let other = public_key_b64(&SigningKey::from_bytes(&[4u8; 32]));
        assert_eq!(
            verify_bytes(&data, None, &sha, &sig, &other),
            Err(VerifyError::BadSignature)
        );
        assert!(matches!(
            verify_bytes(&data, None, &sha, &sig, "AAAA"),
            Err(VerifyError::Key(_))
        ));
    }

    #[test]
    fn truncated_or_changed_file_fails() {
        let (data, sha, sig, pk) = setup();
        let short = &data[..data.len() - 1];
        assert_eq!(
            verify_bytes(short, Some(data.len() as u64), &sha, &sig, &pk),
            Err(VerifyError::Size {
                expected: data.len() as u64,
                actual: data.len() as u64 - 1
            })
        );
        // Without the size check, the SHA-256 check stops it.
        assert_eq!(
            verify_bytes(short, None, &sha, &sig, &pk),
            Err(VerifyError::Sha256Mismatch)
        );
        // A changed file with a matching (attacker) SHA-256 still fails the signature check.
        let mut changed = data.clone();
        changed[500] ^= 1;
        let sha2 = sha256_file_text(&changed, "Rasidu-Setup-x64.exe");
        assert_eq!(
            verify_bytes(&changed, None, &sha2, &sig, &pk),
            Err(VerifyError::BadSignature)
        );
    }
}
