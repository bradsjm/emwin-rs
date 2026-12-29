//! Typed local observation tables for selected regional NWS products.
//!
//! Each supported layout keeps its printed sections and aligned or grouped rows.
//! Field names include units only when the source header states them.

use super::rwr::{MarineLayout, RwrMarineObservation};
use crate::ProductParseIssue;
use serde::Serialize;

/// Decoded sections from one local observation bulletin.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LocalObservations {
    /// Typed sections in source order.
    pub sections: Vec<LocalObservationSection>,
}

/// Layout-specific local observation section.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LocalObservationSection {
    /// Selected coastal observations in OSO tables or TID paragraphs.
    SelectedCoastal {
        /// Selected coastal rows in source order.
        rows: Vec<CoastalObservation>,
    },
    /// Fixed-column Coast Guard reports, including stations with no report.
    CoastGuardReports {
        /// Stations in source order.
        rows: Vec<CoastGuardReport>,
    },
    /// OSOILM county mesonet observations.
    CountyMesonet {
        /// Printed county heading without surrounding punctuation.
        county: String,
        /// County rows in source order.
        rows: Vec<MesonetObservation>,
    },
    /// OMR marine observations grouped by the printed waterway.
    MarineSites {
        /// Printed section heading.
        name: String,
        /// Observations in source order, including repeated station times.
        rows: Vec<MarineSiteObservation>,
    },
    /// One fixed-width OMR marine and buoy report table.
    BuoyReports {
        /// Stations in printed order, including repeated observations.
        rows: Vec<RwrMarineObservation>,
    },
    /// OSOILM marine observations.
    MarineObservations {
        /// Marine rows in source order.
        rows: Vec<MarineObservation>,
    },
    /// OSOILM ocean water temperatures.
    OceanWaterTemperatures {
        /// Water temperature rows in source order.
        rows: Vec<WaterTemperatureObservation>,
    },
    /// OSOILM soil temperatures at printed depths.
    SoilTemperatures {
        /// Printed soil depth columns in inches.
        depths_inches: Vec<u16>,
        /// Soil rows aligned to the printed depth columns.
        rows: Vec<SoilTemperatureObservation>,
    },
    /// OSOBOU grouped pressure readings.
    PressureReadings {
        /// Pressure station groups in source order.
        stations: Vec<PressureStation>,
    },
    /// OSOHFO Hawaii wind observations.
    HawaiiWinds {
        /// Hawaii wind rows in source order.
        rows: Vec<HawaiiWindObservation>,
    },
    /// OSOLIX lake and coastal observations.
    LakeObservations {
        /// Printed lake observation heading.
        name: String,
        /// Lake observation rows in source order.
        rows: Vec<LakeObservation>,
    },
    /// RRMEWX hourly LCRA reports.
    HourlyReports {
        /// Printed county heading without surrounding punctuation.
        county: String,
        /// County report rows in source order.
        rows: Vec<HourlyReport>,
    },
}

/// One site from a coastal observation table or paragraph.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CoastalObservation {
    /// Printed location label.
    pub location: String,
    /// Printed observation time when present.
    pub time: Option<String>,
    /// Printed wind direction.
    pub wind_direction: Option<u16>,
    /// Wind speed in miles per hour from the printed wind header.
    pub wind_speed_mph: Option<u16>,
    /// Wind gust in miles per hour from the printed wind header.
    pub wind_gust_mph: Option<u16>,
    /// Printed air temperature.
    pub air_temperature: Option<i32>,
    /// Printed water temperature.
    pub water_temperature: Option<i32>,
    /// Printed qualifier such as bay, even when the temperature is missing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub water_body: Option<String>,
}

/// One CGR row, without assigning units not stated in the table.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CoastGuardReport {
    /// Printed station name.
    pub station_name: String,
    /// Station identifier unless the source prints three slashes.
    pub station_id: Option<String>,
    /// Combined weather and visibility code.
    pub weather_visibility: Option<String>,
    /// Cardinal direction or CALM.
    pub wind_direction: Option<String>,
    /// Numeric wind speed, including zero for CALM.
    pub wind_speed: Option<u16>,
    /// Gust reported in the remarks.
    pub wind_gust: Option<u16>,
    /// Printed wave code, including leading zeroes.
    pub wave: Option<String>,
    /// Air temperature as printed.
    pub air: Option<i32>,
    /// Printed pressure code.
    pub pressure: Option<String>,
    /// Original remarks, including NO RPT.
    pub remarks: Option<String>,
}

/// One OSOILM county mesonet observation row.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MesonetObservation {
    /// Printed location label.
    pub location: String,
    /// Printed observation time when present.
    pub time: Option<String>,
    /// Printed air temperature.
    pub air_temperature: Option<i32>,
    /// Printed dew point.
    pub dew_point: Option<i32>,
    /// Printed relative humidity.
    pub relative_humidity: Option<u8>,
    /// Printed wind direction.
    pub wind_direction: Option<u16>,
    /// Wind speed in miles per hour from the printed wind header.
    pub wind_speed_mph: Option<u16>,
    /// Wind gust in miles per hour from the printed wind header.
    pub wind_gust_mph: Option<u16>,
    /// Printed station pressure.
    pub pressure: Option<f64>,
    /// Printed one-hour precipitation.
    pub one_hour_precipitation: Option<f64>,
    /// Printed daily precipitation.
    pub daily_precipitation: Option<f64>,
}

/// One site in an OMR wind, wave and water temperature table.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MarineSiteObservation {
    /// Printed station identifier.
    pub site: String,
    /// Printed DDHHMMZ observation time.
    pub time: String,
    /// True only when CALM replaces the wind direction.
    pub calm: bool,
    /// Direction in degrees, retaining 360 for north.
    pub wind_direction: Option<u16>,
    /// Sustained wind speed in knots.
    pub wind_speed_kt: Option<u16>,
    /// Gust speed in knots.
    pub wind_gust_kt: Option<u16>,
    /// Wave height in feet.
    pub wave_height_ft: Option<f64>,
    /// Water temperature in degrees Fahrenheit.
    pub water_temperature_f: Option<f64>,
    /// Station name following the measurement columns.
    pub site_name: String,
}

/// One OSOILM marine observation row.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MarineObservation {
    /// Printed station or buoy label.
    pub location: String,
    /// Printed observation time when present.
    pub time: Option<String>,
    /// Printed air temperature.
    pub air_temperature: Option<i32>,
    /// Printed dew point.
    pub dew_point: Option<i32>,
    /// Printed relative humidity.
    pub relative_humidity: Option<u8>,
    /// Printed wind direction.
    pub wind_direction: Option<u16>,
    /// Wind speed in miles per hour from the printed wind header.
    pub wind_speed_mph: Option<u16>,
    /// Wind gust in miles per hour from the printed wind header.
    pub wind_gust_mph: Option<u16>,
    /// Printed station pressure.
    pub pressure: Option<f64>,
}

/// One OSOILM ocean water temperature row.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WaterTemperatureObservation {
    /// Printed location label.
    pub location: String,
    /// Printed observation time when present.
    pub time: Option<String>,
    /// Printed water temperature.
    pub water_temperature: Option<i32>,
}

/// One OSOILM soil temperature row aligned to the printed depth columns.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SoilTemperatureObservation {
    /// Printed location label.
    pub location: String,
    /// Printed observation time when present.
    pub time: Option<String>,
    /// Printed temperatures aligned to the section depths.
    pub temperatures: Vec<Option<i32>>,
}

/// Seven pressure columns in the order printed by OSOBOU.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PressureValues {
    /// Value in inches of mercury.
    pub inches_mercury: Option<f64>,
    /// Value in millibars or hectopascals.
    pub mb_hpa: Option<f64>,
    /// Value in millimeters of mercury.
    pub millimeters_mercury: Option<f64>,
    /// Value in pounds per square inch.
    pub pounds_per_square_inch: Option<f64>,
    /// Value in atmospheres.
    pub atmospheres: Option<f64>,
    /// Value in kilograms per square centimeter.
    pub kilograms_per_square_centimeter: Option<f64>,
    /// Value in inches of water.
    pub inches_water: Option<f64>,
}

/// One OSOBOU location with its grouped pressure rows.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PressureStation {
    /// Printed station name.
    pub name: String,
    /// Printed elevation in meters.
    pub elevation_m: Option<f64>,
    /// Printed elevation in feet.
    pub elevation_ft: Option<i32>,
    /// First row values for station pressure.
    pub station_pressure: Option<PressureValues>,
    /// Second row values for altimeter setting.
    pub altimeter_setting: Option<PressureValues>,
    /// Third row values for mean sea-level pressure when printed.
    pub sea_level_pressure: Option<PressureValues>,
}

/// One OSOHFO Hawaii wind observation row.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HawaiiWindObservation {
    /// Printed station identifier.
    pub station_id: String,
    /// Printed location name.
    pub location: String,
    /// Printed island label from the location column.
    pub island: String,
    /// Printed observation date when present.
    pub date: Option<String>,
    /// Printed observation time when present.
    pub time: Option<String>,
    /// Printed wind direction.
    pub direction: Option<u16>,
    /// Wind speed in knots from the printed units header.
    pub speed_kt: Option<u16>,
    /// Wind gust in knots from the printed units header.
    pub gust_kt: Option<u16>,
}

/// One OSOLIX lake and coastal observation row.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LakeObservation {
    /// Printed station label.
    pub station: String,
    /// Printed wind direction.
    pub wind_direction: Option<u16>,
    /// Wind speed in miles per hour from the printed units note.
    pub wind_speed_mph: Option<u16>,
    /// Peak wind in miles per hour from the printed units note.
    pub wind_peak_mph: Option<u16>,
    /// Printed air temperature.
    pub air_temperature: Option<i32>,
    /// Printed dew point.
    pub dew_point: Option<i32>,
    /// Printed water temperature.
    pub water_temperature: Option<i32>,
    /// Printed water level.
    pub water_level: Option<f64>,
    /// Printed station pressure.
    pub pressure: Option<f64>,
    /// Printed one-hour precipitation.
    pub one_hour_precipitation: Option<f64>,
}

/// One RRMEWX hourly report row.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HourlyReport {
    /// Printed station label.
    pub station: String,
    /// Printed temperature.
    pub temperature: Option<i32>,
    /// Printed relative humidity.
    pub relative_humidity: Option<u8>,
    /// Printed wind direction.
    pub wind_direction: Option<u16>,
    /// Printed wind speed.
    pub wind_speed: Option<u16>,
    /// Printed hourly precipitation.
    pub hourly_precipitation: Option<f64>,
    /// Printed observation time when present.
    pub time: Option<String>,
}

/// Distinguish an unrelated table from a matched layout with no usable rows.
pub(crate) fn parse(
    afos: &str,
    text: &str,
    issues: &mut Vec<ProductParseIssue>,
) -> Option<Option<LocalObservations>> {
    if !matches!(afos.get(..3), Some("OSO" | "RRM" | "OMR" | "TID" | "CGR")) {
        return None;
    }
    // Share one list of header lines across layout checks.
    let lines = text.lines().collect::<Vec<_>>();
    // Route by the published column signatures within each product family.
    let sections = if afos.starts_with("OSO") {
        // A conflicting layout cannot safely establish units for the whole report.
        match (
            looks_like_ilm(&lines),
            looks_like_bou(&lines),
            looks_like_hfo(&lines),
            looks_like_lix(&lines),
        ) {
            (true, false, false, false) => parse_ilm(text, issues),
            (false, true, false, false) => parse_bou(text, issues),
            (false, false, true, false) => parse_hfo(text, issues),
            (false, false, false, true) => parse_lix(text, issues),
            _ => return None,
        }
    } else if afos.starts_with("TID") {
        parse_coastal_prose(&lines, issues)?
    } else if afos.starts_with("OMR") {
        parse_buoy_reports(&lines, issues).or_else(|| parse_omr(&lines, issues))?
    } else if afos.starts_with("CGR") {
        // A different column layout cannot use the same offsets.
        const HEADER: &str = "ID  WXVSB       /WIND /WAVE/AIR/PRESS     REMARKS  STATION NAME";
        // Leave other Coast Guard formats on their existing path.
        let start = lines.iter().position(|line| line.trim_end() == HEADER)?;
        // Blank padding before the terminator is not a station.
        let reports = lines[start + 1..]
            .iter()
            .copied()
            .take_while(|s| s.trim() != "$$")
            .filter(|s| !s.trim().is_empty());
        // Keep valid stations on either side of a damaged report.
        let rows = parse_rows(
            reports.map(|line| (line, 51)),
            issues,
            parse_coast_guard_row,
        );
        vec![LocalObservationSection::CoastGuardReports { rows }]
    } else if looks_like_rrmewx(&lines) {
        parse_rrmewx(text, issues)
    } else {
        return None;
    };
    Some(finalize(sections, issues))
}

/// Report a matched table with no observations, including an empty sibling.
fn missing_rows() -> ProductParseIssue {
    ProductParseIssue::new(
        "local_parse",
        "missing_local_observation_rows",
        "No local observation rows follow the printed headers.",
        None,
    )
}

/// Keeps only decoded sections and reports a header with no usable rows.
fn finalize(
    sections: Vec<LocalObservationSection>,
    issues: &mut Vec<ProductParseIssue>,
) -> Option<LocalObservations> {
    // Empty sections are rejected so the pipeline reports a malformed family.
    if sections.is_empty() || !sections.iter().any(section_has_rows) {
        if issues.is_empty() {
            issues.push(missing_rows());
        }
        return None;
    }
    Some(LocalObservations { sections })
}

/// Returns whether one typed section contains at least one decoded row.
fn section_has_rows(section: &LocalObservationSection) -> bool {
    match section {
        LocalObservationSection::SelectedCoastal { rows } => !rows.is_empty(),
        LocalObservationSection::CoastGuardReports { rows } => !rows.is_empty(),
        LocalObservationSection::CountyMesonet { rows, .. } => !rows.is_empty(),
        LocalObservationSection::MarineSites { rows, .. } => !rows.is_empty(),
        LocalObservationSection::BuoyReports { rows } => !rows.is_empty(),
        LocalObservationSection::MarineObservations { rows } => !rows.is_empty(),
        LocalObservationSection::OceanWaterTemperatures { rows } => !rows.is_empty(),
        LocalObservationSection::SoilTemperatures { rows, .. } => !rows.is_empty(),
        LocalObservationSection::PressureReadings { stations } => !stations.is_empty(),
        LocalObservationSection::HawaiiWinds { rows } => !rows.is_empty(),
        LocalObservationSection::LakeObservations { rows, .. } => !rows.is_empty(),
        LocalObservationSection::HourlyReports { rows, .. } => !rows.is_empty(),
    }
}

/// Compares one line to an exact sequence of whitespace-separated header tokens.
fn line_tokens(line: &str, expected: &[&str]) -> bool {
    line.split_ascii_whitespace().eq(expected.iter().copied())
}

/// Finds two adjacent lines matching the expected header token sequences.
fn adjacent_headers(lines: &[&str], first: &[&str], second: &[&str]) -> bool {
    lines
        .windows(2)
        .any(|pair| line_tokens(pair[0], first) && line_tokens(pair[1], second))
}

/// Soil columns declare one or more numeric depths after the location and time.
fn depth_header(line: &str) -> bool {
    // The following columns are in inches under the depth units line.
    let mut fields = line.split_ascii_whitespace();
    fields.next() == Some("LOCATION")
        && fields.next() == Some("TIME")
        && fields.clone().next().is_some()
        && fields.all(|field| field.parse::<u16>().is_ok_and(|d| d > 0))
}

/// Returns whether a line is one of the printed column header lines for OSOILM.
fn is_ilm_header_line(line: &str) -> bool {
    line_tokens(
        line,
        &["LOCATION", "TIME", "DIR", "SPD", "GST", "TEMP", "TEMP"],
    ) || line_tokens(
        line,
        &[
            "LOCATION", "TIME", "TEMP", "DEW", "RH", "DIR", "SPD", "GST", "PRESS", "1-HR", "DAILY",
        ],
    ) || line_tokens(line, &["LOCATION", "TIME", "WATER", "TEMP"])
        || depth_header(line)
        || line_tokens(line, &["INCHES", "DEPTH"])
        || line_tokens(line, &["OBS", "---WIND", "MPH--", "AIR", "WATER"])
        || line_tokens(line, &["OBS", "-WIND", "MPH-", "---RAIN----"])
}

/// Detects the complete OSOILM local mesonet header set.
fn looks_like_ilm(lines: &[&str]) -> bool {
    // Require all adjacent unit and column pairs, independent of the regional title.
    adjacent_headers(
        lines,
        &["OBS", "---WIND", "MPH--", "AIR", "WATER"],
        &["LOCATION", "TIME", "DIR", "SPD", "GST", "TEMP", "TEMP"],
    ) && adjacent_headers(
        lines,
        &["OBS", "-WIND", "MPH-", "---RAIN----"],
        &[
            "LOCATION", "TIME", "TEMP", "DEW", "RH", "DIR", "SPD", "GST", "PRESS", "1-HR", "DAILY",
        ],
    ) && lines
        .iter()
        .any(|line| line_tokens(line, &["LOCATION", "TIME", "WATER", "TEMP"]))
        && lines
            .windows(2)
            .any(|pair| line_tokens(pair[0], &["INCHES", "DEPTH"]) && depth_header(pair[1]))
}

/// Detects the complete OSOBOU pressure reading header set.
fn looks_like_bou(lines: &[&str]) -> bool {
    // The legend establishes the order of the three pressure rows.
    adjacent_headers(
        lines,
        &[
            "inches", "mb", "mm", "lb", "per", "atmos-", "kg", "per", "inches",
        ],
        &[
            "mercury", "hPascals", "mercury", "sq", "in", "pheres", "sq", "cm", "water",
        ],
    ) && lines.windows(3).any(|legend| {
        [
            ("1st ", "station pressure"),
            ("2nd ", "altimeter setting"),
            ("3rd ", "mean sea-level pressure"),
        ]
        .into_iter()
        .zip(legend)
        .all(|((ordinal, quantity), line)| {
            line.trim_start().starts_with(ordinal) && line.trim_end().ends_with(quantity)
        })
    }) && lines
        .iter()
        .any(|line| line.trim_start().starts_with("-----"))
}

/// Detects the complete OSOHFO Hawaii wind header set.
fn looks_like_hfo(lines: &[&str]) -> bool {
    // The underline distinguishes local time from UTC in otherwise identical wind grids.
    lines.windows(3).any(hawaii_header)
}

/// Wind labels, speed units and local time must occur together.
fn hawaii_header(rows: &[&str]) -> bool {
    line_tokens(rows[0], &["IN", "KNOTS"])
        && line_tokens(
            rows[1],
            &["ID", "Location", "Date", "Time", "DIR", "SPD", "GUST"],
        )
        && rows[2].contains("(HST)")
}

/// Detects the complete OSOLIX lake and coastal header set.
fn looks_like_lix(lines: &[&str]) -> bool {
    // Do not infer wind units from the station or issuing office.
    adjacent_headers(
        lines,
        &["WIND", "AIR", "DEW", "WTR", "WTR", "BARO", "1-HR"],
        &[
            "STATION", "DIR", "SPD", "PEAK", "TMP", "PT", "TMP", "LVL", "PRES", "PRECIP",
        ],
    ) && lines.iter().any(|line| {
        line.trim_start().starts_with("Winds ")
            && line.trim_end_matches('.').ends_with("miles per hour")
    })
}

/// Detects the complete RRMEWX hourly report header set.
fn looks_like_rrmewx(lines: &[&str]) -> bool {
    // Dotted headings delimit station groups under the adjacent hourly columns.
    lines
        .iter()
        .any(|line| line.trim().starts_with("...") && line.trim().ends_with("..."))
        && adjacent_headers(
            lines,
            &["WIND", "HRLY", "OBS"],
            &["STATION", "TEMP", "RH", "DIR", "SPD", "PCPN", "TIME"],
        )
}

/// Returns whether a token is a printed missing-value marker or blank field.
fn missing(token: &str) -> bool {
    matches!(token, "" | "M" | "MM" | "MMMM" | "MSG")
}

/// Require intact columns before interpreting slash-delimited coastal codes.
fn parse_coast_guard_row(line: &str, name_start: usize) -> Option<CoastGuardReport> {
    // Byte offsets are meaningful only on printable ASCII rows with a complete station field.
    let (codes, station_name) = line.split_at_checked(name_start)?;
    if !line.bytes().all(|b| (b' '..=b'~').contains(&b))
        || !station_name.starts_with(|c: char| c.is_ascii_alphabetic())
        || [16, 22, 27, 31]
            .iter()
            .any(|&i| codes.as_bytes()[i] != b'/')
        || [3, 41, 50].iter().any(|&i| codes.as_bytes()[i] != b' ')
    {
        return None;
    }
    // The three slashes are an absent ID, not part of the weather code.
    let id = &codes[..3];
    if id != "///"
        && !id
            .bytes()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
    {
        return None;
    }
    // Accept only the published wind groups; neither a missing wind nor N00 means CALM.
    let (wind_direction, wind_speed) = match codes[17..22].trim() {
        "" => (None, None),
        "CALM" => (Some("CALM".to_owned()), Some(0)),
        wind => {
            // Require two complete speed digits and a compass direction.
            let (direction, speed) = wind.split_at_checked(wind.len().checked_sub(2)?)?;
            if !matches!(
                direction,
                "N" | "NNE"
                    | "NE"
                    | "ENE"
                    | "E"
                    | "ESE"
                    | "SE"
                    | "SSE"
                    | "S"
                    | "SSW"
                    | "SW"
                    | "WSW"
                    | "W"
                    | "WNW"
                    | "NW"
                    | "NNW"
            ) || !speed.bytes().all(|b| b.is_ascii_digit())
            {
                return None;
            }
            (Some(direction.to_owned()), Some(speed.parse().ok()?))
        }
    };
    // Keep wave height and period together as the printed code.
    let wave = codes[23..27].trim();
    if !wave.is_empty() && (wave.len() != 4 || !wave.bytes().all(|c| c.is_ascii_digit())) {
        return None;
    }
    // Rows with no report cannot simultaneously supply measurements.
    let remarks = codes[42..51].trim();
    // Test the actual columns rather than counting nonblank separators.
    let has_data = [
        &codes[4..16],
        &codes[17..22],
        wave,
        &codes[28..31],
        &codes[32..42],
    ]
    .iter()
    .any(|s| !s.trim().is_empty());
    if has_data == (remarks == "NO RPT") {
        return None;
    }
    // Never treat an incomplete gust or an orphaned gust as a reading.
    let wind_gust = if remarks.starts_with("GUST") {
        wind_speed?;
        Some(remarks.strip_prefix("GUST ")?.parse().ok()?)
    } else {
        None
    };
    Some(CoastGuardReport {
        station_name: station_name.trim_end().to_owned(),
        station_id: (id != "///").then(|| id.to_owned()),
        weather_visibility: optional_text(codes[4..16].trim()),
        wind_direction,
        wind_speed,
        wind_gust,
        wave: optional_text(wave),
        air: optional_i32(codes[28..31].trim())?,
        pressure: optional_text(codes[32..42].trim()),
        remarks: optional_text(remarks),
    })
}

/// Match the TID observation introduction, not other tide or UGC products.
fn parse_coastal_prose(
    lines: &[&str],
    issues: &mut Vec<ProductParseIssue>,
) -> Option<Vec<LocalObservationSection>> {
    // Both signatures must precede the first observation.
    let title = lines
        .iter()
        .position(|line| line.trim() == "Coastal Observations")?;
    // The office and issue time can vary independently of the observation time.
    let after_title = &lines[title + 1..];
    // Skip the introduction and isolate adjacent sites even without a blank line.
    let intro = after_title
        .iter()
        .position(|line| line.trim() == "Here are some coastal observations.")?;
    // Read only this coastal report.
    let body = &after_title[intro + 1..];
    // Keep only the lines belonging to this report.
    let end = body
        .iter()
        .position(|line| line.trim() == "$$")
        .unwrap_or(body.len());
    // A malformed measurement invalidates only its own station paragraph.
    let mut rows = Vec::new();
    for block in body[..end].split(|line| line.trim().is_empty()) {
        for site in block.chunk_by(|_, next| !next.trim_start().starts_with("For ")) {
            // Match complete sentences without allowing a token to span a line break.
            let paragraph = site.join("\n");
            if let Some(row) = coastal_paragraph(paragraph.trim()) {
                rows.push(row);
            } else {
                push_invalid_row(issues, &paragraph);
            }
        }
    }
    Some(vec![LocalObservationSection::SelectedCoastal { rows }])
}

/// Decode the printed labels in order, without inferring temperature units or a calendar date.
fn coastal_paragraph(paragraph: &str) -> Option<CoastalObservation> {
    // All measurement lines are optional, but the station must have at least one.
    static SITE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(concat!(
            r"^For (?:the )?([A-Za-z]+(?:[ '.-][A-Za-z]+)*) at ",
            r"((?:0?[1-9]|1[0-2]) [AP]M (?:Monday|Tuesday|Wednesday|Thursday|Friday|Saturday|Sunday)):",
            r"(?:\nThe air temperature was (-?[0-9]{1,3}|missing)\.)?",
            r"(?:\nThe (?:(bay|ocean|inlet) )?water temperature was (-?[0-9]{1,3}|missing)\.)?",
            r"(?:\nThe wind speed was ([0-9]{1,3}) mph\.)?",
            r"(?:\nThe wind direction was ([0-9]{1,3}) degrees\.)?",
            r"(?:\nWinds gusted to ([0-9]{1,3}) mph\.)?$",
        )).unwrap_or_else(|_| unreachable!())
    });
    // A heading without a sentence has no embedded newline.
    if !paragraph.contains('\n') {
        return None;
    }
    // Captures are bounded to at most three decimal digits.
    let fields = SITE.captures(paragraph)?;
    // A blank or explicitly missing temperature has no numeric value.
    let token = |index| fields.get(index).map_or("", |v| v.as_str());
    // Reject invalid bearings rather than wrapping them to an apparent direction.
    let wind_direction = optional_u16(token(7))?;
    if wind_direction.is_some_and(|degrees| degrees > 360) {
        return None;
    }
    Some(CoastalObservation {
        location: fields[1].to_owned(),
        time: Some(fields[2].to_owned()),
        air_temperature: token(3).parse().ok(),
        water_body: optional_text(token(4)),
        water_temperature: token(5).parse().ok(),
        wind_speed_mph: optional_u16(token(6))?,
        wind_direction,
        wind_gust_mph: optional_u16(token(8))?,
    })
}

/// Reads one fixed-width field, clamped to the line length and trimmed.
fn field(line: &str, start: usize, end: Option<usize>) -> &str {
    // Short trailing lines leave omitted columns empty instead of failing the row.
    let Some(rest) = line.get(start..) else {
        return "";
    };
    // A missing end means the final field extends to the line end.
    let Some(end) = end else {
        return rest.trim();
    };
    // Width is measured from the requested field start.
    let width = end.saturating_sub(start).min(rest.len());
    if !rest.is_char_boundary(width) {
        return "";
    }
    rest[..width].trim()
}

/// Converts a printed token into optional text.
fn optional_text(token: &str) -> Option<String> {
    // Missing markers become absence while printed values stay verbatim.
    (!missing(token)).then(|| token.to_owned())
}

/// Parses an optional `i32`, rejecting non-numeric tokens.
fn optional_i32(token: &str) -> Option<Option<i32>> {
    // Printed missing markers become absence.
    if missing(token) {
        return Some(None);
    }
    // Present tokens must be valid signed integers.
    token.parse::<i32>().ok().map(Some)
}

/// Parses an optional `u16`, rejecting non-numeric tokens.
fn optional_u16(token: &str) -> Option<Option<u16>> {
    // Printed missing markers become absence.
    if missing(token) {
        return Some(None);
    }
    // Present tokens must be valid unsigned integers.
    token.parse::<u16>().ok().map(Some)
}

/// Parses an optional `u8`, rejecting non-numeric tokens.
fn optional_u8(token: &str) -> Option<Option<u8>> {
    // Printed missing markers become absence.
    if missing(token) {
        return Some(None);
    }
    // Present tokens must be valid unsigned integers.
    token.parse::<u8>().ok().map(Some)
}

/// Parses an optional finite `f64`, rejecting non-numeric tokens.
fn optional_f64(token: &str) -> Option<Option<f64>> {
    // Printed missing markers become absence.
    if missing(token) {
        return Some(None);
    }
    // Non-finite numbers are not observations.
    token
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())
        .map(Some)
}

/// Records one rejected local observation row without losing neighboring rows.
fn push_invalid_row(issues: &mut Vec<ProductParseIssue>, line: &str) {
    // The source line anchors the diagnostic to the rejected row.
    issues.push(ProductParseIssue::new(
        "local_parse",
        "invalid_local_observation_row",
        "Expected a complete local observation row in the printed columns.",
        Some(line.to_owned()),
    ));
}

/// Skips blank lines starting at `index`.
fn skip_blank_lines(lines: &[&str], mut index: usize) -> usize {
    // Blank separators do not carry observations.
    while index < lines.len() && lines[index].trim().is_empty() {
        index += 1;
    }
    index
}

/// Returns whether a line begins a new dotted section heading.
fn is_dotted_heading(line: &str) -> bool {
    // Section headings start and end with periods.
    let trimmed = line.trim();
    trimmed.starts_with('.') && trimmed.ends_with("...")
}

/// Strips the surrounding periods from a dotted section heading.
fn dotted_heading_name(line: &str) -> String {
    // Only outer formatting periods are removed.
    line.trim().trim_matches('.').trim().to_owned()
}

/// Separate a padded station name from the grid anchored by the first measurement label.
fn station_fields(line: &str, width: usize) -> Option<(&str, &str)> {
    // Keep spaces within the name and reject cuts through a multibyte character.
    let (label, fields) = line.split_at_checked(width)?;
    (!label.trim().is_empty()).then_some((label.trim(), fields))
}

/// Parses one OSOILM selected coastal row from its fixed columns.
fn parse_coastal_row(line: &str, width: usize) -> Option<CoastalObservation> {
    // Align the measurements with their column labels.
    let (location, line) = station_fields(line, width)?;
    Some(CoastalObservation {
        location: location.to_owned(),
        time: optional_text(field(line, 0, Some(7))),
        wind_direction: optional_u16(field(line, 7, Some(12)))?,
        wind_speed_mph: optional_u16(field(line, 12, Some(17)))?,
        wind_gust_mph: optional_u16(field(line, 17, Some(22)))?,
        air_temperature: optional_i32(field(line, 22, Some(27)))?,
        water_temperature: optional_i32(field(line, 27, Some(32)))?,
        water_body: None,
    })
}

/// Read the shared county and marine grid without splitting a measurement at a column boundary.
fn weather_fields(line: &str) -> Option<[&str; 10]> {
    // Humidity, speed and gust can each expand by one character across the table.
    let widths = [
        (4, 4),
        (5, 5),
        (5, 5),
        (5, 6),
        (6, 6),
        (5, 6),
        (5, 6),
        (8, 8),
        (7, 7),
        (7, 7),
    ];
    // Unprinted columns remain empty, including interior gaps.
    let mut cells = [""; 10];
    // Track the possible right edges until the next printed value fixes the alignment.
    let (mut left, mut right) = (0, 0);
    // Keep each token whole, including signs and decimal points.
    let mut rest = line.trim_ascii_start();
    for (cell, (minimum, maximum)) in cells.iter_mut().zip(widths) {
        if rest.is_empty() {
            break;
        }
        left += minimum;
        right += maximum;
        // Right-aligned values end at the edge of their own field.
        let token = rest.split_ascii_whitespace().next()?;
        // Compare byte offsets relative to the printed TIME column.
        let end = line.len() - rest.len() + token.len();
        if end > right {
            continue;
        }
        if end < left || token.len() > maximum {
            return None;
        }
        *cell = token;
        left = end;
        right = end;
        rest = rest[token.len()..].trim_ascii_start();
    }
    rest.is_empty().then_some(cells)
}

/// Read the county measurements, including both precipitation columns.
fn parse_meson_row(line: &str, width: usize) -> Option<MesonetObservation> {
    // The station label can contain spaces and numbers.
    let (location, line) = station_fields(line, width)?;
    // Parse each printed column once, retaining blanks.
    let [
        time,
        temp,
        dew,
        humidity,
        direction,
        speed,
        gust,
        pressure,
        hourly,
        daily,
    ] = weather_fields(line)?;
    Some(MesonetObservation {
        location: location.to_owned(),
        time: optional_text(time),
        air_temperature: optional_i32(temp)?,
        dew_point: optional_i32(dew)?,
        relative_humidity: optional_u8(humidity)?,
        wind_direction: optional_u16(direction)?,
        wind_speed_mph: optional_u16(speed)?,
        wind_gust_mph: optional_u16(gust)?,
        pressure: optional_f64(pressure)?,
        one_hour_precipitation: optional_f64(hourly)?,
        daily_precipitation: optional_f64(daily)?,
    })
}

/// Read the marine measurements through the pressure column.
fn parse_marine_row(line: &str, width: usize) -> Option<MarineObservation> {
    // Use the same column alignment as the county rows above this section.
    let row = parse_meson_row(line, width)?;
    Some(MarineObservation {
        location: row.location,
        time: row.time,
        air_temperature: row.air_temperature,
        dew_point: row.dew_point,
        relative_humidity: row.relative_humidity,
        wind_direction: row.wind_direction,
        wind_speed_mph: row.wind_speed_mph,
        wind_gust_mph: row.wind_gust_mph,
        pressure: row.pressure,
    })
}

/// Parses one OSOILM ocean water temperature row.
fn parse_water_row(line: &str, width: usize) -> Option<WaterTemperatureObservation> {
    // Align the measurements with their column labels.
    let (location, line) = station_fields(line, width)?;
    Some(WaterTemperatureObservation {
        location: location.to_owned(),
        time: optional_text(field(line, 0, Some(6))),
        water_temperature: optional_i32(field(line, 6, Some(16)))?,
    })
}

/// Parses one OSOILM soil temperature row aligned to the printed depths.
fn parse_soil_row(
    line: &str,
    width: usize,
    depth_count: usize,
) -> Option<SoilTemperatureObservation> {
    // Align the measurements with their column labels.
    let (location, line) = station_fields(line, width)?;
    // Values remain aligned to the section depth columns.
    let mut temperatures = Vec::with_capacity(depth_count);
    for index in 0..depth_count {
        // Five columns per reported depth follow the six-character time field.
        let start = 6 + index * 5;
        // Retain blank temperature cells without shifting later depths.
        let token = field(line, start, Some(start + 5));
        temperatures.push(optional_i32(token)?);
    }
    Some(SoilTemperatureObservation {
        location: location.to_owned(),
        time: optional_text(field(line, 0, Some(6))),
        temperatures,
    })
}

/// Parses one OSOILM bulletin into its typed sections.
fn parse_ilm(text: &str, issues: &mut Vec<ProductParseIssue>) -> Vec<LocalObservationSection> {
    // A dotted heading opens a section. Only a new column header changes its grid.
    let mut lines = text.lines().peekable();
    // County groups and marine rows share the most recent weather header.
    let mut columns = Vec::new();
    // Locate times from the actual header instead of assuming a station width.
    let mut width = 0;
    // Preserve the printed section order.
    let mut sections = Vec::new();
    while let Some(line) = lines.next() {
        if line.trim().starts_with("$$") {
            break;
        }
        if let Some(start) = line.find("TIME")
            && is_ilm_header_line(line)
        {
            columns = line.split_ascii_whitespace().skip(2).collect();
            width = start;
            continue;
        }
        if !is_dotted_heading(line) {
            continue;
        }
        // Headings can precede the grid or appear below a shared grid.
        let heading = dotted_heading_name(line);
        while let Some(label) = lines.next_if(|l| l.trim().is_empty() || is_ilm_header_line(l)) {
            if let Some(start) = label.find("TIME") {
                width = start;
                columns = label.split_ascii_whitespace().skip(2).collect();
            }
        }
        // A repeated column heading can change the padding without ending the station group.
        let rows = std::iter::from_fn(|| {
            loop {
                // Leave the next layout or section for the outer loop.
                let &row = lines.peek()?;
                if is_dotted_heading(row) || row.trim().starts_with("$$") {
                    return None;
                }
                if row.trim().is_empty() || is_ilm_header_line(row) {
                    if let Some(start) = row.find("TIME") {
                        if !row
                            .split_ascii_whitespace()
                            .skip(2)
                            .eq(columns.iter().copied())
                        {
                            return None;
                        }
                        width = start;
                    }
                    lines.next();
                    continue;
                }
                return lines.next().map(|line| (line, width));
            }
        });
        // The header identifies the units even when local section titles change.
        let section = match columns.as_slice() {
            ["DIR", "SPD", "GST", "TEMP", "TEMP"] => LocalObservationSection::SelectedCoastal {
                rows: parse_rows(rows, issues, parse_coastal_row),
            },
            ["WATER", "TEMP"] => LocalObservationSection::OceanWaterTemperatures {
                rows: parse_rows(rows, issues, parse_water_row),
            },
            ["TEMP", "DEW", "RH", ..]
                if heading
                    .split_ascii_whitespace()
                    .any(|word| word == "MARINE") =>
            {
                LocalObservationSection::MarineObservations {
                    rows: parse_rows(rows, issues, parse_marine_row),
                }
            }
            ["TEMP", "DEW", "RH", ..] => LocalObservationSection::CountyMesonet {
                county: heading,
                rows: parse_rows(rows, issues, parse_meson_row),
            },
            [] => continue,
            depths => {
                // Soil temperatures have a value slot for each printed depth.
                let Some(depths_inches) = depths
                    .iter()
                    .map(|d| d.parse::<u16>().ok())
                    .collect::<Option<Vec<_>>>()
                else {
                    continue;
                };
                LocalObservationSection::SoilTemperatures {
                    rows: parse_rows(rows, issues, |row, width| {
                        parse_soil_row(row, width, depths_inches.len())
                    }),
                    depths_inches,
                }
            }
        };
        sections.push(section);
    }
    sections
}

/// Keep valid neighbours and attach errors to the original row, before splitting off its label.
fn parse_rows<'a, T>(
    lines: impl Iterator<Item = (&'a str, usize)>,
    issues: &mut Vec<ProductParseIssue>,
    parse: impl Fn(&str, usize) -> Option<T>,
) -> Vec<T> {
    lines
        .filter_map(|(line, width)| {
            // An invalid measurement does not change the layout of following stations.
            let row = parse(line, width);
            if row.is_none() {
                push_invalid_row(issues, line);
            }
            row
        })
        .collect()
}

/// Parses seven printed pressure tokens into the typed column set.
fn parse_pressure_values(tokens: &[&str]) -> Option<PressureValues> {
    // Exactly seven pressure columns are printed per row.
    if tokens.len() != 7 {
        return None;
    }
    // Each slot remains optional when printed as missing.
    let mut values = [None; 7];
    for (slot, token) in values.iter_mut().zip(tokens) {
        *slot = optional_f64(token)?;
    }
    Some(PressureValues {
        inches_mercury: values[0],
        mb_hpa: values[1],
        millimeters_mercury: values[2],
        pounds_per_square_inch: values[3],
        atmospheres: values[4],
        kilograms_per_square_centimeter: values[5],
        inches_water: values[6],
    })
}

/// Parses one grouped OSOBOU pressure station block.
fn parse_pressure_block(block: &[&str]) -> Option<PressureStation> {
    // A station block has the station row, elevation row, and optional third row.
    if !(2..=3).contains(&block.len()) {
        return None;
    }
    // Station tokens split from the right so names may contain spaces.
    let tokens: Vec<&str> = block[0].split_ascii_whitespace().collect();
    // At least one name token must precede the seven pressure columns.
    let split = tokens.len().checked_sub(7)?;
    if split == 0 {
        return None;
    }
    // The printed station name keeps its words in source order.
    let name = tokens[..split].join(" ");
    // The first row is station pressure.
    let station_pressure = parse_pressure_values(&tokens[split..])?;
    // The second row begins with the printed elevation in both units.
    let (elevation, second_values) = block[1].split_once(" ft")?;
    // Meters and feet are separated by the printed unit markers.
    let (meters, feet) = elevation.split_once(" m /")?;
    // Elevation meters are a finite decimal.
    let elevation_m = meters
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())?;
    // Elevation feet are a printed integer.
    let elevation_ft = feet.trim().parse::<i32>().ok()?;
    // The second row holds the altimeter setting.
    let second_tokens: Vec<&str> = second_values.split_ascii_whitespace().collect();
    // Altimeter values must contain the same seven columns.
    let altimeter_setting = parse_pressure_values(&second_tokens)?;
    // The optional third row holds mean sea-level pressure.
    let sea_level_pressure = if block.len() == 3 {
        // Third rows carry only the seven pressure columns.
        let third_tokens: Vec<&str> = block[2].split_ascii_whitespace().collect();
        // Any third row must carry all seven columns.
        Some(parse_pressure_values(&third_tokens)?)
    } else {
        None
    };
    Some(PressureStation {
        name,
        elevation_m: Some(elevation_m),
        elevation_ft: Some(elevation_ft),
        station_pressure: Some(station_pressure),
        altimeter_setting: Some(altimeter_setting),
        sea_level_pressure,
    })
}

/// Parses one OSOBOU bulletin into one grouped pressure section.
fn parse_bou(text: &str, issues: &mut Vec<ProductParseIssue>) -> Vec<LocalObservationSection> {
    // The header separator anchors the first data row.
    let lines: Vec<&str> = text.lines().collect();
    let Some(header_end) = lines
        .iter()
        .position(|line| line.trim_start().starts_with("-----"))
    else {
        return Vec::new();
    };
    // The repeated unit header marks the end of the data region.
    let start = header_end + 1;
    let end = lines[start..]
        .iter()
        .position(|line| line.trim_start().starts_with("-----"))
        .map(|offset| start + offset)
        .unwrap_or(lines.len());
    // Stations are accumulated as blank lines close each group.
    let mut stations = Vec::new();
    let mut block: Vec<&str> = Vec::new();
    for &line in &lines[start..end] {
        // Blank lines separate station groups.
        if line.trim().is_empty() {
            if !block.is_empty() {
                match parse_pressure_block(&block) {
                    Some(station) => stations.push(station),
                    None => push_invalid_row(issues, block[0]),
                }
                block.clear();
            }
            continue;
        }
        // Non-empty lines accumulate in the current station group.
        block.push(line);
    }
    // Flush a final station group without a trailing blank line.
    if !block.is_empty() {
        match parse_pressure_block(&block) {
            Some(station) => stations.push(station),
            None => push_invalid_row(issues, block[0]),
        }
    }
    vec![LocalObservationSection::PressureReadings { stations }]
}

/// Parses one OSOHFO Hawaii wind row from its fixed columns.
fn parse_hawaii_row(line: &str, width: usize) -> Option<HawaiiWindObservation> {
    // The date follows the ten-character island column.
    let (labels, grid) = line.split_at_checked(width)?;
    // The station ID precedes the location, which can contain spaces.
    let (station, island) = labels.split_at_checked(width.checked_sub(10)?)?;
    // Split the identifier once, without depending on its printed width.
    let (station_id, location) = station.trim().split_once(char::is_whitespace)?;
    if location.trim().is_empty() || island.trim().is_empty() {
        return None;
    }
    Some(HawaiiWindObservation {
        station_id: station_id.to_owned(),
        location: location.trim().to_owned(),
        island: island.trim().to_owned(),
        date: optional_text(field(grid, 0, Some(8))),
        time: optional_text(field(grid, 8, Some(18))),
        direction: optional_u16(field(grid, 18, Some(24)))?,
        speed_kt: optional_u16(field(grid, 24, Some(32)))?,
        gust_kt: optional_u16(field(grid, 32, None))?,
    })
}

/// Decode only the wind table identified by its published speed and time units.
fn parse_hfo(text: &str, issues: &mut Vec<ProductParseIssue>) -> Vec<LocalObservationSection> {
    // Locate the date cell from the centered label on the matching heading.
    let lines = text.lines().collect::<Vec<_>>();
    // The date label starts one space into the measurement grid.
    let Some((start, width)) = lines.windows(3).enumerate().find_map(|(index, header)| {
        if !hawaii_header(header) {
            return None;
        }
        Some((index + 3, header[1].find("Date")?.checked_sub(1)?))
    }) else {
        return Vec::new();
    };
    // Blank lines separate island groups.
    let rows = lines[start..]
        .iter()
        .copied()
        .take_while(|line| !line.trim().starts_with("$$"))
        .filter(|line| !line.trim().is_empty());
    vec![LocalObservationSection::HawaiiWinds {
        rows: parse_rows(rows.map(|row| (row, width)), issues, parse_hawaii_row),
    }]
}

/// OMR can repeat the same timed buoy layout after a section delimiter.
fn parse_buoy_reports(
    lines: &[&str],
    issues: &mut Vec<ProductParseIssue>,
) -> Option<Vec<LocalObservationSection>> {
    // An unrelated layout must not claim the product, even if it contains a station heading.
    let mut sections = None;
    for block in lines.split(|line| line.trim() == "$$") {
        // Match the printed columns and units before sharing the roundup decoder.
        let Some(start) = block.windows(3).position(|h| {
            h[0].trim_end() == "STATION/POSITION TIME  TEMP    WIND        PRES    WAVE"
                && h[1].trim_end() == "                       AIR SEA DIR/SP/G            HT"
                && h[2].trim_end() == "                 (UTC) (F)     (DEG/KT/KT) (MB)    (FT)"
        }) else {
            continue;
        };
        // Discard the envelope before the first table.
        let table = &block[start..];
        // Ignore padding but preserve leading spaces and the original station label.
        let lines = table[3..]
            .iter()
            .copied()
            .filter(|line| !line.trim().is_empty());
        // A blank table still establishes the family for the missing-row diagnostic.
        let sections = sections.get_or_insert_with(Vec::new);
        if lines.clone().next().is_none() {
            issues.push(missing_rows());
            continue;
        }
        // Derive field starts and units from the same headings used for regional roundups.
        let layout = MarineLayout::new(table[0], table[1], table[2], lines.clone())?;
        // Diagnose bad stations individually, retaining the other readings.
        let mut rows = Vec::new();
        for line in lines {
            if let Some(row) = parse_buoy_row(&layout, line) {
                rows.push(row);
            } else {
                push_invalid_row(issues, line);
            }
        }
        if !rows.is_empty() {
            sections.push(LocalObservationSection::BuoyReports { rows });
        }
    }
    sections
}

/// Reject fused columns before the shared decoder trims their padding.
fn parse_buoy_row(layout: &MarineLayout<'_>, line: &str) -> Option<RwrMarineObservation> {
    if line.len() < 43
        || !line.is_ascii()
        || line.bytes().any(|b| b.is_ascii_control())
        || [16, 21, 22, 26, 29, 30, 42, 50]
            .iter()
            .any(|&i| line.as_bytes().get(i).is_some_and(|b| *b != b' '))
    {
        return None;
    }
    // Each timed observation has a four-digit clock, not an inferred issue time.
    let time = line.get(17..21)?;
    if !time.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    // The shared decoder validates CALM and its optional gust. Only numeric groups need both separators.
    let wind = line.get(31..42)?;
    if !wind.trim().is_empty()
        && !wind.trim_start().starts_with("CALM")
        && (wind.as_bytes()[3] != b'/' || wind.as_bytes()[7] != b'/')
    {
        return None;
    }
    layout.parse(line).ok()
}

/// Match the fixed column positions and units before accepting any OMR measurements.
fn parse_omr(
    lines: &[&str],
    issues: &mut Vec<ProductParseIssue>,
) -> Option<Vec<LocalObservationSection>> {
    // Only this pair establishes the field widths used below.
    let header = lines.windows(2).position(|pair| {
        pair[0].trim_end() == "                    WIND  DATA (KTS)   WAVES  WATER"
            && pair[1].trim_end()
                == "SITE   DATE/TIME   DIR   SPEED   GUST  (FT)  TEMP(F) SITE NAME"
    })?;
    // A heading applies only to the next block of rows, never across a damaged group.
    let mut sections = Vec::new();
    // The table ends at the product delimiter.
    let table = &lines[header + 2..];
    // Limit the split to rows before the first delimiter.
    let end = table
        .iter()
        .position(|line| line.trim().starts_with("$$"))
        .unwrap_or(table.len());
    // Each waterway occupies a separate paragraph above its station observations.
    let mut heading = None;
    for block in table[..end].split(|line| line.trim().is_empty()) {
        if block.is_empty() || matches!(block, [line] if line.trim().bytes().all(|b| b == b'-')) {
            continue;
        }
        if let [line] = block
            && line.starts_with(char::is_alphabetic)
            && line
                .chars()
                .all(|c| c.is_alphabetic() || matches!(c, ' ' | '/'))
        {
            if let Some(empty) = heading.replace(line.trim()) {
                push_invalid_row(issues, empty);
            }
            continue;
        }
        let Some(name) = heading.take() else {
            push_invalid_row(issues, block[0]);
            continue;
        };
        // One rejected row does not invalidate its neighbors.
        let mut rows = Vec::new();
        for line in block {
            if let Some(row) = parse_marine_site(line) {
                rows.push(row);
            } else {
                push_invalid_row(issues, line);
            }
        }
        if !rows.is_empty() {
            sections.push(LocalObservationSection::MarineSites {
                name: name.to_owned(),
                rows,
            });
        }
    }
    if let Some(empty) = heading {
        push_invalid_row(issues, empty);
    }
    Some(sections)
}

/// Reject fused columns and short rows before parsing individual readings.
fn parse_marine_site(line: &str) -> Option<MarineSiteObservation> {
    if !line.get(..53)?.is_ascii()
        || line.bytes().any(|b| b.is_ascii_control())
        || [6, 16, 23, 31, 38, 44, 52]
            .iter()
            .any(|&i| line.as_bytes()[i] != b' ')
    {
        return None;
    }
    // Identifiers and printed UTC tokens are mandatory even on sparse rows.
    let site = field(line, 0, Some(6));
    if !(4..=5).contains(&site.len())
        || !site
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
    {
        return None;
    }
    // Do not infer the month or year from the bulletin issue time.
    let time = field(line, 7, Some(16));
    super::parse_day_hour_minute(time.strip_suffix('Z')?, false)?;
    // CALM is a reported state, not a numeric direction or a missing reading.
    let direction = field(line, 17, Some(23));
    // Keep the numeric direction separate from the printed calm marker.
    let wind_direction = if direction == "CALM" {
        None
    } else {
        optional_u16(direction)?
    };
    if wind_direction.is_some_and(|d| d > 360) {
        return None;
    }
    Some(MarineSiteObservation {
        site: site.to_owned(),
        time: time.to_owned(),
        calm: direction == "CALM",
        wind_direction,
        wind_speed_kt: optional_u16(field(line, 24, Some(31)))?,
        wind_gust_kt: optional_u16(field(line, 32, Some(38)))?,
        wave_height_ft: optional_f64(field(line, 39, Some(44)))?,
        water_temperature_f: optional_f64(field(line, 45, Some(52)))?,
        site_name: optional_text(field(line, 53, None))?,
    })
}

/// Parses one OSOLIX lake row from its fixed columns.
fn parse_lake_row(line: &str, width: usize) -> Option<LakeObservation> {
    // Align the measurements with their column labels.
    let (station, line) = station_fields(line, width)?;
    Some(LakeObservation {
        station: station.to_owned(),
        wind_direction: optional_u16(field(line, 0, Some(4)))?,
        wind_speed_mph: optional_u16(field(line, 4, Some(8)))?,
        wind_peak_mph: optional_u16(field(line, 8, Some(14)))?,
        air_temperature: optional_i32(field(line, 14, Some(19)))?,
        dew_point: optional_i32(field(line, 19, Some(24)))?,
        water_temperature: optional_i32(field(line, 24, Some(28)))?,
        water_level: optional_f64(field(line, 28, Some(37)))?,
        pressure: optional_f64(field(line, 37, Some(44)))?,
        one_hour_precipitation: optional_f64(field(line, 44, None))?,
    })
}

/// Parses one OSOLIX bulletin into its named lake sections.
fn parse_lix(text: &str, issues: &mut Vec<ProductParseIssue>) -> Vec<LocalObservationSection> {
    // Each lake section repeats the same two printed header lines.
    let lines: Vec<&str> = text.lines().collect();
    let mut sections = Vec::new();
    let mut index = 0;
    while index + 1 < lines.len() {
        // A header pair begins a new lake section.
        if !line_tokens(
            lines[index],
            &["WIND", "AIR", "DEW", "WTR", "WTR", "BARO", "1-HR"],
        ) || !line_tokens(
            lines[index + 1],
            &[
                "STATION", "DIR", "SPD", "PEAK", "TMP", "PT", "TMP", "LVL", "PRES", "PRECIP",
            ],
        ) {
            index += 1;
            continue;
        }
        // The wind-direction label marks the start of the numeric grid.
        let width = lines[index + 1].find("DIR").unwrap_or_default();
        // The nearest preceding non-empty line is the lake heading.
        let mut heading_index = index;
        while heading_index > 0 {
            heading_index -= 1;
            if !lines[heading_index].trim().is_empty() {
                break;
            }
        }
        // The printed heading names this lake section.
        let name = lines
            .get(heading_index)
            .map(|line| line.trim().to_owned())
            .unwrap_or_default();
        // Rows start after the header pair and any blank separator.
        let mut cursor = skip_blank_lines(&lines, index + 2);
        let mut rows = Vec::new();
        while cursor < lines.len()
            && !lines[cursor].trim().is_empty()
            && !lines[cursor].trim().starts_with("$$")
        {
            let line = lines[cursor];
            match parse_lake_row(line, width) {
                Some(row) => rows.push(row),
                None => push_invalid_row(issues, line),
            }
            cursor += 1;
        }
        sections.push(LocalObservationSection::LakeObservations { name, rows });
        index = cursor;
    }
    sections
}

/// Parses one RRMEWX hourly row from its printed value columns.
fn parse_hourly_row(line: &str) -> Option<HourlyReport> {
    // Tokens split from the right so station names may contain spaces.
    let tokens: Vec<&str> = line.split_ascii_whitespace().collect();
    // At least one station word, five values, and one time token are required.
    if tokens.len() < 7 {
        return None;
    }
    // Anchor measurements to an explicit missing marker or a weekday and clock.
    let time_start = match tokens.as_slice() {
        [prefix @ .., weekday, hour, "AM" | "PM"]
            if prefix.len() >= 6
                && weekday.parse::<chrono::Weekday>().is_ok()
                && hour.bytes().all(|b| b.is_ascii_digit())
                && hour.len() <= 2
                && hour.parse::<u8>().is_ok_and(|n| (1..=12).contains(&n)) =>
        {
            prefix.len()
        }
        [prefix @ .., marker] if missing(marker) => prefix.len(),
        _ => return None,
    };
    // Values and station precede the printed time.
    let body = &tokens[..time_start];
    // One station token plus the five value tokens are required.
    if body.len() < 6 {
        return None;
    }
    // The trailing five body tokens are the printed measurement columns.
    let values = &body[body.len() - 5..];
    // The remaining leading tokens form the station label.
    let station = body[..body.len() - 5].join(" ");
    // The time tokens keep their printed spacing collapsed.
    let time = tokens[time_start..].join(" ");
    Some(HourlyReport {
        station,
        temperature: optional_i32(values[0])?,
        relative_humidity: optional_u8(values[1])?,
        wind_direction: optional_u16(values[2])?,
        wind_speed: optional_u16(values[3])?,
        hourly_precipitation: optional_f64(values[4])?,
        time: optional_text(&time),
    })
}

/// Parses one RRMEWX bulletin into its county sections.
fn parse_rrmewx(text: &str, issues: &mut Vec<ProductParseIssue>) -> Vec<LocalObservationSection> {
    // County headings open each group of hourly rows.
    let lines: Vec<&str> = text.lines().collect();
    let mut sections = Vec::new();
    // The active county name and its rows are emitted at the next heading.
    let mut current: Option<(String, Vec<HourlyReport>)> = None;
    for &line in &lines {
        let trimmed = line.trim();
        // Bulletin terminator ends parsing.
        if trimmed.starts_with("$$") {
            break;
        }
        // Dotted headings mark county groups.
        if trimmed.starts_with("...") && trimmed.ends_with("...") && trimmed.len() > 6 {
            if let Some((county, rows)) = current.take() {
                sections.push(LocalObservationSection::HourlyReports { county, rows });
            }
            current = Some((dotted_heading_name(line), Vec::new()));
            continue;
        }
        // Rows belong to the most recent county heading.
        if let Some((_, rows)) = current.as_mut()
            && !trimmed.is_empty()
        {
            match parse_hourly_row(line) {
                Some(row) => rows.push(row),
                None => push_invalid_row(issues, line),
            }
        }
    }
    if let Some((county, rows)) = current {
        sections.push(LocalObservationSection::HourlyReports { county, rows });
    }
    sections
}

#[cfg(test)]
mod tests {
    // Contract: the public pipeline preserves typed local sections, rejects partial headers, and keeps valid rows beside diagnostics.
    use super::{
        HawaiiWindObservation, LakeObservation, LocalObservationSection, LocalObservations,
        PressureValues, parse,
    };
    use crate::{ProductArtifact, ProductEnrichment, enrich_product};

    const OSOILM: &str = "\
SXUS52 KILM 281231
OSOILM
LOCAL MESONET OBSERVATIONS
.SELECTED COASTAL OBSERVATIONS...
                                  OBS    ---WIND MPH--  AIR  WATER
LOCATION                          TIME   DIR  SPD  GST  TEMP TEMP
WRIGHTSVILLE BCH-MERCER PIER      0718   280   18   30   44   56
MASONBORO ISLAND-SOUTH END        0700   290   16   25   MM

                                  OBS                    -WIND  MPH-             ---RAIN----
LOCATION                          TIME TEMP  DEW   RH    DIR SPD  GST    PRESS   1-HR  DAILY
.PENDER COUNTY NC...
WATHA-HORSE BRANCH RD.            0715   43   38   84   270   11   16   29.73   0.00   0.00
ATKINSON-5 MILES NE               MMMM   MM   MM   MM    MM   MM   MM      MM     MM     MM

.MARINE OBSERVATIONS...
BUOY 41024-2 MI S SUNSET BCH      0608   44   40   MM   250   29   36   29.80

.OCEAN WATER TEMPERATURES...
LOCATION                          TIME  WATER TEMP
WRIGHTSVILLE BCH-MERCER PIER      0718   56
BUOY 41037-29 MI SE WRTSVL B      MMMM   MM

.SOIL TEMPERATURES...
                                         INCHES DEPTH
LOCATION                          TIME    4   12   36
CASTLE HAYNE NCSU-ECONET          0644   50
WILMINGTON-KINGS GRANT            0700   52   57   61
$$

";

    const OSOBOU: &str = "\
NZUS99 KBOU 281240
OSOBOU
Pressure Readings around the Region
For each location:
1st row of numbers is station pressure
2nd row of numbers is altimeter setting
3rd row of numbers is mean sea-level pressure

                       inches     mb        mm    lb per atmos- kg per   inches
                      mercury  hPascals  mercury   sq in pheres  sq cm    water
-------------------------------------------------------------------------------
Denver Int'l Airport   24.777   839.034  629.327  12.169  0.828  0.856  336.826
1655.37 m /  5431 ft   30.250  1024.383  768.350  14.857  1.011  1.045  411.234
                       30.307  1026.300  769.788  14.885  1.013  1.047  412.003

Front Range Airport      M         M        M       M      M      M        M
1680.06 m /  5512 ft     M         M        M       M      M      M        M
-------------------------------------------------------------------------------
";

    const OSOHFO: &str = "\
SXHW50 PHFO 281425
OSOHFO
Hawaii Wind Data
                                                                   IN KNOTS
 ID                Location              Date     Time     DIR    SPD   GUST
--------   -------------------------    -------  -(HST)-  ----   ----   ----
0000LLMH1  Lower Limahuli     Kauai     28Dec26   04:00    320      1      7
0000POIH1  Poipu              Kauai                MSG    MSG    MSG    MSG
0000MKPH1  Makapulapai        Molokai   28Dec26   04:15     90     18     27
$$

";

    const OSOLIX: &str = "\
SXUS54 KLIX 281406
OSOLIX
Lake and Coastal Observations
Lake Pontchartrain and Lake Maurepas Observations

                     WIND      AIR DEW   WTR   WTR    BARO    1-HR
STATION          DIR SPD PEAK  TMP  PT   TMP   LVL    PRES   PRECIP

West End                                      0.10
New Canal         36  16  19    46        54  0.18
Bayou Gauche                    45        53

Lake Borgne Observations

                     WIND      AIR DEW   WTR   WTR    BARO    1-HR
STATION          DIR SPD PEAK  TMP  PT   TMP   LVL    PRES   PRECIP

Chef Pass                                     0.20
Shell Beach       27  14  16    46            1.13

Winds are reported in miles per hour.
$$

";

    const RRMEWX: &str = "\
SRUS44 KEWX 281425
RRMEWX
LCRA Reports
LCRA HOURLY REPORTS
                                    WIND     HRLY  OBS
  STATION               TEMP  RH  DIR  SPD   PCPN  TIME

...MILLS COUNTY...
MILLS 6W                 22    M     M   M   0.00    Mon 08 AM

...COLORADO COUNTY...
EAGLE LAKE                M    M     M   M    M      MM
WEIMAR                   39    M     M   M   0.00    Mon 08 AM
$$

";

    fn parse_body(afos: &str, body: &str) -> LocalObservations {
        let mut issues = Vec::new();
        let parsed = parse(afos, body, &mut issues)
            .flatten()
            .expect("local observations");
        assert!(issues.is_empty(), "{issues:?}");
        parsed
    }

    fn enrich(afos: &str, body: &str) -> ProductEnrichment {
        // Public pipeline test input uses the normal AFOS envelope.
        let source = format!("{body}\n");
        enrich_product(&format!("{afos}.TXT"), source.as_bytes())
    }

    #[test]
    fn coast_guard_rows_require_complete_columns_and_wind_groups() {
        let head = "SXUS40 KXYZ 292252\nCGRXYZ\nID  WXVSB       /WIND /WAVE/AIR/PRESS     REMARKS  STATION NAME\n";
        let good = "NOW             /CALM /    /   /                   PORT ANGELES";
        let zero = good.replace("CALM ", "N00  ");
        let result = parse_body("CGRXYZ", &format!("{head}{good}\n{zero}"));
        let LocalObservationSection::CoastGuardReports { rows } = &result.sections[0] else {
            panic!()
        };
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].wind_direction.as_deref(), Some("CALM"));
        assert_eq!(rows[1].wind_direction.as_deref(), Some("N"));
        assert!(rows.iter().all(|r| r.wind_speed == Some(0)));
        assert_eq!(
            enrich("CGRXYZ", &head.replace("/WAVE", "/SEA")).family,
            Some("nws_text_product")
        );
        assert_eq!(
            enrich("CGRXYZ", head).issues[0].code,
            "missing_local_observation_rows"
        );
        for broken in [
            good.replacen("  ", " ", 1),
            good.replace("CALM ", "N04 2"),
            good.replace("CALM ", "S0   "),
            good.replace("CALM ", "CALMX"),
            good.replace("CALM ", "SE\0  "),
            good.replace("    /   /", " 123/   /"),
            good.replace("         PORT", "NO RPT   PORT"),
            good[..51].to_string(),
        ] {
            let p = enrich("CGRXYZ", &format!("{head}{broken}\n{good}"));
            assert_eq!(p.issues.len(), 1, "{broken}");
            assert_eq!(p.issues[0].code, "invalid_local_observation_row");
            assert_eq!(
                p.parsed,
                Some(ProductArtifact::LocalObservations(parse_body(
                    "CGRXYZ",
                    &format!("{head}{good}")
                )))
            );
        }
    }

    #[test]
    fn tide_paragraphs_require_the_report_signature_and_complete_sentences() {
        let intro = "SOUS41 KXYZ 292245\nTIDXYZ\nCoastal Observations\nHere are some coastal observations.\n";
        let site =
            "For Inlet at 12 PM Friday:\nThe air temperature was -5.\nThe wind speed was 0 mph.";
        for header in [
            intro.replace("Coastal Observations", "Tide Predictions"),
            intro.replace("Here are", "Forecast"),
            intro.replace("TIDXYZ", "OMRXYZ"),
        ] {
            assert_eq!(
                enrich("TIDXYZ", &format!("{header}{site}")).family,
                Some("nws_text_product")
            );
        }
        for damaged in [
            site.replace("12 PM", "13 AM"),
            site.replace("mph.", "kt."),
            site.replace("0 mph.", "5mph."),
            site.replace("-5.", "1\0 2."),
            format!("{site}\nThe wind speed was 12 mph."),
            format!("{site}\nThe wind direction was 361 degrees."),
            format!("{site}\nUnknown."),
            "For Inlet at 09 AM Monday:".to_string(),
        ] {
            let p = enrich("TIDXYZ", &format!("{intro}{damaged}\n{site}"));
            assert_eq!(p.issues.len(), 1, "{damaged}");
            let LocalObservationSection::SelectedCoastal { rows } = &p
                .parsed
                .as_ref()
                .unwrap()
                .as_local_observations()
                .unwrap()
                .sections[0]
            else {
                panic!()
            };
            assert_eq!(rows.len(), 1);
            assert_eq!(
                (rows[0].wind_speed_mph, rows[0].air_temperature),
                (Some(0), Some(-5))
            );
        }
    }

    #[test]
    fn buoy_reports_require_aligned_columns_and_keep_valid_neighbors() {
        let head = "SXUS81 KXYZ 292210\nOMRXYZ\nSTATION/POSITION TIME  TEMP    WIND        PRES    WAVE\n                       AIR SEA DIR/SP/G            HT\n                 (UTC) (F)     (DEG/KT/KT) (MB)    (FT)\n";
        let row = "OCEAN CITY INLET 2130   50 50  220/  8/ 11 1009.1";
        for other in [
            head.replace("(FT)", "(M)"),
            head.replace("AIR SEA", "SEA AIR"),
            head.replace("TEMP    WIND", "TEMP   WIND"),
            head.replace("OMRXYZ", "OSOXYZ"),
        ] {
            assert_eq!(
                enrich("OMRXYZ", &format!("{other}{row}")).family,
                Some("nws_text_product")
            );
        }
        let empty = enrich("OMRXYZ", &format!("{head}$$"));
        assert_eq!(empty.family, Some("local_observations_bulletin"));
        assert_eq!(
            empty.extraction_quality().outcome,
            crate::ExtractionOutcome::Malformed
        );

        let calm = row.replace("220/  8/ 11", " CALM      ");
        let gust = row.replace("220/  8/ 11", " CALM  /  3");
        let valid = parse_body("OMRXYZ", &format!("{head}{calm}\n{gust}\n{row}"));
        let LocalObservationSection::BuoyReports { rows } = &valid.sections[0] else {
            panic!("expected buoy observations");
        };
        assert_eq!(rows.len(), 3);
        assert_eq!((rows[0].speed_kt, rows[0].gust_kt), (Some(0), None));
        assert_eq!((rows[1].speed_kt, rows[1].gust_kt), (Some(0), Some(3)));
        assert_eq!(rows[1].pressure_mb, Some(1009.1));
        let repeated = head.split_once("OMRXYZ\n").unwrap().1;
        let short = enrich(
            "OMRXYZ",
            &format!("{head}{calm}\n{gust}\n{row}\n$$\n{repeated}$$"),
        );
        assert_eq!(
            short.extraction_quality().outcome,
            crate::ExtractionOutcome::Partial
        );
        assert_eq!(short.issues.len(), 1);
        assert_eq!(short.issues[0].code, "missing_local_observation_rows");
        assert_eq!(
            short.parsed,
            Some(ProductArtifact::LocalObservations(valid))
        );

        for bad in [
            gust.replace("  3", "  ?"),
            calm.replace("CALM ", "CALMX"),
            row.replace("2130", "2460"),
            row.replace("2130", "    "),
            row.replace("50 50", "50150"),
            row.replace("220", "361"),
            row.replace(" 8/ 11", " 81111"),
            row.replace("11 1009", "1111009"),
            row.replace("1009.1", "   NaN"),
            row.replace("CITY", "C\0TY"),
            row[..41].into(),
            row[..42].into(),
        ] {
            let mixed = enrich("OMRXYZ", &format!("{head}{row}\n{bad}\n{row}\n$$\n{row}"));
            assert_eq!(
                mixed.extraction_quality().outcome,
                crate::ExtractionOutcome::Partial,
                "{bad}"
            );
            assert_eq!(mixed.issues.len(), 1, "{bad}");
            assert_eq!(mixed.issues[0].code, "invalid_local_observation_row");
            assert_eq!(
                mixed.parsed,
                Some(ProductArtifact::LocalObservations(parse_body(
                    "OMRXYZ",
                    &format!("{head}{row}\n{row}")
                )))
            );
        }
    }

    #[test]
    fn marine_site_columns_require_the_printed_units_and_keep_valid_neighbors() {
        let header = "SXUS83 KXYZ 291938\nOMRXYZ\n                    WIND  DATA (KTS)   WAVES  WATER\nSITE   DATE/TIME   DIR   SPEED   GUST  (FT)  TEMP(F) SITE NAME\n\nLake Test\n\n";
        let full = "KXYZ    291915Z    360      4      9    2.5    39.74    North Pier";
        let calm = "LDTM4   291900Z   CALM             1                 Ludington";
        let product = enrich("OMRXYZ", &format!("{header}{calm}\n{full}\n$$\n{full}"));
        assert!(product.issues.is_empty(), "{:?}", product.issues);
        let table = product.parsed.unwrap();
        let LocalObservationSection::MarineSites { rows, .. } =
            &table.as_local_observations().unwrap().sections[0]
        else {
            panic!("expected marine sites")
        };
        assert_eq!(rows.len(), 2);
        assert!(rows[0].calm);
        assert_eq!(rows[0].wind_direction, None);
        assert_eq!(rows[0].wind_speed_kt, None);
        assert_eq!(rows[0].wind_gust_kt, Some(1));
        assert_eq!(rows[1].wave_height_ft, Some(2.5));
        assert_eq!(rows[1].wind_direction, Some(360));

        for other in [
            header.replace("KTS", "MPH"),
            header.replace("TEMP(F)", "TEMP(C)"),
            header.replace("   DIR", " DIR"),
            header.replace("OMRXYZ", "OSOXYZ"),
        ] {
            assert_eq!(
                enrich("OMRXYZ", &format!("{other}{full}")).family,
                Some("nws_text_product")
            );
        }
        for bad in [
            full.replace("291915Z", "292415Z"),
            full.replace("360", "361"),
            full.replace("4      9", "40000009"),
            full.replace("39.74", "NaN  "),
            full.replace("360", "3\0O"),
            full[..28].to_owned(),
        ] {
            let mixed = enrich("OMRXYZ", &format!("{header}{full}\n{bad}\n{calm}"));
            assert_eq!(mixed.issues.len(), 1, "{bad}");
            assert_eq!(mixed.issues[0].code, "invalid_local_observation_row");
            assert_eq!(
                mixed.parsed,
                Some(ProductArtifact::LocalObservations(parse_body(
                    "OMRXYZ",
                    &format!("{header}{full}\n{calm}")
                )))
            );
        }
        // Damaged or missing group labels cannot move stations into an adjacent waterway.
        let broken = enrich(
            "OMRXYZ",
            &format!("{header}{full}\n\nLake\0Broken\n\n{calm}\n\nOther Lake\n\n{full}"),
        );
        assert_eq!(
            broken.extraction_quality().outcome,
            crate::ExtractionOutcome::Partial
        );
        let groups = broken.parsed.unwrap();
        let sections = &groups.as_local_observations().unwrap().sections;
        assert_eq!(sections.len(), 2);
        for (section, expected) in sections.iter().zip(["Lake Test", "Other Lake"]) {
            let LocalObservationSection::MarineSites { name, rows } = section else {
                panic!("expected marine sites")
            };
            assert_eq!(name, expected);
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].site, "KXYZ");
        }
        let empty = enrich("OMRXYZ", header);
        assert_eq!(empty.family, Some("local_observations_bulletin"));
        assert_eq!(
            empty.extraction_quality().outcome,
            crate::ExtractionOutcome::Malformed
        );
    }

    #[test]
    fn weather_columns_expand_with_wind_width_and_keep_blank_slots() {
        let mesonet = super::parse_meson_row(
            "SAMPLE                            0650   35   35    99   120     0     1   29.97   0.00   0.25", 34,
        ).expect("wider wind columns");
        assert_eq!(
            (
                mesonet.wind_direction,
                mesonet.wind_speed_mph,
                mesonet.wind_gust_mph
            ),
            (Some(120), Some(0), Some(1))
        );
        assert_eq!(
            (
                mesonet.pressure,
                mesonet.one_hour_precipitation,
                mesonet.daily_precipitation
            ),
            (Some(29.97), Some(0.0), Some(0.25))
        );
        let buoy = super::parse_marine_row(
            "STATION A                         0600   38   MM    95   300   113   149",
            34,
        )
        .expect("three-digit readings");
        assert_eq!(
            (buoy.wind_speed_mph, buoy.wind_gust_mph, buoy.pressure),
            (Some(113), Some(149), None)
        );
        let blank=super::parse_meson_row(
            "STATION B                         0618   32   MM   100   290           0      MM         12.00",34,
        ).expect("missing speed and hourly precipitation");
        assert_eq!(
            (
                blank.wind_speed_mph,
                blank.wind_gust_mph,
                blank.pressure,
                blank.one_hour_precipitation,
                blank.daily_precipitation
            ),
            (None, Some(0), None, None, Some(12.0))
        );
        assert!(super::parse_marine_row("ABCD   0600   38   MM    95   300   113149", 7).is_none());
    }

    #[test]
    fn wider_humidity_keeps_wind_pressure_and_rain_aligned() {
        let row = super::parse_meson_row("WATHA-HORSE BRANCH RD.            1920   49   41    72   280    5    8   29.88   0.00   0.25",34).unwrap();
        assert_eq!(
            (
                row.relative_humidity,
                row.wind_direction,
                row.wind_speed_mph,
                row.wind_gust_mph
            ),
            (Some(72), Some(280), Some(5), Some(8))
        );
        assert_eq!(
            (
                row.pressure,
                row.one_hour_precipitation,
                row.daily_precipitation
            ),
            (Some(29.88), Some(0.0), Some(0.25))
        );
        let buoy = super::parse_marine_row(
            "BUOY 41013-FRYING PAN SHOALS      1850   58   47    MM   290   22   27   29.91",
            34,
        )
        .unwrap();
        assert_eq!(
            (buoy.relative_humidity, buoy.wind_direction, buoy.pressure),
            (None, Some(290), Some(29.91))
        );
    }

    #[test]
    fn parses_archive_ilm_aligned_sections_and_missing_values() {
        let parsed = parse_body("OSOILM", OSOILM);
        assert_eq!(parsed.sections.len(), 5);
        let LocalObservationSection::SelectedCoastal { rows } = &parsed.sections[0] else {
            panic!("selected coastal section");
        };
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].location, "WRIGHTSVILLE BCH-MERCER PIER");
        assert_eq!(rows[0].time.as_deref(), Some("0718"));
        assert_eq!(rows[0].wind_direction, Some(280));
        assert_eq!(rows[0].wind_speed_mph, Some(18));
        assert_eq!(rows[0].wind_gust_mph, Some(30));
        assert_eq!(rows[0].air_temperature, Some(44));
        assert_eq!(rows[0].water_temperature, Some(56));
        assert_eq!(rows[1].air_temperature, None);
        assert_eq!(rows[1].water_temperature, None);

        let LocalObservationSection::CountyMesonet { county, rows } = &parsed.sections[1] else {
            panic!("county section");
        };
        assert_eq!(county, "PENDER COUNTY NC");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].location, "WATHA-HORSE BRANCH RD.");
        assert_eq!(rows[0].relative_humidity, Some(84));
        assert_eq!(rows[0].pressure, Some(29.73));
        assert_eq!(rows[0].daily_precipitation, Some(0.0));
        assert_eq!(rows[1].time, None);
        assert_eq!(rows[1].pressure, None);

        let LocalObservationSection::MarineObservations { rows } = &parsed.sections[2] else {
            panic!("marine section");
        };
        assert_eq!(rows[0].location, "BUOY 41024-2 MI S SUNSET BCH");
        assert_eq!(rows[0].wind_speed_mph, Some(29));
        assert_eq!(rows[0].pressure, Some(29.80));

        let LocalObservationSection::OceanWaterTemperatures { rows } = &parsed.sections[3] else {
            panic!("water section");
        };
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].water_temperature, Some(56));
        assert_eq!(rows[1].water_temperature, None);
        assert_eq!(rows[1].time, None);

        let LocalObservationSection::SoilTemperatures {
            depths_inches,
            rows,
        } = &parsed.sections[4]
        else {
            panic!("soil section");
        };
        assert_eq!(depths_inches, &[4, 12, 36]);
        assert_eq!(rows[0].temperatures, vec![Some(50), None, None]);
        assert_eq!(rows[1].temperatures, vec![Some(52), Some(57), Some(61)]);
    }

    #[test]
    fn parses_archive_bou_grouped_pressure_rows() {
        let parsed = parse_body("OSOBOU", OSOBOU);
        let LocalObservationSection::PressureReadings { stations } = &parsed.sections[0] else {
            panic!("pressure section");
        };
        assert_eq!(stations.len(), 2);
        let denver = &stations[0];
        assert_eq!(denver.name, "Denver Int'l Airport");
        assert_eq!(denver.elevation_m, Some(1655.37));
        assert_eq!(denver.elevation_ft, Some(5431));
        assert_eq!(
            denver.station_pressure,
            Some(PressureValues {
                inches_mercury: Some(24.777),
                mb_hpa: Some(839.034),
                millimeters_mercury: Some(629.327),
                pounds_per_square_inch: Some(12.169),
                atmospheres: Some(0.828),
                kilograms_per_square_centimeter: Some(0.856),
                inches_water: Some(336.826),
            })
        );
        assert_eq!(
            denver
                .altimeter_setting
                .as_ref()
                .and_then(|values| values.inches_mercury),
            Some(30.250)
        );
        assert_eq!(
            denver
                .sea_level_pressure
                .as_ref()
                .and_then(|values| values.inches_water),
            Some(412.003)
        );
        let front_range = &stations[1];
        assert_eq!(front_range.elevation_ft, Some(5512));
        assert_eq!(
            front_range
                .station_pressure
                .as_ref()
                .and_then(|values| values.inches_mercury),
            None
        );
        assert!(front_range.altimeter_setting.is_some());
        assert!(front_range.sea_level_pressure.is_none());
    }

    #[test]
    fn parses_archive_hfo_and_lix_local_rows() {
        let parsed = parse_body("OSOHFO", OSOHFO);
        let LocalObservationSection::HawaiiWinds { rows } = &parsed.sections[0] else {
            panic!("Hawaii wind section");
        };
        assert_eq!(
            rows[0],
            HawaiiWindObservation {
                station_id: "0000LLMH1".to_string(),
                location: "Lower Limahuli".to_string(),
                island: "Kauai".to_string(),
                date: Some("28Dec26".to_string()),
                time: Some("04:00".to_string()),
                direction: Some(320),
                speed_kt: Some(1),
                gust_kt: Some(7),
            }
        );
        assert_eq!(rows[1].location, "Poipu");
        assert_eq!(rows[1].date, None);
        assert_eq!(rows[1].time, None);
        assert_eq!(rows[1].direction, None);
        assert_eq!(rows[2].island, "Molokai");

        let lix = parse_body("OSOLIX", OSOLIX);
        assert_eq!(lix.sections.len(), 2);
        let LocalObservationSection::LakeObservations { name, rows } = &lix.sections[0] else {
            panic!("lake section");
        };
        assert_eq!(name, "Lake Pontchartrain and Lake Maurepas Observations");
        assert_eq!(
            rows[1],
            LakeObservation {
                station: "New Canal".to_string(),
                wind_direction: Some(36),
                wind_speed_mph: Some(16),
                wind_peak_mph: Some(19),
                air_temperature: Some(46),
                dew_point: None,
                water_temperature: Some(54),
                water_level: Some(0.18),
                pressure: None,
                one_hour_precipitation: None,
            }
        );
        assert_eq!(rows[0].water_level, Some(0.10));
        assert_eq!(rows[2].air_temperature, Some(45));
        assert_eq!(rows[2].water_temperature, Some(53));
        let LocalObservationSection::LakeObservations { name, rows } = &lix.sections[1] else {
            panic!("second lake section");
        };
        assert_eq!(name, "Lake Borgne Observations");
        assert_eq!(rows[1].wind_peak_mph, Some(16));
        assert_eq!(rows[1].water_level, Some(1.13));
    }

    #[test]
    fn parses_archive_rrmewx_hourly_counties() {
        let parsed = parse_body("RRMEWX", RRMEWX);
        assert_eq!(parsed.sections.len(), 2);
        let LocalObservationSection::HourlyReports { county, rows } = &parsed.sections[0] else {
            panic!("first county");
        };
        assert_eq!(county, "MILLS COUNTY");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].station, "MILLS 6W");
        assert_eq!(rows[0].temperature, Some(22));
        assert_eq!(rows[0].relative_humidity, None);
        assert_eq!(rows[0].wind_speed, None);
        assert_eq!(rows[0].hourly_precipitation, Some(0.0));
        assert_eq!(rows[0].time.as_deref(), Some("Mon 08 AM"));

        let LocalObservationSection::HourlyReports { county, rows } = &parsed.sections[1] else {
            panic!("second county");
        };
        assert_eq!(county, "COLORADO COUNTY");
        assert_eq!(rows[0].station, "EAGLE LAKE");
        assert_eq!(rows[0].temperature, None);
        assert_eq!(rows[0].hourly_precipitation, None);
        assert_eq!(rows[0].time, None);
        assert_eq!(rows[1].relative_humidity, None);
        assert_eq!(rows[1].temperature, Some(39));
    }

    #[test]
    fn observation_columns_follow_the_printed_depths_and_location_width() {
        let soil = OSOILM
            .replace("4   12   36", "2   10   20   40")
            .replace("0700   52   57   61", "0700   52   57   61   62");
        let parsed = parse_body("OSOABC", &soil);
        let LocalObservationSection::SoilTemperatures {
            depths_inches,
            rows,
        } = parsed.sections.last().unwrap()
        else {
            panic!("soil section")
        };
        assert_eq!(depths_inches, &[2, 10, 20, 40]);
        assert_eq!(
            rows[1].temperatures,
            [Some(52), Some(57), Some(61), Some(62)]
        );
        let widened = OSOHFO
            .lines()
            .map(|line| {
                if let Some((start, rest)) = line.split_at_checked(29) {
                    format!("{start}    {rest}")
                } else {
                    line.to_owned()
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(parse_body("OSOABC", &widened), parse_body("OSOABC", OSOHFO));
    }

    #[test]
    fn repeated_headers_keep_the_rest_of_each_station_group() {
        for pad in ["", "    "] {
            let repeated = OSOILM
                .replace("MASONBORO ISLAND-SOUTH END", &format!(
                    "                                  OBS    ---WIND MPH--  AIR  WATER\n{pad}LOCATION                          TIME   DIR  SPD  GST  TEMP TEMP\n{pad}MASONBORO ISLAND-SOUTH END"))
                .replace("ATKINSON-5 MILES NE", &format!(
                    "\n{pad}LOCATION                          TIME TEMP  DEW   RH    DIR SPD  GST    PRESS   1-HR  DAILY\n{pad}ATKINSON-5 MILES NE"))
                .replace("BUOY 41024-2 MI S SUNSET BCH", &format!("{pad}BUOY 41024-2 MI S SUNSET BCH"));
            let result = parse_body("OSOABC", &repeated);
            let LocalObservationSection::SelectedCoastal { rows } = &result.sections[0] else {
                panic!("coastal rows")
            };
            assert_eq!(rows.len(), 2);
            assert_eq!(
                (rows[1].location.as_str(), rows[1].wind_direction),
                ("MASONBORO ISLAND-SOUTH END", Some(290))
            );
            let LocalObservationSection::CountyMesonet { rows, .. } = &result.sections[1] else {
                panic!("county rows")
            };
            assert_eq!(rows.len(), 2);
            assert_eq!(rows[1].location, "ATKINSON-5 MILES NE");
            assert_eq!(result, parse_body("OSOABC", OSOILM));
        }
    }

    #[test]
    fn measurements_follow_the_printed_station_column() {
        for (id, body) in [("OSOABC", OSOILM), ("OSODEF", OSOHFO), ("OSOGHI", OSOLIX)] {
            let shifted = body
                .lines()
                .map(|line| format!("   {line}"))
                .collect::<Vec<_>>()
                .join("\n");
            assert_eq!(parse_body(id, &shifted), parse_body(id, body));
        }
        let changed = OSOILM
            .replace("SELECTED COASTAL OBSERVATIONS", "COASTAL REPORTS")
            .replace("OCEAN WATER TEMPERATURES", "WATER READINGS")
            .replace("SOIL TEMPERATURES", "SOIL READINGS");
        assert_eq!(parse_body("OSOABC", &changed), parse_body("OSOABC", OSOILM));
        let swapped=OSOBOU.replace("2nd row of numbers is altimeter setting\n3rd row of numbers is mean sea-level pressure","3rd row of numbers is mean sea-level pressure\n2nd row of numbers is altimeter setting");
        assert!(parse("OSOABC", &swapped, &mut Vec::new()).is_none());
    }

    #[test]
    fn routes_only_complete_exact_headers_through_public_pipeline() {
        // Each exact AFOS and complete header reaches the typed artifact.
        for (afos, body, sections) in [
            ("OSOILM", OSOILM, 5),
            ("OSOBOU", OSOBOU, 1),
            ("OSOHFO", OSOHFO, 1),
            ("OSOLIX", OSOLIX, 2),
            ("RRMEWX", RRMEWX, 2),
        ] {
            // Public enrichment owns family, pil, and parsed artifact assembly.
            let product = enrich(afos, body);
            assert_eq!(
                product.family,
                Some("local_observations_bulletin"),
                "{afos}"
            );
            assert!(product.issues.is_empty(), "{afos}: {:?}", product.issues);
            let artifact = product
                .parsed
                .as_ref()
                .and_then(ProductArtifact::as_local_observations)
                .expect("local observations artifact");
            assert_eq!(artifact.sections.len(), sections, "{afos}");
            assert_eq!(
                product.parsed.as_ref().map(ProductArtifact::kind),
                Some("local_observations")
            );
        }

        // A different office can publish the same layout with the same units.
        let wrong = enrich_product(
            "OSOLIX.TXT",
            b"SXUS54 KAKQ 281406\nOSOAKQ\nLake and Coastal Observations\n\n                     WIND      AIR DEW   WTR   WTR    BARO    1-HR\nSTATION          DIR SPD PEAK  TMP  PT   TMP   LVL    PRES   PRECIP\nNew Canal         36  16  19    46        54  0.18\nWinds are reported in miles per hour.\n",
        );
        assert_eq!(wrong.family, Some("local_observations_bulletin"));
        assert!(wrong.parsed.is_some());
        assert_eq!(
            enrich(
                "OSOAKQ",
                &OSOHFO
                    .replace("OSOHFO", "OSOAKQ")
                    .replace("Hawaii Wind Data", "Surface Winds")
            )
            .family,
            Some("local_observations_bulletin")
        );
        assert!(
            parse(
                "OSOAKQ",
                &OSOHFO.replace("IN KNOTS", "IN KNOTS\nBREAK"),
                &mut Vec::new()
            )
            .is_none()
        );
        assert!(parse("OSOAKQ", &format!("{OSOHFO}\n{OSOLIX}"), &mut Vec::new()).is_none());

        // Missing the printed units note prevents claiming miles-per-hour readings.
        let partial = enrich_product(
            "OSOLIX.TXT",
            b"SXUS54 KLIX 281406\nOSOLIX\nLake and Coastal Observations\n\n                     WIND      AIR DEW   WTR   WTR    BARO    1-HR\nSTATION          DIR SPD PEAK  TMP  PT   TMP   LVL    PRES   PRECIP\nNew Canal         36  16  19    46        54  0.18\n",
        );
        assert_eq!(partial.family, Some("nws_text_product"));
        assert!(partial.parsed.is_none());

        // Missing one county header line keeps RRMEWX out of the typed layout.
        let partial_rrm = enrich_product(
            "RRMEWX.TXT",
            b"SRUS44 KEWX 281425\nRRMEWX\nLCRA Reports\nLCRA HOURLY REPORTS\n  STATION               TEMP  RH  DIR  SPD   PCPN  TIME\n...MILLS COUNTY...\nMILLS 6W                 22    M     M   M   0.00    Mon 08 AM\n",
        );
        assert_eq!(partial_rrm.family, Some("nws_text_product"));
        assert!(partial_rrm.parsed.is_none());
    }

    #[test]
    fn rejected_row_keeps_valid_neighbors_and_reports_issue() {
        // One damaged selected coastal row must not erase its valid neighbor.
        let damaged = OSOILM.replace(
            "WRIGHTSVILLE BCH-MERCER PIER      0718   280   18   30   44   56",
            "WRIGHTSVILLE BCH-MERCER PIER      0718   280   18   30   44   56\nBROKEN ROW                        0718   XXX   18   30   44   56",
        );
        let product = enrich("OSOILM", &damaged);
        assert_eq!(product.family, Some("local_observations_bulletin"));
        assert_eq!(product.issues.len(), 1);
        assert_eq!(product.issues[0].code, "invalid_local_observation_row");
        let artifact = product
            .parsed
            .as_ref()
            .and_then(ProductArtifact::as_local_observations)
            .expect("local observations artifact");
        let LocalObservationSection::SelectedCoastal { rows } = &artifact.sections[0] else {
            panic!("selected coastal section");
        };
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].location, "WRIGHTSVILLE BCH-MERCER PIER");
        assert_eq!(rows[1].location, "MASONBORO ISLAND-SOUTH END");
    }

    #[test]
    fn hourly_rows_require_explicit_time_or_missing_marker() {
        assert!(super::parse_hourly_row("STATION 22 M M M 0.00 junk").is_none());
        assert!(super::parse_hourly_row("STATION 22 M M M 0.00 0800").is_none());
        assert!(super::parse_hourly_row("STATION 22 M M M 0.00 Mon 99 AM").is_none());
        let missing = super::parse_hourly_row("STATION 22 M M M 0.00 MM").expect("missing marker");
        assert_eq!(
            (missing.hourly_precipitation, missing.time),
            (Some(0.0), None)
        );
        let clock = super::parse_hourly_row("STATION 22 M M M 0.00 Mon 08 AM").expect("clock time");
        assert_eq!(clock.time.as_deref(), Some("Mon 08 AM"));
    }
}
