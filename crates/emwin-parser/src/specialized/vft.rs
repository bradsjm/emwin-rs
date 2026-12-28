//! Terminal Aerodrome Forecast verification records preserve source values verbatim.

use crate::ProductParseIssue;
use serde::Serialize;

/// Parsed TAF verification bulletin with records in transmission order.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct VftBulletin {
    /// Verification records in source order.
    pub records: Vec<VftRecord>,
}

/// One printed TAF verification record.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct VftRecord {
    /// WMO TAF collective heading such as `FTAK31`.
    pub heading: String,
    /// Issuing office CCCC such as `PAFC`.
    pub office: String,
    /// Ten-digit collective issue time as printed.
    pub bulletin_time: String,
    /// Amendment indicator, or `None` when the source prints `___`.
    pub amendment: Option<String>,
    /// Verification site ICAO identifier.
    pub station: String,
    /// TAF issue time with trailing `Z` as printed.
    pub issued: String,
    /// Valid period group such as `2809/2912`.
    pub valid_period: String,
    /// Three-digit verification value retained verbatim while its meaning is undocumented.
    pub verification_value: String,
}

/// Checks for a TAF verification record heading and office before typed routing.
pub(crate) fn looks_like(text: &str) -> bool {
    // A single record-shaped line verifies the layout without requiring all rows to be valid.
    text.lines().any(|line| {
        // Leading and trailing whitespace do not affect record tokens.
        let mut tokens = line.split_whitespace();
        // The first token is a six-character TAF collective heading.
        let Some(heading) = tokens.next() else {
            return false;
        };
        // The second token is a four-letter issuing office.
        let Some(office) = tokens.next() else {
            return false;
        };
        is_heading(heading) && is_office(office)
    })
}

/// Returns whether a token is a TAF collective WMO heading.
fn is_heading(token: &str) -> bool {
    // TAF headings start with FT and contain four uppercase letters or digits.
    token.len() == 6
        && token.starts_with("FT")
        && token
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
}

/// Returns whether a token is a four-letter WMO office identifier.
fn is_office(token: &str) -> bool {
    // WMO location indicators use four uppercase letters.
    token.len() == 4 && token.bytes().all(|byte| byte.is_ascii_uppercase())
}

/// Validates a ten-digit year-less UTC time group.
fn is_time_group(token: &str) -> bool {
    // All ten positions are decimal digits.
    if token.len() != 10 || !token.bytes().all(|byte| byte.is_ascii_digit()) {
        return false;
    }
    // Check month, day, hour and minute ranges.
    let month = token[2..4].parse::<u8>().ok();
    let day = token[4..6].parse::<u8>().ok();
    let hour = token[6..8].parse::<u8>().ok();
    let minute = token[8..10].parse::<u8>().ok();
    matches!(
        (month, day, hour, minute),
        (Some(1..=12), Some(1..=31), Some(0..=23), Some(0..=59))
    )
}

/// Validates a TAF valid-period group in `DDHH/DDHH` form.
fn is_valid_period(token: &str) -> bool {
    // The slash separates start and end day/hour groups.
    let Some((start, end)) = token.split_once('/') else {
        return false;
    };
    // Each side is a day number and an hour that may reach 24.
    let valid_side = |side: &str| {
        // Both sides have exactly four decimal digits.
        if side.len() != 4 || !side.bytes().all(|byte| byte.is_ascii_digit()) {
            return false;
        }
        // Days are calendar dates and end hours may be printed as 24.
        let day = side[..2].parse::<u8>().ok();
        let hour = side[2..4].parse::<u8>().ok();
        matches!((day, hour), (Some(1..=31), Some(0..=24)))
    };
    valid_side(start) && valid_side(end)
}

/// Parses one VFT record line when every structural field verifies.
fn parse_record(line: &str) -> Option<VftRecord> {
    // VFT records have eight whitespace-separated fields.
    let tokens = line.split_whitespace().collect::<Vec<_>>();
    let [
        heading,
        office,
        bulletin_time,
        amendment,
        station,
        issued,
        valid_period,
        value,
    ] = tokens.as_slice()
    else {
        return None;
    };
    // Validate the WMO heading and office pair.
    if !is_heading(heading) || !is_office(office) || !is_time_group(bulletin_time) {
        return None;
    }
    // The amendment field is either three uppercase letters or the blank marker.
    let amendment = if *amendment == "___" {
        None
    } else if amendment.len() == 3 && amendment.bytes().all(|byte| byte.is_ascii_uppercase()) {
        Some((*amendment).to_string())
    } else {
        return None;
    };
    // The station is a four-character ICAO identifier.
    if station.len() != 4
        || !station
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
    {
        return None;
    }
    // The issued time is a ten-digit UTC group followed by Z.
    if issued.len() != 11 || !issued.ends_with('Z') || !is_time_group(&issued[..10]) {
        return None;
    }
    // Validate the valid period and opaque three-digit verification value.
    if !is_valid_period(valid_period)
        || value.len() != 3
        || !value.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    Some(VftRecord {
        heading: (*heading).to_string(),
        office: (*office).to_string(),
        bulletin_time: (*bulletin_time).to_string(),
        amendment,
        station: (*station).to_string(),
        issued: (*issued).to_string(),
        valid_period: (*valid_period).to_string(),
        verification_value: (*value).to_string(),
    })
}

/// Parses a verified verification bulletin and diagnoses malformed records.
pub(crate) fn parse(text: &str, issues: &mut Vec<ProductParseIssue>) -> Option<VftBulletin> {
    // Valid records remain available even when one line is damaged.
    let mut records = Vec::new();
    for line in text.lines() {
        // Trim surrounding whitespace before testing the record.
        let line = line.trim();
        // Blank lines and explicit product separators carry no record data.
        if line.is_empty() || line.trim_matches(|ch| ch == '$' || ch == '=').is_empty() {
            continue;
        }
        match parse_record(line) {
            Some(record) => records.push(record),
            None => issues.push(ProductParseIssue::new(
                "vft_parse",
                "invalid_vft_record",
                "Invalid TAF verification record.",
                Some(line.to_string()),
            )),
        }
    }
    (!records.is_empty()).then_some(VftBulletin { records })
}

#[cfg(test)]
mod tests {
    use super::{looks_like, parse, parse_record};
    use crate::{ProductArtifact, enrich_product};

    const VFT_PAFC: &str = "\
994 
NXUS98 PAFC 281143
VFTAFC
FTAK31 PAFC 2612280900 AAA PANC 2612280912Z 2809/2912 027
FTAK31 PAFC 2612280900 AAA PAGK 2612280912Z 2809/2906 027
FTAK31 PAFC 2612281100 ___ PADQ 2612281112Z 2812/2912 045
FTAK31 PAFC 2612281100 ___ PACV 2612281112Z 2812/2912 045
FTAK31 PAFC 2612281100 ___ PAVD 2612281112Z 2812/2912 045
FTAK31 PAFC 2612281100 ___ PAGK 2612281112Z 2812/2912 045
FTAK31 PAFC 2612281100 ___ PABE 2612281112Z 2812/2912 045
FTAK31 PAFC 2612281100 ___ PAIL 2612281112Z 2812/2912 045
FTAK31 PAFC 2612281100 ___ PAKN 2612281112Z 2812/2912 045
FTAK31 PAFC 2612281100 ___ PADL 2612281112Z 2812/2912 045
FTAK31 PAFC 2612281100 ___ PACD 2612281112Z 2812/2912 026
FTAK31 PAFC 2612281100 ___ PASD 2612281112Z 2812/2912 026
FTAK31 PAFC 2612281100 ___ PADU 2612281112Z 2812/2912 026
FTAK31 PAFC 2612281100 ___ PASN 2612281112Z 2812/2912 026
FTAK31 PAFC 2612281100 ___ PANC 2612281112Z 2812/2918 027
FTAK31 PAFC 2612281100 ___ PAAQ 2612281112Z 2812/2912 027
FTAK31 PAFC 2612281100 ___ PATK 2612281112Z 2812/2912 027
FTAK31 PAFC 2612281100 ___ PAEN 2612281112Z 2812/2912 027
FTAK31 PAFC 2612281100 ___ PAHO 2612281112Z 2812/2912 027";

    #[test]
    fn parses_archived_taf_verification_bulletin() {
        let text = VFT_PAFC.lines().skip(3).collect::<Vec<_>>().join("\n");
        assert!(looks_like(&text));
        let mut issues = Vec::new();
        let bulletin = parse(&text, &mut issues).expect("vft bulletin");
        assert!(issues.is_empty());
        assert_eq!(bulletin.records.len(), 19);
        let first = &bulletin.records[0];
        assert_eq!(first.heading, "FTAK31");
        assert_eq!(first.office, "PAFC");
        assert_eq!(first.bulletin_time, "2612280900");
        assert_eq!(first.amendment.as_deref(), Some("AAA"));
        assert_eq!(first.station, "PANC");
        assert_eq!(first.issued, "2612280912Z");
        assert_eq!(first.valid_period, "2809/2912");
        assert_eq!(first.verification_value, "027");
        let unamended = &bulletin.records[2];
        assert_eq!(unamended.amendment, None);
        assert_eq!(unamended.station, "PADQ");
        assert_eq!(unamended.verification_value, "045");
        assert_eq!(bulletin.records[18].station, "PAHO");
        assert_eq!(bulletin.records[18].valid_period, "2812/2912");
    }

    #[test]
    fn rejects_invalid_record_fields_and_keeps_valid_neighbors() {
        let valid = "FTAK31 PAFC 2612280900 AAA PANC 2612280912Z 2809/2912 027";
        assert!(parse_record(valid).is_some());
        assert!(
            parse_record("FTAK31 PAFC 2613280900 AAA PANC 2612280912Z 2809/2912 027").is_none()
        );
        assert!(
            parse_record("FTAK31 PAFC 2612280900 A1A PANC 2612280912Z 2809/2912 027").is_none()
        );
        assert!(parse_record("FTAK31 PAFC 2612280900 ___ PAN 2612280912Z 2809/2912 027").is_none());
        assert!(parse_record("FTAK31 PAFC 2612280900 ___ PANC 2612280912 2809/2912 027").is_none());
        assert!(
            parse_record("FTAK31 PAFC 2612280900 ___ PANC 2612280912Z 2825/2912 027").is_none()
        );
        assert!(
            parse_record("FTAK31 PAFC 2612280900 ___ PANC 2612280912Z 2809/2912 02X").is_none()
        );

        let mixed = format!("{valid}\nFTAK31 PAFC broken\n{valid}");
        let mut issues = Vec::new();
        let bulletin = parse(&mixed, &mut issues).expect("vft bulletin");
        assert_eq!(bulletin.records.len(), 2);
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].code, "invalid_vft_record");
    }

    #[test]
    fn routes_verified_vft_through_pipeline_and_keeps_generic_fallback() {
        let parsed = enrich_product("VFTAFC.TXT", VFT_PAFC.as_bytes());
        assert_eq!(parsed.family, Some("vft_bulletin"));
        assert!(parsed.issues.is_empty());
        let bulletin = parsed
            .parsed
            .as_ref()
            .and_then(ProductArtifact::as_vft)
            .expect("vft artifact");
        assert_eq!(bulletin.records.len(), 19);

        let generic = enrich_product(
            "VFTXYZ.TXT",
            b"000 \nNXUS98 KBOX 022101\nVFTXYZ\nNarrative product without verification records.\n",
        );
        assert_eq!(generic.family, Some("nws_text_product"));
        assert!(generic.parsed.is_none());
        assert!(generic.issues.is_empty());
    }

    #[test]
    fn malformed_vft_preserves_family_and_issues() {
        let malformed = enrich_product(
            "VFTXYZ.TXT",
            b"000 \nNXUS98 KBOX 022101\nVFTXYZ\nFTAK31 PAFC broken line\n",
        );
        assert_eq!(malformed.family, Some("vft_bulletin"));
        assert!(malformed.parsed.is_none());
        assert_eq!(malformed.issues[0].code, "invalid_vft_record");
    }
}
