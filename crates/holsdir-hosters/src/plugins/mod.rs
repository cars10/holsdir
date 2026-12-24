mod ddownload;
#[cfg(any(feature = "demo", test))]
#[cfg_attr(not(feature = "demo"), allow(dead_code))] // built for its own tests
mod demo;
mod direct;
mod onefichier;

use std::sync::Arc;

pub use ddownload::Ddownload;
pub use direct::Direct;
pub use onefichier::OneFichier;

use crate::Registry;

/// The built-in plugins. `Direct` comes last: it takes any http(s) link the others don't.
pub fn registry() -> Registry {
    let onefichier = Arc::new(OneFichier::default());
    #[allow(unused_mut)]
    let mut hosters: Vec<Arc<dyn crate::Hoster>> = vec![
        onefichier.clone(),
        Arc::new(Ddownload::default()),
        Arc::new(Direct),
    ];
    // First in the list, so they win the real plugins' links and ids.
    #[cfg(feature = "demo")]
    hosters.splice(
        0..0,
        [
            ("ddownload", "DDownload", "ddownload.com"),
            ("1fichier", "1fichier", "1fichier.com"),
        ]
        .map(|(id, name, domain)| {
            Arc::new(demo::Demo { id, name, domain }) as Arc<dyn crate::Hoster>
        }),
    );
    Registry {
        hosters,
        crawlers: vec![onefichier],
    }
}

/// "2026-11-30 12:00:00", "2026-11-30", "2026-11-30T12:00:00.000Z" -> unix seconds (UTC).
pub(crate) fn parse_datetime(s: &str) -> Option<i64> {
    let s = s.trim();
    let (date, time) = match s.find(['T', ' ']) {
        Some(i) => (&s[..i], &s[i + 1..]),
        None => (s, "00:00:00"),
    };
    let mut d = date.split('-').map(|p| p.parse::<i64>());
    let (y, m, day) = (d.next()?.ok()?, d.next()?.ok()?, d.next()?.ok()?);
    let mut t = time
        .trim_end_matches('Z')
        .split([':', '.', '+'])
        .map(|p| p.parse::<i64>().unwrap_or(0));
    let (h, min, sec) = (
        t.next().unwrap_or(0),
        t.next().unwrap_or(0),
        t.next().unwrap_or(0),
    );
    // Days from civil (Howard Hinnant's algorithm).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Some(days * 86400 + h * 3600 + min * 60 + sec)
}

pub(crate) fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Value as u64 whether the JSON has a number or a numeric string.
pub(crate) fn json_u64(v: &serde_json::Value) -> Option<u64> {
    v.as_u64().or_else(|| v.as_str()?.trim().parse().ok())
}

/// `name=value` pairs from Set-Cookie headers.
pub(crate) fn cookies(res: &reqwest::Response) -> Vec<String> {
    res.headers()
        .get_all("set-cookie")
        .iter()
        .filter_map(|v| v.to_str().ok()?.split(';').next().map(String::from))
        .collect()
}

/// The redirect target, if the response is a redirect.
pub(crate) fn location(res: &reqwest::Response) -> Option<String> {
    res.status()
        .is_redirection()
        .then(|| {
            res.headers()
                .get("location")?
                .to_str()
                .ok()
                .map(String::from)
        })
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!(parse_datetime("1970-01-02"), Some(86400));
        assert_eq!(parse_datetime("2026-10-30 12:00:00"), Some(1793361600));
        assert_eq!(parse_datetime("2026-10-30T12:00:00.000Z"), Some(1793361600));
        assert_eq!(parse_datetime("garbage"), None);
    }
}
