//! Parsing for Center Weather Advisories.

use chrono::{DateTime, Utc};
use serde::Serialize;

use crate::GeoPoint;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CwaGeometryKind {
    Polygon,
    LineBuffer,
    Circle,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CwaGeometry {
    pub kind: CwaGeometryKind,
    pub points: Vec<GeoPoint>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CwaBulletin {
    pub center: String,
    pub number: u16,
    pub issue_time: String,
    pub expire_time: String,
    pub is_corrected: bool,
    pub is_cancelled: bool,
    pub narrative: Option<String>,
    pub geometry: Option<CwaGeometry>,
}

/// Parse the issue, validity and optional location chain of an advisory.
pub(crate) fn parse_cwa_bulletin(text: &str, reference_time: DateTime<Utc>) -> Option<CwaBulletin> {
    // Read the issue line when present; AFOS envelopes can supply the issue time instead.
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    // A validity line is mandatory in either format.
    let first = lines.next()?.split_whitespace().collect::<Vec<_>>();
    // Both a numbered and an unnumbered issue line are in use.
    let (valid, issue_time, is_corrected) = if first.get(3) == Some(&"VALID") {
        (first, reference_time, false)
    } else {
        // A correction marker follows the timestamp, not the advisory number.
        let corrected = first.last() == Some(&"COR");
        // Read from the right without confusing a three-digit identifier for a time.
        let [_, "CWA", .., issued] = &first[..first.len() - usize::from(corrected)] else {
            return None;
        };
        (
            lines.next()?.split_whitespace().collect(),
            crate::header::parse_timestamp_fields(issued, reference_time)?,
            corrected,
        )
    };
    // Require the validity marker before interpreting an expiration field.
    let [center, "CWA", number, "VALID", "UNTIL", until, ..] = valid.as_slice() else {
        return None;
    };
    // Keep the issue date as the reference across UTC month boundaries.
    let expire_time = crate::header::parse_timestamp_fields(until, issue_time)?;
    // Join wrapped point chains before separating them from the weather description.
    let body = lines.collect::<Vec<_>>().join(" ");
    // The equals sign is a transport terminator.
    let body = body.trim_end_matches('=').trim();
    if body.is_empty() {
        return None;
    }
    // Correction prose alone does not withdraw an active advisory.
    let is_cancelled = body.split_whitespace().any(|word| {
        matches!(
            word.trim_end_matches(['.', ',']),
            "CANCEL" | "CANCELLED" | "CANCELED"
        )
    });
    // Keep the complete text if any fix is unknown; never bridge across it.
    let (geometry, narrative) = if !is_cancelled && let Some((shape, rest)) = parse_geometry(body) {
        (Some(shape), rest)
    } else {
        (None, body)
    };
    Some(CwaBulletin {
        center: (*center).to_owned(),
        number: number.parse().ok()?,
        issue_time: issue_time.to_rfc3339(),
        expire_time: expire_time.to_rfc3339(),
        is_corrected,
        is_cancelled,
        narrative: (!narrative.is_empty()).then(|| narrative.to_owned()),
        geometry,
    })
}

/// Consume only the leading location chain, leaving movement and altitude ranges in the narrative.
fn parse_geometry(mut body: &str) -> Option<(CwaGeometry, &str)> {
    while let Some(rest) = body.strip_prefix("FROM ") {
        body = rest.trim_start();
    }
    // A dash joins two fixes even when the chain wraps across lines.
    let mut points = Vec::new();
    loop {
        // Consume only the tokens required for one fix, not the text following the last one.
        let (first, rest) = take_field(body)?;
        if let Some(lat) = super::sigmet::parse_sigmet_latitude(first) {
            // CWA coordinates are degrees and optional minutes per NWSI 10-803.
            let (longitude, rest) = take_field(rest)?;
            points.push(GeoPoint {
                lat,
                lon: super::sigmet::parse_sigmet_longitude(longitude)?,
            });
            body = rest;
        } else {
            // An offset may use either joined or separate distance and compass fields.
            let (expression, rest) = if first.starts_with(|c: char| c.is_ascii_digit()) {
                // A bare distance must be followed by a compass direction.
                let (second, rest) = take_field(rest)?;
                if first.bytes().all(|b| b.is_ascii_digit()) {
                    // The last field is the navigation aid.
                    let (fix, rest) = take_field(rest)?;
                    (format!("{first}{second} {fix}"), rest)
                } else {
                    (format!("{first} {second}"), rest)
                }
            } else {
                (first.to_owned(), rest)
            };
            // Use the same geodesic projection and navigation aids as SIGMET.
            let point = super::sigmet::fix_point(&expression)?;
            points.push(GeoPoint {
                lat: point.y(),
                lon: point.x(),
            });
            body = rest;
        }
        let Some(next) = body.strip_prefix('-') else {
            break;
        };
        body = next.trim_start();
    }
    // A diameter can also be described as a width, so check point count first.
    let kind = match points.len() {
        1 if body.contains("DIAM") => CwaGeometryKind::Circle,
        2.. if body.contains("NM WIDE") => CwaGeometryKind::LineBuffer,
        3.. => CwaGeometryKind::Polygon,
        _ => return None,
    };
    Some((CwaGeometry { kind, points }, body))
}

/// Split a location token without consuming the chain's separator.
fn take_field(text: &str) -> Option<(&str, &str)> {
    // Delimiters are ASCII and always fall on character boundaries.
    let (field, rest) = text.split_at(text.find([' ', '\t', '-']).unwrap_or(text.len()));
    (!field.is_empty()).then_some((field, rest.trim_start()))
}

#[cfg(test)]
mod tests {
    use super::{CwaGeometryKind, parse_cwa_bulletin};
    use chrono::Utc;

    #[test]
    fn parses_local_active_cwa() {
        let text = "\
ZLC CWA 202 100229
ZLC CWA 202 VALID UNTIL 100430
FROM SLC-SHR-DDY AREA TS.";
        let bulletin = parse_cwa_bulletin(text, Utc::now()).expect("cwa bulletin");
        assert!(!bulletin.is_cancelled);
        assert_eq!(bulletin.number, 202);
        assert!(matches!(
            bulletin.geometry.as_ref().map(|g| &g.kind),
            Some(CwaGeometryKind::Polygon)
        ));
    }

    #[test]
    fn audit_aviation_fix_chains_and_centers() {
        let report = |body: &str| {
            let text = format!("ZHU2 CWA 081740\nZHU CWA 203 VALID UNTIL 081800\n{body}");
            parse_cwa_bulletin(&text, Utc::now())
                .unwrap()
                .geometry
                .unwrap()
        };
        let line = report(
            "FROM 40ENE IAH-55ESE IAH-85S LCH-105S LCH\nDVLPG AREA OF SCT TS...30 NM WIDE...MOV FM 18035KT.",
        );
        assert_eq!(line.points.len(), 4);
        assert!(line.points[0].lat > 29.9 && line.points[0].lon < -94.);
        let circle = report("20NE IAH\nISOL TS DIAM 15 NM WIDE MOV FROM 24040KT.");
        assert_eq!(circle.kind, CwaGeometryKind::Circle);
        assert_eq!(circle.points.len(), 1);
        let area = report("FROM N4030 W10530 - N3800 W10400 - N40 W100 AREA TS.");
        assert_eq!((area.points[0].lat, area.points[0].lon), (40.5, -105.5));
        let bad = "ZHU2 CWA 081740\nZHU CWA 203 VALID UNTIL 081800\nFROM IAH-ZZZZ-LCH-IAH AREA TS.";
        assert!(
            parse_cwa_bulletin(bad, Utc::now())
                .unwrap()
                .geometry
                .is_none()
        );
        assert!(parse_cwa_bulletin(&bad.replace("081740", "1é111"), Utc::now()).is_none());
    }

    #[test]
    fn parses_local_cancel_cwa() {
        let text = "\
ZFW CWA 101 100038
ZFW CWA 101 VALID UNTIL 100200
CANCEL CWA 101. ERROR CORRECTED.";
        let bulletin = parse_cwa_bulletin(text, Utc::now()).expect("cancel cwa");
        assert!(bulletin.is_cancelled);
        assert!(bulletin.geometry.is_none());
    }
}
