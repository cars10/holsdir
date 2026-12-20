//! Minimal HTML helpers for hosters without a usable API. Regex-based on purpose:
//! the pages are small and the patterns are specific.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use regex::Regex;

static FORM: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?is)<form\b([^>]*)>(.*?)</form>"#).unwrap());
static INPUT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?is)<input\b([^>]*)>"#).unwrap());
static ATTR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?is)([a-z_:-]+)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))"#).unwrap()
});

static INVISIBLE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?is)<script\b.*?</script>|<style\b.*?</style>|<!--.*?-->").unwrap()
});
static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]+>").unwrap());

#[derive(Debug, Clone, PartialEq)]
pub struct Form {
    pub action: String,
    pub method: String,
    pub inputs: BTreeMap<String, String>,
}

fn attrs(tag: &str) -> BTreeMap<String, String> {
    ATTR.captures_iter(tag)
        .map(|c| {
            let v = c
                .get(2)
                .or(c.get(3))
                .or(c.get(4))
                .map(|m| m.as_str())
                .unwrap_or("");
            (c[1].to_ascii_lowercase(), decode_entities(v))
        })
        .collect()
}

/// All forms on the page with their named inputs.
pub fn forms(html: &str) -> Vec<Form> {
    FORM.captures_iter(html)
        .map(|c| {
            let a = attrs(&c[1]);
            let inputs = INPUT
                .captures_iter(&c[2])
                .filter_map(|i| {
                    let ia = attrs(&i[1]);
                    // Browsers don't send unticked checkboxes.
                    // shortcut: ticked ones are skipped too; handle `checked` once a site needs it.
                    if ia
                        .get("type")
                        .is_some_and(|t| t.eq_ignore_ascii_case("checkbox"))
                    {
                        return None;
                    }
                    Some((
                        ia.get("name")?.clone(),
                        ia.get("value").cloned().unwrap_or_default(),
                    ))
                })
                .collect();
            Form {
                action: a.get("action").cloned().unwrap_or_default(),
                method: a
                    .get("method")
                    .cloned()
                    .unwrap_or_else(|| "get".into())
                    .to_ascii_lowercase(),
                inputs,
            }
        })
        .collect()
}

/// The page's visible text, one entry per run between two tags.
pub fn texts(html: &str) -> Vec<String> {
    TAG.split(&INVISIBLE.replace_all(html, "<br>"))
        .map(|t| {
            let words: Vec<&str> = t.split_whitespace().collect();
            decode_entities(&words.join(" "))
        })
        .filter(|t| !t.is_empty())
        .collect()
}

pub fn decode_entities(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
}

/// Parses "1.5 GB", "700 MB", "12,3 KB" into bytes.
pub fn parse_size(s: &str) -> Option<u64> {
    let s = s.trim();
    let split = s.find(|c: char| c.is_ascii_alphabetic())?;
    let num: f64 = s[..split].trim().replace(',', ".").parse().ok()?;
    let mult = match s[split..].trim().to_ascii_uppercase().as_str() {
        "B" | "BYTES" => 1.0,
        "KB" | "KIB" | "KO" => 1024.0,
        "MB" | "MIB" | "MO" => 1024.0 * 1024.0,
        "GB" | "GIB" | "GO" => 1024.0 * 1024.0 * 1024.0,
        "TB" | "TIB" | "TO" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };
    Some((num * mult) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_forms() {
        let html = r#"<form method="post" action="https://1fichier.com/?abc"><input type="hidden" name="adz" value="1.2">
            <input type=checkbox name='dl_no_ssl'><input name="save" value="x" /></form>"#;
        let f = &forms(html)[0];
        assert_eq!(f.action, "https://1fichier.com/?abc");
        assert_eq!(f.method, "post");
        assert_eq!(f.inputs.get("adz").unwrap(), "1.2");
        assert!(!f.inputs.contains_key("dl_no_ssl"));
    }

    #[test]
    fn visible_texts() {
        let html = "<style>a{}</style><p>You\n must <b>wait</b></p><script>if (a < b) {}</script><!-- <i>no</i> --> A &amp; B";
        assert_eq!(texts(html), ["You must", "wait", "A & B"]);
    }

    #[test]
    fn sizes() {
        assert_eq!(parse_size("1.5 GB"), Some(1610612736));
        assert_eq!(parse_size("700 MB"), Some(734003200));
        assert_eq!(parse_size("12,5 Ko"), Some(12800));
        assert_eq!(parse_size("nope"), None);
    }
}
