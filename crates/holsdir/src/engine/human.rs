//! Sizes and durations for log messages.

use std::time::Duration;

/// 1536 → "1.5 KiB"
pub(crate) fn bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut v = n as f64;
    let mut unit = 0;
    while v >= 1024.0 && unit < UNITS.len() - 1 {
        v /= 1024.0;
        unit += 1;
    }
    match unit {
        0 => format!("{n} B"),
        _ => format!("{v:.1} {}", UNITS[unit]),
    }
}

/// 195s → "3m 15s"
pub(crate) fn duration(d: Duration) -> String {
    let s = d.as_secs();
    match s {
        0..60 => format!("{s}s"),
        60..3600 => format!("{}m {}s", s / 60, s % 60),
        _ => format!("{}h {}m", s / 3600, s % 3600 / 60),
    }
}

/// "1.2 GiB in 3m 15s (6.3 MiB/s)"; just the size when no time was measured.
pub(crate) fn transfer(size: u64, took: Option<Duration>) -> String {
    match took {
        Some(d) if d.as_secs_f64() >= 1.0 => format!(
            "{} in {} ({}/s)",
            bytes(size),
            duration(d),
            bytes((size as f64 / d.as_secs_f64()) as u64)
        ),
        _ => bytes(size),
    }
}

/// Unix seconds → "2027-03-01" (UTC).
pub(crate) fn date(ts: i64) -> String {
    // Howard Hinnant's days-to-civil.
    let z = ts.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        assert_eq!(date(0), "1970-01-01");
        assert_eq!(date(1_803_859_200), "2027-03-01");
        assert_eq!(bytes(512), "512 B");
        assert_eq!(bytes(1536), "1.5 KiB");
        assert_eq!(duration(Duration::from_secs(195)), "3m 15s");
        assert_eq!(duration(Duration::from_secs(7300)), "2h 1m");
        assert_eq!(
            transfer(10 * 1024 * 1024, Some(Duration::from_secs(5))),
            "10.0 MiB in 5s (2.0 MiB/s)"
        );
    }
}
