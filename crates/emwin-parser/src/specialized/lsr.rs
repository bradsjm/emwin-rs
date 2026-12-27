//! Parsing for Local Storm Report bulletins.

use chrono::{DateTime, FixedOffset, NaiveDateTime, TimeZone, Utc};
use regex::Regex;
use serde::Serialize;
use std::sync::LazyLock;

use crate::ProductParseIssue;

/// Structured LSR bulletin.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LsrBulletin {
    pub reports: Vec<LsrReport>,
    pub is_summary: bool,
}

/// One LSR report row.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LsrReport {
    /// Observation timestamp as UTC RFC 3339 when the local date, time, and zone resolve.
    pub valid: Option<String>,
    /// Local observation time as written in the report row.
    pub raw_time: String,
    /// Local observation date as written in the report row.
    pub raw_date: String,
    /// Time zone abbreviation from the bulletin heading when present.
    pub time_zone: Option<String>,
    /// Reported event type text.
    pub event_text: String,
    /// Reported city or location text.
    pub city: String,
    /// County name parsed from the attribution line.
    pub county: Option<String>,
    /// Two-letter state or marine area code.
    pub state: Option<String>,
    /// Reported latitude in decimal degrees.
    pub latitude: f64,
    /// Reported longitude in decimal degrees.
    pub longitude: f64,
    /// Reporting source attribution.
    pub source: Option<String>,
    /// Joined remark lines for the report.
    pub remark: Option<String>,
    /// Parsed magnitude value when numeric.
    pub magnitude_value: Option<f64>,
    /// Normalized magnitude units when a numeric magnitude exists.
    pub magnitude_units: Option<String>,
    /// Magnitude qualifier such as measured or estimated.
    pub magnitude_qualifier: Option<String>,
}

/// Failure reasons for converting an LSR local observation time to UTC.
#[derive(Debug, Clone, PartialEq, Eq)]
enum LsrTimeError {
    /// The bulletin heading did not provide a time zone.
    MissingZone,
    /// The bulletin heading named a time zone with no supported offset.
    UnknownZone(String),
    /// The report date or time is not a valid calendar value.
    InvalidDateTime,
}

impl LsrTimeError {
    /// Builds the stable parse issue for an unresolved observation time.
    fn into_issue(
        self,
        raw_date: &str,
        raw_time: &str,
        time_zone: Option<&str>,
    ) -> ProductParseIssue {
        let observation = match time_zone {
            Some(zone) => format!("{raw_date} {raw_time} {zone}"),
            None => format!("{raw_date} {raw_time}"),
        };
        match self {
            LsrTimeError::MissingZone => ProductParseIssue::new(
                "lsr_parse",
                "missing_lsr_time_zone",
                "could not convert LSR observation time to UTC because the bulletin time zone is missing",
                Some(observation),
            ),
            LsrTimeError::UnknownZone(zone) => ProductParseIssue::new(
                "lsr_parse",
                "unknown_lsr_time_zone",
                format!(
                    "could not convert LSR observation time to UTC because time zone `{zone}` is unsupported"
                ),
                Some(observation),
            ),
            LsrTimeError::InvalidDateTime => ProductParseIssue::new(
                "lsr_parse",
                "invalid_lsr_datetime",
                "could not parse LSR observation date or time",
                Some(observation),
            ),
        }
    }
}

pub(crate) fn parse_lsr_bulletin(
    text: &str,
    _reference_time: DateTime<Utc>,
) -> Option<(LsrBulletin, Vec<ProductParseIssue>)> {
    let normalized = text.replace('\r', "");
    let time_zone = extract_lsr_time_zone(&normalized);
    let mut reports = Vec::new();
    let mut issues = Vec::new();
    let chunks = split_lsr_chunks(&normalized);
    for chunk in &chunks {
        match parse_lsr_chunk(chunk, time_zone.as_deref()) {
            Ok((report, time_issue)) => {
                reports.push(report);
                if let Some(issue) = time_issue {
                    issues.push(issue);
                }
            }
            Err(issue) => issues.push(issue),
        }
    }

    (!reports.is_empty()).then_some((
        LsrBulletin {
            reports,
            is_summary: normalized.to_ascii_uppercase().contains("...SUMMARY"),
        },
        issues,
    ))
}

/// Extracts the bulletin heading time zone from preamble lines before the report table.
fn extract_lsr_time_zone(text: &str) -> Option<String> {
    for line in text.lines() {
        if line.trim_start().starts_with("..TIME") || is_time_line(line) {
            break;
        }
        let tokens: Vec<&str> = line.split_whitespace().collect();
        for pair in tokens.windows(2) {
            let marker = pair[0];
            if !(marker.eq_ignore_ascii_case("AM") || marker.eq_ignore_ascii_case("PM")) {
                continue;
            }
            let candidate =
                pair[1].trim_matches(|character: char| !character.is_ascii_alphanumeric());
            if (2..=5).contains(&candidate.len())
                && candidate
                    .chars()
                    .all(|character| character.is_ascii_alphabetic())
                && !is_weekday_token(candidate)
            {
                return Some(candidate.to_string());
            }
        }
    }
    None
}

/// Returns whether a heading token names a weekday rather than a time zone.
fn is_weekday_token(token: &str) -> bool {
    matches!(
        token.to_ascii_uppercase().as_str(),
        "MON" | "TUE" | "WED" | "THU" | "FRI" | "SAT" | "SUN"
    )
}

fn split_lsr_chunks(text: &str) -> Vec<String> {
    let lines: Vec<&str> = text.lines().collect();
    let mut start = None;
    let mut chunks = Vec::new();
    for idx in 0..lines.len() {
        if is_time_line(lines[idx])
            && let Some(existing) = start.replace(idx)
        {
            chunks.push(lines[existing..idx].join("\n"));
        }
    }
    if let Some(existing) = start {
        chunks.push(lines[existing..].join("\n"));
    }
    chunks
}

/// Returns whether a line starts an LSR report row rather than a time-bearing heading.
fn is_time_line(line: &str) -> bool {
    let trimmed = line.trim_end();
    if trimmed.len() < 29 {
        return false;
    }
    let mut tokens = trimmed.split_whitespace();
    let Some(time) = tokens.next() else {
        return false;
    };
    if time.len() != 4 || !time.chars().all(|character| character.is_ascii_digit()) {
        return false;
    }
    let Some(ampm) = tokens.next() else {
        return false;
    };
    if !matches!(ampm, "AM" | "PM") {
        return false;
    }
    let tail: Vec<&str> = tokens.collect();
    let Some(last) = tail.last() else {
        return false;
    };
    let ends_with_year =
        last.len() == 4 && last.chars().all(|character| character.is_ascii_digit());
    !ends_with_year
}

fn parse_lsr_chunk(
    text: &str,
    time_zone: Option<&str>,
) -> Result<(LsrReport, Option<ProductParseIssue>), ProductParseIssue> {
    let invalid_chunk = || {
        ProductParseIssue::new(
            "lsr_parse",
            "invalid_lsr_report",
            "could not parse LSR report block",
            Some(text.trim().to_string()),
        )
    };
    let mut lines = text.lines();
    let first = lines.next().ok_or_else(invalid_chunk)?.trim_end();
    let second = lines.next().ok_or_else(invalid_chunk)?.trim_end();
    let remarks = lines
        .take_while(|line| !line.trim().starts_with("&&") && !line.trim().starts_with("$$"))
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ");

    let first_fields = parse_first_lsr_line(first).ok_or_else(invalid_chunk)?;
    let second_fields = parse_second_lsr_line(second).ok_or_else(invalid_chunk)?;
    let raw_time = format!("{} {}", first_fields.time_token, first_fields.ampm);
    let raw_date = second_fields.date.clone();
    let (valid, time_issue) = match resolve_lsr_datetime(&raw_date, &raw_time, time_zone) {
        Ok(valid) => (Some(valid.to_rfc3339()), None),
        Err(error) => (
            None,
            Some(error.into_issue(&raw_date, &raw_time, time_zone)),
        ),
    };
    let (latitude, longitude) = parse_lat_lon(&first_fields.lat_token, &first_fields.lon_token)
        .ok_or_else(invalid_chunk)?;
    let (magnitude_value, magnitude_units, magnitude_qualifier) =
        parse_magnitude(&second_fields.magnitude);

    Ok((
        LsrReport {
            valid,
            raw_time,
            raw_date,
            time_zone: time_zone.map(str::to_string),
            event_text: first_fields.event_text,
            city: first_fields.city,
            county: empty_to_none(second_fields.county.trim()),
            state: empty_to_none(second_fields.state.trim()),
            latitude,
            longitude,
            source: empty_to_none(second_fields.source.trim()),
            remark: empty_to_none(remarks.trim()),
            magnitude_value,
            magnitude_units,
            magnitude_qualifier,
        },
        time_issue,
    ))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedLsrFirstLine {
    time_token: String,
    ampm: String,
    event_text: String,
    city: String,
    lat_token: String,
    lon_token: String,
}

fn parse_first_lsr_line(line: &str) -> Option<ParsedLsrFirstLine> {
    let time_token = line.get(..4)?;
    if !time_token
        .chars()
        .all(|character| character.is_ascii_digit())
    {
        return None;
    }

    let mut cursor = 4;
    while line
        .as_bytes()
        .get(cursor)
        .is_some_and(u8::is_ascii_whitespace)
    {
        cursor += 1;
    }

    let ampm = match line.get(cursor..cursor + 2)? {
        "AM" | "PM" => line.get(cursor..cursor + 2)?.to_string(),
        _ => return None,
    };
    cursor += 2;

    while line
        .as_bytes()
        .get(cursor)
        .is_some_and(u8::is_ascii_whitespace)
    {
        cursor += 1;
    }

    let payload = line.get(cursor..)?;
    let mut tail = payload.rsplitn(3, char::is_whitespace);
    let lon_token = tail.next()?.trim().to_string();
    let lat_token = tail.next()?.trim().to_string();
    let middle = tail.next()?.trim_end();

    if !is_lsr_lat_token(&lat_token) || !is_lsr_lon_token(&lon_token) {
        return None;
    }

    let (event_text, city) = split_first_line_middle(middle)?;
    if event_text.is_empty() || city.is_empty() {
        return None;
    }

    Some(ParsedLsrFirstLine {
        time_token: time_token.to_string(),
        ampm,
        event_text,
        city,
        lat_token,
        lon_token,
    })
}

fn split_first_line_middle(middle: &str) -> Option<(String, String)> {
    let field_split = middle
        .char_indices()
        .nth(17)
        .map(|(index, _)| index)
        .unwrap_or(middle.len());
    if field_split < middle.len() {
        let event_text = middle.get(..field_split)?.trim().to_string();
        let city = middle.get(field_split..)?.trim().to_string();
        if !event_text.is_empty() && !city.is_empty() {
            return Some((event_text, city));
        }
    }

    let split_at = middle.find("  ")?;
    let event_text = middle.get(..split_at)?.trim().to_string();
    let city = middle.get(split_at..)?.trim().to_string();
    (!event_text.is_empty() && !city.is_empty()).then_some((event_text, city))
}

fn is_lsr_lat_token(token: &str) -> bool {
    token.len() >= 2
        && token.ends_with(['N', 'S'])
        && token
            .get(..token.len() - 1)
            .unwrap_or_default()
            .chars()
            .all(|character| character.is_ascii_digit() || character == '.')
}

fn is_lsr_lon_token(token: &str) -> bool {
    token.len() >= 2
        && token.ends_with(['E', 'W'])
        && token
            .get(..token.len() - 1)
            .unwrap_or_default()
            .chars()
            .all(|character| character.is_ascii_digit() || character == '.')
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedLsrSecondLine {
    date: String,
    magnitude: String,
    county: String,
    state: String,
    source: String,
}

fn parse_second_lsr_line(line: &str) -> Option<ParsedLsrSecondLine> {
    let line = line.trim_end();
    if line.len() < 29 {
        return None;
    }
    let date = line.get(..10)?;
    if !is_lsr_date_shape(date) {
        return None;
    }
    if !line.get(10..12)?.chars().all(char::is_whitespace) {
        return None;
    }
    let magnitude = line.get(12..29)?.trim().to_string();
    let remainder = line.get(29..)?.trim();
    if remainder.is_empty() {
        return None;
    }
    let (county, state, source) = match ATTRIBUTION_RE.captures(remainder) {
        Some(captures) => (
            captures
                .name("county")
                .map(|value| value.as_str().trim())
                .unwrap_or_default(),
            captures
                .name("state")
                .map(|value| value.as_str().trim())
                .unwrap_or_default(),
            captures
                .name("source")
                .map(|value| value.as_str().trim())
                .unwrap_or_default(),
        ),
        None => ("", "", remainder),
    };
    (!source.is_empty()).then(|| ParsedLsrSecondLine {
        date: date.to_string(),
        magnitude,
        county: county.to_string(),
        state: state.to_string(),
        source: source.to_string(),
    })
}

/// Checks the fixed-width calendar date prefix of an LSR attribution line.
fn is_lsr_date_shape(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 10
        && bytes.get(2) == Some(&b'/')
        && bytes.get(5) == Some(&b'/')
        && bytes
            .iter()
            .enumerate()
            .all(|(index, byte)| matches!(index, 2 | 5) || byte.is_ascii_digit())
}

/// Matches county, state, and source columns after the magnitude field.
static ATTRIBUTION_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:(?P<county>.*?)\s+)?(?P<state>[A-Z]{2})\s{2,}(?P<source>.+?)\s*$")
        .expect("valid LSR attribution regex")
});

/// Converts a local report observation to UTC using the bulletin heading time zone.
fn resolve_lsr_datetime(
    raw_date: &str,
    raw_time: &str,
    time_zone: Option<&str>,
) -> Result<DateTime<Utc>, LsrTimeError> {
    let naive =
        NaiveDateTime::parse_from_str(&format!("{raw_date} {raw_time}"), "%m/%d/%Y %I%M %p")
            .map_err(|_| LsrTimeError::InvalidDateTime)?;
    let zone = time_zone.ok_or(LsrTimeError::MissingZone)?;
    let offset_seconds =
        zone_offset_seconds(zone).ok_or_else(|| LsrTimeError::UnknownZone(zone.to_string()))?;
    let offset = FixedOffset::east_opt(offset_seconds)
        .ok_or_else(|| LsrTimeError::UnknownZone(zone.to_string()))?;
    offset
        .from_local_datetime(&naive)
        .single()
        .map(|value| value.with_timezone(&Utc))
        .ok_or(LsrTimeError::InvalidDateTime)
}

/// Maps NWS local time zone abbreviations to their fixed UTC offset in seconds.
fn zone_offset_seconds(zone: &str) -> Option<i32> {
    let upper = zone.to_ascii_uppercase();
    match upper.as_str() {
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

fn parse_lat_lon(lat: &str, lon: &str) -> Option<(f64, f64)> {
    let latitude = lat.get(..lat.len().checked_sub(1)?)?.parse::<f64>().ok()?;
    let lat = if lat.ends_with('S') {
        -latitude
    } else {
        latitude
    };
    let longitude = lon.get(..lon.len().checked_sub(1)?)?.parse::<f64>().ok()?;
    let lon = if lon.ends_with('E') {
        longitude
    } else {
        -longitude
    };
    Some((lat, lon))
}

/// Matches numeric LSR magnitude values with optional qualifier and units.
static MAGNITUDE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(?:(?P<qual>[EMULTG><=]+)\s*)?(?P<value>-?\d+(?:\.\d+)?)\s*(?P<units>[A-Za-z/]+)?$",
    )
    .expect("valid LSR magnitude regex")
});

fn parse_magnitude(raw: &str) -> (Option<f64>, Option<String>, Option<String>) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return (None, None, None);
    }
    let Some(caps) = MAGNITUDE_RE.captures(trimmed) else {
        return (None, None, None);
    };
    let value = caps
        .name("value")
        .and_then(|m| m.as_str().parse::<f64>().ok());
    let units = value.and_then(|_| {
        caps.name("units")
            .map(|m| m.as_str().trim().to_ascii_uppercase())
    });
    let qualifier = caps.name("qual").map(|m| m.as_str().trim().to_string());
    (value, units, qualifier)
}

fn empty_to_none(value: &str) -> Option<String> {
    (!value.is_empty()).then(|| value.to_string())
}

#[cfg(test)]
mod tests {
    use chrono::{DateTime, TimeZone, Utc};

    use super::parse_lsr_bulletin;

    fn reference_time() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 3, 10, 0, 15, 0).unwrap()
    }

    #[test]
    fn parses_local_lsr_report() {
        let text = "\
Preliminary Local Storm Report
National Weather Service Birmingham AL
655 PM CDT Mon Mar 9 2026

0150 AM     HAIL             BROOKSVILLE             34.40N 87.70W
03/10/2026  1.00 IN          WINSTON             AL  PUBLIC
QUARTER SIZE HAIL REPORTED
&&";
        let (bulletin, issues) = parse_lsr_bulletin(text, reference_time()).expect("lsr bulletin");
        assert_eq!(bulletin.reports.len(), 1);
        assert!(issues.is_empty());
        assert_eq!(bulletin.reports[0].city, "BROOKSVILLE");
        assert_eq!(bulletin.reports[0].state.as_deref(), Some("AL"));
        assert_eq!(bulletin.reports[0].raw_time, "0150 AM");
        assert_eq!(bulletin.reports[0].raw_date, "03/10/2026");
        assert_eq!(bulletin.reports[0].time_zone.as_deref(), Some("CDT"));
        assert_eq!(
            bulletin.reports[0].valid.as_deref(),
            Some("2026-03-10T06:50:00+00:00")
        );
    }

    #[test]
    fn malformed_lsr_block_reports_issue_but_keeps_valid_report() {
        let text = "\
Preliminary Local Storm Report
National Weather Service Birmingham AL
715 PM CDT Mon Mar 9 2026

0150 AM     HAIL             BROOKSVILLE             34.40N 87.70W
03/10/2026  1.00 IN          WINSTON             AL  PUBLIC
0145 AM     HAIL             NOWHERE                 34.00N 87.00W
03/10/2026
&&";
        let (bulletin, issues) = parse_lsr_bulletin(text, reference_time()).expect("lsr bulletin");
        assert_eq!(bulletin.reports.len(), 1);
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].code, "invalid_lsr_report");
    }

    #[test]
    fn parses_city_field_that_begins_with_digit() {
        let text = "\
Preliminary Local Storm Report
National Weather Service Cheyenne WY
0236 PM MDT Wed Mar 11 2026

0236 PM     Non-Tstm Wnd Gst 7 NW Elk Mountain       41.75N 106.51W
03/11/2026  M63 MPH          Carbon             WY   Mesonet

            WYDOT Sensor at Halleck Ridge.

&&";
        let (bulletin, issues) = parse_lsr_bulletin(text, reference_time()).expect("lsr bulletin");

        assert_eq!(bulletin.reports.len(), 1);
        assert_eq!(bulletin.reports[0].event_text, "Non-Tstm Wnd Gst");
        assert_eq!(bulletin.reports[0].city, "7 NW Elk Mountain");
        assert_eq!(bulletin.reports[0].magnitude_value, Some(63.0));
        assert_eq!(bulletin.reports[0].magnitude_units.as_deref(), Some("MPH"));
        assert_eq!(
            bulletin.reports[0].magnitude_qualifier.as_deref(),
            Some("M")
        );
        assert_eq!(
            bulletin.reports[0].valid.as_deref(),
            Some("2026-03-11T20:36:00+00:00")
        );
        assert!(issues.is_empty());
    }

    #[test]
    fn parses_mixed_case_units_without_losing_value_or_qualifier() {
        let text = "\
Preliminary Local Storm Report
National Weather Service Marquette MI
1130 AM CDT Fri Mar 13 2026

1130 AM     Snow             2 E Escanaba            45.74N 87.05W
03/13/2026  M9.0 Inch        Delta              MI   Trained Spotter

            Snowfall through 11:30 A.M. in Escanaba.

&&";
        let (bulletin, issues) = parse_lsr_bulletin(text, reference_time()).expect("lsr bulletin");

        assert_eq!(bulletin.reports.len(), 1);
        assert_eq!(bulletin.reports[0].magnitude_value, Some(9.0));
        assert_eq!(bulletin.reports[0].magnitude_units.as_deref(), Some("INCH"));
        assert_eq!(
            bulletin.reports[0].magnitude_qualifier.as_deref(),
            Some("M")
        );
        assert!(issues.is_empty());
    }

    #[test]
    fn birmingham_fixture_resolves_local_observation_to_utc() {
        let text = include_str!(
            "../../tests/fixtures/products/specialized/lsr/202603100015-KBMX-NWUS54-LSRBMX.txt"
        );
        let (bulletin, issues) = parse_lsr_bulletin(text, reference_time()).expect("lsr bulletin");

        assert!(issues.is_empty());
        let report = &bulletin.reports[0];
        assert_eq!(report.valid.as_deref(), Some("2026-03-09T23:50:00+00:00"));
        assert_eq!(report.raw_time, "0650 PM");
        assert_eq!(report.raw_date, "03/09/2026");
        assert_eq!(report.time_zone.as_deref(), Some("CDT"));
        assert_eq!(report.event_text, "Tstm Wnd Dmg");
        assert_eq!(report.city, "Brooksville");
        assert_eq!(report.county.as_deref(), Some("Blount"));
        assert_eq!(report.state.as_deref(), Some("AL"));
        assert_eq!(report.source.as_deref(), Some("Emergency Mngr"));
    }

    #[test]
    fn local_midnight_and_rollover_resolve_across_utc_day() {
        let text = "\
Preliminary Local Storm Report
National Weather Service Birmingham AL
1205 AM CDT Tue Mar 10 2026

1205 AM     HAIL             BROOKSVILLE             34.40N 87.70W
03/10/2026  1.00 IN          WINSTON             AL  PUBLIC
1150 PM     HAIL             BROOKSVILLE             34.40N 87.70W
03/09/2026  1.00 IN          WINSTON             AL  PUBLIC
&&";
        let (bulletin, issues) = parse_lsr_bulletin(text, reference_time()).expect("lsr bulletin");

        assert!(issues.is_empty());
        assert_eq!(bulletin.reports.len(), 2);
        assert_eq!(
            bulletin.reports[0].valid.as_deref(),
            Some("2026-03-10T05:05:00+00:00")
        );
        assert_eq!(
            bulletin.reports[1].valid.as_deref(),
            Some("2026-03-10T04:50:00+00:00")
        );
    }

    #[test]
    fn leap_day_resolves_and_invalid_date_keeps_report_without_utc() {
        let text = "\
Preliminary Local Storm Report
National Weather Service Birmingham AL
1155 PM CST Thu Feb 29 2024

1155 PM     Snow             BROOKSVILLE             34.40N 87.70W
02/29/2024  M2.0 IN          WINSTON             AL  PUBLIC
0150 AM     HAIL             BROOKSVILLE             34.40N 87.70W
02/29/2023  1.00 IN          WINSTON             AL  PUBLIC
&&";
        let (bulletin, issues) = parse_lsr_bulletin(text, reference_time()).expect("lsr bulletin");

        assert_eq!(bulletin.reports.len(), 2);
        assert_eq!(
            bulletin.reports[0].valid.as_deref(),
            Some("2024-03-01T05:55:00+00:00")
        );
        assert_eq!(bulletin.reports[1].valid, None);
        assert_eq!(bulletin.reports[1].raw_date, "02/29/2023");
        assert_eq!(bulletin.reports[1].magnitude_value, Some(1.0));
        assert_eq!(bulletin.reports[1].state.as_deref(), Some("AL"));
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].code, "invalid_lsr_datetime");
    }

    #[test]
    fn missing_or_unknown_zone_keeps_report_without_utc() {
        let without_zone = "\
Preliminary Local Storm Report
National Weather Service Birmingham AL
715 PM Mon Mar 9 2026

0650 PM     Tstm Wnd Dmg     Brooksville             34.18N 86.47W
03/09/2026                   Blount             AL   Emergency Mngr

            Tree down.

&&";
        let (bulletin, issues) =
            parse_lsr_bulletin(without_zone, reference_time()).expect("lsr bulletin");
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].code, "missing_lsr_time_zone");
        assert_eq!(bulletin.reports[0].valid, None);
        assert_eq!(bulletin.reports[0].time_zone, None);
        assert_eq!(bulletin.reports[0].city, "Brooksville");
        assert_eq!(
            bulletin.reports[0].source.as_deref(),
            Some("Emergency Mngr")
        );

        let unknown_zone = without_zone.replace("715 PM Mon", "715 PM XYZ Mon");
        let (bulletin, issues) =
            parse_lsr_bulletin(&unknown_zone, reference_time()).expect("lsr bulletin");
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].code, "unknown_lsr_time_zone");
        assert_eq!(bulletin.reports[0].valid, None);
        assert_eq!(bulletin.reports[0].time_zone.as_deref(), Some("XYZ"));
        assert_eq!(bulletin.reports[0].event_text, "Tstm Wnd Dmg");
        assert_eq!(bulletin.reports[0].city, "Brooksville");
    }
}
