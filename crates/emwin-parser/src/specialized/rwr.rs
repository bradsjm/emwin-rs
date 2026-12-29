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

/// Six-hour precipitation, distinguishing trace from zero and absence.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum RwrPrecipitation {
    /// Precipitation below the reporting threshold.
    Trace,
    /// Reported accumulation.
    Measured {
        /// Depth in inches.
        inches: f64,
    },
}

/// One station observation row from a roundup table.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RwrObservation {
    /// Station or city name from the CITY column.
    pub station: String,
    /// Four-character station identifier in the Alaska layout.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub station_id: Option<String>,
    /// Sky condition and present weather text; missing when reported as unavailable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sky_weather: Option<String>,
    /// Air temperature in degrees Fahrenheit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature_f: Option<i32>,
    /// Six-hour minimum in degrees Fahrenheit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub six_hour_min_temp_f: Option<i32>,
    /// Six-hour maximum in degrees Fahrenheit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub six_hour_max_temp_f: Option<i32>,
    /// Six-hour total or trace.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub six_hour_precipitation: Option<RwrPrecipitation>,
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
    /// Alaska station winds are in knots rather than miles per hour.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speed_kt: Option<u16>,
    /// Gust speed for the Alaska station layout.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gust_kt: Option<u16>,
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
    let mut lines = normalized.trim_end().lines().peekable();
    // Keep explanatory paragraphs out of section titles.
    let mut in_note = false;
    while let Some(raw_line) = lines.next() {
        // Keep original spacing for column decoding.
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            in_note = false;
            continue;
        }
        // True when no nonblank line follows this line in the product.
        let terminal = lines.peek().is_none();
        if trimmed.starts_with("$$") {
            in_note = false;
            table = None;
            pending_ugc_header = None;
            pending_ugc_codes.clear();
            pending_name = None;
            continue;
        }
        // A lone terminal CITY line is an incomplete table heading, not a section label.
        if terminal && trimmed == "CITY" {
            issues.push(ProductParseIssue::new(
                "rwr_parse",
                "truncated_rwr_product",
                "Roundup ends at an incomplete CITY table heading.",
                Some(trimmed.to_string()),
            ));
            table = None;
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
        // A bare marine heading, unlike a populated table, has no columns to decode.
        if trimmed == "STATION/POSITION" {
            table = None;
            continue;
        }
        // Only adjacent lines consumed with a successful row have a station.
        if trimmed.starts_with("6HR ") || trimmed.starts_with("WVE H/P") {
            issues.push(ProductParseIssue::new(
                "rwr_parse",
                "invalid_rwr_row",
                "No matching station row for this continuation",
                Some(trimmed.into()),
            ));
            continue;
        }
        // Match legend delimiters without suppressing stations such as KEY WEST.
        if trimmed.trim_matches(['_', '.']).trim() == "KEY" || trimmed.starts_with("SKY/WX ") {
            in_note = true;
            table = None;
            pending_name = None;
            continue;
        }
        // Legends and non-observation footers close the preceding table.
        if trimmed.starts_with(">>>") && trimmed.contains("KEY")
            || trimmed.starts_with("*****") && !trimmed.ends_with("*****")
            || trimmed.starts_with("NOTE:")
            || trimmed.len() >= 3 && trimmed.bytes().all(|c| c == b'-')
            || terminal && trimmed.trim_end_matches(char::is_control).ends_with("...")
            || trimmed.starts_with("...") && trimmed.ends_with("...")
        {
            table = None;
            pending_name = None;
        }
        if let Some(Table::City(CityLayout::Alaska)) = table {
            // Station status messages do not begin with the four-character site ID.
            if trimmed.starts_with("Station ") {
                continue;
            }
            // Alaska prints only one heading above all of its geographic groups.
            if trimmed
                .chars()
                .all(|c| c.is_ascii_uppercase() || "./- ".contains(c))
                && !trimmed.contains("  ")
                && lines
                    .clone()
                    .find(|l| !l.trim().is_empty())
                    .is_some_and(|next| next.starts_with("Station ") || next.get(4..5) == Some(" "))
            {
                bulletin.sections.push(RwrSection {
                    name: Some(trimmed.to_string()),
                    ugc_header: None,
                    ugc_codes: Vec::new(),
                    observations: Vec::new(),
                    marine_observations: Vec::new(),
                });
                continue;
            }
        }
        if is_table_header(trimmed) {
            // A layout switch alone does not end the region or its UGC list.
            let new_section = table.is_none() || pending_name.is_some();
            table = if trimmed.starts_with("STATION/POSITION") {
                // Validate the labels and units before assigning any measurement.
                let Some(layout) = lines
                    .next_if(|l| l.contains("DIR/SP/G") || l.trim() == "SEA")
                    .zip(lines.next_if(|l| l.contains("(DEG/") || l.trim() == "(F)"))
                    .and_then(|(sub, units)| {
                        MarineLayout::new(raw_line, sub, units, lines.clone())
                    })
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
                Some(Table::City(if alaska_header(trimmed) {
                    CityLayout::Alaska
                } else if raw_line.find("TMP") == Some(28) && raw_line.find("WIND") == Some(40) {
                    CityLayout::Wide
                } else {
                    CityLayout::Standard
                }))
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
                Table::City(layout) => parse_rwr_row(raw_line, *layout, terminal).map(|decoded| {
                    // Keep the decoded row available for any six-hour continuation lines.
                    let mut row = decoded.observation;
                    if decoded.truncated {
                        issues.push(ProductParseIssue::new(
                            "rwr_parse",
                            "truncated_rwr_row",
                            "Final station row is incomplete. Verify the source row.",
                            Some(trimmed.to_string()),
                        ));
                        if row.sky_weather.is_none()
                            && row.temperature_f.is_none()
                            && row.dewpoint_f.is_none()
                            && row.relative_humidity_percent.is_none()
                            && row.wind.is_none()
                            && row.pressure_inhg.is_none()
                        {
                            return;
                        }
                    }
                    while let Some(summary) = lines.next_if(|l| l.trim_start().starts_with("6HR "))
                    {
                        for part in summary.trim().split_terminator(';').map(str::trim) {
                            if row.add_six_hour_field(part).is_none() {
                                issues.push(ProductParseIssue::new(
                                    "rwr_parse",
                                    "invalid_rwr_row",
                                    "Invalid or repeated six-hour observation",
                                    Some(part.into()),
                                ));
                            }
                        }
                    }
                    section.observations.push(row);
                }),
                Table::Marine(layout) => layout.parse(raw_line).map(|mut row| {
                    if layout.uncertain_swell(raw_line) {
                        issues.push(ProductParseIssue::new(
                            "rwr_parse", "invalid_rwr_row",
                            "Cannot determine swell direction and period order; left both fields unset.",
                            Some(raw_line.trim().to_string()),
                        ));
                    }
                    if let Some(line) = lines.next_if(|l| l.trim_start().starts_with("WVE H/P"))
                        && let Err(message) = row.add_waves(line.trim())
                    {
                        issues.push(ProductParseIssue::new(
                            "rwr_parse",
                            "invalid_rwr_row",
                            message,
                            Some(line.trim().to_string()),
                        ));
                    }
                    section.marine_observations.push(row)
                }),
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
    /// Land observations with columns selected by their header.
    City(CityLayout),
    /// Buoy and coastal observations with explicit units.
    Marine(MarineLayout<'a>),
}

/// Land tables differ in padding and the availability of dewpoint and station IDs.
#[derive(Clone, Copy, PartialEq)]
enum CityLayout {
    /// Most CONUS and Hawaii tables.
    Standard,
    /// Extra padding before the Pendleton temperature column.
    Wide,
    /// ID, city, weather, temperature, humidity, wind, pressure, chill and visibility.
    Alaska,
}

/// Identify the Alaska column signature rather than treating every ID list as data.
fn alaska_header(line: &str) -> bool {
    line.split_whitespace().eq([
        "ID", "City", "Weather", "Temp", "Rh", "Wind", "Press", "Chill", "Vis",
    ])
}

/// Detects the fixed-width station table header.
fn is_table_header(line: &str) -> bool {
    (line.contains("CITY") && line.contains("SKY/WX") && line.contains("TMP"))
        || line.starts_with("STATION/POSITION")
        || alaska_header(line)
}

/// Detects region labels that precede a station table.
fn looks_like_section_label(line: &str) -> bool {
    let trimmed = line.trim().trim_matches('_').trim();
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
        && trimmed.split('-').next().is_some_and(|token| {
            token.len() >= 5
                && matches!(token.as_bytes()[2], b'C' | b'Z' | b'M' | b'F')
                && (token.as_bytes()[3].is_ascii_digit() || token.ends_with("ALL"))
        })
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
        if numbers == "ALL" {
            codes.push(format!("{state_class}ALL"));
        } else {
            expand_ugc_range(&state_class, numbers, &mut codes)?;
        }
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

/// One decoded city table row and whether its terminal columns were incomplete.
struct DecodedCityRow {
    /// Observation containing only complete or syntactically valid fields.
    observation: RwrObservation,
    /// True when the row ended before all fixed table columns were present.
    truncated: bool,
}

/// Recover complete fields from a short final city observation.
fn parse_rwr_row(line: &str, layout: CityLayout, terminal: bool) -> Result<DecodedCityRow, String> {
    // Numeric fields can start left of the centered header label.
    let [sky, temp, dew, rh, wind_start, pres, remarks_start] = match layout {
        CityLayout::Standard => [15, 24, 28, 32, 36, 46, 52],
        CityLayout::Wide => [16, 28, 32, 36, 40, 48, 55],
        CityLayout::Alaska => [22, 38, 43, 43, 47, 57, 64],
    };
    // Keep trailing padding out of parsed fields while preserving fixed column offsets.
    let trimmed_end = line.trim_end();
    // Source row preserved without trailing whitespace.
    let raw = trimmed_end.trim_start().to_string();
    // Track probable truncation of the final observation row.
    let mut truncated = false;
    // Keep the original identifier separate from the city label.
    let (station_id, start) = if layout == CityLayout::Alaska {
        // Reject short headings and honor all four ID characters.
        let id = field(trimmed_end, 0, 4)?;
        if id.len() != 4
            || !id.bytes().all(|b| b.is_ascii_alphanumeric())
            || trimmed_end.as_bytes().get(4) != Some(&b' ')
        {
            return Err("Invalid Alaska station ID".into());
        }
        (Some(id.to_string()), 5)
    } else {
        (None, 0)
    };
    if let Some(unavailable) = ["NOT AVBL", "Not Available"].into_iter().find(|suffix| {
        trimmed_end
            .to_ascii_uppercase()
            .ends_with(&suffix.to_ascii_uppercase())
    }) {
        let station = trimmed_end
            .get(start..trimmed_end.len() - unavailable.len())
            .ok_or_else(|| "RWR station column is malformed".to_string())?
            .trim()
            .to_string();
        if station.is_empty() {
            return Err("RWR row is missing a station".to_string());
        }
        return Ok(DecodedCityRow {
            observation: RwrObservation {
                station,
                station_id,
                six_hour_min_temp_f: None,
                six_hour_max_temp_f: None,
                six_hour_precipitation: None,
                sky_weather: None,
                temperature_f: None,
                dewpoint_f: None,
                relative_humidity_percent: None,
                wind: None,
                pressure_inhg: None,
                pressure_tendency: None,
                remarks: None,
                raw,
            },
            truncated: false,
        });
    }
    // Keep malformed interior rows invalid while allowing truncated final rows.
    if !terminal && trimmed_end.len() < pres {
        return Err("RWR row is shorter than the observation table columns".to_string());
    }
    if terminal && trimmed_end.len() < pres {
        truncated = true;
    }
    let station = field(trimmed_end, start, sky)?.trim().to_string();
    if station.is_empty() {
        return Err("RWR row is missing a station".to_string());
    }
    let sky_raw = field(trimmed_end, sky, temp)?.trim();
    let sky_weather = if is_missing_token(sky_raw) {
        None
    } else {
        Some(sky_raw.to_string())
    };
    // Right-aligned numbers need their final digit, not the trailing padding.
    let number = |start, end: usize| {
        if terminal && trimmed_end.len() < end.saturating_sub(1) {
            Ok("")
        } else {
            field(trimmed_end, start, end).map(str::trim)
        }
    };
    // Keep partial numeric tokens only in the source text.
    let temperature_f = parse_optional_i32(number(temp, dew)?, "temperature")?;
    // Read dew point when this layout supplies one.
    let dewpoint_f = parse_optional_i32(number(dew, rh)?, "dewpoint")?;
    // A missing humidity is distinct from zero.
    let humidity = number(rh, wind_start)?;
    // Reject malformed complete tokens.
    let relative_humidity_percent = if is_missing_token(humidity) {
        None
    } else {
        Some(
            humidity
                .parse::<u8>()
                .map_err(|_| "RWR relative humidity is invalid".to_string())?,
        )
    };
    let wind_raw = field(trimmed_end, wind_start, pres)?.trim();
    let wind = if is_missing_token(wind_raw) {
        None
    } else {
        match parse_wind(wind_raw) {
            Ok(mut wind) => {
                // Alaska winds keep the transmitted knots, with no rounding or conversion.
                if layout == CityLayout::Alaska {
                    wind.speed_kt = wind.speed_mph.take();
                    wind.gust_kt = wind.gust_mph.take();
                }
                Some(wind)
            }
            // A trailing wind token cut by truncation is missing, not malformed input.
            Err(_) if terminal && trimmed_end.len() < pres => {
                truncated = true;
                None
            }
            Err(message) => return Err(message),
        }
    };
    let pressure_raw = field(trimmed_end, pres, remarks_start)?.trim();
    let (pressure_inhg, pressure_tendency) = if terminal
        && trimmed_end.len() < remarks_start
        && !is_missing_token(pressure_raw)
        && pressure_raw.len() < 5
    {
        // A pressure token shorter than the five-character format may be truncated.
        truncated = true;
        (None, None)
    } else {
        match parse_pressure(pressure_raw) {
            Ok(values) => values,
            // A pressure token cut by truncation stays missing instead of malformed.
            Err(_) if terminal && trimmed_end.len() < remarks_start => {
                truncated = true;
                (None, None)
            }
            Err(message) => return Err(message),
        }
    };
    let remarks = trimmed_end
        .get(remarks_start..)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    Ok(DecodedCityRow {
        observation: RwrObservation {
            station,
            station_id,
            six_hour_min_temp_f: None,
            six_hour_max_temp_f: None,
            six_hour_precipitation: None,
            sky_weather,
            temperature_f,
            dewpoint_f,
            relative_humidity_percent,
            wind,
            pressure_inhg,
            pressure_tendency,
            remarks,
            raw,
        },
        truncated,
    })
}

impl RwrObservation {
    /// Retain good measurements even when an adjacent field is truncated.
    fn add_six_hour_field(&mut self, field: &str) -> Option<()> {
        // Identify fields independently because precipitation is optional.
        let (label, value) = field.split_once(':')?;
        // Empty values are not explicit missing markers.
        let value = value.trim();
        if value.is_empty() {
            return None;
        }
        match label {
            "6HR MIN TEMP" if self.six_hour_min_temp_f.is_none() => {
                self.six_hour_min_temp_f = parse_optional_i32(value, "minimum").ok()?
            }
            "6HR MAX TEMP" if self.six_hour_max_temp_f.is_none() => {
                self.six_hour_max_temp_f = parse_optional_i32(value, "maximum").ok()?
            }
            "6HR PCP" if self.six_hour_precipitation.is_none() => {
                self.six_hour_precipitation = match value {
                    "TRACE" | "T" => Some(RwrPrecipitation::Trace),
                    _ if is_missing_token(value) => None,
                    _ => {
                        // Negative and nonfinite amounts do not represent rainfall.
                        let inches = value
                            .parse::<f64>()
                            .ok()
                            .filter(|n| n.is_finite() && *n >= 0.0)?;
                        Some(RwrPrecipitation::Measured { inches })
                    }
                };
            }
            _ => return None,
        }
        Some(())
    }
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

/// Decode a calm group and optional gust in the source table's units.
fn calm_gust(value: &str) -> Result<Option<u16>, String> {
    // CALM alone has no reported gust.
    let (base, gust) = value.split_once('/').map_or((value, None), |(base, gust)| {
        (base.trim(), Some(gust.trim()))
    });
    if !base.eq_ignore_ascii_case("CALM") {
        return Err("Invalid calm wind group".into());
    }
    gust.map(str::parse)
        .transpose()
        .map_err(|_| "RWR gust is invalid".into())
}

/// Parses a wind token into compass direction, speed, and optional gust.
fn parse_wind(value: &str) -> Result<RwrWind, String> {
    if value
        .get(..4)
        .is_some_and(|s| s.eq_ignore_ascii_case("CALM"))
    {
        return Ok(RwrWind {
            raw: value.to_string(),
            speed_kt: None,
            gust_kt: None,
            direction: None,
            speed_mph: Some(0),
            gust_mph: calm_gust(value)?,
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
        speed_kt: None,
        gust_kt: None,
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
    fn table_rules_close_observations_before_unrelated_text() {
        let header = "CITY           SKY/WX    TMP DP  RH WIND       PRES   REMARKS";
        let row = "KEY WEST       CLEAR     50  34  54 NW6       30.28R";
        let (out, issues) = parse_rwr_bulletin(&format!(
            "{header}\n{row}\n-------\nRegional station notes.\n-------\n{header}\n{row}\nEND..."
        ));
        assert!(issues.is_empty(), "{issues:?}");
        assert_eq!(
            out.unwrap()
                .sections
                .iter()
                .map(|s| s.observations.len())
                .sum::<usize>(),
            2
        );
    }

    #[test]
    fn station_summaries_preserve_trace_zero_and_row_ownership() {
        let header = "CITY           SKY/WX    TMP DP  RH WIND       PRES   REMARKS";
        let row = "KEY WEST       CLEAR     50  34  54 NW6       30.28R";
        let text = format!(
            "{header}\n{row}\n6HR MIN TEMP: -2; 6HR MAX TEMP:  58; 6HR PCP: TRACE;\n{row}\n6HR PCP: 0.00;\n{row}\n6HR PCP: 0.11;\n6HR MIN T\nBROKEN\n6HR MIN TEMP: 3;\n{row}\n{header}\n6HR PCP: 1.22;\nSKY/WX REPORTED AS FAIR MEANS FEW OR NO CLOUDS BELOW\n12 THOUSAND FEET.\n$$\n_____VERMONT_____\n{header}\n{row}\n_____LAKE CHAMPLAIN_____\n{header}\n{row}\n______KEY______\nVSB  - VISIBILITY IN MILES"
        );
        let (bulletin, issues) = parse_rwr_bulletin(&text);
        assert_eq!(issues.len(), 4, "{issues:?}");
        let sections = bulletin.unwrap().sections;
        let rows = &sections[0].observations;
        assert_eq!(rows[0].raw, row);
        assert_eq!(
            (rows[0].six_hour_min_temp_f, rows[0].six_hour_max_temp_f),
            (Some(-2), Some(58))
        );
        assert_eq!(
            rows[0].six_hour_precipitation,
            Some(super::RwrPrecipitation::Trace)
        );
        assert_eq!(
            rows[1].six_hour_precipitation,
            Some(super::RwrPrecipitation::Measured { inches: 0.0 })
        );
        assert_eq!(
            rows[2].six_hour_precipitation,
            Some(super::RwrPrecipitation::Measured { inches: 0.11 })
        );
        assert_eq!(rows[2].six_hour_min_temp_f, None);
        assert!(
            serde_json::to_value(&rows[3])
                .unwrap()
                .get("six_hour_precipitation")
                .is_none()
        );
        assert_eq!(
            sections.last().unwrap().name.as_deref(),
            Some("_____LAKE CHAMPLAIN_____")
        );
    }

    #[test]
    fn partial_waves_and_adjacent_continuations_keep_station_identity() {
        let text = "STATION/POSITION TIME  TEMP    WIND        PRES    WAVE
                       AIR SEA DIR/SP/G            HT
                 (UTC) (F)     (DEG/KT/KT) (MB)    (FT)
MICHIGAN CITY    0040   41      10/ 13/ 14 1024.4R 2
STATION/POSITION TIME  TEMP    WIND        PRES    WAVE
                       AIR SEA DIR/SP/G            HT/PER
                 (UTC) (F)     (DEG/KT/KT) (MB)    (FT/S)
NANTUCKET        0150   47 47   80/  8/ 10 1025.6F 1
WVE H/P(F/S)=  5/ 8
BUOY             0150   59 59  360/ 12/ 14 1025.0R
WVE H/P(F/S)=  2/ 3
WVE H/P(F/S)=  9/ 7
NEXT             0150   59 59  360/ 12/ 14 1025.0R
WVE H/P(F/S)=  x/ 7";
        let (bulletin, issues) = parse_rwr_bulletin(text);
        assert_eq!(issues.len(), 3, "{issues:?}");
        assert!(issues.iter().all(|issue| issue.code == "invalid_rwr_row"));
        let rows = &bulletin.unwrap().sections[0].marine_observations;
        assert_eq!(
            rows.iter()
                .map(|r| (r.wave_height_ft, r.wave_period_s))
                .collect::<Vec<_>>(),
            [
                (Some(2), None),
                (Some(1), None),
                (Some(2), Some(3)),
                (None, None)
            ]
        );
    }

    #[test]
    fn time_before_sky_and_calm_gust_keep_marine_units() {
        let text = "STATION/POSITION TIME  SKY/WX   TEMP    WIND        PRES    WAVE
                                AIR SEA DIR/SP/G            HT/PER
                 (UTC)          (F)     (DEG/KT/KT) (MB)    (FT/S)
WAVELAND YACHT   2324  FAIR      54 58  350/ 11/ 13 1020.9  3/ 9
STATION/POSITION TIME  TEMP    WIND        PRES    WAVE
                       AIR SEA DIR/SP/G            HT/PER
                 (UTC) (F)     (DEG/KT/KT) (MB)    (FT/S)
KEWAUNEE LAKESH0 2324   29      CALM  /  3 1024.6
KEWAUNEE LAKESH0 2324   29      CALM  /  ? 1024.6";
        let (bulletin, issues) = parse_rwr_bulletin(text);
        assert_eq!(issues.len(), 1, "{issues:?}");
        let rows = &bulletin.unwrap().sections[0].marine_observations;
        assert_eq!(
            (
                rows[0].time_utc.as_deref(),
                rows[0].sky_weather.as_deref(),
                rows[0].wave_period_s
            ),
            (Some("2324"), Some("FAIR"), Some(9))
        );
        assert_eq!(
            (
                rows[1].speed_kt,
                rows[1].gust_kt,
                rows[1].direction_degrees,
                rows[1].pressure_mb
            ),
            (Some(0), Some(3), None, Some(1024.6))
        );
    }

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
    fn regional_layouts_retain_values_units_and_wildcards() {
        let text = "ANZALL-DEZALL-\nMDZ001-272110-\nCITY            SKY/WX      TMP DP  RH  WIND    PRES   REMARKS\n#CLE ELUM HS    N/A         33  31  92  CALM    30.18S\nSTATION/POSITION";
        let (bulletin, issues) = parse_rwr_bulletin(text);
        assert!(issues.is_empty(), "{issues:?}");
        let s = &bulletin.unwrap().sections[0];
        assert_eq!(s.ugc_codes, ["ANZALL", "DEZALL", "MDZ001"]);
        let r = &s.observations[0];
        assert_eq!(
            (
                r.temperature_f,
                r.dewpoint_f,
                r.relative_humidity_percent,
                r.pressure_inhg
            ),
            (Some(33), Some(31), Some(92), Some(30.18))
        );
        assert_eq!(r.wind.as_ref().unwrap().speed_mph, Some(0));
        let gust = super::parse_wind("CALM / 3").unwrap();
        assert_eq!((gust.speed_mph, gust.gust_mph), (Some(0), Some(3)));
        let text = "ID   City             Weather         Temp  Rh   Wind     Press  Chill  Vis\nN.SLOPE/NORTHWEST\nStation PATC not found in any database list\nPAKP Anaktuvuk        Cloudy           -14  78  NE03      29.19   -24    10\nPACD Cold Bay         Fog/Snow          29  92  SE23G31   29.14    14   3/4";
        let (bulletin, issues) = parse_rwr_bulletin(text);
        assert!(issues.is_empty(), "{issues:?}");
        let rows = &bulletin.unwrap().sections[0].observations;
        assert_eq!(rows[0].station_id.as_deref(), Some("PAKP"));
        assert_eq!(rows[0].station, "Anaktuvuk");
        assert_eq!(rows[0].temperature_f, Some(-14));
        let wind = rows[1].wind.as_ref().unwrap();
        assert_eq!(
            (wind.speed_mph, wind.speed_kt, wind.gust_kt),
            (None, Some(23), Some(31))
        );
    }

    #[test]
    fn swell_order_is_local_to_each_header() {
        let header = "STATION/POSITION TIME  TEMP    WIND        PRES    WAVE   SWELL\n                       AIR SEA DIR/SP/G            HT/PER HT/PER/DIR\n                 (UTC) (F)     (DEG/KT/KT) (MB)    (FT/S) (FT/S/D)";
        let row = "BUOY 51002       1950   76 77   70/ 23/ 29 1021.3R  11/16  ";
        let text = format!(
            "{header}\n{row}2/30/11\n{header}\n{row}2/ 30/11\n{row}2/11/ 30\n{header}\n{row}2/11/ 30"
        );
        let (bulletin, issues) = parse_rwr_bulletin(&text);
        assert_eq!(issues.len(), 3, "{issues:?}");
        let rows = &bulletin.unwrap().sections[0].marine_observations;
        for row in &rows[..3] {
            assert_eq!(
                (
                    row.swell_height_ft,
                    row.swell_period_s,
                    row.swell_direction_degrees
                ),
                (Some(2), None, None)
            );
        }
        assert_eq!(rows[3].swell_direction_degrees, Some(30));
        let (bulletin, issues) = parse_rwr_bulletin(&format!("{header}\n{row}3\n{row}3/12\n{row}"));
        let rows = &bulletin.unwrap().sections[0].marine_observations;
        assert_eq!(rows.len(), 3);
        assert_eq!(issues.len(), 2);
        for r in &rows[..2] {
            assert_eq!(
                (r.swell_height_ft, r.swell_period_s, r.pressure_mb),
                (Some(3), None, Some(1021.3))
            );
        }
    }

    #[test]
    fn directional_swell_is_not_a_period() {
        for (detail, unit, value, period, dir) in [
            ("HT/DIR", "(FT/D)", "10/340", None, Some(340)),
            ("HT/DIR", "(FT/D)", "10", None, None),
            ("HT/PER/DIR", "(FT/S/D)", "2/ 90/11", Some(11), Some(90)),
            ("HT/PER/DIR", "(FT/S/D)", "2/ 30/11", Some(11), Some(30)),
            ("HT/PER/DIR", "(FT/S/D)", "2/11/ 90", Some(11), Some(90)),
            ("HT/PER/DIR", "(FT/S/D)", "8/290/13", Some(13), Some(290)),
            ("HT/DIR/PER", "(FT/D/S)", "2/30/11", Some(11), Some(30)),
        ] {
            let text = format!(
                "KAHOOLAWE-\nSTATION/POSITION TIME  TEMP    WIND        PRES    WAVE   SWELL\n                       AIR SEA DIR/SP/G            HT/PER {detail}\n                 (UTC) (F)     (DEG/KT/KT) (MB)    (FT/S) {unit}\nBUOY 51002       1950   76 77   70/ 23/ 29 1021.3R  11/16  {value}"
            );
            let (bulletin, issues) = parse_rwr_bulletin(&text);
            assert!(issues.is_empty(), "{issues:?}");
            let row = &bulletin.unwrap().sections[0].marine_observations[0];
            assert_eq!(
                (row.swell_period_s, row.swell_direction_degrees),
                (period, dir)
            );
        }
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

    #[test]
    fn truncated_terminal_rows_keep_complete_city_fields_without_inference() {
        let header = "CITY           SKY/WX    TMP DP  RH WIND       PRES   REMARKS";
        let cases = [
            (
                "STAMFORD         N/A     33  23  68 W2",
                "STAMFORD",
                None,
                Some(33),
                Some(23),
                Some(68),
                Some(("W", 2)),
            ),
            (
                "LAREDO         CLEAR     46  26  45 E6",
                "LAREDO",
                Some("CLEAR"),
                Some(46),
                Some(26),
                Some(45),
                Some(("E", 6)),
            ),
            (
                "ALBUQUERQUE NM FAIR",
                "ALBUQUERQUE NM",
                Some("FAIR"),
                None,
                None,
                None,
                None,
            ),
        ];
        for (source, station, sky, temp, dew, rh, wind) in cases {
            let text = format!("{header}\n{source}");
            let (bulletin, issues) = parse_rwr_bulletin(&text);
            assert_eq!(issues.len(), 1, "{source}: {issues:?}");
            assert_eq!(issues[0].code, "truncated_rwr_row");
            let row = &bulletin.expect("truncated bulletin").sections[0].observations[0];
            assert_eq!(row.station, station);
            assert_eq!(row.sky_weather.as_deref(), sky);
            assert_eq!(row.temperature_f, temp);
            assert_eq!(row.dewpoint_f, dew);
            assert_eq!(row.relative_humidity_percent, rh);
            assert_eq!(
                row.wind
                    .as_ref()
                    .map(|value| (value.direction.as_deref(), value.speed_mph)),
                wind.map(|(direction, speed)| (Some(direction), Some(speed)))
            );
            assert_eq!(row.pressure_inhg, None);
            assert_eq!(row.remarks, None);
        }
        let (empty, issues) = parse_rwr_bulletin(&format!("{header}\nPORT ISA"));
        assert!(empty.is_none());
        assert_eq!(issues[0].code, "truncated_rwr_row");
        let partial_row = "STAMFORD         N/A     33  23  68 W2";
        let split_text = format!("{header}\n{}", &partial_row[..26]);
        let (bulletin, issues) = parse_rwr_bulletin(&split_text);
        assert_eq!(issues.len(), 1, "{issues:?}");
        assert_eq!(issues[0].code, "truncated_rwr_row");
        assert!(bulletin.is_none());
    }

    #[test]
    fn bare_terminal_city_heading_reports_truncated_product() {
        let text = "\
CITY           SKY/WX    TMP DP  RH WIND       PRES   REMARKS
GOOD           SUNNY     40  20  50 W10       30.10F
$$

SUPPLEMENTAL OBSERVATIONS (NWS NORMAN AREA)

CITY";
        let (bulletin, issues) = parse_rwr_bulletin(text);
        assert_eq!(issues.len(), 1, "{issues:?}");
        assert_eq!(issues[0].code, "truncated_rwr_product");
        let observations = &bulletin.expect("truncated bulletin").sections[0].observations;
        assert_eq!(observations.len(), 1);
        assert_eq!(observations[0].station, "GOOD");
    }

    #[test]
    fn marine_sparse_station_rows_and_present_fields_decode() {
        let text = "\
GMZ033-280700-
KEYS

STATION/POSITION TEMP    WIND        WAVE   SWELL
                 AIR SEA DIR/SP/G    HT/PER HT/PER
                 (F)     (DEG/KT/KT) (FT/S) (FT/S)
SAND KEY          72
65S MOBILE       NOT AVBL
GRAYS REEF
LONG KEY          69
20E CANAVERAL     65     320/ 21/ 25   5/12   3/12
$$";
        let (bulletin, issues) = parse_rwr_bulletin(text);
        assert!(issues.is_empty(), "{issues:?}");
        let rows = &bulletin.expect("RWRBOY bulletin").sections[0].marine_observations;
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[0].station, "SAND KEY");
        assert_eq!(rows[0].air_f, Some(72));
        assert_eq!(rows[1].station, "65S MOBILE");
        assert_eq!(rows[1].air_f, None);
        assert_eq!(rows[2].station, "GRAYS REEF");
        assert_eq!((rows[2].air_f, rows[2].sea_f), (None, None));
        assert_eq!(rows[2].direction_degrees, None);
        assert_eq!(rows[3].station, "LONG KEY");
        assert_eq!(rows[3].air_f, Some(69));
        assert_eq!(
            (rows[4].wave_height_ft, rows[4].wave_period_s),
            (Some(5), Some(12))
        );
        assert_eq!(
            (rows[4].swell_height_ft, rows[4].swell_period_s),
            (Some(3), Some(12))
        );
    }

    #[test]
    fn boyeka_marine_layout_decodes_wind_wave_and_swell_order() {
        let text = "\
NZUS66 KEKA 280550
BOYEKA
AREA BUOY/C-MAN ROUNDUP - 1000 PM PST SUN DEC 27 2026

OPEN PACIFIC BUOYS...

STATION/POSITION TIME  TEMP    WIND        PRES    WAVE   WND WV SWELL
                       AIR SEA DIR/SP/G            HT/PER HT/PER HT/PER/DIR
                 (UTC) (F)     (DEG/KT/KT) (MB)    (FT/S) (FT/S) (FT/S/D)
46246 OS Papa    0456      45                N/A    13/20   8/10  11/280/20
46184 N Nomad    0500   42     330/ 29/ 37  980.3   11/ 9
46246 OS Papa    0456      45                N/A    13/20   8/10  11// 20
LJPC1 La Jolla   0520          110/  3/  8   N/A     3/12          3/ 6
$$";
        let (bulletin, issues) = parse_rwr_bulletin(text);
        assert!(issues.is_empty(), "{issues:?}");
        let rows = &bulletin.expect("BOYEKA bulletin").sections[0].marine_observations;
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].station, "46246 OS Papa");
        assert_eq!(rows[0].time_utc.as_deref(), Some("0456"));
        assert_eq!((rows[0].air_f, rows[0].sea_f), (None, Some(45)));
        assert_eq!(rows[0].pressure_mb, None);
        assert_eq!(
            (rows[0].wave_height_ft, rows[0].wave_period_s),
            (Some(13), Some(20))
        );
        assert_eq!(
            (rows[0].wind_wave_height_ft, rows[0].wind_wave_period_s),
            (Some(8), Some(10))
        );
        assert_eq!(
            (
                rows[0].swell_height_ft,
                rows[0].swell_period_s,
                rows[0].swell_direction_degrees
            ),
            (Some(11), Some(20), Some(280))
        );
        assert_eq!((rows[1].air_f, rows[1].sea_f), (Some(42), None));
        assert_eq!(
            (rows[1].direction_degrees, rows[1].speed_kt, rows[1].gust_kt),
            (Some(330), Some(29), Some(37))
        );
        assert_eq!(rows[1].pressure_mb, Some(980.3));
        assert_eq!(
            (rows[1].wave_height_ft, rows[1].wave_period_s),
            (Some(11), Some(9))
        );
        assert_eq!(
            (
                rows[2].swell_height_ft,
                rows[2].swell_period_s,
                rows[2].swell_direction_degrees
            ),
            (Some(11), Some(20), None)
        );
        assert_eq!(
            (rows[3].direction_degrees, rows[3].speed_kt, rows[3].gust_kt),
            (Some(110), Some(3), Some(8))
        );
        assert_eq!(
            (rows[3].wave_height_ft, rows[3].wave_period_s),
            (Some(3), Some(12))
        );
        assert_eq!(rows[3].swell_height_ft, Some(3));
        assert_eq!(rows[3].swell_direction_degrees, None);
        assert_eq!(rows[3].swell_period_s, Some(6));
    }
}
