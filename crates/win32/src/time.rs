//! Local time conversion using Windows' active time zone and DST rules.

use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};

/// Seconds between the Windows FILETIME epoch (1601-01-01) and Unix epoch (1970-01-01).
const WINDOWS_TO_UNIX_EPOCH_S: u64 = 11_644_473_600;
/// FILETIME ticks per second (100 ns intervals).
const TICKS_PER_SECOND: u64 = 10_000_000;

/// Wall-clock date and time in the local PC time zone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalDateTime {
    pub year: u16,
    pub month: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
}

/// Convert a Unix timestamp (seconds since 1970-01-01 UTC) to local PC time using
/// Windows' active time zone and historical daylight saving rules.
pub fn unix_to_local_time(unix_s: u64) -> Option<LocalDateTime> {
    let ticks = unix_s
        .checked_add(WINDOWS_TO_UNIX_EPOCH_S)?
        .checked_mul(TICKS_PER_SECOND)?;
    let ft = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    // SAFETY: `ft` is a valid initialized FILETIME and `utc` is valid stack memory.
    unsafe { FileTimeToSystemTime(&ft, &mut utc).ok()? };
    let mut local = SYSTEMTIME::default();
    // SAFETY: Passing `None` uses Windows' active time zone rules; both SYSTEMTIME
    // pointers refer to valid stack memory.
    unsafe { SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).ok()? };
    Some(LocalDateTime {
        year: local.wYear,
        month: local.wMonth,
        day: local.wDay,
        hour: local.wHour,
        minute: local.wMinute,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_unix_timestamp_to_valid_local_time() {
        // 2026-12-10 12:34:56 UTC
        let local = unix_to_local_time(1_796_906_096).expect("local time conversion");
        assert!((2026..=2026).contains(&local.year));
        assert_eq!(local.month, 12);
        assert!((9..=11).contains(&local.day));
        assert!(local.hour < 24);
        assert!(local.minute < 60);
    }

    #[test]
    fn rejects_overflowing_timestamp() {
        assert_eq!(unix_to_local_time(u64::MAX), None);
    }
}
