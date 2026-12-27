//! Atlantic aircraft observations. See the NHC HDOB specification, tables G-4 and G-5,
//! and the National Hurricane Operations Plan, Appendix G (RECCO section 1).

use crate::ProductParseIssue;
use chrono::{NaiveDate, NaiveTime};
use serde::Serialize;

/// Keep the two incompatible reconnaissance encodings distinct.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "format", rename_all = "snake_case")]
pub enum HurricaneRecon {
    /// High-density flight-level observations in transmission order.
    Hdob {
        /// Aircraft and mission identifier.
        mission: String,
        /// HDOB message sequence within this mission.
        sequence: u8,
        /// Successfully decoded rows.
        observations: Vec<HdobObservation>,
    },
    /// A single coded reconnaissance observation.
    Recco {
        /// Mandatory section one.
        observation: ReccoObservation,
        /// Optional coded groups, retained without interpretation.
        optional_groups: Vec<String>,
        /// Mission identifier and free-text remarks following RMK.
        remarks: Option<String>,
    },
}

/// One HDOB sample with its original quality flags.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HdobObservation {
    /// Midpoint of the averaging interval in UTC.
    pub observed_at: String,
    /// Signed latitude in decimal degrees.
    pub latitude: f64,
    /// Signed longitude in decimal degrees.
    pub longitude: f64,
    /// Static pressure at flight level.
    pub pressure_mb: Option<f64>,
    /// Aircraft geopotential height.
    pub height_m: Option<u16>,
    /// Extrapolated surface pressure for flights at or below the 550 mb surface.
    pub surface_pressure_mb: Option<f64>,
    /// Geopotential height departure for flights above the 550 mb surface.
    pub d_value_m: Option<i32>,
    /// Flight-level air temperature.
    pub temperature_c: Option<f64>,
    /// Flight-level dewpoint.
    pub dewpoint_c: Option<f64>,
    /// Mean true wind bearing.
    pub wind_direction_degrees: Option<u16>,
    /// Mean wind speed over 30 seconds.
    pub wind_speed_kt: Option<u16>,
    /// Maximum ten-second mean at flight level.
    pub peak_wind_kt: Option<u16>,
    /// Maximum ten-second mean at the surface from the radiometer.
    pub surface_wind_kt: Option<u16>,
    /// Radiometer rain rate at the surface wind maximum.
    pub rain_rate_mm_h: Option<u16>,
    /// Position and meteorological flags in that order, including leading zeros.
    pub quality_flags: String,
    /// Source row for comparison with the decoded sample.
    pub raw: String,
}

/// RECCO reports a weekday and clock, not a calendar date.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ReccoObservation {
    /// Day of the week with Sunday numbered one.
    pub weekday: u8,
    /// Observation clock in UTC.
    pub time_utc: String,
    /// Signed latitude in decimal degrees.
    pub latitude: f64,
    /// Signed longitude in decimal degrees.
    pub longitude: f64,
    /// Pressure altitude in meters.
    pub pressure_altitude_m: Option<u16>,
    /// True flight-level wind bearing.
    pub wind_direction_degrees: Option<u16>,
    /// Flight-level wind speed.
    pub wind_speed_kt: Option<u16>,
    /// Flight-level air temperature.
    pub temperature_c: Option<i16>,
    /// Coded dewpoint, not a value inferred from remarks.
    pub dewpoint_c: Option<i16>,
    /// Retain the height indicator and all other source codes.
    pub raw: String,
}

/// Reject signs, misplaced slash markers and non-ASCII digits.
fn number(value: &str) -> Option<u16> {
    value
        .bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| value.parse().ok())?
}

/// Distinguish absent values from malformed fields.
fn optional(value: &str) -> Option<Option<u16>> {
    if value.bytes().all(|b| b == b'/') {
        Some(None)
    } else {
        number(value).map(Some)
    }
}

/// Decode the three-character HDOB fields with legacy 999 and current slash sentinels.
fn measurement(value: &str) -> Option<Option<u16>> {
    Some(optional(value)?.filter(|v| *v != 999))
}

/// Decode signed tenths of a degree Celsius.
fn temperature(value: &str) -> Option<Option<f64>> {
    if value == "////" {
        return Some(None);
    }
    if !matches!(value.as_bytes()[0], b'+' | b'-') {
        return None;
    }
    Some(Some(f64::from(value.parse::<i16>().ok()?) / 10.0))
}

/// Restore the suppressed thousands digit on near-surface pressures.
fn pressure(code: u16) -> f64 {
    f64::from(if code < 1000 { code + 10000 } else { code }) / 10.0
}

/// Convert degrees and minutes, rejecting impossible hemisphere and boundary combinations.
fn coordinate(field: &str, latitude: bool) -> Option<f64> {
    // The caller validates the field width and ASCII encoding.
    let (digits, hemisphere) = field.split_at(field.len() - 1);
    // The final two digits are minutes, not fractional degrees.
    let packed = number(digits)?;
    // Convert only after validating minutes.
    let degrees = f64::from(packed / 100) + f64::from(packed % 100) / 60.0;
    if packed % 100 >= 60 || degrees > if latitude { 90.0 } else { 180.0 } {
        return None;
    }
    match (latitude, hemisphere) {
        (true, "N") | (false, "E") => Some(degrees),
        (true, "S") | (false, "W") => Some(-degrees),
        _ => None,
    }
}

/// Validate the complete row before advancing the UTC clock.
fn hdob_row(
    raw: &str,
    first_date: NaiveDate,
    previous: Option<NaiveTime>,
) -> Option<(HdobObservation, NaiveTime, NaiveDate)> {
    // Column widths prevent a damaged field from shifting the remaining measurements.
    let fields: Vec<_> = raw.split_ascii_whitespace().collect();
    if !raw.is_ascii()
        || !fields
            .iter()
            .map(|s| s.len())
            .eq([6, 5, 6, 4, 5, 4, 4, 4, 6, 3, 3, 3, 2])
    {
        return None;
    }
    // Time rolls forward only across midnight, not on a small out-of-order step.
    let time = NaiveTime::parse_from_str(fields[0], "%H%M%S").ok()?;
    // The header date belongs to the first observation, not the transmission.
    let date = match previous {
        Some(last) if last - time > chrono::Duration::hours(12) => first_date.succ_opt()?,
        Some(last) if time <= last || time - last > chrono::Duration::hours(12) => return None,
        _ => first_date,
    };
    // The aircraft pressure determines which quantity the next group represents.
    let pressure_mb = optional(fields[3])?.map(pressure);
    // Keep an unavailable or ambiguous field absent rather than assigning a wrong unit.
    let (surface_pressure_mb, d_value_m) = match (pressure_mb, optional(fields[5])?) {
        (Some(p), Some(code)) if p >= 550.0 => (Some(pressure(code)), None),
        (Some(_), Some(code)) => (
            None,
            Some(if code >= 2500 {
                i32::from(code) - 5000
            } else {
                i32::from(code)
            }),
        ),
        _ => (None, None),
    };
    // A missing wind direction does not invalidate the speed.
    let wind_direction_degrees = measurement(&fields[8][..3])?;
    if wind_direction_degrees.is_some_and(|n| n > 360) || number(fields[12])? > 39 {
        return None;
    }
    Some((
        HdobObservation {
            observed_at: date.and_time(time).and_utc().to_rfc3339(),
            latitude: coordinate(fields[1], true)?,
            longitude: coordinate(fields[2], false)?,
            pressure_mb,
            height_m: optional(fields[4])?,
            surface_pressure_mb,
            d_value_m,
            temperature_c: temperature(fields[6])?,
            dewpoint_c: temperature(fields[7])?,
            wind_direction_degrees,
            wind_speed_kt: measurement(&fields[8][3..])?,
            peak_wind_kt: measurement(fields[9])?,
            surface_wind_kt: measurement(fields[10])?,
            rain_rate_mm_h: measurement(fields[11])?,
            quality_flags: fields[12].into(),
            raw: raw.into(),
        },
        time,
        date,
    ))
}

/// Decode the mandatory non-tasked RECCO report, preserving optional groups separately.
fn recco(body: &str) -> Option<HurricaneRecon> {
    // Remarks may wrap across several lines.
    let (coded, remarks) = body
        .split_once("RMK")
        .map_or((body, None), |(c, r)| (c, Some(r.trim().into())));
    // Separate the fixed groups before indexing their subfields.
    let groups: Vec<_> = coded.split_whitespace().collect();
    // Section two, when present, follows the eight mandatory groups.
    let [
        radar,
        clock,
        lat,
        lon,
        height,
        wind,
        temp,
        level,
        extra @ ..,
    ] = groups.as_slice()
    else {
        return None;
    };
    if !matches!(*radar, "97779" | "92229")
        || !level.starts_with('/')
        || groups
            .iter()
            .any(|g| g.len() != 5 || !g.bytes().all(|v| v.is_ascii_digit() || v == b'/'))
    {
        return None;
    }
    // The final time digit indicates the altitude and temperature encoding.
    let indicator = number(&clock[4..])?;
    // Day one is Sunday.
    let weekday = number(&lat[..1])? as u8;
    // Octant four is unused.
    let octant = number(&lat[1..2])?;
    if indicator > 7 || !(1..=7).contains(&weekday) || octant == 4 || octant > 8 {
        return None;
    }
    // Longitude drops its leading hundreds digit only in the outer octants.
    let latitude = f64::from(number(&lat[2..])?) / 10.0;
    // Outer octants cover 90 through 180 degrees.
    let outer = matches!(octant % 5, 1 | 2);
    // Restore the hundreds digit only where required.
    let mut longitude = f64::from(number(&lon[..3])?) / 10.0;
    if outer && longitude < 90.0 {
        longitude += 100.0
    }
    if latitude > 90.0 || longitude > 180.0 || (!outer && longitude > 90.0) {
        return None;
    }
    // Negative temperatures encode magnitude plus 50, modulo 100.
    let decode = |v: u16| {
        if matches!(indicator, 2 | 3 | 6 | 7) {
            -50 - v as i16
        } else if v >= 50 {
            50 - v as i16
        } else {
            v as i16
        }
    };
    // Code 99 denotes a variable direction. Keep the reported wind speed.
    let wind_direction_degrees = optional(&wind[..2])?.filter(|d| *d != 99).map(|n| 10 * n);
    if wind_direction_degrees.is_some_and(|v| v > 360) {
        return None;
    }
    Some(HurricaneRecon::Recco {
        observation: ReccoObservation {
            weekday,
            time_utc: NaiveTime::parse_from_str(&clock[..4], "%H%M")
                .ok()?
                .format("%H:%M")
                .to_string(),
            latitude: if octant >= 5 { -latitude } else { latitude },
            longitude: if octant % 5 < 2 {
                -longitude
            } else {
                longitude
            },
            pressure_altitude_m: optional(&height[..3])?
                .map(|v| 10 * (v + if indicator % 2 == 1 { 1000 } else { 0 })),
            wind_direction_degrees,
            wind_speed_kt: optional(&wind[2..])?,
            temperature_c: optional(&temp[..2])?.map(decode),
            dewpoint_c: optional(&temp[2..4])?.map(decode),
            raw: groups[..8].join(" "),
        },
        optional_groups: extra.iter().map(|s| s.to_string()).collect(),
        remarks,
    })
}

/// Keep valid HDOB observations when one row fails validation.
pub(crate) fn parse(
    designator: &str,
    body: &str,
) -> Option<(HurricaneRecon, Vec<ProductParseIssue>)> {
    // Exclude WMO terminators without discarding optional RECCO groups or remarks.
    let body = body.trim_end_matches(|c: char| c.is_whitespace() || matches!(c, ';' | '$' | '='));
    if designator == "URNT10" {
        return Some((recco(body)?, Vec::new()));
    }
    // Mission and date precede the sample rows.
    let mut lines = body.lines().map(str::trim).filter(|v| !v.is_empty());
    // Parse the mission line from the right because mission labels vary.
    let fields: Vec<_> = lines.next()?.split_whitespace().collect();
    // The last three fields identify the HDOB sequence and date.
    let [mission @ .., "HDOB", sequence, stamp] = fields.as_slice() else {
        return None;
    };
    // The sequence restarts on each flight.
    let sequence = number(sequence).filter(|v| (1..=99).contains(v))? as u8;
    if mission.is_empty() || stamp.len() != 8 {
        return None;
    }
    // Track day rollover separately from WMO issuance time.
    let mut date = NaiveDate::parse_from_str(stamp, "%Y%m%d").ok()?;
    // Only accepted times advance the observation clock.
    let mut previous = None;
    // Collect valid samples in source order.
    let mut observations = Vec::new();
    // Keep diagnostics for damaged rows.
    let mut issues = Vec::new();
    for line in lines {
        if let Some((row, time, day)) = hdob_row(line, date, previous) {
            previous = Some(time);
            date = day;
            observations.push(row);
        } else {
            issues.push(ProductParseIssue::new(
                "recon_parse",
                "invalid_hdob_observation",
                "Invalid HDOB observation fields or time.",
                Some(line.into()),
            ));
        }
    }
    (!observations.is_empty()).then(|| {
        (
            HurricaneRecon::Hdob {
                mission: mission.join(" "),
                sequence,
                observations,
            },
            issues,
        )
    })
}
