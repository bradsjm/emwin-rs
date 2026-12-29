//! Parsing for CF6 climate products.

use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Cf6Bulletin {
    pub station: String,
    pub month: u8,
    pub year: i32,
    pub rows: Vec<Cf6DayRow>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Cf6DayRow {
    pub day: u8,
    pub max_temp_f: Option<i16>,
    pub min_temp_f: Option<i16>,
    pub avg_temp_f: Option<i16>,
    pub departure_f: Option<i16>,
    pub heating_degree_days: Option<i16>,
    pub cooling_degree_days: Option<i16>,
    pub precip_inches: Option<Cf6Amount>,
    pub snow_inches: Option<Cf6Amount>,
    pub snow_depth_inches: Option<Cf6Amount>,
    pub avg_wind_mph: Option<f32>,
    pub max_wind_mph: Option<i16>,
    pub avg_wind_dir_degrees: Option<u16>,
    pub minutes_sunshine: Option<u16>,
    pub possible_sunshine_minutes: Option<u16>,
    pub sky_cover: Option<String>,
    pub weather_codes: Option<String>,
    pub gust_mph: Option<i16>,
    pub gust_dir_degrees: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Cf6Amount {
    Measured { inches: f32 },
    Trace,
}

pub(crate) fn parse_cf6_bulletin(text: &str) -> Option<Cf6Bulletin> {
    let normalized = text.replace('\r', "");
    let station = normalized
        .lines()
        .find(|line| line.contains("STATION:"))?
        .split(':')
        .nth(1)?
        .trim()
        .to_string();
    let month = parse_month(
        normalized
            .lines()
            .find(|line| line.trim_start().starts_with("MONTH:"))?
            .split(':')
            .nth(1)?
            .trim(),
    )?;
    let year = normalized
        .lines()
        .find(|line| line.trim_start().starts_with("YEAR:"))?
        .split(':')
        .nth(1)?
        .trim()
        .parse::<i32>()
        .ok()?;
    let mut rows = Vec::new();
    let mut in_table = false;
    for line in normalized.lines() {
        if line.trim_start().starts_with("DY MAX") {
            in_table = true;
            continue;
        }
        if !in_table {
            continue;
        }
        // A second rule closes the daily table before numerical monthly summaries.
        let trimmed = line.trim_end();
        if !rows.is_empty() && (trimmed.starts_with("===") || trimmed.starts_with("SM ")) {
            break;
        }
        // Use the two-column day and the original field positions for sparse F-6 rows.
        let mut fields = trimmed.split_whitespace().collect::<Vec<_>>();
        if trimmed.len() == 80 && trimmed.is_ascii() {
            // F-6 uses 80 columns even when a whole group of measurements is blank.
            const ENDS: [usize; 20] = [
                0, 2, 6, 10, 14, 18, 22, 26, 32, 36, 41, 46, 49, 53, 57, 62, 66, 72, 76, 80,
            ];
            fields = ENDS
                .windows(2)
                .map(|span| trimmed[span[0]..span[1]].trim())
                .collect();
        }
        if !matches!(fields.len(), 18 | 19) {
            continue;
        }
        // Invalid days cannot erase neighboring observations.
        let Ok(day) = fields[0].parse::<u8>() else {
            continue;
        };
        if chrono::NaiveDate::from_ymd_opt(year, month.into(), day.into()).is_none() {
            continue;
        }
        // A malformed field rejects its own row, never a neighboring day.
        if let Some(row) = daily_row(day, &fields) {
            rows.push(row);
        }
    }
    (!rows.is_empty()).then_some(Cf6Bulletin {
        station,
        month,
        year,
        rows,
    })
}

fn parse_month(value: &str) -> Option<u8> {
    match value.to_ascii_uppercase().as_str() {
        "JANUARY" | "JAN" => Some(1),
        "FEBRUARY" | "FEB" => Some(2),
        "MARCH" | "MAR" => Some(3),
        "APRIL" | "APR" => Some(4),
        "MAY" => Some(5),
        "JUNE" | "JUN" => Some(6),
        "JULY" | "JUL" => Some(7),
        "AUGUST" | "AUG" => Some(8),
        "SEPTEMBER" | "SEP" => Some(9),
        "OCTOBER" | "OCT" => Some(10),
        "NOVEMBER" | "NOV" => Some(11),
        "DECEMBER" | "DEC" => Some(12),
        _ => value.parse().ok().filter(|m| (1..=12).contains(m)),
    }
}

/// Decode a typed value, distinguishing printed absence from invalid syntax.
fn optional<T: std::str::FromStr>(value: &str) -> Option<Option<T>> {
    match value {
        "" | "M" => Some(None),
        _ => value.parse().ok().map(Some),
    }
}

/// Read a measured nonnegative speed or amount.
fn decimal(value: &str) -> Option<Option<f32>> {
    match optional::<f32>(value)? {
        Some(v) if !v.is_finite() || v < 0. => None,
        parsed => Some(parsed),
    }
}

/// Retain the explicit trace marker separately from measured zero.
fn inches(value: &str) -> Option<Option<Cf6Amount>> {
    if value == "T" {
        return Some(Some(Cf6Amount::Trace));
    }
    Some(decimal(value)?.map(|inches| Cf6Amount::Measured { inches }))
}

/// Read one complete fixed or compact climate row.
fn daily_row(day: u8, fields: &[&str]) -> Option<Cf6DayRow> {
    // Compact rows can omit the weather code before the final two fields.
    let gust = fields.len() - 2;
    // A bearing outside the compass cannot represent a direction.
    let direction = |token: &str| optional::<u16>(token).filter(|d| d.is_none_or(|v| v <= 360));
    // Wind speeds and degree-day totals cannot be negative.
    let count = |token: &str| optional::<i16>(token).filter(|n| n.is_none_or(|v| v >= 0));
    Some(Cf6DayRow {
        day,
        max_temp_f: optional(fields[1])?,
        min_temp_f: optional(fields[2])?,
        avg_temp_f: optional(fields[3])?,
        departure_f: optional(fields[4])?,
        heating_degree_days: count(fields[5])?,
        cooling_degree_days: count(fields[6])?,
        precip_inches: inches(fields[7])?,
        snow_inches: inches(fields[8])?,
        snow_depth_inches: inches(fields[9])?,
        avg_wind_mph: decimal(fields[10])?,
        max_wind_mph: count(fields[11])?,
        avg_wind_dir_degrees: direction(fields[12])?,
        minutes_sunshine: optional(fields[13])?,
        possible_sunshine_minutes: optional(fields[14])?,
        sky_cover: string_or_none(fields[15]),
        weather_codes: fields[16..gust].first().and_then(|s| string_or_none(s)),
        gust_mph: count(fields[gust])?,
        gust_dir_degrees: direction(fields[gust + 1])?,
    })
}

fn string_or_none(value: &str) -> Option<String> {
    (value != "M" && !value.is_empty()).then(|| value.to_string())
}

#[cfg(test)]
mod tests {
    use super::{Cf6Amount, parse_cf6_bulletin};

    #[test]
    fn parses_local_cf6_rows() {
        let text = "\
PRELIMINARY LOCAL CLIMATOLOGICAL DATA
STATION: TEST STATION
MONTH: MARCH
YEAR: 2026
DY MAX MIN AVG DEP HDD CDD PCP SNW SND AWD MWD DIR MIN PSBL SKY WX GST GDR
 1 70 50 60 0 5 0 0.10 0.0 0 8.5 20 180 600 720 CLR RA 30 190";
        let bulletin = parse_cf6_bulletin(text).expect("cf6 bulletin");
        assert_eq!(bulletin.station, "TEST STATION");
        assert_eq!(bulletin.rows.len(), 1);
        assert_eq!(
            bulletin.rows[0].precip_inches,
            Some(Cf6Amount::Measured { inches: 0.10 })
        );
    }

    #[test]
    fn preserves_trace_values_without_issue() {
        let text = "\
PRELIMINARY LOCAL CLIMATOLOGICAL DATA
STATION: TEST STATION
MONTH: MARCH
YEAR: 2026
DY MAX MIN AVG DEP HDD CDD PCP SNW SND AWD MWD DIR MIN PSBL SKY WX GST GDR
 1 70 50 60 0 5 0 T T T 8.5 20 180 600 720 CLR RA 30 190";
        let bulletin = parse_cf6_bulletin(text).expect("cf6 bulletin");
        assert_eq!(bulletin.rows[0].precip_inches, Some(Cf6Amount::Trace));
        assert_eq!(bulletin.rows[0].snow_inches, Some(Cf6Amount::Trace));
        assert_eq!(bulletin.rows[0].snow_depth_inches, Some(Cf6Amount::Trace));
    }

    #[test]
    fn rejects_malformed_values_but_keeps_layout_missing_markers() {
        let header = "PRELIMINARY LOCAL CLIMATOLOGICAL DATA\nSTATION: TEST STATION\nMONTH: MARCH\nYEAR: 2026\nDY MAX MIN AVG DEP HDD CDD PCP SNW SND AWD MWD DIR MIN PSBL SKY WX GST GDR\n";
        let row = " 1 70 50 60 0 5 0 VALUE 0.0 0 8.5 20 180 600 720 CLR RA 30 190";
        for value in ["-0.01", "NaN", "inf", "1e999", "bad"] {
            let text = format!("{header}{}", row.replace("VALUE", value));
            assert!(parse_cf6_bulletin(&text).is_none(), "{value}");
        }
        let base =
            " 1  55  43  49  -3  16   0 0.11  0.0    0 13.6 23 150   M    M   9        35 180";
        let blank = parse_cf6_bulletin(&format!("{header}{}", base.replace("0.11", "    ")))
            .expect("blank fixed amount");
        assert_eq!(blank.rows[0].max_temp_f, Some(55));
        assert_eq!(blank.rows[0].precip_inches, None);
        let negative = format!("{header}{}", base.replace("0.11", "-0.1"));
        assert!(parse_cf6_bulletin(&negative).is_none());
        let invalid = format!(
            "{header}{}",
            row.replace("VALUE", "0.1").replace(" 50 ", " XX ")
        );
        assert!(parse_cf6_bulletin(&invalid).is_none());
        let compact = parse_cf6_bulletin(&format!(
            "{header}{}",
            row.replace("VALUE", "M").replace(" 50 ", " M ")
        ))
        .expect("compact markers");
        assert_eq!(
            (
                compact.rows[0].min_temp_f,
                compact.rows[0].precip_inches.as_ref()
            ),
            (None, None)
        );
    }
}
