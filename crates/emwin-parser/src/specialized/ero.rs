//! Parsing for WPC excessive rainfall outlook text products.

use super::outlook_geometry::forecast_polygons;
use crate::LatLonPolygon;
use chrono::{DateTime, NaiveDate, Utc};
use regex::Regex;
use serde::Serialize;
use std::collections::BTreeMap;
use std::sync::OnceLock;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EroBulletin {
    pub day: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cycle: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub valid_from: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub valid_to: Option<DateTime<Utc>>,
    pub outlooks: Vec<EroOutlook>,
    pub raw: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EroOutlook {
    pub category: String,
    pub threshold: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub location_tokens: Vec<String>,
    /// One text path can intersect several disconnected parts of the domain.
    pub polygons: Vec<LatLonPolygon>,
    /// A missing vertex invalidates the complete path, not the other regions.
    pub unresolved_stations: Vec<String>,
    pub raw: String,
}

/// Convert a WPC time such as 12Z or 2156Z with its explicit calendar day.
fn instant(text: &str) -> Option<DateTime<Utc>> {
    // A two-digit time specifies the hour only.
    let (clock, date) = text.trim().split_once('Z')?;
    // Reject inconsistent calendar weekdays rather than silently adjusting the day.
    let date = NaiveDate::parse_from_str(date.trim(), "%a %b %e %Y").ok()?;
    // The bulletin supplies UTC directly.
    let value: u32 = clock.parse().ok()?;
    match clock.len() {
        2 => date.and_hms_opt(value, 0, 0),
        4 => date.and_hms_opt(value / 100, value % 100, 0),
        _ => None,
    }
    .map(|dt| dt.and_utc())
}

/// Resolve a station or a statute-mile compass offset without skipping vertices.
fn resolve(tokens: &[String], missing: &mut Vec<String>) -> Option<Vec<(f64, f64)>> {
    // The surface-station catalog is not the hydrologic NWSLID table.
    static STATIONS: OnceLock<Option<BTreeMap<String, (f64, f64)>>> = OnceLock::new();
    // This archived reference also covers retired station identifiers.
    let stations = STATIONS
        .get_or_init(|| serde_json::from_str(include_str!("../../data/outlook_stations.json")).ok())
        .as_ref()?;
    // WPC text uses the rounded bearings from the IEM reference table.
    const BEARINGS: [(&str, f64); 16] = [
        ("N", 0.),
        ("NNE", 25.),
        ("NE", 45.),
        ("ENE", 70.),
        ("E", 90.),
        ("ESE", 115.),
        ("SE", 135.),
        ("SSE", 155.),
        ("S", 180.),
        ("SSW", 205.),
        ("SW", 225.),
        ("WSW", 250.),
        ("W", 270.),
        ("WNW", 295.),
        ("NW", 315.),
        ("NNW", 335.),
    ];
    // Either a station or a distance, direction and station produces one vertex.
    let mut iter = tokens.iter();
    // Never connect valid neighbors across an unresolved identifier.
    let mut path = Vec::new();
    while let Some(token) = iter.next() {
        // The offsets are in statute miles, not nautical miles.
        let (degrees, angle, station) = if let Ok(miles) = token.parse::<u16>() {
            // Accept only the published compass points.
            let direction = iter.next()?;
            // Convert north-clockwise bearing to offsets in latitude and longitude.
            let (_, bearing) = BEARINGS.iter().find(|(label, _)| *label == direction)?;
            (
                f64::from(miles) * 1609.344 / 111111.0,
                bearing.to_radians(),
                iter.next()?,
            )
        } else {
            (0.0, 0.0, token)
        };
        // Continental US ICAO identifiers include a leading K.
        let id = if station.len() == 4 {
            station.strip_prefix('K').unwrap_or(station)
        } else {
            station
        };
        let Some(&(lat, lon)) = stations.get(id) else {
            missing.push(station.clone());
            continue;
        };
        // Exclude station collisions outside the WPC forecast region.
        if !(15.0..=60.0).contains(&lat) || !(-140.0..=-55.0).contains(&lon) || degrees > 10.0 {
            return None;
        }
        path.push((
            lat + degrees * angle.cos(),
            lon + degrees * angle.sin() / lat.to_radians().cos(),
        ));
    }
    missing.is_empty().then_some(path)
}

pub(crate) fn parse_ero_bulletin(text: &str, afos: Option<&str>) -> Option<EroBulletin> {
    let normalized = text.replace('\r', "");
    let compact = normalized.trim().to_string();
    let day = match afos {
        Some("RBG94E") => 1,
        Some("RBG98E") => 2,
        Some("RBG99E") => 3,
        _ => return None,
    };
    let (valid_from, valid_to) = valid_re()
        .captures(&compact)
        .map(|captures| {
            (
                captures
                    .name("from")
                    .and_then(|value| instant(value.as_str())),
                captures
                    .name("to")
                    .and_then(|value| instant(value.as_str())),
            )
        })
        .unwrap_or((None, None));

    let mut outlooks = Vec::new();
    let lines: Vec<&str> = compact.lines().collect();
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index].trim();
        if let Some(captures) = outlook_re().captures(line) {
            let risk = captures.name("risk")?.as_str().to_ascii_uppercase();
            let mut raw = String::from(line);
            index += 1;
            while index < lines.len() {
                let next = lines[index].trim();
                if next.is_empty() {
                    break;
                }
                raw.push(' ');
                raw.push_str(next);
                if next.ends_with('.') {
                    break;
                }
                index += 1;
            }
            let location_tokens = raw
                .split("TO THE RIGHT OF A LINE FROM")
                .nth(1)
                .unwrap_or_default()
                .trim()
                .trim_end_matches('.')
                .split_whitespace()
                .map(str::to_string)
                .collect::<Vec<_>>();
            // Keep a failed path for diagnostics without assigning it geometry.
            let mut unresolved_stations = Vec::new();
            // A single path can cross coastal waters several times.
            let polygons = resolve(&location_tokens, &mut unresolved_stations)
                .map(|points| forecast_polygons(&points))
                .unwrap_or_default();
            outlooks.push(EroOutlook {
                category: "categorical".to_string(),
                threshold: normalize_risk(&risk),
                location_tokens,
                polygons,
                unresolved_stations,
                raw,
            });
        }
        index += 1;
    }

    (!outlooks.is_empty()).then_some(EroBulletin {
        day,
        cycle: None,
        valid_from,
        valid_to,
        outlooks,
        raw: compact,
    })
}

fn normalize_risk(value: &str) -> String {
    match value {
        "MARGINAL" => "MRGL",
        "SLIGHT" => "SLGT",
        "MODERATE" => "MDT",
        "HIGH" => "HIGH",
        other => other,
    }
    .to_string()
}

fn valid_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?im)^Valid\s+(?P<from>.+?)\s+-\s+(?P<to>.+?)$")
            .expect("valid ero valid regex")
    })
}

fn outlook_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)^(?P<risk>MARGINAL|SLIGHT|MODERATE|HIGH)\s+RISK OF RAINFALL EXCEEDING FFG TO THE RIGHT OF A LINE FROM$",
        )
        .expect("valid ero outlook regex")
    })
}

#[cfg(test)]
mod tests {
    use super::parse_ero_bulletin;

    #[test]
    fn parses_day_and_location_tokens() {
        let text = "\
Day 1 Excessive Rainfall Threat Area
Valid 2156Z Tue Jul 13 2021 - 12Z Wed Jul 14 2021

MARGINAL RISK OF RAINFALL EXCEEDING FFG TO THE RIGHT OF A LINE FROM
20 SE GTF 20 E MBW 20 SW PSF.

SLIGHT RISK OF RAINFALL EXCEEDING FFG TO THE RIGHT OF A LINE FROM
75 W OLS 40 S GBN 35 W GYR.";
        let bulletin = parse_ero_bulletin(text, Some("RBG94E")).expect("ero bulletin");
        assert_eq!(bulletin.day, 1);
        assert_eq!(bulletin.outlooks.len(), 2);
        assert_eq!(bulletin.outlooks[0].threshold, "MRGL");
        assert!(bulletin.outlooks[0].location_tokens.starts_with(&[
            "20".into(),
            "SE".into(),
            "GTF".into()
        ]));
        assert!(bulletin.outlooks[0].polygons.is_empty());
        assert_eq!(bulletin.outlooks[0].unresolved_stations, ["MBW"]);
    }

    #[test]
    fn reproduces_wpc_2021071322_special() {
        let text = include_str!("../../tests/fixtures/products/specialized/ero/ERO-RBG94E.txt");
        let bulletin = parse_ero_bulletin(text, Some("RBG94E")).expect("WPC fixture");
        assert_eq!(
            bulletin.valid_from.expect("start").to_rfc3339(),
            "2021-07-13T21:56:00+00:00"
        );
        assert_eq!(
            bulletin.valid_to.expect("end").to_rfc3339(),
            "2021-07-14T12:00:00+00:00"
        );
        // Interior points from all eight polygons in WPC shp_94e_2021071322_special.zip.
        // The text has seven paths. Its Great Lakes path spans two published land polygons.
        for (risk, lon, lat) in [
            ("MRGL", -84.3457, 46.17),
            ("MRGL", -81.1748, 40.445),
            ("MRGL", -101.3055, 43.66),
            ("MRGL", -109.9441, 36.15),
            ("MRGL", -80.3820, 26.785),
            ("SLGT", -75.8818, 42.76),
            ("SLGT", -112.7523, 37.655),
            ("SLGT", -110.8638, 33.965),
        ] {
            assert!(
                bulletin
                    .outlooks
                    .iter()
                    .filter(|area| area.threshold == risk)
                    .flat_map(|area| &area.polygons)
                    .any(|shape| crate::point_in_polygon(
                        crate::GeoPoint { lat, lon },
                        &shape.points
                    )),
                "{risk} {lat} {lon}"
            );
        }
        assert!(
            bulletin
                .outlooks
                .iter()
                .flat_map(|area| &area.polygons)
                .all(|shape| !crate::point_in_polygon(
                    crate::GeoPoint {
                        lat: 39.75,
                        lon: -104.99
                    },
                    &shape.points
                ))
        );
    }
}
