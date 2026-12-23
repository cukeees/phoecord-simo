//! Discord's ISO 8601 times as the short local times a message row shows (task 2.4.9).

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Seconds since the Unix epoch of `2026-12-02T10:31:00.123000+00:00` (or `…Z`); `None` when the
/// text is not one.
pub fn parse(iso: &str) -> Option<i64> {
    let b = iso.as_bytes();
    let num = |from: usize, len: usize| -> Option<i64> {
        let part = iso.get(from..from + len)?;
        part.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| part.parse().ok())?
    };
    if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || !matches!(b[10], b'T' | b' ') {
        return None;
    }
    let (year, month, day) = (num(0, 4)?, num(5, 2)?, num(8, 2)?);
    let (hour, minute, second) = (num(11, 2)?, num(14, 2)?, num(17, 2)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 {
        return None;
    }
    let mut rest = &iso[19..];
    if let Some(frac) = rest.strip_prefix('.') {
        rest = frac.trim_start_matches(|c: char| c.is_ascii_digit());
    }
    let offset = match rest {
        "" | "Z" => 0,
        _ => {
            let sign = match rest.as_bytes()[0] {
                b'+' => 1,
                b'-' => -1,
                _ => return None,
            };
            let hh = rest.get(1..3)?.parse::<i64>().ok()?;
            let mm = rest.get(4..6)?.parse::<i64>().ok()?;
            sign * (hh * 3600 + mm * 60)
        }
    };
    Some(days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second - offset)
}

/// Days since 1970-01-01 of a proleptic Gregorian date (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `HH:MM` of `secs` in the local time, `offset` saying how far that is from UTC at a time
/// ([`local_offset_at`]); with the day and month (`02.12 14:32`) when that day is not the day of
/// `now`.
pub fn short(secs: i64, now: i64, offset: &dyn Fn(i64) -> i64) -> String {
    let (t, n) = (secs + offset(secs), now + offset(now));
    let (day, today) = (t.div_euclid(86_400), n.div_euclid(86_400));
    let in_day = t.rem_euclid(86_400);
    let hm = format!("{:02}:{:02}", in_day / 3600, in_day % 3600 / 60);
    if day == today {
        return hm;
    }
    let (_, m, d) = civil_from_days(day);
    format!("{d:02}.{m:02} {hm}")
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// Now, in seconds since the Unix epoch.
pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// How far into the current second it is, in milliseconds.
pub fn subsec_ms() -> u32 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_millis())
}

/// How long the offsets found are used: the system's time zone can change while the client runs.
const OFFSETS_FOR: Duration = Duration::from_secs(60);
/// The most offsets kept at once.
const OFFSETS: usize = 1024;
/// An offset changes only at a quarter hour, so one is kept for each.
const QUARTER: i64 = 900;

/// The local time's offset from UTC at `secs`, in seconds, with the summer time of that day; 0
/// when unknown. Cheap enough for a draw: the system is asked once a minute for a quarter hour.
pub fn local_offset_at(secs: i64) -> i64 {
    static KEPT: Mutex<Option<(Instant, HashMap<i64, i64>)>> = Mutex::new(None);
    let quarter = secs.div_euclid(QUARTER);
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    let (_, offsets) = match &mut *kept {
        Some(kept) if kept.0.elapsed() < OFFSETS_FOR && kept.1.len() < OFFSETS => kept,
        kept => kept.insert((Instant::now(), HashMap::new())),
    };
    *offsets
        .entry(quarter)
        .or_insert_with(|| system_offset(quarter * QUARTER).unwrap_or(0))
}

/// What the system says the offset is at `secs`.
#[cfg(windows)]
fn system_offset(secs: i64) -> Option<i64> {
    use windows_sys::Win32::Foundation::SYSTEMTIME;
    use windows_sys::Win32::System::Time::SystemTimeToTzSpecificLocalTimeEx;
    let (year, month, day) = civil_from_days(secs.div_euclid(86_400));
    let in_day = secs.rem_euclid(86_400);
    let utc = SYSTEMTIME {
        wYear: u16::try_from(year).ok()?,
        wMonth: month as u16,
        wDayOfWeek: 0,
        wDay: day as u16,
        wHour: (in_day / 3600) as u16,
        wMinute: (in_day % 3600 / 60) as u16,
        wSecond: (in_day % 60) as u16,
        wMilliseconds: 0,
    };
    // SAFETY: a `SYSTEMTIME` is plain numbers.
    let mut local: SYSTEMTIME = unsafe { std::mem::zeroed() };
    // SAFETY: both point to a `SYSTEMTIME` of this frame; no zone given is the system's own, with
    // the rules of the time's year.
    if unsafe { SystemTimeToTzSpecificLocalTimeEx(std::ptr::null(), &utc, &mut local) } == 0 {
        return None;
    }
    let local = days_from_civil(local.wYear.into(), local.wMonth.into(), local.wDay.into())
        * 86_400
        + i64::from(local.wHour) * 3600
        + i64::from(local.wMinute) * 60
        + i64::from(local.wSecond);
    Some(local - secs)
}

/// What the system says the offset is at `secs`.
#[cfg(unix)]
fn system_offset(secs: i64) -> Option<i64> {
    // SAFETY: a `tm` is numbers and a pointer that may be null.
    let mut local: libc::tm = unsafe { std::mem::zeroed() };
    let secs = secs as libc::time_t;
    // SAFETY: both point into this frame; `localtime_r` may be called on any thread.
    let ok = unsafe { !libc::localtime_r(&secs, &mut local).is_null() };
    ok.then_some(local.tm_gmtoff as i64)
}

/// `iso` as a short local time; `None` when it is not a time.
pub fn local_short(iso: &str) -> Option<String> {
    Some(short(parse(iso)?, now(), &local_offset_at))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discord_times_parse_with_and_without_fractions_and_offsets() {
        let t = parse("2026-12-02T10:31:00.123000+00:00").unwrap();
        assert_eq!(parse("2026-12-02T10:31:00Z"), Some(t));
        assert_eq!(parse("2026-12-02T13:31:00+03:00"), Some(t));
        assert_eq!(parse("2026-12-02T10:31:00"), Some(t));
        assert_eq!(t % 86_400, 10 * 3600 + 31 * 60);
        assert_eq!(parse("1970-01-01T00:00:00Z"), Some(0));
        for bad in [
            "",
            "yesterday",
            "2026-13-02T10:31:00Z",
            "2026-12-02T10:31:00+0x:00",
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_short_time_has_the_date_only_on_another_day() {
        let t = parse("2026-12-02T10:31:00Z").unwrap();
        assert_eq!(short(t, t + 600, &|_| 0), "10:31");
        assert_eq!(short(t, t + 600, &|_| 5 * 3600), "15:31");
        assert_eq!(short(t, t + 86_400, &|_| 0), "02.12 10:31");
        // Late in the evening in UTC+5 is already the next day.
        let late = parse("2026-12-02T20:00:00Z").unwrap();
        assert_eq!(short(late, late, &|_| 5 * 3600), "01:00");
    }

    #[test]
    fn a_time_before_the_clocks_changed_keeps_the_offset_of_its_own_day() {
        // Summer time (UTC+2) ends on 2026-10-25 at 01:00 UTC.
        let change = parse("2026-10-25T01:00:00Z").unwrap();
        let offset = move |t: i64| if t < change { 7200 } else { 3600 };
        let summer = parse("2026-07-01T10:00:00Z").unwrap();
        let winter = parse("2026-12-02T10:00:00Z").unwrap();
        assert_eq!(short(summer, winter, &offset), "01.07 12:00");
        assert_eq!(short(winter, winter, &offset), "11:00");
    }

    #[test]
    fn the_systems_offset_is_one_a_time_zone_can_have() {
        for t in [now(), 1_700_000_000, 1_750_000_000, 0] {
            let offset = local_offset_at(t);
            assert!((-12 * 3600..=14 * 3600).contains(&offset), "{offset}");
            assert_eq!(offset % QUARTER, 0);
            assert_eq!(local_offset_at(t), offset, "kept");
            assert_eq!(system_offset(t), Some(offset));
        }
    }

    #[test]
    fn days_round_trip() {
        for day in [-1000, 0, 19_000, 20_424, 50_000] {
            let (y, m, d) = civil_from_days(day);
            assert_eq!(days_from_civil(y, m, d), day);
        }
    }
}
