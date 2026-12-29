//! Decode marine roundups using the headings as fixed-width column boundaries.

use super::{field, is_missing_token, parse_optional_i32, parse_pressure};
use serde::Serialize;

/// One observation from a STATION/POSITION table, including unavailable stations.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct RwrMarineObservation {
    /// Station name or position exactly as printed.
    pub station: String,
    /// Source HHMM in UTC, without an inferred date.
    pub time_utc: Option<String>,
    /// Weather description, when supplied.
    pub sky_weather: Option<String>,
    /// Air temperature in degrees Fahrenheit.
    pub air_f: Option<i32>,
    /// Sea surface temperature in degrees Fahrenheit.
    pub sea_f: Option<i32>,
    /// Direction from which the wind blows in degrees.
    pub direction_degrees: Option<u16>,
    /// Sustained wind speed in knots.
    pub speed_kt: Option<u16>,
    /// Peak wind speed in knots.
    pub gust_kt: Option<u16>,
    /// Pressure in millibars.
    pub pressure_mb: Option<f64>,
    /// Pressure tendency code F, R or S.
    pub pressure_tendency: Option<String>,
    /// Visibility in statute miles as printed, including fractions.
    pub visibility_miles: Option<String>,
    /// Wave height in feet.
    pub wave_height_ft: Option<u16>,
    /// Wave period in seconds.
    pub wave_period_s: Option<u16>,
    /// Wind-wave height in feet when the table publishes a separate wind-wave column.
    pub wind_wave_height_ft: Option<u16>,
    /// Wind-wave period in seconds when the table publishes a separate wind-wave column.
    pub wind_wave_period_s: Option<u16>,
    /// Swell height in feet.
    pub swell_height_ft: Option<u16>,
    /// Swell period in seconds.
    pub swell_period_s: Option<u16>,
    /// Reported swell bearing in degrees when the header includes direction.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub swell_direction_degrees: Option<u16>,
    /// Original observation line without trailing padding.
    pub raw: String,
}

/// Only use the marine decoder when the subheadings and units agree with the layout.
pub(in crate::specialized) struct MarineLayout<'a> {
    /// Column labels and their starting byte positions.
    columns: Vec<(&'a str, usize)>,
    /// Timed tables require an observation beyond a bare station label.
    timed: bool,
}

impl<'a> MarineLayout<'a> {
    /// Match optional columns without shifting adjacent values into a blank column.
    pub(in crate::specialized) fn new(
        header: &'a str,
        detail: &str,
        units: &str,
        rows: impl Iterator<Item = &'a str> + Clone,
    ) -> Option<Self> {
        // Some coastal tables publish only water temperatures, including stations without readings.
        if header.split_whitespace().eq(["STATION/POSITION", "TEMP"])
            && detail.trim() == "SEA"
            && units.trim() == "(F)"
        {
            // Use the printed column start only when the heading, label and units align.
            let start = header.find("TEMP")?;
            return (detail.find("SEA") == Some(start) && units.find("(F)") == Some(start)).then(
                || Self {
                    columns: vec![("STATION", 0), ("SEA", start)],
                    timed: false,
                },
            );
        }
        // Resolve AIR and SEA from the second line rather than splitting TEMP in half.
        let mut columns = vec![("STATION", 0)];
        for key in [
            "SKY/WX", "TIME", "AIR", "SEA", "WIND", "PRES", "VSBY", "WAVE", "WND WV", "SWELL",
        ] {
            // Check the unit above each data field before assigning dimensional names.
            let label = match key {
                "AIR" | "SEA" => detail,
                _ => header,
            };
            if let Some(start) = label.find(key) {
                // The SEA field shares the AIR unit label.
                let unit = match key {
                    "TIME" => "(UTC)",
                    "AIR" => "(F)",
                    "WIND" => "(DEG/KT/KT)",
                    "PRES" => "(MB)",
                    "VSBY" => "(MI)",
                    "SWELL" if detail.get(start..)?.starts_with("HT/PER/DIR") => "(FT/S/D)",
                    "SWELL" if detail.get(start..)?.starts_with("HT/DIR/PER") => "(FT/D/S)",
                    "SWELL" if detail.get(start..)?.starts_with("HT/DIR") => "(FT/D)",
                    "WAVE" | "WND WV" | "SWELL"
                        if detail.get(start..)?.split_whitespace().next() == Some("HT/PER") =>
                    {
                        "(FT/S)"
                    }
                    "WAVE" if detail.get(start..)?.split_whitespace().next() == Some("HT") => {
                        "(FT)"
                    }
                    "WAVE" | "WND WV" | "SWELL" => return None,
                    _ => "",
                };
                if !unit.is_empty() && !units.get(start..)?.starts_with(unit) {
                    return None;
                }
                // Select the row decoder only after checking the published units.
                let decoder = match unit {
                    "(FT/D/S)" => "HT/DIR/PER",
                    "(FT/S/D)" => swell_layout(start, rows.clone()),
                    "(FT/D)" => "HT/DIR",
                    "(FT)" => "HEIGHT",
                    _ => key,
                };
                columns.push((decoder, start));
            }
        }
        // TIME can precede SKY/WX. Slice by printed position, not discovery order.
        columns.sort_unstable_by_key(|column| column.1);
        // Record whether a station-only row is allowed as a sparse observation.
        let timed = columns.iter().any(|(key, _)| *key == "TIME");
        if !detail.contains("DIR/SP/G")
            || !detail.contains("AIR")
            || !header.contains("WIND")
            || columns.windows(2).any(|pair| pair[0].1 >= pair[1].1)
        {
            return None;
        }
        Some(Self { columns, timed })
    }

    /// Flag unresolved dimensions without discarding the station's other observations.
    pub(super) fn uncertain_swell(&self, line: &str) -> bool {
        self.columns.iter().any(|&(key, start)| {
            if key != "AMBIGUOUS" {
                return false;
            }
            // A separate wave column disambiguates two-part buoy groups.
            let Some(value) = line.get(start..).map(str::trim) else {
                return false;
            };
            !is_missing_token(value)
                && !(value.matches('/').count() == 1
                    && self.columns.iter().any(|(k, _)| *k == "WND WV"))
        })
    }

    /// Read only the fields present in this edition of the table.
    pub(in crate::specialized) fn parse(&self, line: &str) -> Result<RwrMarineObservation, String> {
        // A missing report is distinct from an observation of calm wind.
        let mut row = RwrMarineObservation {
            raw: line.trim_end().to_string(),
            ..Default::default()
        };
        for (index, &(key, start)) in self.columns.iter().enumerate() {
            // A short row omits trailing columns.
            let end = self.columns.get(index + 1).map_or(line.len(), |c| c.1);
            // Trim padding only after isolating the column.
            let value = field(line, start, end)?.trim();
            if key == "STATION" {
                if !self.timed && !value.is_empty() && line.len() <= end {
                    row.station = value.to_owned();
                    return Ok(row);
                }
                if value.is_empty() || line.len() <= end {
                    return Err("Marine roundup row lacks a station or observation".into());
                }
                row.station = value.to_string();
                if line[end..].trim().eq_ignore_ascii_case("NOT AVBL") {
                    return Ok(row);
                }
            } else if !is_missing_token(value) {
                match key {
                    "SKY/WX" => row.sky_weather = Some(value.into()),
                    "TIME" => {
                        chrono::NaiveTime::parse_from_str(value, "%H%M")
                            .map_err(|_| "Invalid marine UTC time")?;
                        row.time_utc = Some(value.into());
                    }
                    "AIR" => row.air_f = parse_optional_i32(value, "air temperature")?,
                    "SEA" => row.sea_f = parse_optional_i32(value, "sea temperature")?,
                    "WIND" if value.starts_with("CALM") => {
                        // Calm wind may still have an independently reported gust in knots.
                        row.speed_kt = Some(0);
                        row.gust_kt = super::calm_gust(value)?;
                    }
                    "WIND" => {
                        [row.direction_degrees, row.speed_kt, row.gust_kt] = group(value)?;
                        if row.direction_degrees.is_some_and(|deg| deg > 360) {
                            return Err("Invalid marine wind direction".into());
                        }
                    }
                    "PRES" => (row.pressure_mb, row.pressure_tendency) = parse_pressure(value)?,
                    "VSBY" => row.visibility_miles = Some(value.into()),
                    "WAVE" if value.contains('/') => {
                        [row.wave_height_ft, row.wave_period_s] = group(value)?
                    }
                    "HEIGHT" | "WAVE" => {
                        row.wave_height_ft = Some(value.parse().map_err(|_| "Invalid wave height")?)
                    }
                    "WND WV" if value.contains('/') => {
                        [row.wind_wave_height_ft, row.wind_wave_period_s] = group(value)?
                    }
                    "WND WV" => {
                        row.wind_wave_height_ft =
                            Some(value.parse().map_err(|_| "Invalid wind wave height")?)
                    }
                    "SWELL" => [row.swell_height_ft, row.swell_period_s] = group(value)?,
                    "HT/DIR" | "HT/DIR/PER" | "HT/PER/DIR" | "AMBIGUOUS"
                        if !value.contains('/') =>
                    {
                        row.swell_height_ft =
                            Some(value.parse().map_err(|_| "Invalid swell height")?)
                    }
                    "HT/DIR" => [row.swell_height_ft, row.swell_direction_degrees] = group(value)?,
                    // A two-part buoy swell omits the bearing.
                    "HT/DIR/PER" | "HT/PER/DIR" | "AMBIGUOUS"
                        if self.columns.iter().any(|(k, _)| *k == "WND WV")
                            && value.matches('/').count() == 1 =>
                    {
                        [row.swell_height_ft, row.swell_period_s] = group(value)?
                    }
                    "HT/DIR/PER" => {
                        [
                            row.swell_height_ft,
                            row.swell_direction_degrees,
                            row.swell_period_s,
                        ] = group(value)?
                    }
                    "AMBIGUOUS" => {
                        row.swell_height_ft = group::<3>(value)?[0];
                    }
                    "HT/PER/DIR" => {
                        [
                            row.swell_height_ft,
                            row.swell_period_s,
                            row.swell_direction_degrees,
                        ] = group(value)?
                    }
                    _ => unreachable!("layout only includes known columns"),
                }
            }
        }
        if row.swell_direction_degrees.is_some_and(|d| d > 360) {
            return Err("Invalid marine swell direction".into());
        }
        Ok(row)
    }
}

impl RwrMarineObservation {
    /// Associate a separate wave group only with a reporting station lacking inline wave fields.
    pub(super) fn add_waves(&mut self, line: &str) -> Result<(), String> {
        if self.wave_height_ft.is_some()
            || self.wave_period_s.is_some()
            || self.raw.ends_with("NOT AVBL")
        {
            return Err("Unexpected wave continuation".into());
        }
        // The printed units give height in feet and period in seconds.
        let value = line
            .strip_prefix("WVE H/P(F/S)=")
            .ok_or("Invalid wave continuation units")?;
        [self.wave_height_ft, self.wave_period_s] = group(value)?;
        Ok(())
    }
}

/// Some tables reverse the last two labels. A bearing occupies three characters and a period two.
fn swell_layout<'a>(start: usize, rows: impl Iterator<Item = &'a str>) -> &'static str {
    // Infer order only from complete, consistently padded triples in this table.
    let mut order = None;
    for line in rows {
        if line.trim_start().starts_with("$$")
            || super::is_table_header(line.trim())
            || super::looks_like_ugc_header(line)
        {
            break;
        }
        // Do not trim away meaningful left padding or infer order from an empty member.
        let Some((_, pair)) = line.get(start..).and_then(|v| v.trim_end().split_once('/')) else {
            continue;
        };
        // Both fields must contain numbers before their widths carry information.
        let Some((a, b)) = pair.split_once('/') else {
            continue;
        };
        if a.trim().parse::<u16>().is_err() || b.trim().parse::<u16>().is_err() {
            continue;
        }
        // Inconsistent widths provide no safe basis for assigning dimensions.
        let layout = match (a.len(), b.len()) {
            (3, 2) => "HT/DIR/PER",
            (2, 3) => "HT/PER/DIR",
            _ => continue,
        };
        if order.is_some_and(|prior| prior != layout) {
            return "AMBIGUOUS";
        }
        order = Some(layout);
    }
    order.unwrap_or("AMBIGUOUS")
}

/// Preserve the position of missing members, including absent gusts.
fn group<const N: usize>(value: &str) -> Result<[Option<u16>; N], String> {
    // Slash separators distinguish absent values from shifted numbers.
    let mut result = [None; N];
    if !value.contains('/') {
        return Err("Incomplete marine observation group".into());
    }
    for (i, part) in value.split('/').map(str::trim).enumerate() {
        if i >= N {
            return Err("Too many marine observation fields".into());
        }
        if !is_missing_token(part) {
            result[i] = Some(
                part.parse()
                    .map_err(|_| "Invalid marine observation value")?,
            );
        }
    }
    Ok(result)
}
