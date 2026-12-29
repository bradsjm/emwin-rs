//! Event-oriented VTEC body modeling.
//!
//! VTEC-bearing generic products are modeled as ordered source segments so the
//! recovered VTEC, UGC, geography, and ancillary fields stay correlated.

use crate::body::CapMetadata;
use crate::body::enrich::ParsedPolygon;
use crate::body::latlon::parse_latlon_polygons_for_office_with_issues;
use crate::body::time_mot_loc::parse_time_mot_loc_entries_for_office_with_issues;
use crate::body::vtec::has_vtec_candidate;
use crate::{
    GeoPoint, HvtecCode, LatLonPolygon, ProductParseIssue, TimeMotLocEntry, UgcSection, VtecCode,
    WindHailEntry, parse_hvtec_codes_with_issues, parse_vtec_codes_with_issues,
    parse_wind_hail_entries_with_issues, polygon_bounds,
};
use chrono::{DateTime, Utc};
use serde::Serialize;
use std::collections::BTreeSet;

/// Official identity from a local tropical cyclone advisory.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Cyclone {
    /// Basin, sequence number and season.
    pub id: String,
    /// Name printed before the advisory heading.
    pub name: String,
}

/// Require one advisory and its issuing line before the first segment.
pub(super) fn cyclone_header(text: &str) -> Option<Cyclone> {
    // Accept only the structured local statement, not mentions in the forecast.
    let mut header = text
        .lines()
        .map(str::trim)
        .take_while(|s| !is_ugc_start(s) && !has_vtec_candidate(s));
    // Reject a second header even if its storm name agrees.
    let mut cyclone = None;
    while let Some(line) = header.next() {
        let Some((name, number)) =
            line.split_once(" Local Watch/Warning Statement/Advisory Number ")
        else {
            continue;
        };
        if cyclone.is_some()
            || number.parse::<u32>().is_err()
            || name.is_empty()
            || !name
                .chars()
                .all(|c| c.is_ascii_alphabetic() || matches!(c, ' ' | '-'))
        {
            return None;
        }
        // Only the terminal token of the immediately following NWS line qualifies.
        let id = header
            .next()?
            .strip_prefix("National Weather Service ")?
            .split_whitespace()
            .last()?;
        if id.len() != 8
            || !matches!(id.get(..2), Some("AL" | "EP" | "CP"))
            || !id[2..].bytes().all(|b| b.is_ascii_digit())
            || &id[2..4] == "00"
            || &id[4..] == "0000"
        {
            return None;
        }
        cyclone = Some(Cyclone {
            id: id.into(),
            name: name.into(),
        });
    }
    cyclone
}

/// Attach unambiguous tags to an operational warning within one segment.
fn warning_evidence(codes: &mut [VtecCode], segment: &str) {
    // Match declarations at the start, never prose that quotes or negates one.
    static DECLARATION: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"^(?:\.\.\.|THIS IS A |\* AT [0-9]{3,4} [AP]M [A-Z]{3}\.\.\.)?(TORNADO|FLASH FLOOD) EMERGENCY FOR \S").unwrap_or_else(|_| unreachable!())
    });
    for (phenomenon, label) in [
        ("TO", "TORNADO"),
        ("FF", "FLASH FLOOD"),
        ("SV", "THUNDERSTORM"),
    ] {
        // A tag without an ETN cannot disambiguate two simultaneous warnings.
        let mut matches = codes.iter_mut().filter(|c| {
            c.status == 'O'
                && c.significance == 'W'
                && c.phenomena == phenomenon
                && matches!(
                    c.action.as_str(),
                    "NEW" | "CON" | "EXT" | "EXA" | "EXB" | "COR"
                )
        });
        let Some(code) = matches.next() else { continue };
        if matches.next().is_some() {
            continue;
        }
        // Require a complete, consistent damage tag.
        let prefix = format!("{label} DAMAGE THREAT...");
        // Normalize ASCII case without joining lines.
        let upper = segment.to_ascii_uppercase();
        // Multiple conflicting levels give no reliable damage reading.
        let tags = upper
            .lines()
            .filter_map(|line| line.trim().strip_prefix(&prefix))
            .collect::<BTreeSet<_>>();
        if tags.len() == 1
            && let Some(&level @ ("CATASTROPHIC" | "DESTRUCTIVE" | "CONSIDERABLE" | "SIGNIFICANT")) =
                tags.first()
        {
            code.damage_threat = Some(level.into());
        }
        if phenomenon != "SV" {
            if upper.lines().any(|line| {
                DECLARATION
                    .captures(line.trim())
                    .is_some_and(|m| &m[1] == label)
            }) {
                code.emergency = Some(true);
            } else if matches!(
                code.damage_threat.as_deref(),
                Some("SIGNIFICANT" | "CONSIDERABLE")
            ) {
                code.emergency = Some(false);
            }
        }
    }
}

/// Event-oriented body for VTEC-bearing generic products.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct VtecEventBody {
    /// Named storm shared by the operational segments of a TCV product.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cyclone: Option<Cyclone>,
    pub segments: Vec<VtecEventSegment>,
    /// Retained CAP envelope metadata when the source body was CAP XML.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub cap: Option<CapMetadata>,
}

/// Source segment containing one or more correlated VTEC events.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct VtecEventSegment {
    pub segment_index: usize,
    pub vtec: Vec<VtecCode>,
    pub ugc_sections: Vec<UgcSection>,
    pub hvtec: Vec<HvtecCode>,
    pub polygons: Vec<LatLonPolygon>,
    pub time_mot_loc: Vec<TimeMotLocEntry>,
    pub wind_hail: Vec<WindHailEntry>,
}

pub(crate) fn validate_vtec_event_segments(
    segments: &[VtecEventSegment],
) -> Vec<ProductParseIssue> {
    let mut issues = Vec::new();
    for segment in segments {
        issues.extend(validate_vtec_segment(
            segment,
            VtecSegmentQcContext::default(),
        ));
    }
    issues
}

pub(crate) fn parse_vtec_event_body_with_issues(
    text: &str,
    reference_time: Option<DateTime<Utc>>,
) -> (Option<VtecEventBody>, Vec<ProductParseIssue>) {
    parse_segments(text, reference_time, None)
}

/// Retain only source text that received an accepted segment index.
pub(crate) fn accepted_segment_texts(
    text: &str,
    reference_time: Option<DateTime<Utc>>,
) -> Vec<(VtecEventSegment, String)> {
    // Collect in the same order as the structured parser.
    let mut texts = Vec::new();
    // Ignore duplicate diagnostics during a read-only archive lookup.
    let (body, _) = parse_segments(text, reference_time, Some(&mut texts));
    body.into_iter()
        .flat_map(|body| body.segments)
        .zip(texts)
        .collect()
}

/// Share all acceptance decisions without retaining prose during normal ingestion.
fn parse_segments(
    text: &str,
    reference_time: Option<DateTime<Utc>>,
    mut texts: Option<&mut Vec<String>>,
) -> (Option<VtecEventBody>, Vec<ProductParseIssue>) {
    let mut segments = Vec::new();
    let mut issues = Vec::new();

    for (source_index, raw_segment) in split_vtec_segments(text).into_iter().enumerate() {
        let (mut vtec, mut segment_issues) = parse_vtec_codes_with_issues(&raw_segment);

        let mut qc_context = VtecSegmentQcContext::default();
        let ugc_sections = match reference_time {
            Some(reference_time) => {
                let (parsed, mut parse_issues) = super::ugc::parse_sections(
                    &raw_segment,
                    reference_time,
                    vtec.iter().any(|c| c.phenomena == "FW"),
                    false,
                );
                segment_issues.append(&mut parse_issues);
                parsed
            }
            None => {
                if raw_segment.lines().any(is_ugc_start) {
                    qc_context.ugc_blocked_by_missing_reference_time = true;
                    segment_issues.push(ProductParseIssue::new(
                        "ugc_parse",
                        "missing_reference_time",
                        format!(
                            "segment {source_index} could not parse UGC sections because the header timestamp could not be resolved"
                        ),
                        None,
                    ));
                }
                Vec::new()
            }
        };

        let (hvtec, mut hvtec_issues) = parse_hvtec_codes_with_issues(&raw_segment);
        segment_issues.append(&mut hvtec_issues);

        let office_hint = vtec.first().map(|code| code.office.clone());

        let (polygons, mut polygon_issues) =
            parse_latlon_polygons_for_office_with_issues(&raw_segment, office_hint.as_deref());
        segment_issues.append(&mut polygon_issues);

        let time_mot_loc = match reference_time {
            Some(reference_time) => {
                let (parsed, mut parse_issues) = parse_time_mot_loc_entries_for_office_with_issues(
                    &raw_segment,
                    reference_time,
                    office_hint.as_deref(),
                );
                segment_issues.append(&mut parse_issues);
                parsed
            }
            None => {
                if super::time_mot_loc::has_marker(&raw_segment) {
                    qc_context.time_mot_loc_blocked_by_missing_reference_time = true;
                    segment_issues.push(ProductParseIssue::new(
                        "time_mot_loc_parse",
                        "missing_reference_time",
                        format!(
                            "segment {source_index} could not parse TIME...MOT...LOC entries because the header timestamp could not be resolved"
                        ),
                        None,
                    ));
                }
                Vec::new()
            }
        };

        let (wind_hail, mut wind_hail_issues) = parse_wind_hail_entries_with_issues(&raw_segment);
        segment_issues.append(&mut wind_hail_issues);

        if vtec.is_empty() {
            issues.append(&mut segment_issues);
            continue;
        }

        warning_evidence(&mut vtec, &raw_segment);
        if let Some(texts) = texts.as_mut() {
            texts.push(raw_segment);
        }
        let segment_index = segments.len();
        let segment = VtecEventSegment {
            segment_index,
            vtec,
            ugc_sections,
            hvtec,
            polygons,
            time_mot_loc,
            wind_hail,
        };

        segment_issues.extend(validate_vtec_segment(&segment, qc_context));
        issues.append(&mut segment_issues);
        segments.push(segment);
    }

    (
        (!segments.is_empty()).then_some(VtecEventBody {
            segments,
            cyclone: None,
            cap: None,
        }),
        issues,
    )
}

fn split_vtec_segments(text: &str) -> Vec<String> {
    let normalized = text.replace('\r', "");
    let mut segments = Vec::new();
    let mut current = Vec::new();
    let mut current_has_vtec = false;
    let mut current_has_geography = false;

    for line in normalized.lines() {
        let trimmed = line.trim_end();
        if trimmed.trim() == "$$" {
            push_vtec_segment(&mut segments, &mut current);
            current_has_vtec = false;
            current_has_geography = false;
            continue;
        }

        let boundary = !current.is_empty()
            && current_has_vtec
            && (is_ugc_start(trimmed) || (line_has_vtec(trimmed) && current_has_geography));
        if boundary {
            push_vtec_segment(&mut segments, &mut current);
            current_has_vtec = false;
            current_has_geography = false;
        }

        if current.is_empty() && !looks_like_event_content(trimmed) {
            continue;
        }

        if trimmed.trim().is_empty() && current.is_empty() {
            continue;
        }

        current.push(trimmed.to_string());
        current_has_vtec |= line_has_vtec(trimmed);
        current_has_geography |= line_has_geography(trimmed);
    }

    push_vtec_segment(&mut segments, &mut current);
    segments
}

fn push_vtec_segment(segments: &mut Vec<String>, current: &mut Vec<String>) {
    if current.is_empty() {
        return;
    }
    segments.push(current.join("\n"));
    current.clear();
}

fn looks_like_event_content(line: &str) -> bool {
    is_ugc_start(line)
        || line_has_vtec(line)
        || line_has_geography(line)
        || line_has_wind_hail(line)
        || !parse_hvtec_codes_with_issues(line).0.is_empty()
}

fn line_has_vtec(line: &str) -> bool {
    has_vtec_candidate(line)
}

fn line_has_geography(line: &str) -> bool {
    let upper = line.trim_start().to_ascii_uppercase();
    upper.starts_with("LAT...LON") || upper.starts_with("TIME...MOT...LOC")
}

fn line_has_wind_hail(line: &str) -> bool {
    let upper = line.trim_start().to_ascii_uppercase();
    upper.starts_with("HAILTHREAT")
        || upper.starts_with("MAXHAILSIZE")
        || upper.starts_with("WINDTHREAT")
        || upper.starts_with("MAXWINDGUST")
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct VtecSegmentQcContext {
    ugc_blocked_by_missing_reference_time: bool,
    time_mot_loc_blocked_by_missing_reference_time: bool,
}

fn validate_vtec_segment(
    segment: &VtecEventSegment,
    context: VtecSegmentQcContext,
) -> Vec<ProductParseIssue> {
    let mut issues = Vec::new();

    if segment.ugc_sections.is_empty() && !context.ugc_blocked_by_missing_reference_time {
        issues.push(ProductParseIssue::new(
            "body_qc",
            "vtec_segment_missing_ugc",
            format!(
                "segment {} parsed VTEC content but did not recover UGC sections from the source text",
                segment.segment_index
            ),
            None,
        ));
    }

    if segment.polygons.is_empty()
        && segment_has_polygon_required_ugc(segment)
        && !segment_has_marine_only_ugc(segment)
        && !segment_is_watch_only(segment)
    {
        issues.push(ProductParseIssue::new(
            "body_qc",
            "vtec_segment_missing_required_polygon",
            format!(
                "segment {} parsed VTEC content but did not recover a LAT...LON polygon from the source text",
                segment.segment_index
            ),
            None,
        ));
    }

    let duplicates = find_segment_duplicate_ugc_codes(segment);
    if !duplicates.is_empty() {
        issues.push(ProductParseIssue::new(
            "body_qc",
            "vtec_segment_duplicate_ugc_code",
            format!(
                "segment {} encountered duplicated UGC codes: {}",
                segment.segment_index,
                duplicates.join(", ")
            ),
            None,
        ));
    }

    issues
}

fn find_segment_duplicate_ugc_codes(segment: &VtecEventSegment) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut duplicates = BTreeSet::new();
    for section in &segment.ugc_sections {
        collect_duplicate_ugc_codes(&section.dispatch_areas, 'C', &mut seen, &mut duplicates);
        collect_duplicate_ugc_codes(&section.counties, 'C', &mut seen, &mut duplicates);
        collect_duplicate_ugc_codes(&section.zones, 'Z', &mut seen, &mut duplicates);
        collect_duplicate_ugc_codes(&section.fire_zones, 'F', &mut seen, &mut duplicates);
        collect_duplicate_ugc_codes(&section.marine_zones, 'M', &mut seen, &mut duplicates);
    }
    duplicates.into_iter().collect()
}

fn collect_duplicate_ugc_codes(
    groups: &std::collections::BTreeMap<String, Vec<crate::UgcArea>>,
    class_code: char,
    seen: &mut BTreeSet<String>,
    duplicates: &mut BTreeSet<String>,
) {
    for (state, areas) in groups {
        for area in areas {
            let canonical = format!("{state}{class_code}{:03}", area.id);
            if !seen.insert(canonical.clone()) {
                duplicates.insert(canonical);
            }
        }
    }
}

pub(super) fn is_ugc_start(line: &str) -> bool {
    let trimmed = line.trim_start();
    let mut chars = trimmed.chars();
    let is_prefix_match = matches!(
        (
            chars.next(),
            chars.next(),
            chars.next(),
            chars.next(),
            chars.next(),
            chars.next()
        ),
        (Some(a), Some(b), Some(class), Some(d1), Some(d2), Some(d3))
            if a.is_ascii_uppercase()
                && b.is_ascii_uppercase()
                && matches!(class, 'C' | 'Z' | 'F' | 'M')
                && d1.is_ascii_digit()
                && d2.is_ascii_digit()
                && d3.is_ascii_digit()
    );
    is_prefix_match
        && trimmed
            .as_bytes()
            .get(6)
            .is_none_or(|character| matches!(character, b'-' | b'>' | b',' | b' ' | b'\t'))
}

fn segment_has_marine_only_ugc(segment: &VtecEventSegment) -> bool {
    !segment.ugc_sections.is_empty()
        && segment.ugc_sections.iter().all(|section| {
            section.counties.is_empty()
                && section.zones.is_empty()
                && section.fire_zones.is_empty()
                && !section.marine_zones.is_empty()
        })
}

fn segment_has_polygon_required_ugc(segment: &VtecEventSegment) -> bool {
    segment
        .ugc_sections
        .iter()
        .any(|section| !section.counties.is_empty() || !section.fire_zones.is_empty())
}

fn segment_is_watch_only(segment: &VtecEventSegment) -> bool {
    !segment.vtec.is_empty() && segment.vtec.iter().all(|code| code.significance == 'A')
}

pub(crate) fn vtec_event_body_has_marine_only_ugc(body: &VtecEventBody) -> bool {
    !body.segments.is_empty() && body.segments.iter().all(segment_has_marine_only_ugc)
}

pub(crate) fn vtec_event_body_iter_location_points(
    body: &VtecEventBody,
) -> impl Iterator<Item = GeoPoint> + '_ {
    body.segments.iter().flat_map(|segment| {
        let time_mot_loc = segment
            .time_mot_loc
            .iter()
            .flat_map(|entry| entry.points.iter().map(|&(lat, lon)| GeoPoint { lat, lon }));
        let ugc = segment.ugc_sections.iter().flat_map(|section| {
            section
                .counties
                .values()
                .chain(section.zones.values())
                .chain(section.fire_zones.values())
                .chain(section.marine_zones.values())
                .flat_map(|areas| areas.iter())
                .filter_map(|area| {
                    area.lat
                        .zip(area.lon)
                        .map(|(lat, lon)| GeoPoint { lat, lon })
                })
        });
        let hvtec = segment.hvtec.iter().filter_map(|code| {
            code.location.map(|location| GeoPoint {
                lat: location.latitude,
                lon: location.longitude,
            })
        });

        time_mot_loc.chain(ugc).chain(hvtec)
    })
}

pub(crate) fn vtec_event_body_iter_polygons(
    body: &VtecEventBody,
) -> impl Iterator<Item = ParsedPolygon<'_>> + '_ {
    body.segments.iter().flat_map(|segment| {
        segment.polygons.iter().map(|polygon| ParsedPolygon {
            points: &polygon.points,
            bounds: polygon_bounds(&polygon.points),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::parse_vtec_event_body_with_issues;

    #[test]
    fn ambiguous_headers_and_invalid_basin_numbers_are_not_identities() {
        let header = "Helene Local Watch/Warning Statement/Advisory Number 15\nNational Weather Service Tallahassee FL  AL092024\n";
        assert_eq!(super::cyclone_header(header).unwrap().id, "AL092024");
        assert!(super::cyclone_header(&header.repeat(2)).is_none());
        for id in ["AL002024", "AL0920240", "AL0X2024", "XX092024", "AL0é2024"] {
            assert!(super::cyclone_header(&header.replace("AL092024", id)).is_none());
        }
    }

    #[test]
    fn evidence_stays_with_one_operational_warning() {
        let text = "/O.CON.KPAH.TO.W.0038.000000T0000Z-211211T0415Z/\n/O.CON.KPAH.FF.W.0039.000000T0000Z-211211T0415Z/\n...TORNADO EMERGENCY FOR Mayfield...\nTORNADO DAMAGE THREAT...CATASTROPHIC\n$$\n/O.CON.KPAH.TO.W.0036.000000T0000Z-211211T0415Z/\nNo tornado emergency for Mayfield\nEarlier: TORNADO EMERGENCY FOR Mayfield\nTORNADO DAMAGE THREAT...CONSIDERABLE\nTORNADO DAMAGE THREAT...CATASTROPHIC\n";
        let segments = parse_vtec_event_body_with_issues(text, None)
            .0
            .unwrap()
            .segments;
        assert_eq!(segments[0].vtec[0].emergency, Some(true));
        for v in [&segments[0].vtec[1], &segments[1].vtec[0]] {
            assert_eq!((v.emergency, v.damage_threat.as_ref()), (None, None));
        }
        for prefix in ["T.CON", "O.CAN", "O.UPG"] {
            let v = &parse_vtec_event_body_with_issues(&text.replace("O.CON", prefix), None)
                .0
                .unwrap()
                .segments[0]
                .vtec[0];
            assert_eq!((v.emergency, v.damage_threat.as_ref()), (None, None));
        }
    }
    use chrono::Utc;

    #[test]
    fn single_segment_warning_yields_one_segment() {
        let text = "NEC001-051300-\n/O.NEW.KOAX.SV.W.0001.250305T1200Z-250305T1800Z/\nLAT...LON 4143 9613 4145 9610 4140 9608 4138 9612\n";
        let (body, issues) = parse_vtec_event_body_with_issues(text, Some(Utc::now()));
        assert!(issues.is_empty());
        assert_eq!(body.expect("body").segments.len(), 1);
    }

    #[test]
    fn multi_segment_flood_product_yields_multiple_segments() {
        let text = "NCC101-051300-\n/O.NEW.KRAH.FL.W.0001.250305T1200Z-250305T1800Z/\nLAT...LON 3554 7829 3548 7834 3544 7829 3541 7833\n$$\nNCC101-051500-\n/O.CON.KRAH.FL.W.0001.250305T1800Z-250306T0200Z/\nLAT...LON 3554 7829 3548 7834 3544 7829 3541 7833\n";
        let (body, _issues) = parse_vtec_event_body_with_issues(text, Some(Utc::now()));
        assert_eq!(body.expect("body").segments.len(), 2);
    }

    #[test]
    fn segment_with_multiple_vtec_codes_keeps_both_vtec_entries() {
        let text = "/O.NEW.KOAX.SV.W.0001.250305T1200Z-250305T1800Z//O.NEW.KOAX.TO.W.0002.250305T1200Z-250305T1800Z/\nLAT...LON 4143 9613 4145 9610 4140 9608 4138 9612\n";
        let (body, _issues) = parse_vtec_event_body_with_issues(text, Some(Utc::now()));
        assert_eq!(body.expect("body").segments[0].vtec.len(), 2);
    }

    #[test]
    fn marine_only_ugc_skips_missing_polygon_issue() {
        let text = "AMZ250-051300-\n/O.NEW.KKEY.MA.W.0001.250305T1200Z-250305T1800Z/\n";
        let (_body, issues) = parse_vtec_event_body_with_issues(text, Some(Utc::now()));
        assert!(
            !issues
                .iter()
                .any(|issue| issue.code == "vtec_segment_missing_required_polygon")
        );
    }

    #[test]
    fn watch_only_segments_skip_missing_polygon_issue() {
        let text = "ALC023-025-047-120700-\n/O.CON.KWNS.TO.A.0048.000000T0000Z-260312T0700Z/\nAL\n.    ALABAMA COUNTIES INCLUDED ARE\n\nCHOCTAW CLARKE DALLAS\n";
        let (_body, issues) = parse_vtec_event_body_with_issues(text, Some(Utc::now()));
        assert!(
            !issues
                .iter()
                .any(|issue| issue.code == "vtec_segment_missing_required_polygon")
        );
    }

    #[test]
    fn missing_ugc_issue_is_emitted() {
        let text = "/O.NEW.KOAX.SV.W.0001.250305T1200Z-250305T1800Z/\nLAT...LON 4143 9613 4145 9610 4140 9608 4138 9612\n";
        let (_body, issues) = parse_vtec_event_body_with_issues(text, Some(Utc::now()));
        assert!(
            issues
                .iter()
                .any(|issue| issue.code == "vtec_segment_missing_ugc")
        );
    }

    #[test]
    fn missing_reference_time_still_keeps_vtec_segment() {
        let text = "NEC001-051300-\n/O.NEW.KOAX.SV.W.0001.250305T1200Z-250305T1800Z/\nTIME...MOT...LOC 1200Z 300DEG 25KT 4143 9613\n";
        let (body, issues) = parse_vtec_event_body_with_issues(text, None);
        assert_eq!(body.expect("body").segments.len(), 1);
        assert!(
            issues
                .iter()
                .any(|issue| issue.code == "missing_reference_time")
        );
    }

    #[test]
    fn missing_reference_time_with_ugc_does_not_emit_missing_ugc_qc() {
        let text = "NEC001-051300-\n/O.NEW.KOAX.SV.W.0001.250305T1200Z-250305T1800Z/\nLAT...LON 4143 9613 4145 9610 4140 9608 4138 9612\n";
        let (body, issues) = parse_vtec_event_body_with_issues(text, None);
        assert_eq!(body.expect("body").segments.len(), 1);
        assert!(
            issues
                .iter()
                .any(|issue| issue.code == "missing_reference_time")
        );
        assert!(
            !issues
                .iter()
                .any(|issue| issue.code == "vtec_segment_missing_ugc")
        );
    }

    #[test]
    fn missing_reference_time_without_ugc_candidate_emits_missing_ugc_qc() {
        let text = "/O.NEW.KOAX.SV.W.0001.250305T1200Z-250305T1800Z/\nLAT...LON 4143 9613 4145 9610 4140 9608 4138 9612\n";
        let (body, issues) = parse_vtec_event_body_with_issues(text, None);
        assert_eq!(body.expect("body").segments.len(), 1);
        assert!(
            !issues
                .iter()
                .any(|issue| issue.code == "missing_reference_time")
        );
        assert!(
            issues
                .iter()
                .any(|issue| issue.code == "vtec_segment_missing_ugc")
        );
    }

    #[test]
    fn duplicate_ugc_across_two_sections_in_same_segment_emits_duplicate_issue() {
        let text = "\
NCC101-051300-
NCC101-051300-
/O.NEW.KRAH.FL.W.0001.250305T1200Z-250305T1800Z/
LAT...LON 3554 7829 3548 7834 3544 7829 3541 7833
";
        let (_body, issues) = parse_vtec_event_body_with_issues(text, Some(Utc::now()));
        assert!(
            issues
                .iter()
                .any(|issue| issue.code == "vtec_segment_duplicate_ugc_code")
        );
    }

    #[test]
    fn contiguous_vtec_lines_after_single_ugc_stay_in_same_segment() {
        let text = "LEZ040-041-120800-\n/O.CON.KBUF.SC.Y.0019.000000T0000Z-260312T2100Z/\n/O.NEW.KBUF.GL.A.0006.260313T1600Z-260314T0800Z/\n";
        let (body, _issues) = parse_vtec_event_body_with_issues(text, Some(Utc::now()));
        assert_eq!(body.expect("body").segments.len(), 1);
    }

    #[test]
    fn guam_vtec_segment_uses_eastern_longitudes() {
        let text = "GUC100-250015-\n/O.NEW.PGUM.FF.W.0014.181024T2023Z-181025T0015Z/\nLAT...LON 1516 14580 1521 14572 1529 14581\n";
        let (body, issues) = parse_vtec_event_body_with_issues(text, Some(Utc::now()));
        assert!(issues.is_empty(), "issues={issues:?}");
        let polygon = &body.expect("body").segments[0].polygons[0];
        assert_eq!(polygon.points[0], (15.16, 145.80));
        assert_eq!(polygon.points[1], (15.21, 145.72));
    }

    #[test]
    fn new_vtec_after_geography_starts_new_segment() {
        let text = "IAC001-051300-\n/O.NEW.KDMX.TO.W.0001.250305T1200Z-250305T1800Z/\nLAT...LON 4143 9613 4145 9610 4140 9608 4138 9612\n/O.NEW.KDMX.SV.W.0002.250305T1205Z-250305T1815Z/\nLAT...LON 4142 9612 4144 9609 4139 9607 4137 9611\n";
        let (body, _issues) = parse_vtec_event_body_with_issues(text, Some(Utc::now()));
        assert_eq!(body.expect("body").segments.len(), 2);
    }

    #[test]
    fn malformed_vtec_only_segment_reports_issue_without_body() {
        let text = "NEC001-051300-\n/O.NEW.KOAX.SV.W.BAD.250305T1200Z-250305T1800Z/\nLAT...LON 4143 9613 4145 9610 4140 9608 4138 9612\n";
        let (body, issues) = parse_vtec_event_body_with_issues(text, Some(Utc::now()));
        assert!(body.is_none());
        assert!(issues.iter().any(|issue| issue.code == "invalid_vtec_etn"));
    }

    #[test]
    fn malformed_vtec_with_unfinished_ugc_reports_both_diagnostics() {
        let text = "NEC001-\n/O.NEW.KOAX.SV.W.BAD.250305T1200Z-250305T1800Z/\n";
        let (body, issues) = parse_vtec_event_body_with_issues(text, Some(Utc::now()));
        assert!(body.is_none());
        assert!(issues.iter().any(|issue| issue.code == "invalid_vtec_etn"));
        assert!(
            issues
                .iter()
                .any(|issue| issue.code == "invalid_ugc_format")
        );
    }

    #[test]
    fn damaged_segment_keeps_valid_sibling_segment() {
        let text = "NEC001-051300-\n/O.NEW.KOAX.SV.W.BAD.250305T1200Z-250305T1800Z/\nLAT...LON 4143 9613 4145 9610 4140 9608 4138 9612\n$$\nNEC003-051300-\n/O.NEW.KOAX.SV.W.0002.250305T1200Z-250305T1800Z/\nLAT...LON 4143 9613 4145 9610 4140 9608 4138 9612\n";
        let (body, issues) = parse_vtec_event_body_with_issues(text, Some(Utc::now()));
        assert!(issues.iter().any(|issue| issue.code == "invalid_vtec_etn"));
        let body = body.expect("expected valid sibling segment");
        assert_eq!(body.segments.len(), 1);
        assert_eq!(body.segments[0].segment_index, 0);
        assert_eq!(body.segments[0].vtec[0].etn, 2);
        assert_eq!(body.segments[0].ugc_sections.len(), 1);
        assert_eq!(body.segments[0].polygons.len(), 1);
    }
}
