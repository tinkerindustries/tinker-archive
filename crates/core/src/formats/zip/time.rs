//! The three ways a ZIP says when a file was last changed.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::entry::CivilTime;

/// Seconds between 1601, where Windows file times start, and 1970.
const FILETIME_EPOCH: u64 = 11_644_473_600;

/// The MS-DOS date and time, which is local time with no zone and a resolution
/// of two seconds. `None` if the fields are not a date that exists.
pub(super) fn dos(date: u16, time: u16) -> Option<CivilTime> {
    let year = 1980 + (date >> 9);
    let month = ((date >> 5) & 0x0f) as u8;
    let day = (date & 0x1f) as u8;
    let hour = (time >> 11) as u8;
    let minute = ((time >> 5) & 0x3f) as u8;
    let second = ((time & 0x1f) * 2) as u8;
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => 28 + u8::from(leap),
        _ => return None,
    };
    (day >= 1 && day <= days && hour < 24 && minute < 60 && second < 60).then_some(CivilTime {
        year,
        month,
        day,
        hour,
        minute,
        second,
    })
}

/// Seconds since 1970, which may be negative.
pub(super) fn unix(seconds: i64) -> Option<SystemTime> {
    let offset = Duration::from_secs(seconds.unsigned_abs());
    if seconds >= 0 {
        UNIX_EPOCH.checked_add(offset)
    } else {
        UNIX_EPOCH.checked_sub(offset)
    }
}

/// A Windows file time: 100 ns steps since 1601, 0 meaning none.
pub(super) fn filetime(ticks: u64) -> Option<SystemTime> {
    if ticks == 0 {
        return None;
    }
    let seconds = (ticks / 10_000_000) as i64 - FILETIME_EPOCH as i64;
    unix(seconds)?.checked_add(Duration::from_nanos((ticks % 10_000_000) * 100))
}

/// Days from 1970-01-01 to the given date of the Gregorian calendar.
#[cfg(any(windows, test))]
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    // Counting from March puts the leap day at the end of the year.
    let year = year - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let month_of_year = (month + 9) % 12;
    let day_of_year = (153 * month_of_year + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// Reads a time without a zone as local time, with the daylight saving rule of
/// that date.
#[cfg(windows)]
pub(super) fn from_local(civil: CivilTime) -> Option<SystemTime> {
    use windows_sys::Win32::Foundation::SYSTEMTIME;
    use windows_sys::Win32::System::Time::TzSpecificLocalTimeToSystemTime;

    let local = SYSTEMTIME {
        wYear: civil.year,
        wMonth: civil.month.into(),
        wDay: civil.day.into(),
        wHour: civil.hour.into(),
        wMinute: civil.minute.into(),
        wSecond: civil.second.into(),
        ..Default::default()
    };
    let mut utc = SYSTEMTIME::default();
    // SAFETY: both pointers are to live structures of the right type, and a null
    // zone means the current one. The standard library cannot convert local
    // time, and a dependency for it would be larger than this.
    #[allow(unsafe_code)]
    let ok = unsafe { TzSpecificLocalTimeToSystemTime(std::ptr::null(), &local, &mut utc) };
    if ok == 0 {
        return None;
    }
    let days = days_from_civil(utc.wYear.into(), utc.wMonth.into(), utc.wDay.into());
    unix(
        days * 86_400
            + i64::from(utc.wHour) * 3600
            + i64::from(utc.wMinute) * 60
            + i64::from(utc.wSecond),
    )
}

/// Reads a time without a zone as local time, with the daylight saving rule of
/// that date.
#[cfg(unix)]
pub(super) fn from_local(civil: CivilTime) -> Option<SystemTime> {
    // SAFETY: a zeroed `tm` is a valid value of this plain C structure, which has
    // fields that differ between systems and so cannot be written out.
    #[allow(unsafe_code)]
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    tm.tm_year = i32::from(civil.year) - 1900;
    tm.tm_mon = i32::from(civil.month) - 1;
    tm.tm_mday = civil.day.into();
    tm.tm_hour = civil.hour.into();
    tm.tm_min = civil.minute.into();
    tm.tm_sec = civil.second.into();
    // Let the system decide whether daylight saving applies.
    tm.tm_isdst = -1;
    // SAFETY: the pointer is to a live structure, which mktime reads and fills
    // in. The standard library cannot convert local time.
    #[allow(unsafe_code)]
    let seconds = unsafe { libc::mktime(&mut tm) };
    // -1 is also a valid time, but not one a DOS date can name.
    if seconds == -1 {
        return None;
    }
    // `time_t` is 32 bits on some systems.
    #[allow(clippy::useless_conversion)]
    unix(i64::from(seconds))
}

#[cfg(not(any(windows, unix)))]
pub(super) fn from_local(_civil: CivilTime) -> Option<SystemTime> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packed(year: u16, month: u16, day: u16, hour: u16, minute: u16, second: u16) -> (u16, u16) {
        (
            (year - 1980) << 9 | month << 5 | day,
            (hour << 11) | (minute << 5) | (second / 2),
        )
    }

    #[test]
    fn dos_fields_are_checked() {
        let (date, time) = packed(2024, 2, 29, 23, 59, 58);
        let civil = dos(date, time).unwrap();
        assert_eq!((civil.year, civil.month, civil.day), (2024, 2, 29));
        assert_eq!((civil.hour, civil.minute, civil.second), (23, 59, 58));
        for (date, time) in [
            packed(2023, 2, 29, 0, 0, 0),
            packed(2023, 13, 1, 0, 0, 0),
            packed(2023, 0, 1, 0, 0, 0),
            packed(2023, 1, 0, 0, 0, 0),
            packed(2023, 1, 1, 24, 0, 0),
            packed(2023, 1, 1, 0, 60, 0),
            (0, 0),
        ] {
            assert_eq!(dos(date, time), None);
        }
    }

    #[test]
    fn calendar_days_are_counted() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
        assert_eq!(days_from_civil(2024, 2, 29), 19_782);
        assert_eq!(
            days_from_civil(1601, 1, 1) * 86_400,
            -(FILETIME_EPOCH as i64)
        );
    }

    #[test]
    fn local_time_is_within_a_day_of_the_same_utc() {
        let civil = dos(
            packed(2024, 6, 15, 12, 0, 0).0,
            packed(2024, 6, 15, 12, 0, 0).1,
        )
        .unwrap();
        let local = from_local(civil).unwrap();
        let utc = unix(days_from_civil(2024, 6, 15) * 86_400 + 12 * 3600).unwrap();
        let apart = local.duration_since(utc).unwrap_or_else(|e| e.duration());
        assert!(apart <= Duration::from_secs(14 * 3600), "{apart:?}");
    }

    #[test]
    fn file_times_and_unix_times() {
        assert_eq!(filetime(0), None);
        assert_eq!(filetime(FILETIME_EPOCH * 10_000_000), Some(UNIX_EPOCH));
        assert!(filetime(u64::MAX).is_none_or(|t| t > UNIX_EPOCH));
        assert_eq!(unix(-1), UNIX_EPOCH.checked_sub(Duration::from_secs(1)));
    }
}
