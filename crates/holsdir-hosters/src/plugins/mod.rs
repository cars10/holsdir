mod ddownload;
mod direct;
mod nitroflare;
mod onefichier;
mod rapidgator;
mod realdebrid;

use std::sync::Arc;

pub use ddownload::Ddownload;
pub use direct::Direct;
pub use nitroflare::Nitroflare;
pub use onefichier::OneFichier;
pub use rapidgator::Rapidgator;
pub use realdebrid::RealDebrid;

use crate::Registry;

/// The built-in plugins. `direct_http` adds a catch-all plugin for plain http(s) links.
pub fn registry(direct_http: bool) -> Registry {
    let onefichier = Arc::new(OneFichier::default());
    let mut hosters: Vec<Arc<dyn crate::Hoster>> = vec![
        Arc::new(Rapidgator::default()),
        onefichier.clone(),
        Arc::new(Nitroflare::default()),
        Arc::new(Ddownload::default()),
    ];
    if direct_http {
        hosters.push(Arc::new(Direct));
    }
    Registry {
        hosters,
        crawlers: vec![onefichier],
        debrids: vec![Arc::new(RealDebrid::default())],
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
