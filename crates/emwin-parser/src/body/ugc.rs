//! NWS UGC (Universal Geographic Code) parsing module.
//!
//! UGC sections are line-oriented blocks with dense shorthand expansion. This
//! parser preserves that behavior while avoiding the previous full-text line
//! collection and regex-heavy candidate assembly.

use crate::ProductParseIssue;
use crate::data::{ugc_county_entry, ugc_zone_entry};
use crate::time::resolve_day_time_nearest;
use chrono::{DateTime, Utc};
use std::collections::BTreeMap;

/// A parsed UGC section containing codes and expiration time.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct UgcSection {
    /// County UGC areas grouped by state/prefix.
    #[serde(skip_serializing_if = "BTreeMap::is_empty", default)]
    pub counties: BTreeMap<String, Vec<UgcArea>>,
    /// Local dispatch areas grouped by transmitted prefix, not a state.
    #[serde(skip_serializing_if = "BTreeMap::is_empty", default)]
    pub dispatch_areas: BTreeMap<String, Vec<UgcArea>>,
    /// Zone UGC areas grouped by state/prefix.
    #[serde(skip_serializing_if = "BTreeMap::is_empty", default)]
    pub zones: BTreeMap<String, Vec<UgcArea>>,
    /// Fire weather UGC areas grouped by state/prefix.
    #[serde(skip_serializing_if = "BTreeMap::is_empty", default)]
    pub fire_zones: BTreeMap<String, Vec<UgcArea>>,
    /// Marine UGC areas grouped by state/prefix.
    #[serde(skip_serializing_if = "BTreeMap::is_empty", default)]
    pub marine_zones: BTreeMap<String, Vec<UgcArea>>,
    /// The single marine code introduces an explicit regional synopsis, not an individual zone.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub marine_synopsis: bool,
    /// Expiration time for this UGC section.
    pub expires: DateTime<Utc>,
}

/// Enriched county or zone area within a UGC section.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct UgcArea {
    /// Three-digit UGC identifier within the enclosing state.
    pub id: u16,
    /// County or zone name, including known retired public zones.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<&'static str>,
    /// Representative latitude for the county or zone when present in the generated lookup catalog.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lat: Option<f64>,
    /// Representative longitude for the county or zone when present in the generated lookup catalog.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lon: Option<f64>,
}

/// A single UGC code representing a county or zone.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct UgcCode {
    /// 2-letter state code (e.g., "IA", "NE")
    pub state: String,
    /// Geographic class (County or Zone)
    pub geoclass: UgcClass,
    /// 3-digit county/zone number
    pub number: u16,
}

/// Geographic classification for UGC codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum UgcClass {
    /// County (C)
    County,
    /// Zone (Z)
    Zone,
    /// Fire Zone (F)
    FireZone,
    /// Marine Zone (M)
    Marine,
    /// Unknown classification
    Unknown,
}

impl UgcClass {
    pub(crate) fn from_char(c: char) -> Self {
        match c {
            'C' => UgcClass::County,
            'Z' => UgcClass::Zone,
            'F' => UgcClass::FireZone,
            'M' => UgcClass::Marine,
            _ => UgcClass::Unknown,
        }
    }

    pub(crate) fn as_char(self) -> char {
        match self {
            UgcClass::County => 'C',
            UgcClass::Zone => 'Z',
            UgcClass::FireZone => 'F',
            UgcClass::Marine => 'M',
            UgcClass::Unknown => 'Z',
        }
    }
}

impl UgcSection {
    /// Resolve the correct zone catalog without changing transmitted codes.
    pub(crate) fn from_codes(
        codes: Vec<UgcCode>,
        expires: DateTime<Utc>,
        fire_weather: bool,
    ) -> Self {
        let mut counties = BTreeMap::new();
        // ECC codes designate dispatch offices rather than counties.
        let mut dispatch_areas = BTreeMap::new();
        let mut zones = BTreeMap::new();
        let mut fire_zones = BTreeMap::new();
        let mut marine_zones = BTreeMap::new();

        for code in codes {
            match code.geoclass {
                UgcClass::County => {
                    // Never place local dispatch identifiers at county coordinates.
                    if code.state == "EC" {
                        // Dispatch areas have no county geometry.
                        let mut area = build_area(&code, None);
                        area.name = crate::data::local_dispatch_name(&code.state, code.number);
                        dispatch_areas
                            .entry(code.state)
                            .or_insert_with(Vec::new)
                            .push(area);
                        continue;
                    }
                    // Only real county codes use the county catalog.
                    let area = build_area(&code, Some(ugc_county_entry));
                    counties
                        .entry(code.state.clone())
                        .or_insert_with(Vec::new)
                        .push(area);
                }
                UgcClass::Zone | UgcClass::Unknown => {
                    // Marine Z codes retain their own bucket and public metadata.
                    let marine = is_marine_zone_state(&code.state);
                    // Fire forecasts change the lookup, not the transmitted Z identifier.
                    let lookup = if fire_weather && !marine {
                        crate::data::fire_zone_entry
                    } else {
                        ugc_zone_entry
                    };
                    // Keep the same keys in summaries, filters and storage.
                    let bucket = if marine {
                        &mut marine_zones
                    } else {
                        &mut zones
                    };
                    // Never use the replacement zone's location for a retired identifier.
                    let mut area = build_area(&code, Some(lookup));
                    if area.name.is_none() && !fire_weather && code.geoclass == UgcClass::Zone {
                        area.name = crate::data::supplemental_zone_name(&code.state, code.number);
                    }
                    bucket.entry(code.state).or_insert_with(Vec::new).push(area);
                }
                UgcClass::FireZone => {
                    // Explicit fire-zone codes use the same catalog as fire forecasts.
                    let area = build_area(&code, Some(crate::data::fire_zone_entry));
                    fire_zones
                        .entry(code.state)
                        .or_insert_with(Vec::new)
                        .push(area);
                }
                UgcClass::Marine => {
                    let area = build_area(&code, None);
                    marine_zones
                        .entry(code.state)
                        .or_insert_with(Vec::new)
                        .push(area);
                }
            }
        }

        Self {
            counties,
            dispatch_areas,
            zones,
            fire_zones,
            marine_zones,
            marine_synopsis: false,
            expires,
        }
    }
}

fn build_area(
    code: &UgcCode,
    lookup: Option<fn(&str) -> Option<&'static crate::data::UgcLocationEntry>>,
) -> UgcArea {
    // The fire GIS edition uses Z codes even for explicit F input.
    let class = if code.geoclass == UgcClass::FireZone {
        'Z'
    } else {
        code.geoclass.as_char()
    };
    // Only the metadata key changes, not the original class.
    let canonical = format!("{}{}{:03}", code.state, class, code.number);
    let entry = lookup.and_then(|lookup| lookup(&canonical));

    // Wildcard 000 names a whole region. Its catalog placeholder (0, 0) is not a location.
    let location = entry.filter(|_| code.number != 0);
    UgcArea {
        id: code.number,
        name: entry.map(|entry| entry.name),
        lat: location.map(|entry| entry.latitude),
        lon: location.map(|entry| entry.longitude),
    }
}

fn is_marine_zone_state(state: &str) -> bool {
    matches!(
        state,
        "AM" | "AN"
            | "GM"
            | "LC"
            | "LE"
            | "LH"
            | "LM"
            | "LO"
            | "LS"
            | "PH"
            | "PK"
            | "PM"
            | "PS"
            | "PZ"
            | "SL"
    )
}

/// Parses all UGC sections found in the given text.
pub fn parse_ugc_sections(text: &str, valid_time: DateTime<Utc>) -> Vec<UgcSection> {
    parse_ugc_sections_with_issues(text, valid_time).0
}

/// Parses all UGC sections found in the given text and returns any issues.
pub fn parse_ugc_sections_with_issues(
    text: &str,
    valid_time: DateTime<Utc>,
) -> (Vec<UgcSection>, Vec<ProductParseIssue>) {
    parse_sections(text, valid_time, false, false)
}

/// Select metadata at the segment boundary, before constructing any UGC areas.
pub(super) fn parse_sections(
    text: &str,
    valid_time: DateTime<Utc>,
    fire_weather: bool,
    marine_forecast: bool,
) -> (Vec<UgcSection>, Vec<ProductParseIssue>) {
    // Keep successful sections and diagnostics in source order.
    let mut sections = Vec::new();
    // A damaged code must not discard valid neighbors.
    let mut issues = Vec::new();
    // Peek after each header without consuming the next candidate.
    let mut lines = text
        .lines()
        .map(|line| line.trim_end_matches('\r'))
        .peekable();
    while let Some(line) = lines.next() {
        if !is_ugc_start(line) {
            continue;
        }
        // The collector may join lines or truncate attached location text.
        let Some(candidate) = collect_ugc_candidate(line, &mut lines) else {
            continue;
        };
        match parse_ugc_capture(&candidate, valid_time, fire_weather) {
            Ok(mut section) => {
                // Only a standalone XXZnnn-DDHHMM- can identify a synopsis.
                section.marine_synopsis = marine_forecast
                    && candidate.len() == 14
                    && candidate.as_bytes()[2] == b'Z'
                    && line.trim() == candidate
                    && section
                        .marine_zones
                        .values()
                        .flatten()
                        .any(|a| a.name.is_none())
                    && has_synopsis_heading(lines.clone());
                sections.push(section);
            }
            Err(issue) => issues.push(issue),
        }
    }
    (sections, issues)
}

/// Accept a regional heading immediately after the code or its local issue line.
fn has_synopsis_heading<'a>(lines: impl Iterator<Item = &'a str>) -> bool {
    // Marine issue lines use a local clock, time zone and calendar date.
    static ISSUE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)^(?:0?[1-9]|1[0-2])[0-5][0-9] [AP]M [A-Z]{2,5} [A-Z]{3} [A-Z]{3} [0-9]{1,2} [0-9]{4}$")
            .unwrap_or_else(|_| unreachable!())
    });
    // Never skip area names, prose, other codes or segment boundaries.
    let mut content = lines.map(str::trim).filter(|line| !line.is_empty());
    // A heading may have a leading period.
    let Some(mut heading) = content.next() else {
        return false;
    };
    if ISSUE.is_match(heading) {
        heading = content.next().unwrap_or_default();
    }
    // Some forecasts start the narrative directly after the dotted heading.
    if let Some((label, text)) = heading.split_once("...")
        && label.eq_ignore_ascii_case(".synopsis")
    {
        return text
            .trim_start()
            .starts_with(|c: char| c.is_ascii_alphabetic());
    }
    // Require a subject so an incomplete heading cannot explain an unknown code.
    let mut words = heading
        .strip_prefix('.')
        .unwrap_or(heading)
        .split_ascii_whitespace();
    words
        .next()
        .is_some_and(|w| w.eq_ignore_ascii_case("synopsis"))
        && words.next().is_some_and(|w| w.eq_ignore_ascii_case("for"))
        && words
            .next()
            .is_some_and(|w| w.bytes().any(|b| b.is_ascii_alphabetic()))
}

fn collect_ugc_candidate<'a, I>(
    first_line: &'a str,
    remaining_lines: &mut std::iter::Peekable<I>,
) -> Option<String>
where
    I: Iterator<Item = &'a str>,
{
    // A purge code can touch the first location name when a line break is absent.
    let mut combined = compact_ugc_text(first_line);

    // Resume at the first incomplete delimiter.
    let mut search_from = 0;
    loop {
        // Search only the newly appended text, including a purge code split across lines.
        if let Some(end) = combined
            .as_bytes()
            .windows(8)
            .skip(search_from)
            .position(|w| w[0] == b'-' && w[7] == b'-' && w[1..7].iter().all(u8::is_ascii_digit))
        {
            combined.truncate(search_from + end + 8);
            break;
        }
        search_from = combined.len().saturating_sub(7);
        // An advisory reference can wrap and ends with a period instead of a purge time.
        if let Some(list) = combined.strip_suffix('.')
            && expand_ugc_block(list).is_some()
        {
            return None;
        }
        let Some(next_line) = remaining_lines.peek().copied() else {
            break;
        };
        let next = next_line.trim();
        if next.is_empty() || starts_new_section_header(next) {
            break;
        }
        // A trailing separator allows a wrapped list to continue in another state.
        if !combined.ends_with(['-', ','])
            && is_ugc_start(next)
            && has_ugc_expiration_suffix(&compact_ugc_text(next))
        {
            break;
        }
        combined.push_str(&compact_ugc_text(next));
        let _ = remaining_lines.next();
    }

    Some(combined)
}

fn compact_ugc_text(text: &str) -> String {
    text.chars()
        .filter(|character| !character.is_whitespace())
        .collect()
}

fn is_ugc_start(line: &str) -> bool {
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
    if !is_prefix_match {
        return false;
    }

    trimmed
        .as_bytes()
        .get(6)
        .is_some_and(|character| matches!(character, b'-' | b'>' | b','))
}

fn has_ugc_expiration_suffix(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() >= 8
        && bytes[bytes.len() - 1] == b'-'
        && bytes[bytes.len() - 8] == b'-'
        && bytes[bytes.len() - 7..bytes.len() - 1]
            .iter()
            .all(|character| character.is_ascii_digit())
}

fn starts_new_section_header(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return false;
    }

    if trimmed.ends_with(':') || trimmed.contains("...") {
        return true;
    }

    let first_token = trimmed.split_whitespace().next().unwrap_or("");
    !is_ugc_start(trimmed)
        && first_token.len() >= 4
        && first_token
            .chars()
            .next()
            .is_some_and(|character| character.is_ascii_uppercase())
        && first_token.chars().all(|character| {
            character.is_ascii_uppercase()
                || character.is_ascii_digit()
                || matches!(character, '/' | '-')
        })
}

fn extract_expiration(text: &str) -> Option<(String, String)> {
    if !has_ugc_expiration_suffix(text) {
        return None;
    }

    let split_at = text.len() - 8;
    let code_block = &text[..split_at];
    let expire_code = &text[split_at + 1..text.len() - 1];
    Some((code_block.to_string(), expire_code.to_string()))
}

/// Decode a compact UGC block with the enclosing product's zone policy.
fn parse_ugc_capture(
    text: &str,
    valid_time: DateTime<Utc>,
    fire_weather: bool,
) -> Result<UgcSection, ProductParseIssue> {
    let (code_block, expire_code) = extract_expiration(text).ok_or_else(|| {
        ProductParseIssue::new(
            "ugc_parse",
            "invalid_ugc_format",
            format!("could not parse UGC section: `{text}`"),
            Some(text.to_string()),
        )
    })?;

    let codes = expand_ugc_block(&code_block).ok_or_else(|| {
        ProductParseIssue::new(
            "ugc_parse",
            "invalid_ugc_codes",
            format!("could not parse UGC codes from section: `{text}`"),
            Some(text.to_string()),
        )
    })?;
    let expires = parse_expire_time(&expire_code, valid_time).ok_or_else(|| {
        ProductParseIssue::new(
            "ugc_parse",
            "invalid_ugc_expiration",
            format!("could not parse UGC expiration from section: `{text}`"),
            Some(text.to_string()),
        )
    })?;

    Ok(UgcSection::from_codes(codes, expires, fire_weather))
}

fn expand_ugc_block(block: &str) -> Option<Vec<UgcCode>> {
    let mut codes = Vec::new();
    let mut current_prefix: Option<(String, UgcClass)> = None;

    for segment in block.split([',', '-']) {
        if segment.is_empty() {
            continue;
        }

        let parsed = parse_ugc_segment(segment.trim(), &mut current_prefix)?;
        codes.extend(parsed);
    }

    if codes.is_empty() { None } else { Some(codes) }
}

/// Expands both full (`IAC001>003`) and shorthand (`004>007`) segments.
///
/// The dense expansion is intentional and matches the long-standing UGC
/// contract exposed by the crate.
fn parse_ugc_segment(
    segment: &str,
    current_prefix: &mut Option<(String, UgcClass)>,
) -> Option<Vec<UgcCode>> {
    let (state, geoclass, numeric) =
        if let Some((state, geoclass, numeric)) = parse_full_ugc_segment(segment) {
            *current_prefix = Some((state.clone(), geoclass));
            (state, geoclass, numeric)
        } else if is_ugc_numeric_sequence(segment) {
            let (state, geoclass) = current_prefix.clone()?;
            (state, geoclass, segment)
        } else {
            return None;
        };

    let mut codes = Vec::new();
    for (start_num, end_num) in parse_ugc_numeric_ranges(numeric)? {
        for number in start_num..=end_num {
            codes.push(UgcCode {
                state: state.clone(),
                geoclass,
                number,
            });
        }
    }

    Some(codes)
}

fn parse_full_ugc_segment(segment: &str) -> Option<(String, UgcClass, &str)> {
    if segment.len() < 6 || !segment.is_ascii() {
        return None;
    }

    let state = &segment[..2];
    let geoclass = segment.as_bytes().get(2).copied()? as char;
    if !state
        .chars()
        .all(|character| character.is_ascii_uppercase())
    {
        return None;
    }
    if !matches!(geoclass, 'C' | 'Z' | 'F' | 'M') {
        return None;
    }

    let numeric = &segment[3..];
    if is_ugc_numeric_sequence(numeric) {
        Some((state.to_string(), UgcClass::from_char(geoclass), numeric))
    } else {
        None
    }
}

fn is_ugc_numeric_sequence(segment: &str) -> bool {
    let tokens = segment.split('>').collect::<Vec<_>>();
    let Some(first) = tokens.first().copied() else {
        return false;
    };

    if !is_three_digit_ugc_token(first) {
        return false;
    }

    if tokens.len() == 1 {
        return true;
    }

    if tokens.len() == 2 {
        return is_one_to_three_digit_ugc_token(tokens[1]);
    }

    tokens.len().is_multiple_of(2)
        && tokens[1..]
            .iter()
            .copied()
            .all(is_one_to_three_digit_ugc_token)
}

fn parse_ugc_numeric_ranges(numeric: &str) -> Option<Vec<(u16, u16)>> {
    let tokens = numeric.split('>').collect::<Vec<_>>();
    let first = parse_ugc_number(tokens.first().copied()?)?;

    if tokens.len() == 1 {
        return Some(vec![(first, first)]);
    }

    if tokens.len() == 2 {
        let end = parse_ugc_range_end(first, tokens[1])?;
        return Some(vec![(first, end)]);
    }

    if !tokens.len().is_multiple_of(2) {
        return None;
    }

    let mut ranges = Vec::with_capacity(tokens.len() / 2);
    let mut index = 0;
    while index + 1 < tokens.len() {
        let start = parse_ugc_number(tokens[index])?;
        let end = parse_ugc_range_end(start, tokens[index + 1])?;
        ranges.push((start, end));
        index += 2;
    }

    Some(ranges)
}

fn parse_ugc_range_end(start: u16, token: &str) -> Option<u16> {
    if !is_one_to_three_digit_ugc_token(token) {
        return None;
    }

    if token.len() == 3 {
        let end = parse_ugc_number(token)?;
        return (end >= start).then_some(end);
    }

    let suffix: u16 = token.parse().ok()?;
    let magnitude = 10u16.checked_pow(token.len() as u32)?;
    let prefix = (start / magnitude) * magnitude;
    let end = prefix + suffix;
    (end >= start).then_some(end)
}

fn is_three_digit_ugc_token(token: &str) -> bool {
    token.len() == 3 && token.chars().all(|character| character.is_ascii_digit())
}

fn is_one_to_three_digit_ugc_token(token: &str) -> bool {
    (1..=3).contains(&token.len()) && token.chars().all(|character| character.is_ascii_digit())
}

fn parse_ugc_number(text: &str) -> Option<u16> {
    if !is_three_digit_ugc_token(text) {
        return None;
    }
    text.parse().ok()
}

fn parse_expire_time(expire_code: &str, valid_time: DateTime<Utc>) -> Option<DateTime<Utc>> {
    if expire_code.len() != 6
        || !expire_code.is_ascii()
        || !expire_code
            .chars()
            .all(|character| character.is_ascii_digit())
    {
        return None;
    }

    let day: u32 = expire_code[0..2].parse().ok()?;
    let hour: u32 = expire_code[2..4].parse().ok()?;
    let minute: u32 = expire_code[4..6].parse().ok()?;

    resolve_day_time_nearest(valid_time, day, hour, minute)
}

#[cfg(test)]
mod tests {
    use chrono::{DateTime, TimeZone, Utc};

    use super::{UgcArea, parse_ugc_sections, parse_ugc_sections_with_issues};

    fn ids(areas: &[UgcArea]) -> Vec<u16> {
        areas.iter().map(|area| area.id).collect()
    }

    fn names(areas: &[UgcArea]) -> Vec<Option<&'static str>> {
        areas.iter().map(|area| area.name).collect()
    }

    #[test]
    fn retired_zone_names_do_not_supply_replacement_coordinates() {
        for (state, id, name) in [
            ("FL", 20, "Hamilton"),
            ("FL", 22, "Columbia"),
            ("FL", 25, "Inland Duval"),
            ("FL", 32, "Clay"),
            ("FL", 33, "Inland St. Johns"),
            ("FL", 36, "Alachua"),
            ("FL", 37, "Putnam"),
            ("FL", 40, "Marion"),
            ("GA", 150, "Ware"),
            ("GA", 164, "Charlton"),
            ("IN", 3, "La Porte County"),
            ("VA", 52, "Prince William/Manassas/Manassas Park"),
            ("VA", 71, "Henrico Including City of Richmond"),
            ("VA", 94, "Hampton/Newport News"),
            ("NC", 93, "Craven"),
            ("NC", 95, "Carteret"),
            ("NC", 98, "Onslow"),
            ("NC", 103, "Outer Banks Dare"),
            ("CA", 364, "Los Angeles County Beaches"),
        ] {
            let header = format!("{state}Z{id:03}-051200-");
            let area = &parse_ugc_sections(&header, test_valid_time())[0].zones[state][0];
            assert_eq!(
                (area.id, area.name, area.lat, area.lon),
                (id, Some(name), None, None)
            );
        }
        let sections = parse_ugc_sections("FLZ120-999-051200-", test_valid_time());
        assert!(sections[0].zones["FL"][0].lat.is_some());
        assert!(sections[0].zones["FL"][1].name.is_none());
        let fire = super::parse_sections("FLZ020-051200-", test_valid_time(), true, false);
        assert_eq!(fire.0[0].zones["FL"][0].name, None);
    }

    #[test]
    fn retired_marine_and_dispatch_names_have_no_synthetic_coordinates() {
        let marine = parse_ugc_sections("GMZ230-235-051200-", test_valid_time());
        let bays = &marine[0].marine_zones["GM"];
        assert_eq!(
            names(bays),
            vec![
                Some("Bays and Waterways from Baffin Bay to Port Aransas"),
                Some("Bays and Waterways from Port Aransas to Port O'Connor")
            ]
        );
        let dispatch = parse_ugc_sections("ECC005-007-008-011-015-051200-", test_valid_time());
        let areas = &dispatch[0].dispatch_areas["EC"];
        assert_eq!(
            names(areas),
            vec![
                Some("Redding"),
                Some("Willows"),
                Some("Red Bluff and Oroville"),
                Some("Grass Valley"),
                Some("San Andreas")
            ]
        );
        assert!(
            bays.iter()
                .chain(areas)
                .all(|a| a.lat.is_none() && a.lon.is_none())
        );
    }

    #[test]
    fn hanford_local_dispatch_codes_keep_names_without_county_geometry() {
        let text = "\
ECC019-290015-
MARIPOSA-
ECC021-290015-
FRESNO-
ECC023-290015-
VISALIA-
ECC025-290015-
BAKERSFIELD-
ECC020-290015-
YOSEMITE-
ECC022-290015-
ASH MOUNTAIN-
ECC026-290015-
PORTERVILLE-
ECC024-290015-
ECC028-290015-
ECC029-290015-
ECC030-290015-
ECC031-290015-
ECC032-290015-
ECC099-290015-
";
        let sections = parse_ugc_sections(text, test_valid_time());
        let expected = [
            (19, Some("Mariposa")),
            (21, Some("Fresno")),
            (23, Some("Visalia")),
            (25, Some("Bakersfield")),
            (20, Some("Yosemite")),
            (22, Some("Ash Mountain")),
            (26, Some("Porterville")),
            (24, Some("San Luis Obispo")),
            (28, Some("Santa Barbara")),
            (29, Some("Vandenberg")),
            (30, Some("Los Angeles")),
            (31, Some("Lancaster")),
            (32, Some("Ventura")),
            (99, None),
        ];
        assert_eq!(sections.len(), expected.len());
        for (section, (id, name)) in sections.iter().zip(expected) {
            assert!(section.counties.is_empty());
            let area = &section.dispatch_areas["EC"][0];
            assert_eq!(
                (area.id, area.name, area.lat, area.lon),
                (id, name, None, None)
            );
        }
    }

    #[test]
    fn las_vegas_san_bernardino_dispatch_keeps_name_without_county_geometry() {
        let text = "\
ECC027-290730-
SAN BERNARDINO ECC DISPATCH-
DISCUSSION FOR SAN BERNARDINO ECC DISPATCH
530 AM PST MON DEC 28 2026
";
        let sections = parse_ugc_sections(text, test_valid_time());
        assert_eq!(sections.len(), 1);
        let section = &sections[0];
        assert!(section.counties.is_empty());
        assert_eq!(section.dispatch_areas.len(), 1);
        let area = &section.dispatch_areas["EC"][0];
        assert_eq!(
            (area.id, area.name, area.lat, area.lon),
            (27, Some("San Bernardino"), None, None)
        );
    }

    fn test_valid_time() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2025, 3, 5, 12, 0, 0).unwrap()
    }

    #[test]
    fn coastal_wildcard_and_dispatch_names_have_no_synthetic_points() {
        let sections = parse_ugc_sections(
            "FLZ000-GAZ000-SCZ000-CWZ000-240000-\nECC001-002-102-003-006-099-300615-",
            test_valid_time(),
        );
        let coast = &sections[0].zones["CW"][0];
        assert_eq!(
            (coast.id, coast.name, coast.lat, coast.lon),
            (0, Some("Coastal Waters"), None, None)
        );
        let areas = &sections[1].dispatch_areas["EC"];
        assert_eq!(
            areas
                .iter()
                .map(|area| (area.id, area.name))
                .collect::<Vec<_>>(),
            [
                (1, Some("Fortuna")),
                (2, Some("West Yreka")),
                (102, Some("East Yreka")),
                (3, Some("Alturas")),
                (6, Some("Howard Forest")),
                (99, None)
            ]
        );
        assert!(
            areas
                .iter()
                .all(|area| area.lat.is_none() && area.lon.is_none())
        );
    }

    #[test]
    fn statewide_wildcard_has_an_identifier_but_no_search_point() {
        let sections = parse_ugc_sections("IAZ000-051200-\n", test_valid_time());
        let area = &sections[0].zones["IA"][0];
        assert_eq!(area.id, 0);
        assert!(area.name.is_some());
        assert_eq!((area.lat, area.lon), (None, None));
    }

    #[test]
    fn parse_single_ugc() {
        let text = "IAC001-051200-\n";
        let sections = parse_ugc_sections(text, test_valid_time());

        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].counties["IA"][0].id, 1);
        assert_eq!(sections[0].counties["IA"][0].name, Some("Adair"));
    }

    #[test]
    fn parse_ugc_range() {
        let text = "IAC001>003-051200-\n";
        let sections = parse_ugc_sections(text, test_valid_time());

        assert_eq!(sections.len(), 1);
        assert_eq!(ids(&sections[0].counties["IA"]), vec![1, 2, 3]);
        assert_eq!(
            names(&sections[0].counties["IA"]),
            vec![Some("Adair"), None, Some("Adams")]
        );
    }

    #[test]
    fn parse_ugc_abbreviated_range_end() {
        let text = "IDZ051>75-121100-\n";
        let sections = parse_ugc_sections(text, test_valid_time());

        assert_eq!(sections.len(), 1);
        assert_eq!(
            sections[0].zones["ID"]
                .iter()
                .map(|area| area.id)
                .collect::<Vec<_>>(),
            (51..=75).collect::<Vec<_>>()
        );
    }

    #[test]
    fn parse_ugc_multiple_range_pairs_in_single_segment() {
        let text = "MDZ501>502>509>510-121100-\n";
        let sections = parse_ugc_sections(text, test_valid_time());

        assert_eq!(sections.len(), 1);
        assert_eq!(
            sections[0].zones["MD"]
                .iter()
                .map(|area| area.id)
                .collect::<Vec<_>>(),
            vec![501, 502, 509, 510]
        );
    }

    #[test]
    fn parse_ugc_combines_abbreviated_and_standard_ranges() {
        let text = "MTZ028>42-056>058-112100-\n";
        let sections = parse_ugc_sections(text, test_valid_time());

        assert_eq!(sections.len(), 1);
        let ids = sections[0].zones["MT"]
            .iter()
            .map(|area| area.id)
            .collect::<Vec<_>>();
        assert!(ids.starts_with(&(28..=42).collect::<Vec<_>>()));
        assert!(ids.ends_with(&[56, 57, 58]));
    }

    #[test]
    fn parse_pyiem_nm_county_sample_keeps_dense_county_expansion() {
        let text = "NMC001-005>007-011-019-027-028-031-033-039-041-043-045-047-049-053-055-057-061-040300-\n";
        let sections = parse_ugc_sections(text, test_valid_time());

        assert_eq!(sections.len(), 1);
        assert_eq!(
            ids(&sections[0].counties["NM"]),
            vec![
                1, 5, 6, 7, 11, 19, 27, 28, 31, 33, 39, 41, 43, 45, 47, 49, 53, 55, 57, 61
            ]
        );
        assert!(
            sections[0].counties["NM"]
                .iter()
                .any(|area| area.id == 6 && area.name == Some("Cibola"))
        );
    }

    #[test]
    fn parse_ugc_multiple() {
        let text = "IAC001-IAC003-IAC005-051200-\n";
        let sections = parse_ugc_sections(text, test_valid_time());

        assert_eq!(sections.len(), 1);
        assert_eq!(ids(&sections[0].counties["IA"]), vec![1, 3, 5]);
    }

    #[test]
    fn candidate_spanning_more_than_eight_lines_is_supported() {
        let text = "\
IAC001-\n\
003-\n\
005-\n\
007-\n\
009-\n\
011-\n\
013-\n\
015-\n\
017-\n\
019-\n\
051200-\n";
        let sections = parse_ugc_sections(text, test_valid_time());

        assert_eq!(sections.len(), 1);
        assert_eq!(
            ids(&sections[0].counties["IA"]),
            vec![1, 3, 5, 7, 9, 11, 13, 15, 17, 19]
        );
    }

    #[test]
    fn block_terminated_by_blank_line_reports_unfinished_candidate() {
        let text = "IAC001-\n\nNEXT SECTION:\n";
        let (sections, issues) = parse_ugc_sections_with_issues(text, test_valid_time());

        assert!(sections.is_empty());
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].code, "invalid_ugc_format");
    }

    #[test]
    fn block_terminated_by_next_section_after_expiration_still_parses() {
        let text = "IAC001-051200-\nLAT...LON 4123 09312\n";
        let sections = parse_ugc_sections(text, test_valid_time());

        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].counties["IA"][0].id, 1);
    }

    #[test]
    fn mixed_comma_and_hyphen_shorthand_segments_parse() {
        let text = "IAC001,003-005>007-051200-\n";
        let sections = parse_ugc_sections(text, test_valid_time());

        assert_eq!(sections.len(), 1);
        assert_eq!(ids(&sections[0].counties["IA"]), vec![1, 3, 5, 6, 7]);
    }

    #[test]
    fn invalid_expiration_fragment_reports_unfinished_candidate() {
        let text = "IAC001-\nBROKEN CONTINUATION\n";
        let (sections, issues) = parse_ugc_sections_with_issues(text, test_valid_time());

        assert!(sections.is_empty());
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].code, "invalid_ugc_format");
    }

    #[test]
    fn wrapped_prefix_does_not_start_a_new_header() {
        let (sections, issues) = parse_ugc_sections_with_issues(
            "ANZ530>543-DCZ001-MDZ008-011-013-014-016>018-504-506-508-\nVAZ053>057-527-282000-",
            test_valid_time(),
        );
        assert!(issues.is_empty(), "{issues:?}");
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].marine_zones["AN"].len(), 14);
        assert_eq!(sections[0].zones["VA"].len(), 6);
    }

    #[test]
    fn marine_zone_has_current_nws_metadata() {
        let sections = parse_ugc_sections("GMZ751-752-755-281000-", test_valid_time());
        let first = &sections[0].marine_zones["GM"][0];
        assert_eq!(first.id, 751);
        assert!(
            first
                .name
                .expect("known GMZ751 name")
                .contains("Mexico Beach")
        );
        assert!(first.lat.unwrap() > 29. && first.lon.unwrap() < -85.);
    }

    #[test]
    fn discussion_lists_do_not_consume_headers() {
        let text = "     MEZ011-015>017-029>032.\n     High Wind Watch for\n     ANZ050>052-080-081.\nGAZ005>009-013>016.\nMEZ011-015>017-\n    029>032.\nHigh Wind Watch for\nMEZ011-272100-\n";
        let (sections, issues) = parse_ugc_sections_with_issues(text, test_valid_time());
        assert!(issues.is_empty(), "{issues:?}");
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].zones["ME"][0].id, 11);
    }

    #[test]
    fn dotted_advisory_lines_do_not_start_ugc_capture() {
        let text = "AKZ321.WinterWeatherAdvisoryfrom4AMto4PMAKDTWednesdayforAKZ323.";
        let (sections, issues) = parse_ugc_sections_with_issues(text, test_valid_time());

        assert!(sections.is_empty());
        assert!(issues.is_empty());
    }

    #[test]
    fn unfinished_ugc_candidates_report_diagnostics_without_metar_false_positive() {
        let text = "OVC002\nWAZ040-10630-\n";
        let (sections, issues) = parse_ugc_sections_with_issues(text, test_valid_time());

        assert!(sections.is_empty());
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].code, "invalid_ugc_format");
        assert!(
            issues[0]
                .line
                .as_deref()
                .is_some_and(|line| line.starts_with("WAZ040"))
        );
    }

    #[test]
    fn unfinished_ugc_candidate_keeps_valid_sibling() {
        let text = "IAC001-\n\nNEC001-051200-\n";
        let (sections, issues) = parse_ugc_sections_with_issues(text, test_valid_time());

        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].counties["NE"][0].id, 1);
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].code, "invalid_ugc_format");
    }

    #[test]
    fn unicode_ugc_segment_reports_issue_without_panicking() {
        let text = "IAC001-ééé-051200-\n";
        let (sections, issues) = parse_ugc_sections_with_issues(text, test_valid_time());

        assert!(sections.is_empty());
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].code, "invalid_ugc_codes");
    }

    #[test]
    fn stale_expiration_stays_in_reference_month() {
        let sections = parse_ugc_sections("IAC001-051100-\n", test_valid_time());

        assert_eq!(sections.len(), 1);
        assert_eq!(
            sections[0].expires,
            Utc.with_ymd_and_hms(2025, 3, 5, 11, 0, 0).unwrap()
        );
    }

    #[test]
    fn audit_purge_time_delimits_glued_location_names() {
        let sections = super::parse_ugc_sections(
            "SCZ058-292100-Central Horry-\nIncluding Conway",
            chrono::Utc::now(),
        );
        assert_eq!(sections.len(), 1);
    }

    #[test]
    fn expiration_rolls_across_month_and_leap_day_midnight() {
        let month_ref = Utc.with_ymd_and_hms(2026, 3, 31, 23, 55, 0).unwrap();
        let month_sections = parse_ugc_sections("IAC001-010005-\n", month_ref);
        assert_eq!(
            month_sections[0].expires,
            Utc.with_ymd_and_hms(2026, 4, 1, 0, 5, 0).unwrap()
        );

        let leap_ref = Utc.with_ymd_and_hms(2024, 2, 29, 23, 55, 0).unwrap();
        let leap_sections = parse_ugc_sections("IAC001-010005-\n", leap_ref);
        assert_eq!(
            leap_sections[0].expires,
            Utc.with_ymd_and_hms(2024, 3, 1, 0, 5, 0).unwrap()
        );
    }
}
