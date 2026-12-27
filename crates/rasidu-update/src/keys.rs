//! The text forms of the ed25519 keys and of the signature.
//!
//! - Private key file: UTF-8 text. Lines that start with `#` and empty lines are ignored.
//!   The first other line is the base64 (standard alphabet, with padding) of the 32-byte
//!   ed25519 secret seed. The same text works as the GitHub Actions secret `RASIDU_SIGNING_KEY`.
//! - Public key: base64 of the 32-byte ed25519 public key (44 characters).
//! - Signature file (`<file>.sig`): base64 of the 64-byte ed25519 signature (88 characters)
//!   over the raw bytes of the file, then one newline. Plain ed25519 (RFC 8032), not ed25519ph.
//! - Checksum file (`<file>.sha256`): `<64 lowercase hex>  <file name>` and one newline
//!   (the `sha256sum` form).

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyError {
    /// The text has no key line, or the line is not base64 of the correct length.
    Format(&'static str),
    /// The public key bytes are not a valid ed25519 point.
    Invalid,
}

impl std::fmt::Display for KeyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            KeyError::Format(what) => write!(f, "{what}"),
            KeyError::Invalid => write!(f, "the public key is not a valid ed25519 key"),
        }
    }
}

fn key_line(text: &str) -> Option<&str> {
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#'))
}

fn decode_exact<const N: usize>(text: &str, what: &'static str) -> Result<[u8; N], KeyError> {
    let bytes = B64
        .decode(text.trim())
        .map_err(|_| KeyError::Format(what))?;
    bytes.try_into().map_err(|_| KeyError::Format(what))
}

/// Reads a private key file (see the module text).
pub fn parse_private_key(text: &str) -> Result<SigningKey, KeyError> {
    let line = key_line(text).ok_or(KeyError::Format("the private key text has no key line"))?;
    let seed: [u8; 32] = decode_exact(line, "the private key is not base64 of 32 bytes")?;
    Ok(SigningKey::from_bytes(&seed))
}

/// The private key file text for a key.
pub fn private_key_text(key: &SigningKey) -> String {
    format!(
        "# Rasidu release signing key (ed25519 seed, base64). Keep this file secret.\n{}\n",
        B64.encode(key.to_bytes())
    )
}

/// The public key of a private key, as base64.
pub fn public_key_b64(key: &SigningKey) -> String {
    B64.encode(key.verifying_key().to_bytes())
}

/// Reads a base64 public key.
pub fn parse_public_key(b64: &str) -> Result<VerifyingKey, KeyError> {
    let bytes: [u8; 32] = decode_exact(b64, "the public key is not base64 of 32 bytes")?;
    VerifyingKey::from_bytes(&bytes).map_err(|_| KeyError::Invalid)
}

/// Reads the text of a `.sig` file.
pub fn parse_signature(text: &str) -> Result<Signature, KeyError> {
    let line = key_line(text).ok_or(KeyError::Format("the signature file is empty"))?;
    let bytes: [u8; 64] = decode_exact(line, "the signature is not base64 of 64 bytes")?;
    Ok(Signature::from_bytes(&bytes))
}

/// Signs `data` and gives the text of the `.sig` file.
pub fn sign_text(key: &SigningKey, data: &[u8]) -> String {
    format!("{}\n", B64.encode(key.sign(data).to_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_key_text_round_trips_with_and_without_comments() {
        let key = SigningKey::from_bytes(&[7u8; 32]);
        let text = private_key_text(&key);
        assert!(text.starts_with('#'));
        assert_eq!(
            parse_private_key(&text).expect("file").to_bytes(),
            key.to_bytes()
        );
        // The GitHub secret can hold only the key line, with spaces or a CRLF end.
        let line = text.lines().nth(1).expect("line");
        let secret = format!("  {line}\r\n");
        assert_eq!(
            parse_private_key(&secret).expect("secret").to_bytes(),
            key.to_bytes()
        );
        assert!(parse_private_key("# only a comment\n").is_err());
        assert!(parse_private_key("AAAA").is_err());
    }

    #[test]
    fn public_key_and_signature_texts_parse() {
        let key = SigningKey::from_bytes(&[9u8; 32]);
        let pk = public_key_b64(&key);
        assert_eq!(pk.len(), 44);
        let vk = parse_public_key(&pk).expect("pk");
        let sig = sign_text(&key, b"data");
        assert_eq!(sig.trim_end().len(), 88);
        assert!(sig.ends_with('\n'));
        let s = parse_signature(&sig).expect("sig");
        assert!(vk.verify_strict(b"data", &s).is_ok());
        assert!(parse_public_key("short").is_err());
        assert!(parse_signature("").is_err());
        assert!(parse_signature("AAAA").is_err());
    }
}
