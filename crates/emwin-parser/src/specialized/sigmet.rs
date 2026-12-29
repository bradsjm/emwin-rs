//! Structured SIGMET bulletin parsing.

use geo::{Bearing, Buffer, Destination, Distance, Geodesic, LineString, Point};
use serde::Serialize;
use std::collections::HashMap;
use std::sync::OnceLock;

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
    /// Explicit polygon or estimated domestic footprint from a complete chain of FAA fixes.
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
            // Blank lines sometimes separate a FROM chain from its descriptor.
            if current.starts_with("CONVECTIVE SIGMET ") {
                continue;
            }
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
    // A FROM chain may wrap before a fix or continue after a hyphen.
    let mut fixes_raw = None::<String>;
    // Only explicit FROM expressions can define a polygon or a corridor.
    let mut collecting = false;
    // Capture the shape and published width separately from storm movement.
    let mut descriptor = String::new();
    let mut hazard = hazard_from_descriptor(first).map(str::to_string);

    for line in lines {
        if let Some(time) = line.strip_prefix("VALID UNTIL ") {
            if is_hhmmz(time) {
                valid_to = Some(time.to_string());
            }
            continue;
        }
        if let Some(fixes) = line.strip_prefix("FROM ")
            && fixes_raw.is_none()
        {
            fixes_raw = Some(fixes.trim().to_string());
            collecting = true;
            continue;
        }
        let trimmed = line.trim();
        if collecting {
            if trimmed
                .split_whitespace()
                .any(|word| matches!(word, "AREA" | "LINE" | "ISOL"))
            {
                collecting = false;
            } else if let Some(fixes) = &mut fixes_raw {
                fixes.push(' ');
                fixes.push_str(trimmed);
                continue;
            }
        }
        if fixes_raw.is_none() && looks_like_location_line(trimmed) {
            fixes_raw = Some(trimmed.to_string());
            continue;
        }
        if hazard.is_none() {
            hazard = hazard_from_descriptor(line).map(str::to_string);
        }
        if fixes_raw.is_some() {
            descriptor.push(' ');
            descriptor.push_str(trimmed);
            continue;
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
        geometry: fixes_raw
            .as_deref()
            .and_then(|fixes| convective_geometry(fixes, &descriptor)),
        fixes_raw,
        is_cancellation: false,
        raw: raw.to_string(),
    })
}

/// Convert nautical miles to the units of geodesic and planar geometry.
const METRES_PER_NM: f64 = 1852.0;

/// Resolve a radio navigation aid or a compass offset, never a same-named airport.
pub(super) fn fix_point(expression: &str) -> Option<Point> {
    // Read the generated, versioned FAA table only for domestic notices.
    static FIXES: OnceLock<HashMap<String, (f64, f64)>> = OnceLock::new();
    // Parsing an unknown entry must not join the neighboring vertices across a gap.
    let table = FIXES.get_or_init(|| {
        serde_json::from_str(include_str!("../../data/sigmet_fixes.json")).unwrap_or_default()
    });
    // Offset syntax is one integer distance and one compass point before the identifier.
    let fields: Vec<_> = expression.split_whitespace().collect();
    // A single token denotes the aid itself.
    let (offset, code) = match fields.as_slice() {
        [code] => (None, *code),
        [offset, code] => (Some(*offset), *code),
        _ => return None,
    };
    // geo uses longitude first.
    let &(lat, lon) = table.get(code)?;
    // Measure from the aid, not from the previous fix.
    let origin = Point::new(lon, lat);
    // Bare identifiers require no displacement.
    let Some(offset) = offset else {
        return Some(origin);
    };
    // Domestic fixes use up to three digits for the distance.
    let digits = offset.bytes().take_while(u8::is_ascii_digit).count();
    if !(1..=3).contains(&digits) {
        return None;
    }
    // The distance prefix contains ASCII digits only.
    let (miles, direction) = offset.split_at(digits);
    // Each interval on the 16-point compass is 22.5 degrees.
    let compass = [
        "N", "NNE", "NE", "ENE", "E", "ESE", "SE", "SSE", "S", "SSW", "SW", "WSW", "W", "WNW",
        "NW", "NNW",
    ];
    // Invalid bearings must not default to north.
    let bearing = compass.iter().position(|d| *d == direction)? as f64 * 22.5;
    Some(Geodesic.destination(origin, bearing, miles.parse::<f64>().ok()? * METRES_PER_NM))
}

/// Decode a closed area or an explicitly sized line. Never close an open chain by inference.
fn convective_geometry(fixes: &str, descriptor: &str) -> Option<LatLonPolygon> {
    // Reject the entire shape when a single fix cannot be resolved.
    let mut points = fixes
        .split('-')
        .map(fix_point)
        .collect::<Option<Vec<_>>>()?;
    points.dedup();
    // Only the hazard description can supply a width, not the following movement or remarks.
    let words: Vec<_> = descriptor
        .split_whitespace()
        .take_while(|s| !matches!(*s, "MOV" | "STNR" | "TOPS"))
        .collect();
    if words.contains(&"AREA") && !words.contains(&"LINE") {
        if points.len() < 4 || points.first() != points.last() {
            return None;
        }
        return LatLonPolygon::from_points(points.iter().map(|p| (p.y(), p.x())).collect()).ok();
    }
    if !words.contains(&"LINE") || words.contains(&"AREA") || points.len() < 2 {
        return None;
    }
    // The bulletin states the total width, not the distance on each side.
    let width = words.windows(3).find(|s| s[1..] == ["NM", "WIDE"])?[0]
        .parse::<u16>()
        .ok()?;
    if width == 0 {
        return None;
    }
    // Use a local azimuthal equidistant projection about a central fix.
    let origin = points[points.len() / 2];
    // Buffer the projected path in metres.
    let path = LineString::from_iter(points.into_iter().map(|p| {
        // The forward azimuth runs clockwise from north.
        let angle = Geodesic.bearing(origin, p).to_radians();
        // Use the physical distance from the projection origin.
        let distance = Geodesic.distance(origin, p);
        (distance * angle.sin(), distance * angle.cos())
    }));
    // A section can represent only one exterior ring.
    let buffered = path.buffer(f64::from(width) * METRES_PER_NM / 2.);
    // Multipart results cannot fit the section schema.
    let [polygon] = buffered.0.as_slice() else {
        return None;
    };
    if !polygon.interiors().is_empty() {
        return None;
    }
    // Transform the corridor back to the parser's latitude-first convention.
    let ring = polygon
        .exterior()
        .points()
        .map(|p| {
            // Invert the local projection at each exterior point.
            let position =
                Geodesic.destination(origin, p.x().atan2(p.y()).to_degrees(), p.x().hypot(p.y()));
            (position.y(), position.x())
        })
        .collect();
    LatLonPolygon::from_points(ring).ok()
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
    // Validate the start and end clocks separately so only ends allow hour 24.
    if !is_ddhhmm(valid_from, false) || !is_ddhhmm(valid_to, true) {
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
    // Keep separators so a missing vertex cannot disappear between two valid points.
    let spaced = raw.replace('-', " - ");
    // The WI marker distinguishes the area from hazard positions in the preamble.
    let mut tokens = spaced
        .split_whitespace()
        .map(|s| s.trim_matches([',', '.', ';', '=']))
        .peekable();
    tokens.find(|t| *t == "WI")?;
    // Require each explicit vertex, including wrapped pairs, in source order.
    let mut points = Vec::new();
    loop {
        // Read one packed or two separate hemisphere coordinates.
        let token = tokens.next()?;
        points.push(match parse_combined_coordinate(token) {
            Some(point) => point,
            None => (
                parse_sigmet_latitude(token)?,
                parse_sigmet_longitude(tokens.next()?)?,
            ),
        });
        if tokens.next_if_eq(&"-").is_some() {
            continue;
        }
        if !tokens
            .peek()
            .is_some_and(|t| matches!(t.as_bytes(), [b'N' | b'S', b'0'..=b'9', ..]))
        {
            // A detached axis cannot be treated as the end of a polygon.
            if tokens
                .peek()
                .is_some_and(|t| matches!(t.as_bytes(), [b'E' | b'W', b'0'..=b'9', ..]))
            {
                return None;
            }
            break;
        }
    }
    LatLonPolygon::from_points(points).ok()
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
pub(super) fn parse_sigmet_latitude(token: &str) -> Option<f64> {
    let first = *token.as_bytes().first()?;
    let sign = match first {
        b'N' => 1.0,
        b'S' => -1.0,
        _ => return None,
    };
    parse_latitude_component(&token[1..]).map(|value| value * sign)
}

/// Parses a standalone hemisphere-prefixed longitude token.
pub(super) fn parse_sigmet_longitude(token: &str) -> Option<f64> {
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

/// Validate a DDHHMM clock with hour 24 allowed only for an end boundary.
fn is_ddhhmm(token: &str, allow_end_hour: bool) -> bool {
    super::parse_day_hour_minute(token, allow_end_hour).is_some()
}

/// Validate an HHMMZ end clock with hour 24 allowed only at midnight.
fn is_hhmmz(token: &str) -> bool {
    token
        .strip_suffix('Z')
        .is_some_and(|digits| super::parse_hour_minute(digits, true).is_some())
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
        let points = &bulletin.sections[0]
            .geometry
            .as_ref()
            .expect("line corridor")
            .points;
        assert!(points.len() > 5);
        assert_eq!(points.first(), points.last());
        // The first line endpoint is 10 NM northwest of EWC; the cap is 17.5 NM farther.
        let north = points.iter().map(|p| p.0).reduce(f64::max).unwrap();
        assert!((north - 41.235).abs() < 0.015);
    }

    #[test]
    fn convective_geometry_requires_complete_known_chains_and_published_width() {
        let section = |fixes: &str, descriptor: &str| {
            let input = format!(
                "CONVECTIVE SIGMET 7E\nVALID UNTIL 1755Z\nFL AND CSTL WTRS\nFROM {fixes}\n{descriptor} MOV FROM 22010KT."
            );
            parse_sigmet_bulletin(&input).unwrap().sections.remove(0)
        };
        let fl = section(
            "10SSW TRV-50NE PBI-40SSE EYW-80WSW EYW-110WNW\nEYW-10SSW TRV",
            "AREA EMBD TS",
        );
        let p = fl.geometry.unwrap();
        assert_eq!(p.points.len(), 6);
        assert!((p.points[0].0 - 27.524).abs() < 0.003 && (p.points[0].1 + 80.562).abs() < 0.003);
        assert_eq!(p.points.first(), p.points.last());
        assert!(
            section(
                "30W RDU-40N ILM-100ESE CHS-60E OMN-30NNE CRG-30W RDU",
                "AREA TS"
            )
            .geometry
            .is_some()
        );
        assert!(
            section(
                "140NE ACK-180S YSJ-140E ACK-80E ACK-140NE ACK",
                "AREA EMBD TS"
            )
            .geometry
            .is_some()
        );
        for (fixes, kind) in [
            ("TRV-XXX-PBI-EYW-TRV", "AREA TS"),
            ("TRV-PBI-EYW", "AREA TS"),
            ("TRV-20XX PBI-EYW-TRV", "AREA TS"),
            ("TRV-PBI", "LINE TS"),
            ("TRV-PBI", "LINE TS 0 NM WIDE"),
            ("TRV-TRV", "LINE TS 30 NM WIDE"),
        ] {
            assert!(section(fixes, kind).geometry.is_none(), "{fixes} {kind}");
        }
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

    #[test]
    fn explicit_polygon_preserves_wrapped_vertices_and_rejects_corruption() {
        let text = |body: &str| {
            format!(
                r#"WAAF SIGMET 05 VALID 090100/090700 WAAA-
WAAF UJUNG PANDANG FIR VA ERUPTION MT IBU PSN N0129 E12738 VA CLD
OBS AT 0040Z WI {body} SFC/FL070 MOV SE 10KT NC=
"#
            )
        };
        let valid = parse_sigmet_bulletin(&text(
            r#"N0129 E12737 - N0131 E12738 - N0129 E12751 - N0117
E12744 - N0129 E12737"#,
        ))
        .expect("valid SIGMET should parse");
        let geometry = valid.sections[0]
            .geometry
            .as_ref()
            .expect("explicit polygon");
        assert_eq!(geometry.points.len(), 5);
        assert_eq!(geometry.points.first(), geometry.points.last());

        for corrupted in [
            "N0129 E12737 - N0131 BAD - N0129 E12751 - N0117 E12744 - N0129 E12737",
            "N0129 E12737 - N0131 - E12738 - N0129 E12751 - N0117 E12744 - N0129 E12737",
            "N0129 E12737 - N0131 E12738 - N0129 E12751 - N0199 E12744 - N0129 E12737",
            "N0129 E12737 - N0131 E12738 - N0129 E12751 - N0117 E12744 - BOGUS - N0129 E12737",
        ] {
            let bulletin = parse_sigmet_bulletin(&text(corrupted))
                .expect("corrupted SIGMET section should parse");
            assert!(
                bulletin.sections[0].geometry.is_none(),
                "corrupted vertex should not produce geometry: {corrupted}"
            );
        }
    }
    #[test]
    fn rejects_invalid_sigmet_clock_bounds() {
        let header = |validity: &str| {
            format!("KZAK SIGMET ALFA 1 VALID {validity} KKCI-\nOAKLAND OCEANIC FIR EMBD TS.")
        };
        for validity in [
            "000100/010200",
            "320100/010200",
            "012400/020100",
            "010100/012460",
            "010100/012500",
            "010100/0124X0",
        ] {
            assert!(
                parse_sigmet_bulletin(&header(validity)).is_none(),
                "{validity}"
            );
        }
        let bulletin = parse_sigmet_bulletin(&header("010100/012400")).unwrap();
        assert_eq!(bulletin.sections[0].valid_from.as_deref(), Some("010100"));
        assert_eq!(bulletin.sections[0].valid_to.as_deref(), Some("012400"));
        for (until, expected) in [
            ("1355Z", Some("1355Z")),
            ("2400Z", Some("2400Z")),
            ("2460Z", None),
            ("2500Z", None),
            ("12Z", None),
            ("1355", None),
        ] {
            let text = format!(
                "CONVECTIVE SIGMET 54E\nVALID UNTIL {until}\nPA\nFROM 10NW EWC-40NNE HNN-20ESE VXV\nLINE EMBD TS 35 NM WIDE MOV FROM 24020KT."
            );
            let parsed = parse_sigmet_bulletin(&text).unwrap();
            assert_eq!(parsed.sections[0].valid_to.as_deref(), expected, "{until}");
        }
    }
}
