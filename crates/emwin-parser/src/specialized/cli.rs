//! Parsing for daily climate report (CLI) products.

use chrono::NaiveDate;
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CliBulletin {
    pub reports: Vec<CliReport>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CliReport {
    pub station: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub valid_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature_maximum: Option<i16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature_minimum: Option<i16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature_maximum_time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature_minimum_time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub precip_today_inches: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub precip_month_inches: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub precip_year_inches: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snow_today_inches: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snow_month_inches: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snow_season_inches: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snow_depth_inches: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub average_sky_cover: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub average_wind_speed_mph: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resultant_wind_speed_mph: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resultant_wind_direction_degrees: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub highest_wind_speed_mph: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub highest_wind_direction_degrees: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub highest_gust_speed_mph: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub highest_gust_direction_degrees: Option<u16>,
    pub raw: String,
}

/// Split at the start of each climate headline and the explicit report terminator.
pub(crate) fn parse_cli_bulletin(text: &str) -> Option<CliBulletin> {
    // Keep the original lines for the report alongside the extracted observations.
    let normalized = text.replace('\r', "");
    // Each headline can span multiple lines.
    let mut reports = Vec::new();
    // Identify complete sections without discarding wrapped headline lines.
    let mut section = String::new();
    for line in normalized.lines().chain(["&&"]) {
        if line.trim() == "&&" || line.trim_start().starts_with("...THE ") {
            if let Some(report) = parse_cli_section(&section) {
                reports.push(report);
            }
            section.clear();
        }
        if line.trim() != "&&" {
            section.push_str(line.trim_end());
            section.push('\n');
        }
    }
    (!reports.is_empty()).then_some(CliBulletin { reports })
}

/// Read a nested or flat CLI report, keeping observations separate from climate normals.
fn parse_cli_section(section: &str) -> Option<CliReport> {
    // Recognize the bulletin heading before considering any measurements.
    let headline = section
        .trim()
        .strip_prefix("...THE ")?
        .split_once("...")?
        .0
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    // Both FOR and FROM occur before the observation date.
    let (station, tail) = headline.split_once(" CLIMATE SUMMARY ")?;
    // Ignore trailing corrections and time qualifiers after the calendar date.
    let mut words = tail.split_whitespace();
    if station.is_empty() || !matches!(words.next()?, "FOR" | "FROM") {
        return None;
    }
    // Drop punctuation between day and year.
    let date = words.take(3).collect::<Vec<_>>().join(" ").replace(',', "");
    // Accept full month names and abbreviations.
    let valid_date = NaiveDate::parse_from_str(&date, "%B %d %Y")
        .or_else(|_| NaiveDate::parse_from_str(&date, "%b %d %Y"))
        .ok()
        .map(|d| d.to_string());
    // A missing observation must not fall through to a record, normal or year column.
    let mut report = CliReport {
        station: station.to_owned(),
        valid_date,
        temperature_maximum: None,
        temperature_minimum: None,
        temperature_maximum_time: None,
        temperature_minimum_time: None,
        precip_today_inches: None,
        precip_month_inches: None,
        precip_year_inches: None,
        snow_today_inches: None,
        snow_month_inches: None,
        snow_season_inches: None,
        snow_depth_inches: None,
        average_sky_cover: None,
        average_wind_speed_mph: None,
        resultant_wind_speed_mph: None,
        resultant_wind_direction_degrees: None,
        highest_wind_speed_mph: None,
        highest_wind_direction_degrees: None,
        highest_gust_speed_mph: None,
        highest_gust_direction_degrees: None,
        raw: section.trim().to_owned(),
    };
    // The same time labels recur under precipitation, snowfall and degree days.
    let mut group = "";
    for line in section.lines() {
        // Parentheses delimit units, directions and flat period qualifiers.
        let fields = line
            .split(|c: char| c.is_ascii_whitespace() || matches!(c, '(' | ')'))
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>();
        match fields.as_slice() {
            ["THE", ..] if fields.contains(&"NORMALS") => break,
            ["TEMPERATURE", ..] => group = "TEMPERATURE",
            ["DEGREE", ..]
            | ["HEATING", ..]
            | ["COOLING", ..]
            | ["WIND", ..]
            | ["RELATIVE", ..] => group = "",
            ["MAXIMUM" | "MINIMUM", "TEMPERATURE", "F", values @ ..]
            | ["MAXIMUM" | "MINIMUM", "TEMPERATURE", values @ ..] => {
                temperature(&mut report, fields[0], values)
            }
            ["MAXIMUM" | "MINIMUM", values @ ..] if group == "TEMPERATURE" => {
                temperature(&mut report, fields[0], values)
            }
            ["SNOW", "DEPTH", "IN", value, ..] | ["SNOW", "DEPTH", value, ..] => {
                report.snow_depth_inches = amount(value)
            }
            [.., "AVERAGE", "SKY", "COVER", value] | ["AVERAGE", "SKY", "COVER", value, ..] => {
                report.average_sky_cover = amount(value)
            }
            ["AVERAGE", "WIND", "SPEED", value, ..] => {
                report.average_wind_speed_mph = amount(value)
            }
            [
                kind @ ("HIGHEST" | "RESULTANT"),
                wind @ ("WIND" | "GUST"),
                ..,
            ] => {
                // Speeds and compass bearings may share a row.
                let (speed, direction) = match (*kind, *wind) {
                    ("HIGHEST", "WIND") => (
                        &mut report.highest_wind_speed_mph,
                        &mut report.highest_wind_direction_degrees,
                    ),
                    ("HIGHEST", "GUST") => (
                        &mut report.highest_gust_speed_mph,
                        &mut report.highest_gust_direction_degrees,
                    ),
                    _ => (
                        &mut report.resultant_wind_speed_mph,
                        &mut report.resultant_wind_direction_degrees,
                    ),
                };
                if let [_, _, "SPEED", v, ..] = fields.as_slice() {
                    *speed = amount(v);
                }
                if let Some(index) = fields.iter().position(|s| *s == "DIRECTION") {
                    *direction = fields[index + 1..]
                        .iter()
                        .take(2)
                        .find_map(|v| v.parse::<u16>().ok())
                        .filter(|n| *n <= 360);
                }
            }
            _ => {
                // A flattened row repeats its group label immediately before the period.
                let row = match fields.as_slice() {
                    [label @ ("PRECIPITATION" | "SNOWFALL"), rest @ ..] => {
                        group = label;
                        rest
                    }
                    other => other,
                };
                match (group, row) {
                    ("PRECIPITATION", ["TODAY" | "YESTERDAY", v, ..]) => {
                        report.precip_today_inches = amount(v)
                    }
                    ("SNOWFALL", ["TODAY" | "YESTERDAY", v, ..]) => {
                        report.snow_today_inches = amount(v)
                    }
                    ("PRECIPITATION", ["MONTH", "TO", "DATE", v, ..]) => {
                        report.precip_month_inches = amount(v)
                    }
                    ("SNOWFALL", ["MONTH", "TO", "DATE", v, ..]) => {
                        report.snow_month_inches = amount(v)
                    }
                    (
                        "PRECIPITATION",
                        ["SINCE", "JAN" | "JANUARY", "1" | "1ST", v, ..]
                        | ["SINCE", "1", "JAN", v, ..],
                    ) => report.precip_year_inches = amount(v),
                    (
                        "SNOWFALL",
                        ["SINCE", "JUL" | "JULY", "1" | "1ST", v, ..]
                        | ["SINCE", "1", "JUL", v, ..],
                    ) => report.snow_season_inches = amount(v),
                    _ => {}
                }
            }
        }
    }
    Some(report)
}

/// Read an extreme and its adjacent observation time, never a later record year.
fn temperature(report: &mut CliReport, label: &str, values: &[&str]) {
    // The daily extreme can carry a record indicator.
    let Some(value) = values
        .first()
        .and_then(|v| v.trim_end_matches('R').parse().ok())
    else {
        return;
    };
    // A separate indicator may intervene before the clock.
    let time = match values[1..].strip_prefix(&["R"]).unwrap_or(&values[1..]) {
        [clock, half @ ("AM" | "PM"), ..] => Some(format!("{clock} {half}")),
        [clock, ..] if clock.ends_with("AM") || clock.ends_with("PM") => Some((*clock).to_owned()),
        _ => None,
    };
    if label == "MAXIMUM" {
        report.temperature_maximum = Some(value);
        report.temperature_maximum_time = time;
    } else {
        report.temperature_minimum = Some(value);
        report.temperature_minimum_time = time;
    }
}

/// A trace is not a measured zero. Keep it out of numeric amounts.
fn amount(token: &str) -> Option<f32> {
    token
        .strip_suffix('R')
        .unwrap_or(token)
        .parse::<f32>()
        .ok()
        .filter(|v| v.is_finite() && *v >= 0.)
}

#[cfg(test)]
mod tests {
    use super::parse_cli_bulletin;

    #[test]
    fn traces_and_invalid_amounts_are_not_measurements() {
        for value in ["T", "TR", "-0.5", "NaN", "inf"] {
            assert_eq!(super::amount(value), None);
        }
        assert_eq!(super::amount("0.00"), Some(0.));
        assert_eq!(super::amount("1.25R"), Some(1.25));
    }

    #[test]
    fn observes_combined_rows_and_declared_units() {
        let text = "...THE BETHEL CLIMATE SUMMARY FOR MARCH 10 2026...\n\nWEATHER ITEM   OBSERVED TIME LAST\nMAXIMUM TEMPERATURE (F) 15  135 PM\nSNOW DEPTH (IN) 3 9\nPOSSIBLE SUNSHINE MM  AVERAGE SKY COVER 0.4";
        let report = &parse_cli_bulletin(text).unwrap().reports[0];
        assert_eq!(
            (
                report.temperature_maximum,
                report.snow_depth_inches,
                report.average_sky_cover
            ),
            (Some(15), Some(3.), Some(0.4))
        );
    }

    #[test]
    fn parses_basic_cli_section() {
        let text = "\
...THE DES MOINES CLIMATE SUMMARY FOR MARCH 10 2026...

WEATHER ITEM   OBSERVED TIME   RECORD YEAR NORMAL DEPARTURE LAST
MAXIMUM TEMPERATURE         72   3:52 PM   78  1894  48       24       61
MINIMUM TEMPERATURE         41   6:05 AM   18  1948  29       12       28
PRECIPITATION (TODAY)     0.10
PRECIPITATION MONTH TO DATE 0.42
SNOWFALL (TODAY)          0.0
AVERAGE WIND SPEED        12.5
HIGHEST GUST SPEED        31";
        let bulletin = parse_cli_bulletin(text).expect("cli bulletin");
        assert_eq!(bulletin.reports.len(), 1);
        let report = &bulletin.reports[0];
        assert_eq!(report.station, "DES MOINES");
        assert_eq!(report.valid_date.as_deref(), Some("2026-03-10"));
        assert_eq!(report.temperature_maximum, Some(72));
        assert_eq!(report.temperature_minimum, Some(41));
        assert_eq!(report.precip_today_inches, Some(0.10));
        assert_eq!(report.average_wind_speed_mph, Some(12.5));
        assert_eq!(report.highest_gust_speed_mph, Some(31.0));
    }
}
