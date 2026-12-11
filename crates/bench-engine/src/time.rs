//! Small UTC date helpers (no time-zone database needed for ids and file names).

/// `YYYY-MM-DD HH:MM` (UTC) for a UNIX timestamp.
pub fn format_unix_utc(ts: u64) -> String {
    let (y, m, d, hh, mm, _) = civil(ts);
    format!("{y:04}-{m:02}-{d:02} {hh:02}:{mm:02} UTC")
}

/// `YYYYMMDD-HHMMSS` (UTC), used in session ids and export file names.
pub fn compact_unix_utc(ts: u64) -> String {
    let (y, m, d, hh, mm, ss) = civil(ts);
    format!("{y:04}{m:02}{d:02}-{hh:02}{mm:02}{ss:02}")
}

/// Days-from-civil inverse (Howard Hinnant's algorithm), UTC.
fn civil(ts: u64) -> (i64, u32, u32, u32, u32, u32) {
    let days = (ts / 86_400) as i64;
    let secs = ts % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = if m <= 2 { y + 1 } else { y };
    (
        y,
        m,
        d,
        (secs / 3_600) as u32,
        ((secs % 3_600) / 60) as u32,
        (secs % 60) as u32,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_known_dates() {
        assert_eq!(format_unix_utc(0), "1970-01-01 00:00 UTC");
        // 2026-12-10 12:34:56 UTC
        assert_eq!(compact_unix_utc(1_796_906_096), "20261210-123456");
        // Leap day 2024-02-29 00:00:00 UTC
        assert_eq!(format_unix_utc(1_709_164_800), "2024-02-29 00:00 UTC");
    }
}
