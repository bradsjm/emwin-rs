//! Structured SIGMET bulletin parsing.

use serde::Serialize;

use crate::{LatLonPolygon, parse_latlon_polygons};

/// SIGMET bulletin containing multiple SIGMET sections.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SigmetBulletin {
    /// Individual SIGMET sections in the bulletin
    pub sections: Vec<SigmetSection>,
}

/// Individual SIGMET section with normalized validity and geometry.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SigmetSection {
    /// Section kind such as `convective` or `international`
    pub kind: String,
    /// Series identifier (e.g., `SIERRA`, `TANGO`)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub series: Option<String>,
    /// SIGMET alphanumeric identifier
    #[serde(skip_serializing_if = "Option::is_none")]
    pub identifier: Option<String>,
    /// Hazard type description (e.g., `EMBD TS`)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hazard: Option<String>,
    /// Valid from time (DDHHMM)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub valid_from: Option<String>,
    /// Valid until time (DDHHMM or HHMMZ)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub valid_to: Option<String>,
    /// Originating weather office (e.g., `KZAK`)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    /// Raw states/areas text from convective products
    #[serde(skip_serializing_if = "Option::is_none")]
    pub states_raw: Option<String>,
    /// Raw location/fix expression
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fixes_raw: Option<String>,
    /// Polygon geometry only when directly encoded in the bulletin
    #[serde(skip_serializing_if = "Option::is_none")]
    pub geometry: Option<LatLonPolygon>,
    /// True when the section is a cancellation
    pub is_cancellation: bool,
    /// Complete raw text of this SIGMET section
    pub raw: String,
}

/// Parses a SIGMET bulletin from text content.
pub(crate) fn parse_sigmet_bulletin(text: &str) -> Option<SigmetBulletin> {
    let sections = split_sigmet_sections(text);
    if sections.is_empty() {
        return None;
    }

    let parsed = sections
        .into_iter()
        .filter_map(|raw| {
            parse_convective_section(&raw)
                .or_else(|| parse_header_section(&raw))
                .or_else(|| parse_cancellation_section(&raw))
        })
        .collect::<Vec<_>>();

    (!parsed.is_empty()).then_some(SigmetBulletin { sections: parsed })
}

/// Fallback parsing for cancellation sections with incomplete headers.
fn parse_cancellation_section(raw: &str) -> Option<SigmetSection> {
    // Marker detection works on normalized case before returning a minimal section.
    let upper = raw.to_ascii_uppercase();
    if !contains_cancellation_marker(&upper) {
        return None;
    }

    Some(SigmetSection {
        kind: "cancellation".to_string(),
        series: None,
        identifier: extract_identifier(&upper),
        hazard: None,
        valid_from: None,
        valid_to: None,
        origin: None,
        states_raw: None,
        fixes_raw: None,
        geometry: None,
        is_cancellation: true,
        raw: raw.to_string(),
    })
}

/// Recognizes both `CNL SIGMET` and `CNL <origin> SIGMET` cancellation markers.
fn contains_cancellation_marker(upper: &str) -> bool {
    let tokens = upper.split_whitespace().collect::<Vec<_>>();
    tokens
        .windows(2)
        .any(|pair| (pair[0] == "CANCEL" || pair[0] == "CNL") && pair[1] == "SIGMET")
        || tokens
            .windows(3)
            .any(|triple| triple[0] == "CNL" && triple[2] == "SIGMET")
}

/// Splits SIGMET text into individual sections in a single pass over the lines.
fn split_sigmet_sections(text: &str) -> Vec<String> {
    let mut sections = Vec::new();
    let mut current = String::new();

    for raw_line in text.lines() {
        let line = strip_control_chars(raw_line);
        let trimmed = line.trim();
        if trimmed.is_empty() {
            push_section(&mut sections, &mut current);
            continue;
        }
        if trimmed.starts_with("^^") {
            continue;
        }
        if trimmed.starts_with("OUTLOOK VALID ") {
            push_section(&mut sections, &mut current);
            break;
        }
        if starts_new_section(trimmed) && !current.is_empty() {
            push_section(&mut sections, &mut current);
        }
        if !current.is_empty() {
            current.push('\n');
        }
        current.push_str(trimmed);
    }

    push_section(&mut sections, &mut current);
    sections
}

/// A negative report is a complete section, not a cancellation or an empty bulletin.
const NO_CONVECTION: &str = "CONVECTIVE SIGMET...NONE";

/// Recognize section boundaries even when the transmission omits blank lines.
fn starts_new_section(line: &str) -> bool {
    line == NO_CONVECTION
        || line.starts_with("CONVECTIVE SIGMET ")
        || line.starts_with("KZAK SIGMET ")
        || line.starts_with("SIGMET ")
        || starts_with_icao_sigmet(line)
}

fn starts_with_icao_sigmet(line: &str) -> bool {
    let mut parts = line.split_whitespace();
    let Some(origin) = parts.next() else {
        return false;
    };
    let Some(sigmet) = parts.next() else {
        return false;
    };
    origin.len() == 4 && origin.chars().all(|ch| ch.is_ascii_uppercase()) && sigmet == "SIGMET"
}

fn push_section(sections: &mut Vec<String>, current: &mut String) {
    if current.is_empty() {
        return;
    }
    sections.push(std::mem::take(current));
}

/// Decode domestic notices, including explicit reports of no qualifying activity.
fn parse_convective_section(raw: &str) -> Option<SigmetSection> {
    if raw == NO_CONVECTION {
        return Some(SigmetSection {
            kind: "none".into(),
            series: Some("convective".into()),
            identifier: None,
            hazard: None,
            valid_from: None,
            valid_to: None,
            origin: None,
            states_raw: None,
            fixes_raw: None,
            geometry: None,
            is_cancellation: false,
            raw: raw.to_owned(),
        });
    }
    let mut lines = raw.lines();
    let first = lines.next()?;
    let identifier = first.strip_prefix("CONVECTIVE SIGMET ")?;
    if identifier.is_empty() || identifier.contains(' ') {
        return None;
    }

    let mut valid_to = None;
    let mut states_buffer = String::new();
    let mut fixes_raw = None::<String>;
    let mut hazard = hazard_from_descriptor(first).map(str::to_string);

    for line in lines {
        if let Some(time) = line.strip_prefix("VALID UNTIL ") {
            if is_hhmmz(time) {
                valid_to = Some(time.to_string());
            }
            continue;
        }
        if let Some(fixes) = line.strip_prefix("FROM ") {
            fixes_raw = Some(fixes.trim().to_string());
            if hazard.is_none() {
                hazard = hazard_from_descriptor(line).map(str::to_string);
            }
            continue;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if fixes_raw.is_none() && looks_like_location_line(trimmed) {
            fixes_raw = Some(trimmed.to_string());
            continue;
        }
        if hazard.is_none() {
            hazard = hazard_from_descriptor(line).map(str::to_string);
        }
        if !states_buffer.is_empty() {
            states_buffer.push(' ');
        }
        states_buffer.push_str(trimmed);
    }

    Some(SigmetSection {
        kind: "convective".to_string(),
        series: Some("convective".to_string()),
        identifier: Some(identifier.to_string()),
        hazard,
        valid_from: None,
        valid_to,
        origin: None,
        states_raw: (!states_buffer.is_empty()).then_some(states_buffer),
        fixes_raw,
        geometry: None,
        is_cancellation: false,
        raw: raw.to_string(),
    })
}

/// Recognizes the short location lines used by convective SIGMETs without `FROM`.
fn looks_like_location_line(line: &str) -> bool {
    let mut parts = line.split_whitespace();
    let Some(place) = parts.next() else {
        return false;
    };
    let Some(fix) = parts.next() else {
        return false;
    };
    if parts.next().is_some() {
        return false;
    }
    place.as_bytes().first().is_some_and(u8::is_ascii_digit)
        && matches!(place.as_bytes().last(), Some(b'N' | b'S' | b'E' | b'W'))
        && fix.chars().all(|ch| ch.is_ascii_uppercase())
}

/// Parses oceanic, international and cancellation headers with explicit validity.
fn parse_header_section(raw: &str) -> Option<SigmetSection> {
    // Tokenize the compact section once to walk header fields in order.
    let compact = compact_section(raw);
    let tokens = compact.split_whitespace().collect::<Vec<_>>();
    let mut index = 0;
    // Multiple responsible offices can precede the SIGMET keyword.
    let mut origins = Vec::new();
    while let Some(token) = tokens.get(index).copied() {
        if token == "SIGMET" {
            break;
        }
        if token.len() != 4
            || !token.bytes().all(|byte| byte.is_ascii_uppercase())
            || origins.len() >= 8
        {
            return None;
        }
        origins.push(token);
        index += 1;
    }
    if origins.is_empty() || tokens.get(index).copied() != Some("SIGMET") {
        return None;
    }
    index += 1;

    // The identifier may be series-prefixed or a bare number before VALID.
    let first = *tokens.get(index)?;
    index += 1;
    let (series, identifier) = if tokens.get(index).copied() == Some("VALID") {
        (None, first.to_string())
    } else {
        let second = *tokens.get(index)?;
        index += 1;
        (Some(first.to_string()), second.to_string())
    };
    if tokens.get(index).copied() != Some("VALID") {
        return None;
    }
    index += 1;
    // Validity must carry both DDHHMM endpoints.
    let validity = *tokens.get(index)?;
    let (valid_from, valid_to) = validity.split_once('/')?;
    if !is_ddhhmm(valid_from) || !is_ddhhmm(valid_to) {
        return None;
    }

    // Cancellation notices keep the same header metadata as normal sections.
    let is_cancellation = contains_cancellation_marker(&compact.to_ascii_uppercase());
    // Prefer explicit LAT...LON polygons, then direct SIGMET coordinate lists.
    let fixes_raw = extract_fixes_after_fir(&compact, is_cancellation);
    let geometry = parse_latlon_polygons(raw)
        .into_iter()
        .next()
        .or_else(|| parse_explicit_sigmet_polygon(raw));

    Some(SigmetSection {
        kind: if is_cancellation {
            "cancellation".to_string()
        } else {
            "international".to_string()
        },
        series,
        identifier: Some(identifier),
        hazard: hazard_from_descriptor(&compact).map(str::to_string),
        valid_from: Some(valid_from.to_string()),
        valid_to: Some(valid_to.to_string()),
        origin: Some(origins[0].to_string()),
        states_raw: None,
        fixes_raw,
        geometry,
        is_cancellation,
        raw: raw.to_string(),
    })
}

/// Extracts the fix or hazard expression following the `FIR` designator.
fn extract_fixes_after_fir(compact: &str, is_cancellation: bool) -> Option<String> {
    // Locate the FIR designator without changing the preserved source casing.
    let upper = compact.to_ascii_uppercase();
    let position = upper.find(" FIR")?;
    // Drop punctuation separating the header from its fix expression.
    let rest = compact[position + 4..]
        .trim_start_matches(|ch: char| ch == '.' || ch == ',' || ch.is_whitespace());
    // Remove the sentence terminator before exposing the fix text.
    let trimmed = rest.trim_end_matches('.').trim();
    if trimmed.is_empty()
        || (is_cancellation
            && (trimmed.to_ascii_uppercase().starts_with("CNL ")
                || trimmed.to_ascii_uppercase().starts_with("CANCEL ")))
    {
        return None;
    }
    Some(trimmed.to_string())
}

/// Builds a polygon only from coordinates explicitly written after the `WI` marker.
fn parse_explicit_sigmet_polygon(raw: &str) -> Option<LatLonPolygon> {
    // Strip punctuation so coordinate tokens can be parsed uniformly.
    let tokens = raw
        .split_whitespace()
        .map(|token| token.trim_matches(|ch: char| !ch.is_ascii_alphanumeric()))
        .filter(|token| !token.is_empty())
        .collect::<Vec<_>>();
    // Explicit polygons start after the standalone `WI` token, excluding hazard positions.
    let marker = tokens.iter().position(|token| *token == "WI")?;
    // Only three or more explicitly written vertices become geometry.
    let mut points = Vec::new();
    // Start coordinate scanning immediately after the `WI` marker.
    let mut index = marker + 1;
    while index < tokens.len() {
        if let Some(point) = parse_combined_coordinate(tokens[index]) {
            points.push(point);
            index += 1;
            continue;
        }
        if let Some(lat) = parse_sigmet_latitude(tokens[index])
            && let Some(lon) = tokens
                .get(index + 1)
                .and_then(|token| parse_sigmet_longitude(token))
        {
            points.push((lat, lon));
            index += 2;
            continue;
        }
        index += 1;
    }
    (points.len() >= 3)
        .then(|| LatLonPolygon::from_points(points).ok())
        .flatten()
}

/// Parses a packed coordinate such as `N2220E14456` or `N12E156`.
fn parse_combined_coordinate(token: &str) -> Option<(f64, f64)> {
    // The latitude hemisphere is always the first byte.
    let first = *token.as_bytes().first()?;
    let lat_sign = match first {
        b'N' => 1.0,
        b'S' => -1.0,
        _ => return None,
    };
    // Split on the longitude hemisphere after the latitude digits.
    let lon_offset = token[1..].find(['E', 'W'])? + 1;
    let lon_byte = *token.as_bytes().get(lon_offset)?;
    let lon_sign = match lon_byte {
        b'E' => 1.0,
        b'W' => -1.0,
        _ => return None,
    };
    // Convert each component before applying hemisphere signs.
    let lat = parse_latitude_component(&token[1..lon_offset])? * lat_sign;
    let lon = parse_longitude_component(&token[lon_offset + 1..])? * lon_sign;
    Some((lat, lon))
}

/// Parses a standalone hemisphere-prefixed latitude token.
fn parse_sigmet_latitude(token: &str) -> Option<f64> {
    let first = *token.as_bytes().first()?;
    let sign = match first {
        b'N' => 1.0,
        b'S' => -1.0,
        _ => return None,
    };
    parse_latitude_component(&token[1..]).map(|value| value * sign)
}

/// Parses a standalone hemisphere-prefixed longitude token.
fn parse_sigmet_longitude(token: &str) -> Option<f64> {
    let first = *token.as_bytes().first()?;
    let sign = match first {
        b'E' => 1.0,
        b'W' => -1.0,
        _ => return None,
    };
    parse_longitude_component(&token[1..]).map(|value| value * sign)
}

/// Converts latitude digits in degrees or degrees-minutes form.
fn parse_latitude_component(digits: &str) -> Option<f64> {
    if !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    // Two digits are whole degrees; four digits include minutes.
    let value = match digits.len() {
        2 => digits.parse::<f64>().ok()?,
        4 => {
            let degrees = digits[..2].parse::<f64>().ok()?;
            let minutes = digits[2..].parse::<f64>().ok()?;
            if minutes >= 60.0 {
                return None;
            }
            degrees + minutes / 60.0
        }
        _ => return None,
    };
    (value <= 90.0).then_some(value)
}

/// Converts longitude digits in degrees or degrees-minutes form.
fn parse_longitude_component(digits: &str) -> Option<f64> {
    if !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    // Three digits are whole degrees; five digits include minutes.
    let value = match digits.len() {
        3 => digits.parse::<f64>().ok()?,
        5 => {
            let degrees = digits[..3].parse::<f64>().ok()?;
            let minutes = digits[3..].parse::<f64>().ok()?;
            if minutes >= 60.0 {
                return None;
            }
            degrees + minutes / 60.0
        }
        _ => return None,
    };
    (value <= 180.0).then_some(value)
}

fn compact_section(raw: &str) -> String {
    let mut compact = String::with_capacity(raw.len());
    let mut pending_space = false;

    for ch in raw.chars() {
        if ch.is_ascii_whitespace() {
            pending_space = true;
            continue;
        }

        if pending_space && !compact.is_empty() {
            compact.push(' ');
        }
        pending_space = false;
        compact.push(ch);
    }

    compact
}

fn strip_control_chars(line: &str) -> String {
    line.chars()
        .filter(|ch| !ch.is_ascii_control() || ch.is_ascii_whitespace())
        .collect()
}

fn hazard_from_descriptor(line: &str) -> Option<&'static str> {
    let upper = line.to_ascii_uppercase();
    if upper.contains("SEV EMBD TS") {
        return Some("SEV EMBD TS");
    }
    if upper.contains("EMBD TS") {
        return Some("EMBD TS");
    }
    if upper.contains("SEV TS") {
        return Some("SEV TS");
    }
    if upper.contains(" TS") || upper.starts_with("TS ") || upper.contains("TS.") {
        return Some("TS");
    }
    if upper.contains("TURB") {
        return Some("TURB");
    }
    if upper.contains("ICE") {
        return Some("ICE");
    }
    if upper.contains("VA CLD") || upper.contains("VA ERUPTION") {
        return Some("VA");
    }
    None
}

fn extract_identifier(upper: &str) -> Option<String> {
    let mut parts = upper.split_whitespace();
    while let Some(token) = parts.next() {
        if token == "SIGMET" {
            return parts.next().map(str::to_string);
        }
    }
    None
}

fn is_ddhhmm(token: &str) -> bool {
    token.len() == 6 && token.chars().all(|ch| ch.is_ascii_digit())
}

fn is_hhmmz(token: &str) -> bool {
    token.len() == 5 && token.ends_with('Z') && token[..4].chars().all(|ch| ch.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::parse_sigmet_bulletin;

    #[test]
    fn parses_convective_sigmet_sections() {
        let text = "CONVECTIVE SIGMET 54E\nVALID UNTIL 1355Z\nPA VA NC WV OH TN KY\nFROM 10NW EWC-40NNE HNN-20ESE VXV\nLINE EMBD TS 35 NM WIDE MOV FROM 24020KT. TOPS TO FL340.\n";
        let bulletin = parse_sigmet_bulletin(text).expect("sigmet bulletin should parse");

        assert_eq!(bulletin.sections.len(), 1);
        assert_eq!(bulletin.sections[0].identifier.as_deref(), Some("54E"));
        assert_eq!(bulletin.sections[0].hazard.as_deref(), Some("EMBD TS"));
        assert!(bulletin.sections[0].geometry.is_none());
    }

    #[test]
    fn parses_international_sigmet_sections() {
        let text = "WAAF SIGMET 05 VALID 090100/090700 WAAA-\nWAAF UJUNG PANDANG FIR VA ERUPTION MT IBU PSN N0129 E12738 VA CLD\nOBS AT 0040Z WI N0129 E12737 - N0131 E12738 - N0129 E12751 - N0117\nE12744 - N0129 E12737 SFC/FL070 MOV SE 10KT NC=\n";
        let bulletin = parse_sigmet_bulletin(text).expect("sigmet bulletin should parse");

        assert_eq!(bulletin.sections.len(), 1);
        assert_eq!(bulletin.sections[0].origin.as_deref(), Some("WAAF"));
        assert_eq!(bulletin.sections[0].identifier.as_deref(), Some("05"));
        assert_eq!(bulletin.sections[0].valid_from.as_deref(), Some("090100"));
    }

    #[test]
    fn keeps_cancellation_sections() {
        let text = "KZAK SIGMET ALFA 3 VALID 090100/090700 KZAK-\nCANCEL SIGMET ALFA 2.\n";
        let bulletin = parse_sigmet_bulletin(text).expect("sigmet bulletin should parse");

        assert_eq!(bulletin.sections.len(), 1);
        assert!(bulletin.sections[0].is_cancellation);
        assert_eq!(bulletin.sections[0].series.as_deref(), Some("ALFA"));
        assert_eq!(bulletin.sections[0].identifier.as_deref(), Some("3"));
        assert_eq!(bulletin.sections[0].valid_from.as_deref(), Some("090100"));
    }

    #[test]
    fn parses_multiple_origin_sigmet_and_explicit_polygon() {
        let text = "KZNY KZMA SIGMET ALFA 4 VALID 111915/112315 KKCI-\nNEW YORK OCEANIC FIR MIAMI OCEANIC FIR FRQ TS OBS AT 1915Z WI\nN3100 W07600 - N2930 W06600 - N2630 W07700 - N3100 W07600. TOP\nFL450. MOV SE 30KT. INTSF.\n";
        let bulletin = parse_sigmet_bulletin(text).expect("sigmet bulletin should parse");

        let section = &bulletin.sections[0];
        assert_eq!(section.origin.as_deref(), Some("KZNY"));
        assert_eq!(section.series.as_deref(), Some("ALFA"));
        assert_eq!(section.identifier.as_deref(), Some("4"));
        assert_eq!(section.valid_from.as_deref(), Some("111915"));
        assert_eq!(section.valid_to.as_deref(), Some("112315"));
        let geometry = section.geometry.as_ref().expect("explicit SIGMET polygon");
        assert_eq!(geometry.points.len(), 4);
    }

    #[test]
    fn leaves_named_fix_only_sigmet_without_geometry() {
        let text = "CONVECTIVE SIGMET 17C\nVALID UNTIL 0155Z\nNM\n30ESE FTI\nDVLPG ISOL SEV TS D30 MOV FROM 32010KT. TOPS ABV FL450.\n";
        let bulletin = parse_sigmet_bulletin(text).expect("sigmet bulletin should parse");

        let section = &bulletin.sections[0];
        assert_eq!(section.fixes_raw.as_deref(), Some("30ESE FTI"));
        assert!(section.geometry.is_none());
    }

    #[test]
    fn explicit_sigmet_polygon_starts_at_wi_marker() {
        let text = "WAAF SIGMET 05 VALID 090100/090700 WAAA-\nWAAF UJUNG PANDANG FIR VA ERUPTION MT IBU PSN N0129 E12738 VA CLD\nOBS AT 0040Z WI N0129 E12737 - N0131 E12738 - N0129 E12751 - N0117\nE12744 - N0129 E12737 SFC/FL070 MOV SE 10KT NC=\n";
        let bulletin = parse_sigmet_bulletin(text).expect("sigmet bulletin should parse");

        let geometry = bulletin.sections[0]
            .geometry
            .as_ref()
            .expect("explicit SIGMET polygon");
        assert_eq!(geometry.points.len(), 5);
        assert_eq!(geometry.points.first(), geometry.points.last());
        let (_, first_lon) = geometry.points[0];
        assert!((first_lon - (127.0 + 37.0 / 60.0)).abs() < 1e-9);
    }
}
