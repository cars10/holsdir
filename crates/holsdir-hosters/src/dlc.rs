//! DLC containers (JDownloader's encrypted link lists).
//!
//! The last 88 characters of a container are its encrypted key. JDownloader's service
//! decrypts that key and returns it re-encrypted for a known client ("pylo", as used by
//! pyLoad), which we then decrypt locally. Only the key is sent; the links stay local.

use aes::Aes128;
use base64::Engine;
use base64::engine::general_purpose::{GeneralPurpose, GeneralPurposeConfig};
use base64::engine::{DecodePaddingMode, general_purpose};
use cbc::cipher::block_padding::NoPadding;
use cbc::cipher::{BlockModeDecrypt, KeyIvInit};

use crate::Ctx;

const CLIENT_KEY: &[u8; 16] = b"cb99b5cbc24db398";
const CLIENT_IV: &[u8; 16] = b"9bc24cb995cb8db3";
pub const SERVICE_URL: &str = "http://service.jdownloader.org/dlcrypt/service.php";

/// Accepts missing padding and stray newlines, as found in real containers.
const LENIENT: GeneralPurpose = GeneralPurpose::new(
    &base64::alphabet::STANDARD,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

#[derive(Debug, Clone, PartialEq)]
pub struct DlcPackage {
    pub name: Option<String>,
    pub files: Vec<DlcFile>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DlcFile {
    pub url: String,
    pub name: Option<String>,
    pub size: Option<u64>,
}

#[derive(Debug, thiserror::Error)]
pub enum DlcError {
    #[error("not a DLC container")]
    Invalid,
    #[error("DLC key service unreachable: {0}")]
    Service(String),
    #[error("DLC key service rejected the container")]
    Rejected,
}

/// Decrypts a container, asking `service_url` (normally [`SERVICE_URL`]) for the key.
pub async fn decrypt(
    ctx: &Ctx,
    service_url: &str,
    container: &str,
) -> Result<Vec<DlcPackage>, DlcError> {
    let (data, key) = split(container)?;
    let url = format!("{service_url}?srcType=dlc&destType=pylo&data={key}");
    let res = ctx
        .client
        .get(url)
        .send()
        .await
        .map_err(|e| DlcError::Service(e.to_string()))?;
    let body = res
        .text()
        .await
        .map_err(|e| DlcError::Service(e.to_string()))?;
    let rc = body
        .split_once("<rc>")
        .and_then(|(_, r)| r.split_once("</rc>"))
        .map(|(rc, _)| rc.trim())
        .filter(|rc| !rc.is_empty())
        .ok_or(DlcError::Rejected)?;
    decrypt_with_rc(&data, rc)
}

/// Splits into the encrypted payload and the 88-character key.
fn split(container: &str) -> Result<(Vec<u8>, String), DlcError> {
    let clean: String = container.chars().filter(|c| !c.is_whitespace()).collect();
    if clean.len() <= 88 || !clean.is_ascii() {
        return Err(DlcError::Invalid);
    }
    let (data, key) = clean.split_at(clean.len() - 88);
    let data = LENIENT.decode(data).map_err(|_| DlcError::Invalid)?;
    if data.is_empty() || data.len() % 16 != 0 {
        return Err(DlcError::Invalid);
    }
    Ok((data, key.to_string()))
}

/// Decrypts the payload with the service's answer (`rc`, base64).
pub fn decrypt_with_rc(data: &[u8], rc: &str) -> Result<Vec<DlcPackage>, DlcError> {
    let rc = general_purpose::STANDARD
        .decode(rc)
        .map_err(|_| DlcError::Rejected)?;
    let mut key = rc.get(..16).ok_or(DlcError::Rejected)?.to_vec();
    cbc::Decryptor::<Aes128>::new(CLIENT_KEY.into(), CLIENT_IV.into())
        .decrypt_padded::<NoPadding>(&mut key)
        .map_err(|_| DlcError::Rejected)?;

    let mut buf = data.to_vec();
    let plain = cbc::Decryptor::<Aes128>::new_from_slices(&key, &key)
        .map_err(|_| DlcError::Rejected)?
        .decrypt_padded::<NoPadding>(&mut buf)
        .map_err(|_| DlcError::Invalid)?;
    // The plaintext is base64 of the XML, padded with zeros to the block size.
    let text: String = String::from_utf8_lossy(plain)
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '\0')
        .collect();
    let xml = LENIENT
        .decode(text.trim_end_matches(|c: char| {
            !c.is_ascii_alphanumeric() && c != '=' && c != '+' && c != '/'
        }))
        .map_err(|_| DlcError::Invalid)?;
    parse_xml(&String::from_utf8_lossy(&xml))
}

fn b64_text(s: &str) -> Option<String> {
    let bytes = LENIENT.decode(s.trim()).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned()).filter(|s| !s.is_empty())
}

fn parse_xml(xml: &str) -> Result<Vec<DlcPackage>, DlcError> {
    let doc = roxmltree::Document::parse(xml).map_err(|_| DlcError::Invalid)?;
    let child_text = |n: roxmltree::Node, tag: &str| {
        n.children()
            .find(|c| c.has_tag_name(tag))
            .and_then(|c| c.text())
            .and_then(b64_text)
    };
    let packages: Vec<DlcPackage> = doc
        .descendants()
        .filter(|n| n.has_tag_name("package"))
        .map(|p| DlcPackage {
            name: p.attribute("name").and_then(b64_text),
            files: p
                .children()
                .filter(|f| f.has_tag_name("file"))
                .filter_map(|f| {
                    Some(DlcFile {
                        url: child_text(f, "url")?,
                        name: child_text(f, "filename"),
                        size: child_text(f, "size").and_then(|s| s.trim().parse().ok()),
                    })
                })
                .collect(),
        })
        .filter(|p: &DlcPackage| !p.files.is_empty())
        .collect();
    if packages.is_empty() {
        return Err(DlcError::Invalid);
    }
    Ok(packages)
}

/// Builds containers for tests elsewhere in the workspace.
#[cfg(any(test, feature = "testing"))]
pub mod testing {
    pub use super::tests::make_container;
}

#[cfg(any(test, feature = "testing"))]
pub(crate) mod tests {
    use super::*;
    use cbc::cipher::BlockModeEncrypt;

    fn b64(s: &str) -> String {
        general_purpose::STANDARD.encode(s)
    }

    fn encrypt(key: &[u8; 16], iv: &[u8; 16], data: &[u8]) -> Vec<u8> {
        let mut buf = data.to_vec();
        let len = buf.len();
        buf.resize(len.div_ceil(16) * 16, 0);
        let n = buf.len();
        cbc::Encryptor::<Aes128>::new(key.into(), iv.into())
            .encrypt_padded::<NoPadding>(&mut buf, n)
            .unwrap()
            .to_vec()
    }

    /// Builds a container the way JDownloader does; returns (container, rc answer).
    pub fn make_container(packages: &[(&str, &[&str])]) -> (String, String) {
        let mut xml =
            String::from("<dlc><header><generator><app>test</app></generator></header><content>");
        for (name, urls) in packages {
            xml += &format!(r#"<package name="{}">"#, b64(name));
            for u in *urls {
                xml += &format!(
                    "<file><url>{}</url><filename>{}</filename><size>{}</size></file>",
                    b64(u),
                    b64("x.rar"),
                    b64("123")
                );
            }
            xml += "</package>";
        }
        xml += "</content></dlc>";
        let key: [u8; 16] = *b"0123456789abcdef";
        let payload = encrypt(&key, &key, b64(&xml).as_bytes());
        let rc = general_purpose::STANDARD.encode(encrypt(CLIENT_KEY, CLIENT_IV, &key));
        let container = general_purpose::STANDARD.encode(payload) + &"K".repeat(88);
        (container, rc)
    }

    #[cfg(test)]
    #[test]
    fn roundtrip() {
        let (container, rc) = make_container(&[(
            "Show S01",
            &[
                "https://rapidgator.net/file/abc",
                "https://rapidgator.net/file/def",
            ],
        )]);
        let (data, key) = split(&container).unwrap();
        assert_eq!(key.len(), 88);
        let pkgs = decrypt_with_rc(&data, &rc).unwrap();
        assert_eq!(pkgs.len(), 1);
        assert_eq!(pkgs[0].name.as_deref(), Some("Show S01"));
        assert_eq!(pkgs[0].files[1].url, "https://rapidgator.net/file/def");
        assert_eq!(pkgs[0].files[0].size, Some(123));
    }

    #[cfg(test)]
    #[test]
    fn rejects_garbage() {
        assert!(matches!(split("not a container"), Err(DlcError::Invalid)));
        let (container, _) = make_container(&[("p", &["https://x.y/z"])]);
        let (data, _) = split(&container).unwrap();
        let wrong_rc = general_purpose::STANDARD.encode([7u8; 16]);
        assert!(decrypt_with_rc(&data, &wrong_rc).is_err());
    }
}
