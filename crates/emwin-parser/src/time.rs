//! Resolve partial WMO timestamps against a reference instant.
//!
//! WMO headers usually carry `DDHHMM` data without a month or year. These helpers keep that
//! ambiguity local by generating a small set of plausible UTC instants and choosing the one that
//! best fits the caller's reference time.

use chrono::{DateTime, Datelike, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc};

/// Resolves a `DDHHMM`-style timestamp to the closest plausible UTC instant.
///
/// The helper only looks at the previous, current, and next month so the caller can recover a
/// stable timestamp without carrying extra calendar state through the parser.
pub(crate) fn resolve_day_time_nearest(
    reference: DateTime<Utc>,
    day: u32,
    hour: u32,
    minute: u32,
) -> Option<DateTime<Utc>> {
    candidate_datetimes(reference, day, hour, minute)?
        .into_iter()
        .min_by_key(|candidate| {
            candidate
                .signed_duration_since(reference)
                .num_seconds()
                .abs()
        })
}

/// Resolves an `HHMM` clock reading to the nearest UTC instant around `reference`.
///
/// This variant only considers yesterday, today, and tomorrow because the day is not encoded.
pub(crate) fn resolve_clock_time_nearest(
    reference: DateTime<Utc>,
    hour: u32,
    minute: u32,
) -> Option<DateTime<Utc>> {
    if hour > 23 || minute > 59 {
        return None;
    }

    let base_date = reference.date_naive();
    let time = NaiveTime::from_hms_opt(hour, minute, 0)?;
    let mut candidates = Vec::with_capacity(3);

    for day_offset in [-1_i64, 0, 1] {
        let date = base_date.checked_add_signed(chrono::TimeDelta::days(day_offset))?;
        candidates.push(Utc.from_utc_datetime(&date.and_time(time)));
    }

    candidates.into_iter().min_by_key(|candidate| {
        candidate
            .signed_duration_since(reference)
            .num_seconds()
            .abs()
    })
}

/// Extracts a UTC reference instant from a timestamp-prefixed filename.
///
/// Archive filenames can start with `YYYYMMDDHHMM`; callers without a source
/// timestamp can use it to resolve partial bulletin timestamps deterministically.
pub(crate) fn filename_reference_time(filename: &str) -> Option<DateTime<Utc>> {
    // Only the basename prefix matters, with or without a file extension.
    let prefix = filename.rsplit('/').next()?.get(..12)?;
    NaiveDateTime::parse_from_str(prefix, "%Y%m%d%H%M")
        .ok()
        .map(|naive| naive.and_utc())
}

/// Builds the small candidate set used to disambiguate `DDHHMM` timestamps.
///
/// Invalid dates are discarded up front so downstream resolution code can compare only valid UTC
/// instants.
fn candidate_datetimes(
    reference: DateTime<Utc>,
    day: u32,
    hour: u32,
    minute: u32,
) -> Option<Vec<DateTime<Utc>>> {
    if day == 0 || day > 31 || hour > 23 || minute > 59 {
        return None;
    }

    let mut candidates = Vec::with_capacity(3);
    for (year, month) in surrounding_months(reference.year(), reference.month()) {
        if let Some(candidate) = build_candidate(year, month, day, hour, minute) {
            candidates.push(candidate);
        }
    }

    if candidates.is_empty() {
        None
    } else {
        Some(candidates)
    }
}

/// Returns the previous, current, and next month around the reference month.
fn surrounding_months(year: i32, month: u32) -> [(i32, u32); 3] {
    let previous = if month == 1 {
        (year - 1, 12)
    } else {
        (year, month - 1)
    };
    let next = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };

    [previous, (year, month), next]
}

/// Builds a UTC candidate only when the date and time components are valid together.
fn build_candidate(
    year: i32,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
) -> Option<DateTime<Utc>> {
    let date = NaiveDate::from_ymd_opt(year, month, day)?;
    let time = NaiveTime::from_hms_opt(hour, minute, 0)?;
    Some(Utc.from_utc_datetime(&date.and_time(time)))
}

/// Maps explicit NWS time zone abbreviations to fixed UTC offsets.
pub(crate) fn zone_offset_seconds(zone: &str) -> Option<i32> {
    match zone.to_ascii_uppercase().as_str() {
        "EST" => Some(-5 * 3600),
        "EDT" => Some(-4 * 3600),
        "CST" => Some(-6 * 3600),
        "CDT" => Some(-5 * 3600),
        "MST" => Some(-7 * 3600),
        "MDT" => Some(-6 * 3600),
        "PST" => Some(-8 * 3600),
        "PDT" => Some(-7 * 3600),
        "AKST" => Some(-9 * 3600),
        "AKDT" => Some(-8 * 3600),
        "HST" => Some(-10 * 3600),
        "AST" => Some(-4 * 3600),
        "ADT" => Some(-3 * 3600),
        "SST" => Some(-11 * 3600),
        "CHST" => Some(10 * 3600),
        "UTC" | "GMT" => Some(0),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use chrono::{TimeZone, Utc};

    use super::{filename_reference_time, resolve_clock_time_nearest, resolve_day_time_nearest};

    #[test]
    fn day_time_rolls_into_next_month_at_midnight() {
        let reference = Utc.with_ymd_and_hms(2026, 3, 31, 23, 55, 0).unwrap();

        assert_eq!(
            resolve_day_time_nearest(reference, 1, 0, 5),
            Some(Utc.with_ymd_and_hms(2026, 4, 1, 0, 5, 0).unwrap())
        );
    }

    #[test]
    fn day_time_resolves_leap_day_across_year_boundary() {
        let reference = Utc.with_ymd_and_hms(2024, 3, 1, 0, 5, 0).unwrap();

        assert_eq!(
            resolve_day_time_nearest(reference, 29, 23, 50),
            Some(Utc.with_ymd_and_hms(2024, 2, 29, 23, 50, 0).unwrap())
        );
    }

    #[test]
    fn day_time_does_not_jump_to_following_month_for_stale_time() {
        let reference = Utc.with_ymd_and_hms(2025, 3, 5, 12, 0, 0).unwrap();

        assert_eq!(
            resolve_day_time_nearest(reference, 5, 11, 0),
            Some(Utc.with_ymd_and_hms(2025, 3, 5, 11, 0, 0).unwrap())
        );
    }

    #[test]
    fn clock_time_rolls_across_midnight() {
        let reference = Utc.with_ymd_and_hms(2026, 3, 7, 0, 5, 0).unwrap();

        assert_eq!(
            resolve_clock_time_nearest(reference, 23, 59),
            Some(Utc.with_ymd_and_hms(2026, 3, 6, 23, 59, 0).unwrap())
        );
        assert_eq!(
            resolve_clock_time_nearest(reference, 0, 10),
            Some(Utc.with_ymd_and_hms(2026, 3, 7, 0, 10, 0).unwrap())
        );
    }

    #[test]
    fn filename_reference_time_reads_twelve_digit_prefix() {
        assert_eq!(
            filename_reference_time("202603100015-KBMX-NWUS54-LSRBMX.txt"),
            Some(Utc.with_ymd_and_hms(2026, 3, 10, 0, 15, 0).unwrap())
        );
        assert_eq!(
            filename_reference_time("archive/202603100015-KWNS-PTSDY1"),
            Some(Utc.with_ymd_and_hms(2026, 3, 10, 0, 15, 0).unwrap())
        );
        assert_eq!(filename_reference_time("AFDBOX.TXT"), None);
    }
}
