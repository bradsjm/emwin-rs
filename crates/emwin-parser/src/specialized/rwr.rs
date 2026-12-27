//! Parsing for Regional Weather Roundup (RWR) observation tables.

mod marine;
use marine::MarineLayout;
pub use marine::RwrMarineObservation;

use chrono::{DateTime, FixedOffset, NaiveDate, NaiveDateTime, TimeZone, Utc};
use regex::Regex;
use serde::Serialize;
use std::sync::LazyLock;

use crate::ProductParseIssue;

/// Parsed regional weather roundup bulletin.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RwrBulletin {
    /// Bulletin title line when present.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Issuing office line when present.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub office_name: Option<String>,
    /// Local issue time line exactly as written.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issued_local: Option<String>,
    /// Issue time resolved to UTC when the time zone is supported.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issued_at: Option<String>,
    /// Observation sections in source order.
    pub sections: Vec<RwrSection>,
}

/// Region grouping within a roundup.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RwrSection {
    /// Region label following the UGC header when present.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// UGC header line associated with the section.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ugc_header: Option<String>,
    /// Expanded UGC zone codes from the UGC header.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ugc_codes: Vec<String>,
    /// Station observations in source order.
    pub observations: Vec<RwrObservation>,
    /// Marine station and buoy reports use separate columns and units.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub marine_observations: Vec<RwrMarineObservation>,
}

/// One station observation row from a roundup table.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RwrObservation {
    /// Station or city name from the CITY column.
    pub station: String,
    /// Sky condition and present weather text; missing when reported as unavailable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sky_weather: Option<String>,
    /// Air temperature in degrees Fahrenheit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature_f: Option<i32>,
    /// Dewpoint temperature in degrees Fahrenheit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dewpoint_f: Option<i32>,
    /// Relative humidity in percent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relative_humidity_percent: Option<u8>,
    /// Parsed wind group.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wind: Option<RwrWind>,
    /// Sea-level pressure in inches of mercury.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pressure_inhg: Option<f64>,
    /// Pressure tendency code (`F`, `R`, or `S`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pressure_tendency: Option<String>,
    /// Trailing remarks text.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remarks: Option<String>,
    /// Complete source row with trailing whitespace removed.
    pub raw: String,
}

/// Wind group parsed from the roundup WIND column.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RwrWind {
    /// Raw WIND column token such as `SW12G23`, `VRB3`, or `CALM`.
    pub raw: String,
    /// Compass direction or `VRB` when reported.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direction: Option<String>,
    /// Sustained wind speed in miles per hour.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speed_mph: Option<u16>,
    /// Gust speed in miles per hour when reported.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gust_mph: Option<u16>,
}

/// Parses a roundup body and retains non-fatal row and timestamp issues.
pub(crate) fn parse_rwr_bulletin(text: &str) -> (Option<RwrBulletin>, Vec<ProductParseIssue>) {
    let normalized = text.replace('\r', "");
    let mut issues = Vec::new();
    let mut bulletin = RwrBulletin {
        title: None,
        office_name: None,
        issued_local: None,
        issued_at: None,
        sections: Vec::new(),
    };
    let mut pending_name: Option<String> = None;
    let mut pending_ugc_header: Option<String> = None;
    let mut pending_ugc_codes: Vec<String> = Vec::new();
    // Select the layout at each header even without a section delimiter.
    let mut table = None;
    // Look ahead for wrapped lists and consecutive table headings.
    let mut lines = normalized.lines().peekable();
    // Keep explanatory paragraphs out of section titles.
    let mut in_note = false;
    while let Some(raw_line) = lines.next() {
        // Keep original spacing for column decoding.
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            in_note = false;
            continue;
        }
        if trimmed.starts_with("$$") {
            in_note = false;
            table = None;
            pending_ugc_header = None;
            pending_ugc_codes.clear();
            pending_name = None;
            continue;
        }
        if looks_like_ugc_header(trimmed) {
            table = None;
            pending_name = None;
            // Join wrapped zone lists through their six-digit purge time.
            let mut header = trimmed.to_string();
            while !header
                .rsplit('-')
                .nth(1)
                .is_some_and(|s| s.len() == 6 && s.bytes().all(|b| b.is_ascii_digit()))
                && let Some(next) = lines.next_if(|l| {
                    l.trim().ends_with('-')
                        && l.trim().bytes().all(|b| {
                            b.is_ascii_digit() || b.is_ascii_uppercase() || matches!(b, b'-' | b'>')
                        })
                })
            {
                header.push_str(next.trim());
            }
            pending_ugc_codes.clear();
            pending_ugc_header = None;
            if let Some(codes) = parse_ugc_header(&header) {
                pending_ugc_header = Some(header);
                pending_ugc_codes = codes;
            } else {
                issues.push(ProductParseIssue::new(
                    "rwr_parse",
                    "invalid_rwr_ugc_header",
                    "could not parse RWR UGC header",
                    Some(header),
                ));
            }
            continue;
        }
        if is_table_header(trimmed) {
            // A layout switch alone does not end the region or its UGC list.
            let new_section = table.is_none() || pending_name.is_some();
            table = if trimmed.starts_with("STATION/POSITION") {
                // Validate the labels and units before assigning any measurement.
                let Some(layout) = lines
                    .next_if(|l| l.contains("DIR/SP/G"))
                    .zip(lines.next_if(|l| l.contains("(DEG/")))
                    .and_then(|(sub, units)| MarineLayout::new(raw_line, sub, units))
                else {
                    issues.push(ProductParseIssue::new(
                        "rwr_parse",
                        "invalid_rwr_header",
                        "Unrecognized marine roundup columns or units",
                        Some(trimmed.into()),
                    ));
                    table = None;
                    continue;
                };
                Some(Table::Marine(layout))
            } else {
                Some(Table::City)
            };
            if new_section {
                bulletin.sections.push(RwrSection {
                    name: pending_name.take(),
                    ugc_header: pending_ugc_header.take(),
                    ugc_codes: std::mem::take(&mut pending_ugc_codes),
                    observations: Vec::new(),
                    marine_observations: Vec::new(),
                });
            }
            continue;
        }
        // A title within a table requires a new header after any blank lines.
        if table.is_some()
            && looks_like_section_label(trimmed)
            && !trimmed.contains("  ")
            && lines
                .clone()
                .find(|l| !l.trim().is_empty())
                .is_some_and(|l| is_table_header(l.trim()))
        {
            pending_name = Some(trimmed.into());
            continue;
        }
        if let (Some(layout), Some(section)) = (&table, bulletin.sections.last_mut()) {
            // Reject only the affected row when a column is invalid.
            let result = match layout {
                Table::City => parse_rwr_row(raw_line).map(|row| section.observations.push(row)),
                Table::Marine(layout) => layout
                    .parse(raw_line)
                    .map(|row| section.marine_observations.push(row)),
            };
            if let Err(message) = result {
                issues.push(ProductParseIssue::new(
                    "rwr_parse",
                    "invalid_rwr_row",
                    message,
                    Some(trimmed.to_string()),
                ));
            }
            continue;
        }
        let upper = trimmed.to_ascii_uppercase();
        if upper.starts_with("NOTE:") {
            in_note = true;
        }
        if in_note {
            continue;
        }
        if bulletin.title.is_none() && upper.contains("WEATHER ROUNDUP") {
            bulletin.title = Some(trimmed.to_string());
            continue;
        }
        if bulletin.office_name.is_none() && upper.starts_with("NATIONAL WEATHER SERVICE") {
            bulletin.office_name = Some(trimmed.to_string());
            continue;
        }
        if bulletin.issued_local.is_none()
            && let Some(captures) = issue_line_re().captures(trimmed)
        {
            bulletin.issued_local = Some(trimmed.to_string());
            match resolve_issue_line(&captures) {
                Ok(instant) => bulletin.issued_at = Some(instant.to_rfc3339()),
                Err(reason) => issues.push(ProductParseIssue::new(
                    "rwr_parse",
                    "unresolved_rwr_time",
                    reason,
                    Some(trimmed.to_string()),
                )),
            }
            continue;
        }
        if pending_ugc_header.is_some() && pending_name.is_none() {
            pending_name = Some(trimmed.to_string());
            continue;
        }
        if looks_like_section_label(trimmed) {
            pending_name = Some(trimmed.to_string());
        }
    }

    bulletin.sections.retain(|section| {
        !section.observations.is_empty() || !section.marine_observations.is_empty()
    });
    let parsed = (!bulletin.sections.is_empty()).then_some(bulletin);
    (parsed, issues)
}

/// Column layout of the current observation table.
enum Table<'a> {
    /// Standard land observations.
    City,
    /// Buoy and coastal observations with explicit units.
    Marine(MarineLayout<'a>),
}

/// Detects the fixed-width station table header.
fn is_table_header(line: &str) -> bool {
    (line.contains("CITY") && line.contains("SKY/WX") && line.contains("TMP"))
        || line.starts_with("STATION/POSITION")
}

/// Detects region labels that precede a station table.
fn looks_like_section_label(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.len() > 60 {
        return false;
    }
    // Explanatory KEY and NOTE lines are not section labels.
    let upper = trimmed.to_ascii_uppercase();
    if upper.starts_with("KEY") || upper.starts_with("NOTE") {
        return false;
    }
    if trimmed.contains("...") {
        return true;
    }
    // Require an alphabetic label with title-case words or uppercase abbreviations.
    trimmed.bytes().any(|ch| ch.is_ascii_uppercase())
        && trimmed
            .split([' ', '/', '&', '-'])
            .filter(|word| !word.is_empty())
            .all(|word| {
                // Each label word starts with a capital or digit.
                let first = word.as_bytes()[0];
                (first.is_ascii_uppercase() || first.is_ascii_digit())
                    && (word
                        .bytes()
                        .all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit())
                        || word
                            .bytes()
                            .skip(1)
                            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit()))
            })
}

/// Checks whether a line resembles a UGC header before reporting parse failure.
fn looks_like_ugc_header(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.ends_with('-')
        && trimmed.len() >= 8
        && trimmed
            .split('-')
            .next()
            .is_some_and(|token| token.len() >= 5)
        && trimmed
            .chars()
            .all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == '-' || ch == '>')
}

/// Expands a UGC header line into explicit zone codes.
fn parse_ugc_header(line: &str) -> Option<Vec<String>> {
    let trimmed = line.trim();
    let tokens: Vec<&str> = trimmed.strip_suffix('-')?.split('-').collect();
    let (expiry, body) = tokens.split_last()?;
    if expiry.len() != 6 || !expiry.chars().all(|ch| ch.is_ascii_digit()) {
        return None;
    }
    let mut codes = Vec::new();
    let mut prefix: Option<String> = None;
    for &token in body {
        let (state_class, numbers) = if token.len() >= 5
            && token.as_bytes()[0].is_ascii_uppercase()
            && token.as_bytes()[1].is_ascii_uppercase()
            && token.as_bytes()[2].is_ascii_uppercase()
        {
            let state_class = token.get(..3)?.to_string();
            prefix = Some(state_class.clone());
            (state_class, token.get(3..)?)
        } else {
            (prefix.clone()?, token)
        };
        expand_ugc_range(&state_class, numbers, &mut codes)?;
    }
    (!codes.is_empty()).then_some(codes)
}

/// Expands either a single three-digit number or an inclusive range.
fn expand_ugc_range(prefix: &str, numbers: &str, codes: &mut Vec<String>) -> Option<()> {
    let (start, end) = match numbers.split_once('>') {
        Some((start, end)) => (parse_ugc_number(start)?, parse_ugc_number(end)?),
        None => {
            let value = parse_ugc_number(numbers)?;
            (value, value)
        }
    };
    if end < start || end - start > 100 {
        return None;
    }
    for value in start..=end {
        codes.push(format!("{prefix}{value:03}"));
    }
    Some(())
}

/// Parses one UGC number, accepting the two-digit range shorthand.
fn parse_ugc_number(token: &str) -> Option<u16> {
    ((2..=3).contains(&token.len()) && token.chars().all(|ch| ch.is_ascii_digit()))
        .then(|| token.parse::<u16>().ok())
        .flatten()
}

/// Returns the localized issue-time matcher.
fn issue_line_re() -> &'static Regex {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?i)^(?P<clock>\d{1,4})(?::(?P<minute>\d{2}))?\s*(?P<ampm>AM|PM)\s+(?P<tz>[A-Z]{2,5})\s+(?P<weekday>[A-Z]{3})\s+(?P<month>[A-Z]{3})\s+(?P<day>\d{1,2})\s+(?P<year>\d{4})$",
        )
        .expect("valid rwr issue line regex")
    });
    &RE
}

/// Converts the localized roundup time line into UTC when the zone is supported.
fn resolve_issue_line(captures: &regex::Captures<'_>) -> Result<DateTime<Utc>, String> {
    let clock = captures
        .name("clock")
        .ok_or_else(|| "RWR issue time is missing".to_string())?
        .as_str();
    let minute = match captures.name("minute") {
        Some(value) => value
            .as_str()
            .parse::<u32>()
            .map_err(|_| "RWR issue minute is invalid".to_string())?,
        None => 0,
    };
    let hour = match clock.len() {
        1 | 2 => clock
            .parse::<u32>()
            .map_err(|_| "RWR issue hour is invalid".to_string())?,
        3 | 4 => {
            let split = clock.len() - 2;
            let hour = clock
                .get(..split)
                .and_then(|value| value.parse::<u32>().ok())
                .ok_or_else(|| "RWR issue hour is invalid".to_string())?;
            let minutes = clock
                .get(split..)
                .and_then(|value| value.parse::<u32>().ok())
                .ok_or_else(|| "RWR issue minute is invalid".to_string())?;
            if minutes >= 60 {
                return Err("RWR issue minute is invalid".to_string());
            }
            return build_issue_time(hour, minutes, captures);
        }
        _ => return Err("RWR issue hour is invalid".to_string()),
    };
    build_issue_time(hour, minute, captures)
}

/// Finishes AM/PM conversion and UTC formatting from the captured date and zone.
fn build_issue_time(
    hour: u32,
    minute: u32,
    captures: &regex::Captures<'_>,
) -> Result<DateTime<Utc>, String> {
    let ampm = captures
        .name("ampm")
        .ok_or_else(|| "RWR issue time is missing".to_string())?
        .as_str()
        .to_ascii_uppercase();
    let hour = match (ampm.as_str(), hour) {
        ("AM", 12) => 0,
        ("AM", 0..=11) => hour,
        ("PM", 12) => 12,
        ("PM", 1..=11) => hour + 12,
        _ => return Err("RWR issue hour is invalid".to_string()),
    };
    if hour > 23 || minute >= 60 {
        return Err("RWR issue time is invalid".to_string());
    }
    let month = match captures
        .name("month")
        .ok_or_else(|| "RWR issue month is missing".to_string())?
        .as_str()
        .to_ascii_uppercase()
        .as_str()
    {
        "JAN" => 1,
        "FEB" => 2,
        "MAR" => 3,
        "APR" => 4,
        "MAY" => 5,
        "JUN" => 6,
        "JUL" => 7,
        "AUG" => 8,
        "SEP" => 9,
        "OCT" => 10,
        "NOV" => 11,
        "DEC" => 12,
        _ => return Err("RWR issue month is invalid".to_string()),
    };
    let day = captures
        .name("day")
        .ok_or_else(|| "RWR issue day is missing".to_string())?
        .as_str()
        .parse::<u32>()
        .map_err(|_| "RWR issue day is invalid".to_string())?;
    let year = captures
        .name("year")
        .ok_or_else(|| "RWR issue year is missing".to_string())?
        .as_str()
        .parse::<i32>()
        .map_err(|_| "RWR issue year is invalid".to_string())?;
    let date = NaiveDate::from_ymd_opt(year, month, day)
        .ok_or_else(|| "RWR issue date is invalid".to_string())?;
    let time = chrono::NaiveTime::from_hms_opt(hour, minute, 0)
        .ok_or_else(|| "RWR issue time is invalid".to_string())?;
    let zone = captures
        .name("tz")
        .ok_or_else(|| "RWR issue time zone is missing".to_string())?
        .as_str()
        .to_ascii_uppercase();
    let offset = crate::time::zone_offset_seconds(&zone).ok_or_else(|| {
        format!("could not convert RWR issue time to UTC because time zone `{zone}` is unsupported")
    })?;
    let fixed = FixedOffset::east_opt(offset).ok_or_else(|| {
        format!("could not convert RWR issue time to UTC because time zone `{zone}` is unsupported")
    })?;
    fixed
        .from_local_datetime(&NaiveDateTime::new(date, time))
        .single()
        .map(|value| value.with_timezone(&Utc))
        .ok_or_else(|| "RWR issue time is invalid".to_string())
}

/// Parses one fixed-width observation row from an RWR table.
fn parse_rwr_row(line: &str) -> Result<RwrObservation, String> {
    let trimmed_end = line.trim_end();
    let raw = trimmed_end.trim_start().to_string();
    if trimmed_end.to_ascii_uppercase().ends_with("NOT AVBL") {
        let station = trimmed_end
            .get(..trimmed_end.len() - "NOT AVBL".len())
            .ok_or_else(|| "RWR station column is malformed".to_string())?
            .trim()
            .to_string();
        if station.is_empty() {
            return Err("RWR row is missing a station".to_string());
        }
        return Ok(RwrObservation {
            station,
            sky_weather: None,
            temperature_f: None,
            dewpoint_f: None,
            relative_humidity_percent: None,
            wind: None,
            pressure_inhg: None,
            pressure_tendency: None,
            remarks: None,
            raw,
        });
    }
    if trimmed_end.len() < 46 {
        return Err("RWR row is shorter than the observation table columns".to_string());
    }
    let station = field(trimmed_end, 0, 15)?.trim().to_string();
    if station.is_empty() {
        return Err("RWR row is missing a station".to_string());
    }
    let sky_raw = field(trimmed_end, 15, 24)?.trim();
    let sky_weather = if is_missing_token(sky_raw) {
        None
    } else {
        Some(sky_raw.to_string())
    };
    let temperature_f = parse_optional_i32(field(trimmed_end, 24, 28)?, "temperature")?;
    let dewpoint_f = parse_optional_i32(field(trimmed_end, 28, 32)?, "dewpoint")?;
    let rh_raw = field(trimmed_end, 32, 36)?.trim();
    let relative_humidity_percent = if is_missing_token(rh_raw) {
        None
    } else {
        Some(
            rh_raw
                .parse::<u8>()
                .map_err(|_| "RWR relative humidity is invalid".to_string())?,
        )
    };
    let wind_raw = field(trimmed_end, 36, 46)?.trim();
    let wind = if is_missing_token(wind_raw) {
        None
    } else {
        Some(parse_wind(wind_raw)?)
    };
    let pressure_raw = field(trimmed_end, 46, 52)?.trim();
    let (pressure_inhg, pressure_tendency) = parse_pressure(pressure_raw)?;
    let remarks = trimmed_end
        .get(52..)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    Ok(RwrObservation {
        station,
        sky_weather,
        temperature_f,
        dewpoint_f,
        relative_humidity_percent,
        wind,
        pressure_inhg,
        pressure_tendency,
        remarks,
        raw,
    })
}

/// Returns a byte range from the fixed-width table without panicking on boundaries.
fn field(line: &str, start: usize, end: usize) -> Result<&str, String> {
    if start >= line.len() {
        return Ok("");
    }
    line.get(start..end.min(line.len()))
        .ok_or_else(|| "RWR row columns do not align to character boundaries".to_string())
}

/// Parses a numeric field that allows explicit missing markers.
fn parse_optional_i32(value: &str, name: &str) -> Result<Option<i32>, String> {
    let trimmed = value.trim();
    if is_missing_token(trimmed) {
        return Ok(None);
    }
    trimmed
        .parse::<i32>()
        .map(Some)
        .map_err(|_| format!("RWR {name} is invalid"))
}

/// Recognizes explicit missing markers used in roundup columns.
fn is_missing_token(value: &str) -> bool {
    matches!(
        value.to_ascii_uppercase().as_str(),
        "" | "N/A" | "NA" | "MISG" | "M" | "MM" | "-" | "--" | "NOT AVBL"
    )
}

/// Parses a wind token into compass direction, speed, and optional gust.
fn parse_wind(value: &str) -> Result<RwrWind, String> {
    if value.eq_ignore_ascii_case("CALM") {
        return Ok(RwrWind {
            raw: value.to_string(),
            direction: None,
            speed_mph: Some(0),
            gust_mph: None,
        });
    }
    let captures = wind_re()
        .captures(value)
        .ok_or_else(|| "RWR wind token is invalid".to_string())?;
    let direction = captures
        .name("direction")
        .map(|value| value.as_str().to_string());
    let speed_mph = captures
        .name("speed")
        .and_then(|value| value.as_str().parse::<u16>().ok());
    let gust_mph = captures
        .name("gust")
        .and_then(|value| value.as_str().parse::<u16>().ok());
    Ok(RwrWind {
        raw: value.to_string(),
        direction,
        speed_mph,
        gust_mph,
    })
}

/// Returns the wind token matcher for compass directions and variable winds.
fn wind_re() -> &'static Regex {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?P<direction>[A-Z]{1,3}|VRB)(?P<speed>\d{1,3})(?:G(?P<gust>\d{1,3}))?$")
            .expect("valid rwr wind regex")
    });
    &RE
}

/// Parses pressure and its optional tendency code.
fn parse_pressure(value: &str) -> Result<(Option<f64>, Option<String>), String> {
    if is_missing_token(value) {
        return Ok((None, None));
    }
    let (number, tendency) = match value.chars().last() {
        Some(last @ ('F' | 'R' | 'S')) if value.len() > 1 => (
            value.get(..value.len() - 1).unwrap_or_default(),
            Some(last.to_string()),
        ),
        _ => (value, None),
    };
    let pressure = number
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())
        .ok_or_else(|| "RWR pressure is invalid".to_string())?;
    Ok((Some(pressure), tendency))
}

#[cfg(test)]
mod tests {
    use super::{parse_rwr_bulletin, parse_ugc_header};

    const RWRALYNY: &str =
        include_str!("../../tests/fixtures/products/generic/regional_weather_roundup/RWRALYNY.TXT");
    const RWRMTMT: &str =
        include_str!("../../tests/fixtures/products/generic/regional_weather_roundup/RWRMTMT.TXT");

    #[test]
    fn parses_real_rwralyny_fixture() {
        let (bulletin, issues) = parse_rwr_bulletin(RWRALYNY);
        let bulletin = bulletin.expect("RWR bulletin");
        assert!(issues.is_empty(), "unexpected issues: {issues:?}");
        assert_eq!(
            bulletin.title.as_deref(),
            Some("NEW YORK STATE HOURLY WEATHER ROUNDUP")
        );
        assert_eq!(
            bulletin.office_name.as_deref(),
            Some("NATIONAL WEATHER SERVICE ALBANY NY")
        );
        assert_eq!(
            bulletin.issued_local.as_deref(),
            Some("400 PM EDT TUE MAR 17 2026")
        );
        assert_eq!(
            bulletin.issued_at.as_deref(),
            Some("2026-03-17T20:00:00+00:00")
        );
        assert_eq!(bulletin.sections.len(), 4);
        assert_eq!(bulletin.sections[0].name.as_deref(), Some("EAST"));
        assert_eq!(bulletin.sections[0].ugc_codes[0], "NYZ032");
        let albany = &bulletin.sections[0].observations[0];
        assert_eq!(albany.station, "ALBANY");
        assert_eq!(albany.sky_weather.as_deref(), Some("MOSUNNY"));
        assert_eq!(albany.temperature_f, Some(33));
        assert_eq!(albany.dewpoint_f, Some(13));
        assert_eq!(albany.relative_humidity_percent, Some(43));
        let wind = albany.wind.as_ref().expect("wind");
        assert_eq!(wind.direction.as_deref(), Some("W"));
        assert_eq!(wind.speed_mph, Some(20));
        assert_eq!(wind.gust_mph, Some(29));
        assert_eq!(albany.pressure_inhg, Some(29.86));
        assert_eq!(albany.pressure_tendency.as_deref(), Some("R"));
        assert_eq!(albany.remarks.as_deref(), Some("WCI  21"));

        let fort_drum = bulletin
            .sections
            .iter()
            .flat_map(|section| &section.observations)
            .find(|observation| observation.station == "FORT DRUM")
            .expect("FORT DRUM row");
        assert!(fort_drum.sky_weather.is_none());
        assert!(fort_drum.temperature_f.is_none());
        assert_eq!(fort_drum.raw, "FORT DRUM      NOT AVBL");
    }

    #[test]
    fn parses_real_rwrmtmt_fixture() {
        let (bulletin, issues) = parse_rwr_bulletin(RWRMTMT);
        let bulletin = bulletin.expect("RWR bulletin");
        assert!(issues.is_empty(), "unexpected issues: {issues:?}");
        assert_eq!(
            bulletin.title.as_deref(),
            Some("Montana Regional Weather Roundup")
        );
        assert_eq!(
            bulletin.issued_at.as_deref(),
            Some("2026-03-11T20:00:00+00:00")
        );
        let observations: Vec<_> = bulletin
            .sections
            .iter()
            .flat_map(|section| &section.observations)
            .collect();
        let fairbanks = observations
            .iter()
            .find(|observation| observation.station == "Fairbanks")
            .expect("Fairbanks row");
        assert_eq!(fairbanks.temperature_f, Some(-20));
        assert_eq!(fairbanks.dewpoint_f, Some(-27));
        let jordan = observations
            .iter()
            .find(|observation| observation.station == "Jordan")
            .expect("Jordan row");
        assert!(jordan.sky_weather.is_none());
        assert_eq!(jordan.temperature_f, Some(45));
        let spokane = observations
            .iter()
            .find(|observation| observation.station == "Spokane")
            .expect("Spokane row");
        assert_eq!(spokane.sky_weather.as_deref(), Some("LGT RAIN"));
        assert_eq!(spokane.remarks.as_deref(), Some("FOG     WCI  29"));
        let dakotas = bulletin
            .sections
            .iter()
            .find(|section| {
                section
                    .name
                    .as_deref()
                    .is_some_and(|name| name.contains("Dakotas/MN"))
            })
            .expect("Dakotas section");
        assert!(dakotas.ugc_codes.is_empty());
        assert!(!dakotas.observations.is_empty());
        let other = bulletin
            .sections
            .iter()
            .find(|section| section.name.as_deref() == Some("Other Reports"))
            .expect("mixed-case section label");
        assert!(other.ugc_codes.is_empty());
        assert!(
            other
                .observations
                .iter()
                .any(|observation| observation.station == "Atlanta")
        );
    }

    #[test]
    fn mixed_tables_keep_units_times_and_wrapped_regions() {
        let (bulletin, issues) = parse_rwr_bulletin(
            "200 PM EST SUN DEC 27 2026
FLZ001>003-
005-272000-
PANHANDLE FLORIDA
CITY           SKY/WX    TMP DP  RH WIND       PRES   REMARKS
PENSACOLA      MOSUNNY   62  48  60 NW18G28   30.07F
DAL-EXECUTIVE  FAIR      53  32  44 MISG      30.37F
STATION/POSITION SKY/WX   TEMP    WIND        PRES    WAVE   SWELL
                          AIR SEA DIR/SP/G            HT/PER HT/PER
                          (F)     (DEG/KT/KT) (MB)    (FT/S) (FT/S)
30.1N   87.5W              60 66  300/ 17/ 23 1018.6    3/ 5
SOUTHEAST MONTANA

CITY           SKY/WX    TMP DP  RH WIND       PRES   REMARKS
BILLINGS       MOSUNNY   41  22  46 W13       30.12F",
        );
        assert!(issues.is_empty(), "{issues:?}");
        let sections = bulletin.unwrap().sections;
        assert_eq!(sections.len(), 2);
        assert_eq!(sections[0].name.as_deref(), Some("PANHANDLE FLORIDA"));
        assert_eq!(
            sections[0].ugc_codes,
            ["FLZ001", "FLZ002", "FLZ003", "FLZ005"]
        );
        let wind = sections[0].observations[0].wind.as_ref().unwrap();
        assert_eq!((wind.speed_mph, wind.gust_mph), (Some(18), Some(28)));
        assert!(sections[0].observations[1].wind.is_none());
        assert!(
            serde_json::to_value(&sections[1])
                .unwrap()
                .get("marine_observations")
                .is_none()
        );
        let buoy = &sections[0].marine_observations[0];
        assert_eq!((buoy.air_f, buoy.sea_f), (Some(60), Some(66)));
        assert_eq!(
            (buoy.direction_degrees, buoy.speed_kt, buoy.gust_kt),
            (Some(300), Some(17), Some(23))
        );
        assert_eq!(buoy.pressure_mb, Some(1018.6));
        assert_eq!(
            (buoy.wave_height_ft, buoy.wave_period_s),
            (Some(3), Some(5))
        );
        assert_eq!(sections[1].name.as_deref(), Some("SOUTHEAST MONTANA"));
    }

    #[test]
    fn marine_tables_validate_units_and_recover_after_bad_rows() {
        let header = "STATION/POSITION TIME  TEMP    WIND        PRES    WAVE   SWELL
                       AIR SEA DIR/SP/G            HT/PER HT/PER
                 (UTC) (F)     (DEG/KT/KT) (MB)    (FT/S) (FT/S)";
        let rows = "
64 E VA BEACH    1856   58 59                N/A     3/ 9   2/11
BROKEN ROW
DUCK PIER        1848   57      90/ 15/ 16 1021.2";
        let (bulletin, issues) = parse_rwr_bulletin(&format!("{header}{rows}"));
        assert_eq!(issues.len(), 1);
        let sections = bulletin.unwrap().sections;
        let marine = &sections[0].marine_observations;
        assert_eq!(marine.len(), 2);
        assert_eq!(marine[0].time_utc.as_deref(), Some("1856"));
        assert_eq!(marine[0].speed_kt, None);
        assert_eq!(
            (marine[0].swell_height_ft, marine[0].swell_period_s),
            (Some(2), Some(11))
        );
        assert_eq!(marine[1].sea_f, None);
        assert!(parse_rwr_bulletin(header).0.is_none());
        assert!(
            parse_rwr_bulletin(&format!("{}{rows}", header.replace("(F)", "(C)")))
                .0
                .is_none()
        );
    }

    #[test]
    fn marine_fields_keep_visibility_tendency_and_missing_gusts() {
        let (bulletin, issues) = parse_rwr_bulletin(
            "STATION/POSITION TEMP    WIND        PRES    VSBY  WAVE   SWELL
                 AIR SEA DIR/SP/G                  HT/PER HT/PER
                 (F)     (DEG/KT/KT) (MB)    (MI)  (FT/S) (FT/S)
ST PETE TPA BAY   71 63     CALM     1015.6
MIDDLE TAMPA BAY  63      90/  1/  2 1016.2      6
$$
STATION/POSITION TIME  TEMP    WIND        PRES    VSBY  WAVE
                       AIR SEA DIR/SP/G                  HT/PER
                 (UTC) (F)     (DEG/KT/KT) (MB)    (MI)  (FT/S)
APALACHICOLA     1850   67 72  250/ 16/ 23 1017.4R         2/ 4
Apalach East Bay 1800   53      20/  9     1019.0",
        );
        assert!(issues.is_empty(), "{issues:?}");
        let sections = bulletin.unwrap().sections;
        let first = &sections[0].marine_observations;
        assert_eq!(first[0].speed_kt, Some(0));
        assert_eq!(first[1].visibility_miles.as_deref(), Some("6"));
        let second = &sections[1].marine_observations;
        assert_eq!(second[0].pressure_tendency.as_deref(), Some("R"));
        assert_eq!((second[1].speed_kt, second[1].gust_kt), (Some(9), None));
    }

    #[test]
    fn expands_ugc_ranges() {
        let codes = parse_ugc_header("MTZ001>003-043-112100-").expect("ugc header");
        assert_eq!(codes, ["MTZ001", "MTZ002", "MTZ003", "MTZ043"]);
    }

    #[test]
    fn rejects_malformed_row_but_keeps_valid_rows() {
        let text = "\
Regional Weather Roundup
National Weather Service Test
200 PM MDT WED MAR 11 2026

CITY           SKY/WX    TMP DP  RH WIND       PRES   REMARKS
Good           SUNNY     40  20  50 W10        30.10F
BROKEN ROW
Other          CLOUDY    35  25  65 CALM       30.00S
$$";
        let (bulletin, issues) = parse_rwr_bulletin(text);
        let bulletin = bulletin.expect("RWR bulletin");
        assert_eq!(bulletin.sections[0].observations.len(), 2);
        assert!(issues.iter().any(|issue| issue.code == "invalid_rwr_row"));
        assert_eq!(
            bulletin.issued_at.as_deref(),
            Some("2026-03-11T20:00:00+00:00")
        );
    }

    #[test]
    fn accepts_title_case_labels_and_rejects_key_note_lines() {
        let text = "\
Regional Weather Roundup
National Weather Service Test
200 PM MDT WED MAR 11 2026
Key Stations

CITY           SKY/WX    TMP DP  RH WIND       PRES   REMARKS
Good           SUNNY     40  20  50 W10        30.10F
$$
Other Reports

CITY           SKY/WX    TMP DP  RH WIND       PRES   REMARKS
Better         CLOUDY    35  25  65 CALM       30.00S
$$
Note Summary

CITY           SKY/WX    TMP DP  RH WIND       PRES   REMARKS
Last           SUNNY     50  20  30 W5         30.05F
$$";
        let (bulletin, issues) = parse_rwr_bulletin(text);
        let bulletin = bulletin.expect("RWR bulletin");
        assert!(issues.is_empty(), "unexpected issues: {issues:?}");
        assert_eq!(bulletin.sections.len(), 3);
        assert_eq!(bulletin.sections[0].name, None);
        assert_eq!(bulletin.sections[1].name.as_deref(), Some("Other Reports"));
        assert_eq!(bulletin.sections[2].name, None);
    }

    #[test]
    fn keeps_unknown_issue_time_with_issue() {
        let text = "\
Regional Weather Roundup
National Weather Service Test
200 PM XYZ WED MAR 11 2026

CITY           SKY/WX    TMP DP  RH WIND       PRES   REMARKS
Good           SUNNY     40  20  50 W10        30.10F
$$";
        let (bulletin, issues) = parse_rwr_bulletin(text);
        let bulletin = bulletin.expect("RWR bulletin");
        assert!(bulletin.issued_at.is_none());
        assert_eq!(
            bulletin.issued_local.as_deref(),
            Some("200 PM XYZ WED MAR 11 2026")
        );
        assert!(
            issues
                .iter()
                .any(|issue| issue.code == "unresolved_rwr_time")
        );
    }
}
