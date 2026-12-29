//! Parsing for SPC convective and fire weather outlook point products.

use crate::geo::{LongitudeHemisphere, decode_packed_longitude, valid_geo_coordinate};
use crate::{LatLonPolygon, ProductParseIssue};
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
    /// True if conflicting contours limited this threshold to their shared region.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub partial_boundary: bool,
}

/// Parsed area with its resolved product day attribution.
#[derive(Clone)]
struct AttributedArea {
    days: Vec<u8>,
    /// Directed source fragments, including repeated threshold blocks.
    tokens: Vec<String>,
    /// Weather hazard for these contours.
    category: String,
    /// Intensity or probability shared by the paths.
    threshold: String,
}

pub(crate) fn parse_spc_outlook_bulletin(
    text: &str,
    afos: Option<&str>,
    reference: DateTime<Utc>,
) -> Option<(SpcOutlookBulletin, Vec<ProductParseIssue>)> {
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

    // Report day conflicts even in areal outlines that do not require polygons.
    let mut issues = Vec::new();
    // Area claims depend on the most recent section and the product day range.
    let areas = parse_outlook_areas(&compact, &product_days, &mut issues);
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
    for target in &mut days {
        // Join repeated blocks of one risk only within their actual forecast day.
        let mut groups: Vec<AttributedArea> = Vec::new();
        for area in areas.iter().filter(|a| a.days.contains(&target.day)) {
            if let Some(group) = groups
                .iter_mut()
                .find(|g| g.threshold == area.threshold && g.category == area.category)
            {
                group.tokens.push("99999999".into());
                group.tokens.extend_from_slice(&area.tokens);
            } else {
                groups.push(area.clone());
            }
        }
        for group in groups {
            // Keep reconstructed provenance separate from closed wire rings.
            let ((polygons, boundary_closures), partial_boundary) = parse_polygon_tokens(&group);
            target.outlooks.push(SpcOutlookArea {
                category: group.category,
                threshold: group.threshold,
                polygons,
                boundary_closures,
                partial_boundary,
            });
        }
        // SIGN is a ten-percent significant hazard, a subset of the matching five-percent envelope.
        for index in 0..target.outlooks.len() {
            // Compare only areas for the same hazard and forecast day.
            let significant = &target.outlooks[index];
            if significant.threshold != "SIGN" {
                continue;
            }
            // Missing parent geometry cannot establish a contradiction.
            if let Some(parent) = target.outlooks.iter().find(|a| {
                a.category == significant.category
                    && a.threshold == "0.05"
                    && !a.polygons.is_empty()
            }) && contour_area(significant) > contour_area(parent)
            {
                target.outlooks[index].polygons.clear();
                target.outlooks[index].boundary_closures.clear();
            }
        }
    }

    if days.iter().all(|day| day.outlooks.is_empty())
        && !matches!(format, SpcOutlookFormat::ArealOutline)
    {
        return None;
    }

    Some((
        SpcOutlookBulletin {
            product_kind,
            format,
            days,
            raw: compact,
        },
        issues,
    ))
}

/// Compare planar coverage only for nested forecasts on the same domain.
fn contour_area(area: &SpcOutlookArea) -> f64 {
    area.polygons
        .iter()
        .map(|p| {
            p.points
                .windows(2)
                .map(|e| e[0].1 * e[1].0 - e[0].0 * e[1].1)
                .sum::<f64>()
                .abs()
                * 0.5
        })
        .sum()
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

/// Bind contours to their declared days without substituting a default for a damaged marker.
fn parse_outlook_areas(
    text: &str,
    product_days: &[u8],
    issues: &mut Vec<ProductParseIssue>,
) -> Vec<AttributedArea> {
    // Identify the conflicting declaration rather than every dependent coordinate.
    let reject = |line: &str| {
        ProductParseIssue::new(
            "spc_parse",
            "invalid_spc_day",
            "Outlook day range is invalid or conflicts with the product.",
            Some(line.to_owned()),
        )
    };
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
            // Invalid or disjoint headers cancel the preceding section scope.
            section_days = capture_day_range(&captures)
                .filter(|days| days.iter().all(|day| product_days.contains(day)))
                .unwrap_or_default();
            if section_days.is_empty() {
                issues.push(reject(line));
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

        // An explicit day overrides a previous section in older multiday lists.
        let target_days = if let Some(days) = marker_days {
            if days.is_empty() || !days.iter().all(|day| product_days.contains(day)) {
                issues.push(reject(line));
                continue;
            }
            days
        } else if section_days.is_empty() {
            continue;
        } else {
            section_days.clone()
        };
        areas.push(AttributedArea {
            days: target_days,
            tokens: raw_tokens,
            category: current_category,
            threshold,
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
        marker_days = Some(capture_day_range(&captures).unwrap_or_default());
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
        .map_or(Some(start), |value| value.as_str().parse().ok())?;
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

/// Retain malformed tokens so decoding rejects a truncated path instead of bridging it.
fn extract_coordinate_tokens(line: &str) -> Vec<String> {
    line.split_whitespace().map(str::to_owned).collect()
}

/// A numeric continuation must be validated in full by the path decoder.
fn coordinate_only_tokens(line: &str) -> Option<Vec<String>> {
    line.as_bytes()
        .first()?
        .is_ascii_digit()
        .then(|| extract_coordinate_tokens(line))
}

/// Decode separate paths without joining disjoint areas with straight chords.
fn parse_polygon_tokens(group: &AttributedArea) -> ((Vec<LatLonPolygon>, Vec<usize>), bool) {
    // Reject malformed coordinates before considering any reconstruction.
    let Some(paths) = group
        .tokens
        .split(|token| token == "99999999")
        .filter(|s| !s.is_empty())
        .map(decode_path)
        .collect::<Option<Vec<_>>>()
    else {
        return Default::default();
    };
    // Only a two-part TSTM group can use the conservative overlap check below.
    if group.threshold == "TSTM"
        && let [first, second] = paths.as_slice()
        && (first.len() == 2) != (second.len() == 2)
        && first.first() != first.last()
        && second.first() != second.last()
    {
        if let Some(complete) = super::outlook_geometry::forecast_polygons(paths.clone()) {
            return (complete, false);
        }
        // Nested right-hand regions do not alternate on the perimeter. Use only
        // their common region, independently of which path was listed first.
        if let Some(a) = super::outlook_geometry::forecast_polygons(vec![first.clone()])
            && let Some(b) = super::outlook_geometry::forecast_polygons(vec![second.clone()])
            && let ([left], [right]) = (a.0.as_slice(), b.0.as_slice())
        {
            // Both clips round independently to six decimals along their shared coast.
            let covers = |outer: &LatLonPolygon, inner: &LatLonPolygon| {
                // Both rings use the same geographic axes.
                let shape = |p: &LatLonPolygon| {
                    geo::Polygon::new(geo::LineString::from(p.points.clone()), vec![])
                };
                geo::Contains::contains(
                    &geo::Buffer::buffer(&shape(outer), 0.000002),
                    &shape(inner),
                )
            };
            if covers(right, left) {
                return (a, true);
            }
            if covers(left, right) {
                return (b, true);
            }
        }
        return Default::default();
    }
    (
        super::outlook_geometry::forecast_polygons(paths).unwrap_or_default(),
        false,
    )
}

/// A truncated token invalidates the entire path.
fn decode_path(tokens: &[String]) -> Option<Vec<(f64, f64)>> {
    if tokens.len() < 2 {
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

static VALID_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?im)^VALID TIME\s+(?P<from>\d{6}Z)\s*-\s*(?P<to>\d{6}Z)\s*$")
        .expect("valid spc valid regex")
});

static CATEGORY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\.\.\.\s*(?P<name>[A-Za-z][A-Za-z0-9 /-]*?)\s*\.\.\.$")
        .expect("valid spc category regex")
});

static SECTION_DAY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\bOUTLOOK\s+POINTS\s+DAY\s+(?P<start>[0-9]+)(?:\s*-\s*(?P<end>[0-9]+))?\b")
        .expect("valid spc section day regex")
});

static DAY_MARKER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^D(?P<start>[0-9]+)(?:\s*-\s*(?P<end>[0-9]+))?\b")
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
            .map(|(bulletin, _)| bulletin)
    }

    #[test]
    fn redundant_short_cut_does_not_erase_the_atlantic_thunderstorm_area() {
        let source = "VALID TIME 280100Z - 281200Z\n... CATEGORICAL ...\nTSTM 33147837 34337802 35797736 37497610 38957411";
        let base = parse_spc_outlook_bulletin(source, Some("PTSDY1")).unwrap();
        let original = parse_spc_outlook_bulletin(
            &format!("{source} 99999999 25927956 24028149"),
            Some("PTSDY1"),
        )
        .unwrap();
        let area = &original.days[0].outlooks[0];
        assert_eq!(area.polygons.len(), 1);
        assert_eq!(area.polygons, base.days[0].outlooks[0].polygons);
        assert!(area.partial_boundary);
        assert!(
            area.polygons[0]
                .points
                .iter()
                .all(|&(lat, lon)| lat > 32. && lat < 40. && lon > -80.)
        );
        let coast = "33147837 34337802 35797736 37497610 38957411";
        for cut in ["25927956 24028149", "35007720 36507630"] {
            for pair in [
                format!("{cut} 99999999 {coast}"),
                format!("{coast} 99999999 {cut}"),
            ] {
                let message = source.replace(coast, &pair);
                let parsed = parse_spc_outlook_bulletin(&message, Some("PTSDY1")).unwrap();
                let overlap = &parsed.days[0].outlooks[0];
                assert!(overlap.partial_boundary, "{pair}");
                assert_eq!(overlap.polygons.len(), 1);
                if cut.starts_with("35") {
                    assert!(
                        overlap.polygons[0]
                            .points
                            .iter()
                            .all(|&(lat, lon)| lat > 34.0 && lat < 38.0 && lon > -78.0)
                    );
                } else {
                    assert_eq!(overlap.polygons, area.polygons);
                }
            }
        }
        let damaged = parse_spc_outlook_bulletin(
            &format!("{source} 99999999 25927956 99998149"),
            Some("PTSDY1"),
        )
        .unwrap();
        assert!(damaged.days[0].outlooks[0].polygons.is_empty());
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
        // Repeated malformed 0.15 blocks describe one unusable threshold.
        assert_eq!(bulletin.days[0].outlooks.len(), 2);
        assert!(!bulletin.days[0].outlooks[0].boundary_closures.is_empty());
        for area in &bulletin.days[0].outlooks[1..] {
            assert!(area.polygons.is_empty(), "area={area:?}");
        }
    }

    #[test]
    fn invalid_day_claims_never_inherit_the_product_range() {
        for marker in ["D8-4 0.15", "D4-9 0.15", "OUTLOOK POINTS DAY 8-4\n0.15"] {
            let text = format!("... ANY SEVERE ...\n{marker} 29618978 29419135 29289452 29618978");
            let mut issues = Vec::new();
            assert!(
                super::parse_outlook_areas(&text, &[4, 5, 6, 7, 8], &mut issues).is_empty(),
                "{marker}"
            );
            assert_eq!(issues[0].code, "invalid_spc_day");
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
}
