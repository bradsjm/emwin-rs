//! Parsing for SPC convective and fire weather outlook point products.

use crate::LatLonPolygon;
use crate::geo::{
    LongitudeHemisphere, decode_packed_longitude, polygon_is_degenerate, polygon_self_intersects,
    valid_geo_coordinate,
};
use chrono::{DateTime, TimeDelta, Utc};
use regex::Regex;
use serde::Serialize;
use std::sync::LazyLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SpcOutlookKind {
    Convective,
    FireWeather,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SpcOutlookFormat {
    Points,
    ArealOutline,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SpcOutlookBulletin {
    pub product_kind: SpcOutlookKind,
    pub format: SpcOutlookFormat,
    pub days: Vec<SpcOutlookDay>,
    pub raw: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SpcOutlookDay {
    pub day: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cycle: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    /// Inclusive UTC start of this forecast day.
    pub valid_from: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    /// Exclusive UTC end of this forecast day.
    pub valid_to: Option<DateTime<Utc>>,
    pub outlooks: Vec<SpcOutlookArea>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SpcOutlookArea {
    pub category: String,
    pub threshold: String,
    pub polygons: Vec<LatLonPolygon>,
    /// Polygon indices reconstructed along the forecast-domain edge.
    pub boundary_closures: Vec<usize>,
}

/// Parsed area with its resolved product day attribution.
struct AttributedArea {
    days: Vec<u8>,
    area: SpcOutlookArea,
}

pub(crate) fn parse_spc_outlook_bulletin(
    text: &str,
    afos: Option<&str>,
    reference: DateTime<Utc>,
) -> Option<SpcOutlookBulletin> {
    let normalized = text.replace('\r', "");
    let compact = normalized.trim().to_string();
    let afos = afos?;
    let product_kind = if afos.starts_with("PFW") {
        SpcOutlookKind::FireWeather
    } else {
        SpcOutlookKind::Convective
    };
    let product_days = day_numbers_for_afos(afos)?;
    let format = if compact.to_ascii_uppercase().contains("AREAL OUTLINE") {
        SpcOutlookFormat::ArealOutline
    } else {
        SpcOutlookFormat::Points
    };
    // Resolve the envelope against issuance, including month and year boundaries.
    let window = VALID_RE.captures(&compact).and_then(|captures| {
        // Both captures consist of exactly six ASCII digits and the UTC suffix.
        let instant = |s: &str| {
            crate::time::resolve_day_time_nearest(
                reference,
                s[..2].parse().ok()?,
                s[2..4].parse().ok()?,
                s[4..6].parse().ok()?,
            )
        };
        // SPC lists the entire range once, before the daily sections.
        let start = instant(&captures["from"])?;
        // Do not derive a daily forecast from an inverted period.
        let end = instant(&captures["to"])?;
        (start < end).then_some((start, end))
    });

    let areas = parse_outlook_areas(&compact, &product_days);
    let mut days: Vec<SpcOutlookDay> = product_days
        .iter()
        .enumerate()
        .map(|(offset, &day)| {
            // Only multiday products split at successive 24-hour boundaries.
            let validity = window.and_then(|(start, end)| {
                // Single-day forecasts can be shorter than 24 hours.
                let from = start.checked_add_signed(TimeDelta::days(offset as i64))?;
                // Clip the last day to the stated end of the product.
                let to = if product_days.len() == 1 {
                    end
                } else {
                    end.min(from.checked_add_signed(TimeDelta::days(1))?)
                };
                (from < to).then_some((from, to))
            });
            SpcOutlookDay {
                day,
                cycle: None,
                valid_from: validity.map(|v| v.0),
                valid_to: validity.map(|v| v.1),
                outlooks: Vec::new(),
            }
        })
        .collect();
    for attributed in areas {
        for day in attributed.days {
            if let Some(target) = days.iter_mut().find(|target| target.day == day) {
                target.outlooks.push(attributed.area.clone());
            }
        }
    }

    if days.iter().all(|day| day.outlooks.is_empty())
        && !matches!(format, SpcOutlookFormat::ArealOutline)
    {
        return None;
    }

    Some(SpcOutlookBulletin {
        product_kind,
        format,
        days,
        raw: compact,
    })
}

fn day_numbers_for_afos(afos: &str) -> Option<Vec<u8>> {
    Some(match afos {
        "PTSDY1" | "PFWFD1" => vec![1],
        "PTSDY2" | "PFWFD2" => vec![2],
        "PTSDY3" => vec![3],
        "PTSD48" => vec![4, 5, 6, 7, 8],
        "PFWF38" => vec![3, 4, 5, 6, 7, 8],
        _ => return None,
    })
}

fn parse_outlook_areas(text: &str, product_days: &[u8]) -> Vec<AttributedArea> {
    let lines: Vec<&str> = text.lines().collect();
    let mut areas = Vec::new();
    let mut category = None::<String>;
    let mut section_days = product_days.to_vec();
    let mut index = 0;

    while index < lines.len() {
        let line = lines[index].trim();
        if line.is_empty() || line == "&&" {
            index += 1;
            continue;
        }
        if let Some(captures) = CATEGORY_RE.captures(line) {
            if let Some(name) = captures.name("name") {
                let normalized = name.as_str().trim().to_ascii_uppercase();
                if normalized != "CONT" {
                    category = Some(normalized);
                }
            }
            index += 1;
            continue;
        }
        if let Some(captures) = SECTION_DAY_RE.captures(line) {
            if let Some(days) = capture_day_range(&captures) {
                let allowed: Vec<u8> = days
                    .into_iter()
                    .filter(|day| product_days.contains(day))
                    .collect();
                if !allowed.is_empty() {
                    section_days = allowed;
                }
            }
            index += 1;
            continue;
        }
        let Some(current_category) = category.clone() else {
            index += 1;
            continue;
        };
        let Some((marker_days, threshold, remainder)) =
            parse_area_start_line(line, &current_category)
        else {
            index += 1;
            continue;
        };

        let mut raw_tokens = extract_coordinate_tokens(remainder);
        index += 1;
        while index < lines.len() {
            let next = lines[index].trim();
            if next.is_empty()
                || next == "&&"
                || CATEGORY_RE.is_match(next)
                || SECTION_DAY_RE.is_match(next)
                || line_starts_area(next)
            {
                break;
            }
            let Some(next_tokens) = coordinate_only_tokens(next) else {
                break;
            };
            raw_tokens.extend(next_tokens);
            index += 1;
        }

        let target_days = marker_days
            .unwrap_or_else(|| section_days.clone())
            .into_iter()
            .filter(|day| product_days.contains(day))
            .collect::<Vec<_>>();
        if target_days.is_empty() {
            continue;
        }
        // Keep reconstruction provenance per ring even when a threshold has several contours.
        let (polygons, boundary_closures) = parse_polygon_tokens(&raw_tokens);
        areas.push(AttributedArea {
            days: target_days,
            area: SpcOutlookArea {
                category: current_category,
                threshold,
                polygons,
                boundary_closures,
            },
        });
    }

    areas
}

fn parse_area_start_line<'a>(
    line: &'a str,
    category: &str,
) -> Option<(Option<Vec<u8>>, String, &'a str)> {
    let mut rest = line.trim_start();
    let mut marker_days = None;
    if let Some(captures) = DAY_MARKER_RE.captures(rest) {
        marker_days = capture_day_range(&captures);
        if let Some(matched) = captures.get(0) {
            rest = rest[matched.end()..].trim_start();
        }
    }

    let mut threshold = None;
    if let Some(captures) = THRESHOLD_RE.captures(rest) {
        let token = captures.name("threshold")?.as_str();
        threshold = Some(normalize_threshold(token)?);
        let matched = captures.get(0)?;
        rest = rest[matched.end()..].trim_start();
    }

    if marker_days.is_none() && threshold.is_none() {
        return None;
    }
    let threshold = threshold.unwrap_or_else(|| fallback_threshold(category));
    Some((marker_days, threshold, rest))
}

fn line_starts_area(line: &str) -> bool {
    let trimmed = line.trim_start();
    DAY_MARKER_RE.is_match(trimmed) || THRESHOLD_RE.is_match(trimmed)
}

fn capture_day_range(captures: &regex::Captures<'_>) -> Option<Vec<u8>> {
    let start: u8 = captures.name("start")?.as_str().parse().ok()?;
    let end: u8 = captures
        .name("end")
        .and_then(|value| value.as_str().parse().ok())
        .unwrap_or(start);
    if start == 0 || end < start || end > 8 {
        return None;
    }
    Some((start..=end).collect())
}

fn normalize_threshold(token: &str) -> Option<String> {
    let upper = token.trim().to_ascii_uppercase();
    if let Ok(value) = upper.parse::<f64>() {
        if value > 0.0 && value <= 1.0 {
            return Some(format!("{value:.2}"));
        }
        return None;
    }
    matches!(
        upper.as_str(),
        "TSTM"
            | "MRGL"
            | "SLGT"
            | "ENH"
            | "MDT"
            | "HIGH"
            | "SIGN"
            | "ELEV"
            | "CRIT"
            | "CRITICAL"
            | "EXTM"
            | "IDRT"
            | "SDRT"
            | "CIG1"
            | "CIG2"
            | "CIG3"
    )
    .then_some(upper)
}

fn fallback_threshold(category: &str) -> String {
    if category.contains("CRITICAL") {
        "CRITICAL".to_string()
    } else if category.contains("ANY SEVERE") {
        "ANY SEVERE".to_string()
    } else if category.contains("CATEGORICAL") {
        "CATEGORICAL".to_string()
    } else {
        category.to_string()
    }
}

fn extract_coordinate_tokens(line: &str) -> Vec<String> {
    line.split_whitespace()
        .filter(|token| is_packed_token(token))
        .map(str::to_string)
        .collect()
}

fn coordinate_only_tokens(line: &str) -> Option<Vec<String>> {
    let mut tokens = Vec::new();
    for token in line.split_whitespace() {
        if is_packed_token(token) {
            tokens.push(token.to_string());
        } else {
            return None;
        }
    }
    (!tokens.is_empty()).then_some(tokens)
}

fn is_packed_token(token: &str) -> bool {
    token == "99999999" || (token.len() == 8 && token.chars().all(|ch| ch.is_ascii_digit()))
}

/// Decode separate paths without joining disjoint areas with straight chords.
fn parse_polygon_tokens(raw_tokens: &[String]) -> (Vec<LatLonPolygon>, Vec<usize>) {
    // A clipped path can produce several disconnected rings.
    let mut polygons = Vec::new();
    // Directly supplied rings do not need this annotation.
    let mut boundary_closures = Vec::new();
    for tokens in raw_tokens.split(|token| token == "99999999") {
        let Some(points) = decode_path(tokens) else {
            continue;
        };
        if points.first() != points.last() {
            for polygon in super::outlook_geometry::forecast_polygons(&points) {
                boundary_closures.push(polygons.len());
                polygons.push(polygon);
            }
        } else if !polygon_is_degenerate(&points) && !polygon_self_intersects(&points) {
            polygons.push(LatLonPolygon {
                wkt: format_polygon_wkt(&points),
                points,
            });
        }
    }
    (polygons, boundary_closures)
}

/// A truncated token invalidates the entire path.
fn decode_path(tokens: &[String]) -> Option<Vec<(f64, f64)>> {
    if tokens.len() < 3 {
        return None;
    }
    // Packed tokens use latitude followed by western longitude.
    let mut points = Vec::with_capacity(tokens.len());
    for token in tokens {
        if token.len() != 8 || !token.chars().all(|ch| ch.is_ascii_digit()) {
            return None;
        }
        let lat = token[..4].parse::<f64>().ok()? / 100.0;
        let lon_magnitude = token[4..].parse::<f64>().ok()? / 100.0;
        let lon = decode_packed_longitude(lon_magnitude, LongitudeHemisphere::West)?;
        if !valid_geo_coordinate(lat, lon) {
            return None;
        }
        points.push((lat, lon));
    }
    Some(points)
}

fn format_polygon_wkt(points: &[(f64, f64)]) -> String {
    let mut wkt = String::from("POLYGON((");
    for (index, (lat, lon)) in points.iter().enumerate() {
        if index > 0 {
            wkt.push_str(", ");
        }
        wkt.push_str(&format!("{lon:.6} {lat:.6}"));
    }
    wkt.push_str("))");
    wkt
}

static VALID_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?im)^VALID TIME\s+(?P<from>\d{6}Z)\s*-\s*(?P<to>\d{6}Z)\s*$")
        .expect("valid spc valid regex")
});

static CATEGORY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\.\.\.\s*(?P<name>[A-Za-z][A-Za-z0-9 /-]*?)\s*\.\.\.$")
        .expect("valid spc category regex")
});

static SECTION_DAY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\bOUTLOOK\s+POINTS\s+DAY\s+(?P<start>[1-8])(?:\s*-\s*(?P<end>[1-8]))?\b")
        .expect("valid spc section day regex")
});

static DAY_MARKER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^D(?P<start>[1-8])(?:\s*-\s*(?P<end>[1-8]))?\b")
        .expect("valid spc day marker regex")
});

static THRESHOLD_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(?P<threshold>[0-9]+\.[0-9]{2}|TSTM|MRGL|SLGT|ENH|MDT|HIGH|SIGN|ELEV|CRIT|CRITICAL|EXTM|IDRT|SDRT|CIG1|CIG2|CIG3)\b",
    )
    .expect("valid spc threshold regex")
});

#[cfg(test)]
mod tests {
    use super::{SpcOutlookFormat, SpcOutlookKind};
    fn parse_spc_outlook_bulletin(
        text: &str,
        afos: Option<&str>,
    ) -> Option<super::SpcOutlookBulletin> {
        super::parse_spc_outlook_bulletin(text, afos, "2026-03-05T00:00:00Z".parse().unwrap())
    }

    #[test]
    fn parses_convective_points_product_with_western_longitude_recovery() {
        let text = "\
VALID TIME 071300Z - 081200Z

... TORNADO ...

0.02 39419768 39819865 40749901 39419768
&&

... CATEGORICAL ...

MRGL 49061987 48451952 47761927 49061987";
        let bulletin =
            parse_spc_outlook_bulletin(text, Some("PTSDY1")).expect("spc outlook bulletin");
        assert_eq!(bulletin.product_kind, SpcOutlookKind::Convective);
        assert_eq!(bulletin.format, SpcOutlookFormat::Points);
        assert_eq!(bulletin.days.len(), 1);
        assert_eq!(bulletin.days[0].outlooks.len(), 2);
        assert_eq!(bulletin.days[0].outlooks[0].polygons.len(), 1);
        let polygon = &bulletin.days[0].outlooks[1].polygons[0];
        assert_eq!(polygon.points[0], (49.06, -119.87));
        assert_eq!(polygon.points[1], (48.45, -119.52));
        assert_eq!(polygon.points[2], (47.76, -119.27));
    }

    #[test]
    fn parses_multi_day_product_ids_without_cloning_day_areas() {
        let text = "\
VALID TIME 091200Z - 141200Z

SEVERE WEATHER OUTLOOK POINTS DAY 4

... ANY SEVERE ...

0.15 42969611 43879445 44169264 42969611
&&

SEVERE WEATHER OUTLOOK POINTS DAY 5

... ANY SEVERE ...

0.15 32229014 31919171 31969289 32229014
&&
";
        let bulletin =
            parse_spc_outlook_bulletin(text, Some("PTSD48")).expect("spc outlook bulletin");
        assert_eq!(
            bulletin.days.iter().map(|day| day.day).collect::<Vec<_>>(),
            vec![4, 5, 6, 7, 8]
        );
        assert_eq!(bulletin.days[0].outlooks.len(), 1);
        assert_eq!(bulletin.days[1].outlooks.len(), 1);
        assert!(bulletin.days[2].outlooks.is_empty());
        assert_eq!(
            bulletin.days[0].outlooks[0].polygons[0].points[0],
            (42.96, -96.11)
        );
        assert_eq!(
            bulletin.days[1].outlooks[0].polygons[0].points[0],
            (32.22, -90.14)
        );
        for day in &bulletin.days {
            assert_eq!(
                day.valid_from.unwrap().format("%d%H%MZ").to_string(),
                format!("{:02}1200Z", day.day + 5)
            );
            assert_eq!(
                day.valid_to.unwrap().format("%d%H%MZ").to_string(),
                format!("{:02}1200Z", day.day + 6)
            );
        }
    }

    #[test]
    fn parses_old_day_markers_and_separated_areas() {
        let text = "\
VALID TIME 041200Z - 091200Z

SEVERE WEATHER OUTLOOK POINTS DAY 4-8

... ANY SEVERE ...

D4 29618978 29419135 29289452 29618978
D5 32228915 34028728 35668533 32228915 99999999 33000000 34010100 35000000 33000000
&&
";
        let bulletin =
            parse_spc_outlook_bulletin(text, Some("PTSD48")).expect("spc outlook bulletin");
        assert_eq!(bulletin.days[0].outlooks.len(), 1);
        assert_eq!(bulletin.days[0].outlooks[0].polygons.len(), 1);
        assert_eq!(bulletin.days[1].outlooks.len(), 1);
        assert_eq!(bulletin.days[1].outlooks[0].polygons.len(), 2);
        assert!(bulletin.days[2].outlooks.is_empty());
    }

    #[test]
    fn parses_fire_weather_day_markers_and_critical_threshold() {
        let text = "\
VALID TIME 031200Z - 091200Z

FIRE WEATHER OUTLOOK POINTS DAY 3-8

... CRITICAL FIRE WEATHER AREA ...

D3 34170766 34640819 35160836 34170766
D6 31621208 33540936 34550973 31621208
D4-5 33970945 35120901 35830728 33970945
&&
";
        let bulletin =
            parse_spc_outlook_bulletin(text, Some("PFWF38")).expect("spc outlook bulletin");
        assert_eq!(bulletin.product_kind, SpcOutlookKind::FireWeather);
        assert_eq!(bulletin.days.len(), 6);
        assert_eq!(bulletin.days[0].outlooks[0].threshold, "CRITICAL");
        assert_eq!(bulletin.days[1].outlooks[0].threshold, "CRITICAL");
        assert_eq!(bulletin.days[2].outlooks[0].threshold, "CRITICAL");
        assert_eq!(bulletin.days[3].outlooks[0].threshold, "CRITICAL");
        assert_eq!(
            bulletin.days[0].outlooks[0].polygons[0].points[0],
            (34.17, -107.66)
        );
        assert_eq!(
            bulletin.days[2].outlooks[0].polygons[0].points[0],
            (33.97, -109.45)
        );
        assert!(bulletin.days[4].outlooks.is_empty());
    }

    #[test]
    fn recognizes_sign_threshold_and_rejects_implausible_thresholds() {
        let text = "\
VALID TIME 011200Z - 021200Z

... ANY SEVERE ...

SIGN 30290136 30730158 31570157 30290136
9.99 31000000 31100000 32000000 31000000
&&
";
        let bulletin =
            parse_spc_outlook_bulletin(text, Some("PTSDY2")).expect("spc outlook bulletin");
        assert_eq!(bulletin.days[0].outlooks.len(), 1);
        assert_eq!(bulletin.days[0].outlooks[0].threshold, "SIGN");
    }

    #[test]
    fn reconstructs_coastal_paths_but_rejects_degenerate_and_invalid_polygons() {
        let text = "\
VALID TIME 111200Z - 121200Z

... ANY SEVERE ...

D4 31157884 31158198 31138344 31508575 32588739 35008750 36328508 37038175 38187866 37447384
0.15 40000000 41000000 42000000 40000000
0.15 99000000 96000000 98000000 99000000
0.15 43000000 95000000 44000000 96000000 43000000
&&
";
        let bulletin =
            parse_spc_outlook_bulletin(text, Some("PTSD48")).expect("spc outlook bulletin");
        assert_eq!(bulletin.days[0].outlooks.len(), 4);
        assert!(!bulletin.days[0].outlooks[0].boundary_closures.is_empty());
        for area in &bulletin.days[0].outlooks[1..] {
            assert!(area.polygons.is_empty(), "area={area:?}");
        }
    }

    #[test]
    fn parses_areal_outline_without_point_geometry() {
        let text = "\
DAY 1 CONVECTIVE OUTLOOK AREAL OUTLINE
VALID TIME 071300Z - 081200Z

... TORNADO ...

&&
";
        let bulletin =
            parse_spc_outlook_bulletin(text, Some("PTSDY1")).expect("spc areal outline bulletin");

        assert_eq!(bulletin.format, SpcOutlookFormat::ArealOutline);
        assert_eq!(bulletin.days.len(), 1);
        assert!(bulletin.days[0].outlooks.is_empty());
    }

    #[test]
    fn parses_real_ptsd48_and_pfwf38_fixtures() {
        let ptsd48 =
            include_str!("../../tests/fixtures/products/specialized/spc_outlook/SPCPTS-PTSD48.txt");
        let bulletin = parse_spc_outlook_bulletin(ptsd48, Some("PTSD48"))
            .expect("PTSD48 fixture should parse");
        assert_eq!(bulletin.days[0].outlooks.len(), 1);
        assert!(bulletin.days[1].outlooks.is_empty());
        assert!(bulletin.days[2].outlooks.is_empty());
        assert_eq!(
            bulletin.days[0].outlooks[0].polygons[0].points[0],
            (42.96, -96.11)
        );

        let crosses = include_str!(
            "../../tests/fixtures/products/specialized/spc_outlook/SPCPTS-PTSD48_crosses.txt"
        );
        let crossed = parse_spc_outlook_bulletin(crosses, Some("PTSD48"))
            .expect("PTSD48 crosses fixture should parse");
        assert_eq!(crossed.days[0].outlooks.len(), 1);
        assert_eq!(crossed.days[1].outlooks.len(), 1);
        assert!(crossed.days[2].outlooks.is_empty());

        let pfwf38 =
            include_str!("../../tests/fixtures/products/specialized/spc_outlook/SPCPTS-PFWF38.txt");
        let fire = parse_spc_outlook_bulletin(pfwf38, Some("PFWF38"))
            .expect("PFWF38 fixture should parse");
        assert_eq!(fire.days[0].outlooks.len(), 1);
        assert_eq!(fire.days[1].outlooks.len(), 1);
        assert_eq!(fire.days[2].outlooks.len(), 1);
        assert_eq!(fire.days[3].outlooks.len(), 1);
        assert!(fire.days[4].outlooks.is_empty());
        assert_eq!(
            fire.days[0].outlooks[0].polygons[0].points[0],
            (34.17, -107.66)
        );

        let legacy = include_str!(
            "../../tests/fixtures/products/specialized/spc_outlook/SPCPTS-PTSD48_pre2015.txt"
        );
        let legacy =
            parse_spc_outlook_bulletin(legacy, Some("PTSD48")).expect("legacy PTSD48 parses");
        assert_eq!(legacy.days[0].outlooks.len(), 1);
        assert_eq!(legacy.days[1].outlooks.len(), 1);
        assert!(legacy.days[2].outlooks.is_empty());
        assert_eq!(
            legacy.days[0].outlooks[0].polygons[0].points[0],
            (29.61, -89.78)
        );

        let nullgeom = include_str!(
            "../../tests/fixtures/products/specialized/spc_outlook/SPCPTS-PTSD48_nullgeom.txt"
        );
        let nullgeom =
            parse_spc_outlook_bulletin(nullgeom, Some("PTSD48")).expect("nullgeom PTSD48 parses");
        assert_eq!(nullgeom.days[0].outlooks.len(), 1);
        assert!(!nullgeom.days[0].outlooks[0].boundary_closures.is_empty());

        let day1 = parse_spc_outlook_bulletin(
            include_str!(
                "../../tests/fixtures/products/specialized/spc_outlook/SPCPTS-PTSDY1_190907.txt"
            ),
            Some("PTSDY1"),
        )
        .unwrap();
        let washington = day1.days[0]
            .outlooks
            .iter()
            .find(|a| a.threshold == "MRGL" && !a.boundary_closures.is_empty())
            .unwrap();
        let ring = &washington.polygons[0].points;
        assert!(crate::point_in_polygon(
            crate::GeoPoint {
                lat: 48.0,
                lon: -120.5
            },
            ring
        ));
        assert!(!crate::point_in_polygon(
            crate::GeoPoint {
                lat: 44.0,
                lon: -93.0
            },
            ring
        ));

        let month = include_str!(
            "../../tests/fixtures/products/specialized/spc_outlook/SPCPTS-PTSDY2_month.txt"
        );
        let month = parse_spc_outlook_bulletin(month, Some("PTSDY2"))
            .expect("month-rollover PTSDY2 parses");
        assert!(
            month.days[0]
                .outlooks
                .iter()
                .any(|area| area.threshold == "SIGN" && !area.polygons.is_empty())
        );
        assert_eq!(
            month.days[0].valid_from.unwrap().to_rfc3339(),
            "2026-03-01T12:00:00+00:00"
        );
        assert_eq!(
            month.days[0].valid_to.unwrap().to_rfc3339(),
            "2026-03-02T12:00:00+00:00"
        );
    }
}
