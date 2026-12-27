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
    /// Preserve paragraph boundaries for a threshold with several directed paths.
    pub location_tokens: Vec<Vec<String>>,
    /// One text path can intersect several disconnected parts of the domain.
    pub polygons: Vec<LatLonPolygon>,
    /// A missing vertex invalidates this threshold but not the other thresholds.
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
        .get_or_init(|| {
            // Keep historical IEM locations and add the missing US METAR identifiers from AWC.
            let mut stations: BTreeMap<String, (f64, f64)> =
                serde_json::from_str(include_str!("../../data/awc-20261227.json")).ok()?;
            stations.extend(
                serde_json::from_str::<BTreeMap<String, (f64, f64)>>(include_str!(
                    "../../data/outlook_stations.json"
                ))
                .ok()?,
            );
            Some(stations)
        })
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
    (missing.is_empty() && path.len() >= 2).then_some(path)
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

    // A threshold can continue in later paragraphs across coastal waters.
    let mut outlooks: Vec<EroOutlook> = Vec::new();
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
            // Preserve every source paragraph when grouping connected contours.
            let threshold = normalize_risk(&risk);
            if let Some(group) = outlooks.iter_mut().find(|o| o.threshold == threshold) {
                group.location_tokens.push(location_tokens);
                group.raw.push_str("\n\n");
                group.raw.push_str(&raw);
            } else {
                outlooks.push(EroOutlook {
                    category: "categorical".into(),
                    threshold,
                    location_tokens: vec![location_tokens],
                    polygons: vec![],
                    unresolved_stations: vec![],
                    raw,
                });
            }
        }
        index += 1;
    }

    for group in &mut outlooks {
        // A missing station must not cause a closure across an unknown section.
        let paths = group
            .location_tokens
            .iter()
            .map(|tokens| resolve(tokens, &mut group.unresolved_stations))
            .collect::<Vec<_>>();
        // Resolve all paragraphs before failing so diagnostics include every unknown station.
        if paths.iter().all(Option::is_some)
            && let Some((polygons, _)) = forecast_polygons(paths.into_iter().flatten().collect())
        {
            group.polygons = polygons;
        }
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
        assert!(bulletin.outlooks[0].location_tokens[0].starts_with(&[
            "20".into(),
            "SE".into(),
            "GTF".into()
        ]));
        assert!(bulletin.outlooks[0].polygons.is_empty());
        assert_eq!(bulletin.outlooks[0].unresolved_stations, ["MBW"]);
    }
}
