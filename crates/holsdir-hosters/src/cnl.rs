//! Click'n'Load v2 (`/flash/addcrypted2`): link lists that sites encrypt with AES-128-CBC.
//!
//! The site sends the links base64-encoded and encrypted, plus `jk`: a JavaScript function
//! returning the key as 32 hex characters. The key doubles as the IV; the plaintext is the
//! links, one per line, padded with zero bytes and/or PKCS#7 (filecrypt sends both).

use std::sync::LazyLock;

use aes::Aes128;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use cbc::cipher::block_padding::NoPadding;
use cbc::cipher::{BlockDecryptMut, KeyIvInit};
use regex::Regex;

static KEY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"['"]([0-9a-fA-F]{32})['"]"#).unwrap());

#[derive(Debug, PartialEq, thiserror::Error)]
pub enum CnlError {
    #[error("no key found in jk")]
    NoKey,
    #[error("crypted data is not valid")]
    Invalid,
}

/// Decrypts `crypted` with the key returned by the `jk` function; returns the links.
pub fn decrypt(jk: &str, crypted: &str) -> Result<Vec<String>, CnlError> {
    // shortcut: takes the first 32-hex string literal in `jk` instead of running the JavaScript;
    // covers the usual `function f(){ return '...'; }`. Add a JS engine if a site obfuscates it.
    let hex_key = KEY.captures(jk).ok_or(CnlError::NoKey)?;
    let key: [u8; 16] = hex::decode(&hex_key[1])
        .ok()
        .and_then(|k| k.try_into().ok())
        .ok_or(CnlError::NoKey)?;
    let clean: String = crypted.chars().filter(|c| !c.is_whitespace()).collect();
    let mut data = STANDARD.decode(clean).map_err(|_| CnlError::Invalid)?;
    if data.is_empty() || data.len() % 16 != 0 {
        return Err(CnlError::Invalid);
    }
    let plain = cbc::Decryptor::<Aes128>::new(&key.into(), &key.into())
        .decrypt_padded_mut::<NoPadding>(&mut data)
        .map_err(|_| CnlError::Invalid)?;
    let text = String::from_utf8_lossy(plain);
    // Padding bytes are control characters; a URL never contains them.
    let links: Vec<String> = text
        .lines()
        .map(|l| l.trim_matches(|c: char| c.is_whitespace() || c.is_control()))
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect();
    if links.is_empty() {
        return Err(CnlError::Invalid);
    }
    Ok(links)
}

/// Builds Click'n'Load payloads for tests elsewhere in the workspace.
#[cfg(any(test, feature = "testing"))]
pub mod testing {
    use super::*;
    use cbc::cipher::BlockEncryptMut;

    /// The `crypted` field for `text` and the `jk` function that returns `key`.
    pub fn encrypt(key: &[u8; 16], text: &str) -> (String, String) {
        let mut buf = text.as_bytes().to_vec();
        let len = buf.len().div_ceil(16) * 16;
        buf.resize(len, 0);
        let out = cbc::Encryptor::<Aes128>::new(key.into(), key.into())
            .encrypt_padded_mut::<NoPadding>(&mut buf, len)
            .unwrap();
        let jk = format!("function f(){{ return '{}';}}", hex::encode(key));
        (STANDARD.encode(out), jk)
    }
}

#[cfg(test)]
mod tests {
    use super::testing::encrypt;
    use super::*;

    #[test]
    fn decrypts_links() {
        let (crypted, jk) = encrypt(b"0123456789abcdef", "https://a.com/1\r\nhttps://a.com/2\n");
        assert_eq!(
            decrypt(&jk, &crypted).unwrap(),
            ["https://a.com/1", "https://a.com/2"]
        );
    }

    #[test]
    fn strips_padding() {
        // As filecrypt sends it: zero bytes, then PKCS#7 padding.
        let text = "https://1fichier.com/?af8pns8dqmhl1ptl3a08\0\0\x08\x08\x08\x08\x08\x08\x08\x08";
        let (crypted, jk) = encrypt(b"0123456789abcdef", text);
        assert_eq!(
            decrypt(&jk, &crypted).unwrap(),
            ["https://1fichier.com/?af8pns8dqmhl1ptl3a08"]
        );
    }

    #[test]
    fn rejects_bad_input() {
        assert_eq!(decrypt("function f(){}", "AAAA"), Err(CnlError::NoKey));
        let jk = "function f(){ return '30313233343536373839616263646566';}";
        assert_eq!(decrypt(jk, "not base64!"), Err(CnlError::Invalid));
        assert_eq!(decrypt(jk, "AAAA"), Err(CnlError::Invalid));
    }
}
