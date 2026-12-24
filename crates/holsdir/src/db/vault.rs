//! Encryption for account secrets. The key is kept outside the database: a leaked DB file
//! alone reveals no passwords or API keys.
//!
//! Key source, first match wins: `HOLSDIR_SECRET_KEY` (64 hex chars), the file named by
//! `HOLSDIR_SECRET_KEY_FILE` (e.g. a Docker secret), `<data_dir>/secret.key` (created on
//! first start with mode 0600).

use std::path::Path;

use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};

#[derive(Clone)]
pub struct Vault {
    cipher: XChaCha20Poly1305,
}

#[derive(Debug, thiserror::Error)]
pub enum VaultError {
    #[error("secret key must be 64 hex characters")]
    BadKey,
    #[error("secret key file: {0}")]
    Io(#[from] std::io::Error),
    #[error("cannot decrypt a stored secret (was the secret key changed?)")]
    Decrypt,
}

impl Vault {
    pub fn from_key(key: &[u8; 32]) -> Self {
        Self {
            cipher: XChaCha20Poly1305::new(key.into()),
        }
    }

    pub fn load_or_create(data_dir: &Path) -> Result<Self, VaultError> {
        if let Ok(hex_key) = std::env::var("HOLSDIR_SECRET_KEY") {
            return Self::from_hex(&hex_key);
        }
        if let Ok(path) = std::env::var("HOLSDIR_SECRET_KEY_FILE") {
            return Self::from_hex(&std::fs::read_to_string(path)?);
        }
        let path = data_dir.join("secret.key");
        if path.exists() {
            return Self::from_hex(&std::fs::read_to_string(&path)?);
        }
        let key: [u8; 32] = rand::random();
        std::fs::create_dir_all(data_dir)?;
        write_private(&path, &hex::encode(key))?;
        tracing_note(&path);
        Ok(Self::from_key(&key))
    }

    fn from_hex(s: &str) -> Result<Self, VaultError> {
        let bytes = hex::decode(s.trim()).map_err(|_| VaultError::BadKey)?;
        let key: [u8; 32] = bytes.try_into().map_err(|_| VaultError::BadKey)?;
        Ok(Self::from_key(&key))
    }

    pub fn encrypt(&self, plain: &str) -> Vec<u8> {
        let nonce: [u8; 24] = rand::random();
        let mut out = nonce.to_vec();
        out.extend(
            self.cipher
                .encrypt(&XNonce::from(nonce), plain.as_bytes())
                .expect("encrypt"),
        );
        out
    }

    pub fn decrypt(&self, data: &[u8]) -> Result<String, VaultError> {
        if data.len() < 24 {
            return Err(VaultError::Decrypt);
        }
        let (nonce, ct) = data.split_at(24);
        let nonce = XNonce::try_from(nonce).map_err(|_| VaultError::Decrypt)?;
        let plain = self
            .cipher
            .decrypt(&nonce, ct)
            .map_err(|_| VaultError::Decrypt)?;
        String::from_utf8(plain).map_err(|_| VaultError::Decrypt)
    }
}

fn write_private(path: &Path, content: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    opts.open(path)?.write_all(content.as_bytes())
}

fn tracing_note(path: &Path) {
    // The db crate has no logger; printing once on first start is enough.
    eprintln!(
        "holsdir: created secret key {} — back it up together with the database",
        path.display()
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_tamper() {
        let v = Vault::from_key(&[7; 32]);
        let enc = v.encrypt("hunter2");
        assert!(!enc.windows(7).any(|w| w == b"hunter2"));
        assert_eq!(v.decrypt(&enc).unwrap(), "hunter2");
        let mut bad = enc.clone();
        *bad.last_mut().unwrap() ^= 1;
        assert!(v.decrypt(&bad).is_err());
        assert!(Vault::from_key(&[8; 32]).decrypt(&enc).is_err());
    }

    #[test]
    fn creates_key_file_once() {
        let dir = std::env::temp_dir().join(format!("holsdir-vault-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let a = Vault::load_or_create(&dir).unwrap();
        let b = Vault::load_or_create(&dir).unwrap();
        assert_eq!(b.decrypt(&a.encrypt("x")).unwrap(), "x");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.join("secret.key"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
