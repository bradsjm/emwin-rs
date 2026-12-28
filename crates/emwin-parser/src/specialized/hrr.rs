//! Paired hourly temperature and moisture rows, distinct from HRR city roundups.

use crate::ProductParseIssue;
use serde::Serialize;

/// The two physical rows use different units and different humidity references.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HrrBulletin {
    /// Station readings in source order.
    pub stations: Vec<HrrStation>,
}

/// Temperatures in the scale indicated by the parent row.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HrrTemperatures {
    /// Ambient air temperature.
    pub air: Option<f32>,
    /// Wet-bulb temperature.
    pub wet_bulb: Option<f32>,
    /// Dew point.
    pub dew_point: Option<f32>,
    /// Reported wind chill.
    pub wind_chill: Option<f32>,
    /// Reported heat index.
    pub heat_index: Option<f32>,
    /// Wet-bulb globe temperature.
    pub wet_bulb_globe: Option<f32>,
}

/// Matched station and elevation rows without recomputing rounded observations.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HrrStation {
    /// Printed station name.
    pub name: String,
    /// Elevation in meters.
    pub elevation_m: f32,
    /// Elevation in feet.
    pub elevation_ft: i32,
    /// First-row readings in degrees Fahrenheit.
    pub fahrenheit: HrrTemperatures,
    /// Second-row readings in degrees Celsius.
    pub celsius: HrrTemperatures,
    /// Relative humidity with respect to water.
    pub humidity_water_percent: Option<f32>,
    /// Relative humidity with respect to ice when reported.
    pub humidity_ice_percent: Option<f32>,
    /// Printed compass direction or CALM.
    pub wind_direction: Option<String>,
    /// Wind speed in miles per hour.
    pub wind_mph: Option<f32>,
}

/// Require both header lines to distinguish HRR formats.
fn heading(first: &str, second: &str) -> bool {
    first.split_ascii_whitespace().eq([
        "Air", "Wet", "Dew", "Wind", "Heat", "WetBlb", "RHH2O", "Wind",
    ]) && second.split_ascii_whitespace().eq([
        "Temp", "Bulb", "Point", "Chill", "Index", "Globe", "Ice", "mph",
    ])
}

/// Return data lines only for the temperature and moisture layout.
pub(crate) fn table(text: &str) -> Option<&str> {
    if !text
        .trim_start()
        .starts_with("Temperature/Moisture Readings around the Region")
    {
        return None;
    }
    // Search adjacent lines so unrelated headers cannot supply half the signature.
    let mut rest = text;
    while let Some((first, after)) = rest.split_once('\n') {
        if let Some((second, rows)) = after.split_once('\n')
            && heading(first, second)
        {
            return Some(rows);
        }
        rest = after;
    }
    None
}

/// Reject nonfinite observations and distinguish missing from malformed values.
fn value(token: &str, unit: &str) -> Option<Option<f32>> {
    if token == "M" || token.is_empty() {
        return Some(None);
    }
    token
        .strip_suffix(unit)?
        .parse::<f32>()
        .ok()
        .filter(|v| v.is_finite())
        .map(Some)
}

/// The name occupies 21 columns followed by seven-column fields.
fn temperatures(line: &str, unit: &str) -> Option<HrrTemperatures> {
    // Temperature slots are required, even when explicitly marked missing.
    let slot = |i: usize| {
        // Each numeric value carries its temperature suffix.
        let token = line.get(i..i + 7)?.trim();
        if token.is_empty() {
            return None;
        }
        value(token, unit)
    };
    Some(HrrTemperatures {
        air: slot(21)?,
        wet_bulb: slot(28)?,
        dew_point: slot(35)?,
        wind_chill: slot(42)?,
        heat_index: slot(49)?,
        wet_bulb_globe: slot(56)?,
    })
}

/// Parse the second line only when the elevation identifies the companion row.
fn station(first: &str, second: &str) -> Option<HrrStation> {
    // Do not trim leading spaces before slicing fixed-width fields.
    let name = first.get(..21)?.trim();
    // Elevation remains in both printed units.
    let (meters, feet) = second
        .get(..21)?
        .trim()
        .strip_suffix(" ft")?
        .split_once(" m /")?;
    // Direction labels are not speeds.
    let direction = first.get(70..)?.trim();
    if name.is_empty()
        || !(matches!(direction, "M" | "CALM" | "VRB")
            || matches!(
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
            ))
    {
        return None;
    }
    // Trailing spaces may be absent for calm winds.
    let speed = second.get(70..).unwrap_or_default().trim();
    Some(HrrStation {
        name: name.into(),
        elevation_m: value(meters, "")??,
        elevation_ft: feet.trim().parse().ok()?,
        fahrenheit: temperatures(first, "F")?,
        celsius: temperatures(second, "C")?,
        humidity_water_percent: value(first.get(63..70)?.trim(), "%")?,
        humidity_ice_percent: value(second.get(63..second.len().min(70))?.trim(), "%")?,
        wind_direction: (direction != "M").then(|| direction.into()),
        wind_mph: if direction == "CALM" && speed.is_empty() {
            Some(0.)
        } else {
            value(speed, "")?
        },
    })
}

/// Recover on the next station when an elevation row is missing.
pub(crate) fn parse(rows: &str, issues: &mut Vec<ProductParseIssue>) -> Option<HrrBulletin> {
    // Retain leading whitespace and ignore separators.
    let mut lines = rows
        .lines()
        .filter(|s| {
            !s.trim().is_empty() && !s.trim().bytes().all(|b| b == b'-') && s.trim() != "$$"
        })
        .peekable();
    // Preserve rows whose measurements are all explicitly missing.
    let mut stations = Vec::new();
    while let Some(first) = lines.next() {
        if lines.peek().is_some_and(|second| heading(first, second)) {
            lines.next();
            continue;
        }
        if let Some(second) =
            lines.next_if(|line| line.get(..21).is_some_and(|s| s.contains(" m /")))
            && let Some(row) = station(first, second)
        {
            stations.push(row);
        } else {
            issues.push(ProductParseIssue::new(
                "hrr_parse",
                "invalid_hrr_station",
                "Invalid temperature or moisture station pair.",
                Some(first.into()),
            ));
        }
    }
    (!stations.is_empty()).then_some(HrrBulletin { stations })
}
