//! rasidu-sign: the release signing tool for the Rasidu installer.
//!
//! Commands:
//!   rasidu-sign keygen <out private key file>     Makes a key pair. Prints the public key.
//!   rasidu-sign pubkey <private key>              Prints the public key of a private key.
//!   rasidu-sign sign <private key> <file>         Writes <file>.sig and <file>.sha256.
//!   rasidu-sign verify <public key|embedded> <file>
//!                                                 Checks <file> with <file>.sig and <file>.sha256.
//!
//! <private key> is a file path, or `env:NAME` to read the key text from the environment
//! variable NAME (for GitHub Actions). The formats are in crates/rasidu-update/src/keys.rs.
//! `embedded` is the public key that the app has (rasidu_update::RELEASE_PUBLIC_KEY).

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use ed25519_dalek::SigningKey;
use rasidu_update::keys;
use rasidu_update::verify;

const USAGE: &str = "usage:
  rasidu-sign keygen <out private key file>
  rasidu-sign pubkey <private key file | env:NAME>
  rasidu-sign sign <private key file | env:NAME> <file>
  rasidu-sign verify <public key base64 | embedded> <file>";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["keygen", out] => keygen(Path::new(out)),
        ["pubkey", key] => read_key(key).map(|k| println!("{}", keys::public_key_b64(&k))),
        ["sign", key, file] => read_key(key).and_then(|k| sign(&k, Path::new(file))),
        ["verify", pk, file] => verify_file(pk, Path::new(file)),
        _ => Err(USAGE.to_string()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn read_key(source: &str) -> Result<SigningKey, String> {
    let text = match source.strip_prefix("env:") {
        Some(name) => std::env::var(name).map_err(|_| format!("the variable {name} is not set"))?,
        None => {
            std::fs::read_to_string(source).map_err(|e| format!("cannot read {source}: {e}"))?
        }
    };
    keys::parse_private_key(&text).map_err(|e| e.to_string())
}

/// Writes a new private key to `out` (mode 600 on Unix). It does not replace a file.
fn keygen(out: &Path) -> Result<(), String> {
    if out.exists() {
        return Err(format!(
            "{} exists. Remove it first, or use a different path.",
            out.display()
        ));
    }
    let mut seed = [0u8; 32];
    getrandom::getrandom(&mut seed).map_err(|e| format!("no random source: {e}"))?;
    let key = SigningKey::from_bytes(&seed);
    seed = [0u8; 32];
    let _ = seed;
    if let Some(parent) = out.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    write_private(out, &keys::private_key_text(&key))?;
    eprintln!("Private key written to {}. Keep it secret.", out.display());
    println!("{}", keys::public_key_b64(&key));
    Ok(())
}

#[cfg(unix)]
fn write_private(out: &Path, text: &str) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(out)
        .map_err(|e| format!("cannot write {}: {e}", out.display()))?;
    f.write_all(text.as_bytes()).map_err(|e| e.to_string())
}

#[cfg(not(unix))]
fn write_private(out: &Path, text: &str) -> Result<(), String> {
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(out)
        .map_err(|e| format!("cannot write {}: {e}", out.display()))?;
    f.write_all(text.as_bytes()).map_err(|e| e.to_string())
}

fn side_file(file: &Path, ext: &str) -> PathBuf {
    let mut name = file.as_os_str().to_owned();
    name.push(ext);
    PathBuf::from(name)
}

/// Writes `<file>.sig` and `<file>.sha256`, then checks them with the public key.
fn sign(key: &SigningKey, file: &Path) -> Result<(), String> {
    let data = std::fs::read(file).map_err(|e| format!("cannot read {}: {e}", file.display()))?;
    let name = file
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("the file name is not valid UTF-8")?;
    let sig = keys::sign_text(key, &data);
    let sha = verify::sha256_file_text(&data, name);
    let pk = keys::public_key_b64(key);
    verify::verify_bytes(&data, Some(data.len() as u64), &sha, &sig, &pk)
        .map_err(|e| format!("self-check failed: {e}"))?;
    std::fs::write(side_file(file, ".sig"), &sig).map_err(|e| e.to_string())?;
    std::fs::write(side_file(file, ".sha256"), &sha).map_err(|e| e.to_string())?;
    println!(
        "Signed {} ({} bytes) with public key {pk}",
        file.display(),
        data.len()
    );
    Ok(())
}

fn verify_file(pk: &str, file: &Path) -> Result<(), String> {
    let pk = if pk == "embedded" {
        rasidu_update::RELEASE_PUBLIC_KEY
    } else {
        pk
    };
    let read = |p: PathBuf| {
        std::fs::read_to_string(&p).map_err(|e| format!("cannot read {}: {e}", p.display()))
    };
    let sig = read(side_file(file, ".sig"))?;
    let sha = read(side_file(file, ".sha256"))?;
    verify::verify_file(file, None, &sha, &sig, pk).map_err(|e| e.to_string())?;
    println!("OK: {} has a valid signature and SHA-256.", file.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keygen_sign_verify_round_trip() {
        let dir = tempfile::tempdir().expect("dir");
        let key_path = dir.path().join("keys/signing.key");
        keygen(&key_path).expect("keygen");
        assert!(keygen(&key_path).is_err(), "keygen must not replace a key");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&key_path)
                .expect("meta")
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let key = read_key(key_path.to_str().expect("path")).expect("read");
        let file = dir.path().join("Rasidu-Setup-x64.exe");
        std::fs::write(&file, b"installer").expect("w");
        sign(&key, &file).expect("sign");
        let sha = std::fs::read_to_string(side_file(&file, ".sha256")).expect("sha");
        assert!(sha.ends_with("  Rasidu-Setup-x64.exe\n"));
        let pk = keys::public_key_b64(&key);
        verify_file(&pk, &file).expect("verify");
        // A different key or a changed file fails.
        let other = keys::public_key_b64(&SigningKey::from_bytes(&[1u8; 32]));
        assert!(verify_file(&other, &file).is_err());
        std::fs::write(&file, b"installeR").expect("w");
        assert!(verify_file(&pk, &file).is_err());
    }

    #[test]
    fn key_from_an_environment_variable() {
        let key = SigningKey::from_bytes(&[5u8; 32]);
        // SAFETY: this test is the only code that reads this variable.
        unsafe { std::env::set_var("RASIDU_SIGN_TEST_KEY", keys::private_key_text(&key)) };
        let back = read_key("env:RASIDU_SIGN_TEST_KEY").expect("env");
        assert_eq!(back.to_bytes(), key.to_bytes());
        assert!(read_key("env:RASIDU_SIGN_TEST_MISSING").is_err());
    }
}
