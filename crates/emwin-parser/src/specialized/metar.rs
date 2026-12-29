//! Structured METAR bulletin parsing for WMO collectives without AFOS PIL lines.

use super::aviation_wind as parse_wind;
use super::taf::{TafReport, parse_taf_bulletin};
use crate::ProductParseIssue;
use serde::Serialize;

/// Type of METAR report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MetarReportKind {
    /// Routine METAR observation
    Metar,
    /// Special (non-routine) observation
    Speci,
}

/// Wind block from a METAR observation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MetarWind {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direction_degrees: Option<u16>,
    pub speed_kt: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gust_kt: Option<u16>,
    pub is_variable: bool,
}

/// Sky condition group from a METAR observation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MetarSkyCondition {
    pub cover: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height_ft_agl: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modifier: Option<String>,
}

/// Individual METAR report from a single station.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MetarReport {
    /// Type of report (METAR or SPECI)
    pub kind: MetarReportKind,
    /// ICAO station identifier (e.g., `KBOS`)
    pub station: String,
    /// Observation time in `HHMMSSZ` format
    pub observation_time: String,
    /// True when `COR` was present in the header
    pub correction: bool,
    /// Parsed wind group
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wind: Option<MetarWind>,
    /// Parsed visibility token
    #[serde(skip_serializing_if = "Option::is_none")]
    pub visibility: Option<String>,
    /// Present-weather tokens such as `-RA`
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub weather: Vec<String>,
    /// Parsed sky groups
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sky_conditions: Vec<MetarSkyCondition>,
    /// Air temperature in Celsius
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature_c: Option<i16>,
    /// Dewpoint in Celsius
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dewpoint_c: Option<i16>,
    /// Altimeter setting such as `Q1029` or `A3017`
    #[serde(skip_serializing_if = "Option::is_none")]
    pub altimeter: Option<String>,
    /// Remainder beginning with `RMK`, when present
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remarks: Option<String>,
    /// Complete raw METAR text
    pub raw: String,
}

/// METAR bulletin containing multiple station reports.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MetarBulletin {
    /// Individual METAR reports in the bulletin
    pub reports: Vec<MetarReport>,
    /// Terminal aerodrome forecasts embedded in a mixed weather bulletin.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub embedded_forecasts: Vec<TafReport>,
}

impl MetarBulletin {
    /// Returns the number of reports in the bulletin.
    pub fn report_count(&self) -> usize {
        self.reports.len()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedMetarRef {
    kind: MetarReportKind,
    station: String,
    observation_time: String,
    correction: bool,
    wind: Option<MetarWind>,
    visibility: Option<String>,
    weather: Vec<String>,
    sky_conditions: Vec<MetarSkyCondition>,
    temperature_c: Option<i16>,
    dewpoint_c: Option<i16>,
    altimeter: Option<String>,
    remarks: Option<String>,
}

impl ParsedMetarRef {
    fn into_owned(self, raw: String) -> MetarReport {
        MetarReport {
            kind: self.kind,
            station: self.station,
            observation_time: self.observation_time,
            correction: self.correction,
            wind: self.wind,
            visibility: self.visibility,
            weather: self.weather,
            sky_conditions: self.sky_conditions,
            temperature_c: self.temperature_c,
            dewpoint_c: self.dewpoint_c,
            altimeter: self.altimeter,
            remarks: self.remarks,
            raw,
        }
    }
}

/// Read an explicit report identity without decoding free-form remarks or forecast text.
pub(crate) fn explicit_header(line: &str) -> Option<(MetarReportKind, &str, &str)> {
    // Four fields cover both correction placements and a separate station.
    let mut words = line.split_ascii_whitespace();
    // Compact and space-separated station prefixes occur in the same feeds.
    let marker = words.next()?;
    // Identify the observation type before accepting a station.
    let (kind, suffix) = marker
        .strip_prefix("METAR")
        .map(|s| (MetarReportKind::Metar, s))
        .or_else(|| {
            marker
                .strip_prefix("SPECI")
                .map(|s| (MetarReportKind::Speci, s))
        })?;
    // A compact prefix already includes the station, so retain its suffix.
    let first = if suffix.is_empty() {
        words.next()?
    } else {
        suffix
    };
    // Recognize a boundary before validating the observation.
    // COR can precede or follow the station.
    let mut fields = std::iter::once(first)
        .chain(words)
        .filter(|word| *word != "COR");
    // Do not classify free text as a dropped collective observation.
    let station = fields.next()?;
    // Keep attached fields outside the clock slot.
    let clock = fields.next()?;
    // A damaged or absent Z prevents decoding but not recognition.
    let clock = clock
        .get(..7)
        .filter(|time| time.ends_with('Z'))
        .unwrap_or(clock);
    // One intact slot is enough evidence to diagnose the other, not to decode it.
    ((is_metar_station(station) && looks_like_clock(clock)) || is_observation_time(clock))
        .then_some((kind, station, clock))
}

/// A UTC suffix or a largely numeric clock slot is boundary evidence, not a decoded time.
fn looks_like_clock(token: &str) -> bool {
    token.ends_with('Z') || token.bytes().filter(u8::is_ascii_digit).count() >= 5
}

/// Parser family selected for one source fragment inside a bulletin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReportSegmentKind {
    /// Fragment handled by the METAR observation parser.
    Metar,
    /// Forecast block handed to the existing TAF parser.
    EmbeddedForecast,
}

/// Source slice and parser family preserved in bulletin order.
struct ReportSegment<'a> {
    /// Fragment text without its trailing report separator.
    text: &'a str,
    /// Family selected from the fragment header.
    kind: ReportSegmentKind,
}

/// Split on the forecast header shape before validating the forecast itself.
fn starts_embedded_taf(line: &str) -> bool {
    // A marker is conclusive even when the next field is damaged.
    let mut tokens = line.split_ascii_whitespace();
    // An intact time pair can identify a boundary even without a usable station.
    let Some(first) = tokens.next() else {
        return false;
    };
    if first == "TAF" {
        return true;
    }
    if !super::taf::is_issue_time_token(first) {
        // Ignore modifiers between the station slot and issue time.
        let Some(clock) = tokens.find(|word| !matches!(*word, "AMD" | "COR")) else {
            return false;
        };
        // Require a valid station if the issue time itself is damaged.
        if !(super::taf::is_issue_time_token(clock)
            || (super::taf::is_station_token(first) && looks_like_clock(clock)))
        {
            return false;
        }
    }
    // With no explicit TAF marker a compact range must be numeric. A damaged
    // wind group also occupies six columns but does not establish a forecast.
    tokens.next().is_some_and(|token| {
        (token.len() != 6 || token.bytes().all(|b| b.is_ascii_digit()))
            && super::taf::looks_like_validity(token)
    })
}

/// Keep collective and station-led tokens but isolate embedded reports before folding whitespace.
fn report_segments(segment: &str) -> Vec<ReportSegment<'_>> {
    // Label fragments so mixed bulletins can route observations and forecasts.
    let mut parts = Vec::new();
    // Track the active fragment start, family and first blank-line end.
    let mut current: Option<(usize, ReportSegmentKind, Option<usize>)> = None;
    // Count physical bytes including CRLF.
    let mut offset = 0;
    for line in segment.split_inclusive('\n') {
        // Explicit headers start observations and station-led TAF headers start forecasts.
        let kind = if explicit_header(line).is_some() {
            Some(ReportSegmentKind::Metar)
        } else if starts_embedded_taf(line) {
            // A wrapped station completes the preceding forecast preamble.
            if let Some((start, ReportSegmentKind::EmbeddedForecast, None)) = current
                && segment[start..offset]
                    .split_ascii_whitespace()
                    .all(|word| matches!(word, "TAF" | "AMD" | "COR"))
            {
                offset += line.len();
                continue;
            }
            Some(ReportSegmentKind::EmbeddedForecast)
        } else {
            None
        };
        if let Some(kind) = kind {
            if let Some((start, current_kind, end)) = current.take() {
                // A blank line ends the preceding report before a later header.
                let end = end.unwrap_or(offset).min(offset);
                if end > start {
                    parts.push(ReportSegment {
                        text: &segment[start..end],
                        kind: current_kind,
                    });
                }
            } else if offset > 0 && parts.is_empty() {
                // A stripped AFOS marker can leave a station-led first observation.
                parts.push(ReportSegment {
                    text: &segment[..offset],
                    kind: ReportSegmentKind::Metar,
                });
            }
            // Start a new report fragment at this header line.
            current = Some((offset, kind, None));
        } else if line.trim().is_empty()
            && let Some((_, _, end)) = current.as_mut()
            && end.is_none()
        {
            // A blank line ends both explicit reports and embedded forecast blocks.
            *end = Some(offset);
        }
        offset += line.len();
    }
    if let Some((start, kind, end)) = current {
        // Keep the first report up to its trailing blank line.
        let end = end.unwrap_or(segment.len()).min(segment.len());
        if end > start {
            parts.push(ReportSegment {
                text: &segment[start..end],
                kind,
            });
        }
    } else if parts.is_empty() {
        // Preserve a markerless segment for the existing station-led fallback.
        parts.push(ReportSegment {
            text: segment,
            kind: ReportSegmentKind::Metar,
        });
    }
    parts
}

/// Parses a METAR bulletin from text content.
pub(crate) fn parse_metar_bulletin(text: &str) -> Option<(MetarBulletin, Vec<ProductParseIssue>)> {
    parse_metar_with_header(text, None)
}

/// Use the stripped text header only when the first segment has no report marker.
pub(crate) fn parse_metar_with_header(
    text: &str,
    header: Option<&str>,
) -> Option<(MetarBulletin, Vec<ProductParseIssue>)> {
    let mut reports = Vec::new();
    let mut issues = Vec::new();
    let mut collective_kind = None;
    // Collect embedded forecast blocks without adding them to observation counts.
    let mut embedded_forecasts = Vec::new();

    for segment in text.split('=').flat_map(report_segments) {
        if segment.kind == ReportSegmentKind::EmbeddedForecast {
            match parse_taf_bulletin(segment.text) {
                Some((bulletin, taf_issues)) => {
                    embedded_forecasts.extend(bulletin.reports);
                    issues.extend(taf_issues);
                }
                None => issues.push(ProductParseIssue::new(
                    "taf_parse",
                    "invalid_taf_report",
                    "Cannot parse embedded TAF report.",
                    Some(normalize_metar_segment(segment.text)),
                )),
            }
            continue;
        }
        let normalized = normalize_metar_segment(segment.text);
        if normalized.is_empty() {
            continue;
        }
        if let Some(kind) = metar_kind(&normalized) {
            collective_kind = Some(kind);
            continue;
        }

        match parse_metar_report_ref(&normalized) {
            Some(parsed) => {
                collective_kind = Some(parsed.kind);
                reports.push(parsed.into_owned(normalized.clone()));
            }
            None => {
                // Restore a stripped marker for diagnostics even if the station itself is damaged.
                let mut inherited_marker = None;
                if collective_kind.is_none() {
                    // Prefer explicit markers even after a sequence number.
                    let tokens = normalized.split_whitespace().collect::<Vec<_>>();
                    if let Some((kind, _, _)) = find_metar_start(&tokens) {
                        collective_kind = Some(kind);
                    } else {
                        collective_kind = header.and_then(metar_kind);
                        if collective_kind.is_some() {
                            inherited_marker = header;
                        }
                    }
                }
                if is_nil_only_station_segment(&normalized) {
                    if normalized.starts_with("METAR ") {
                        collective_kind = Some(MetarReportKind::Metar);
                    } else if normalized.starts_with("SPECI ") {
                        collective_kind = Some(MetarReportKind::Speci);
                    }
                    continue;
                }
                if let Some(parsed) = parse_surface_sa_report_ref(&normalized) {
                    collective_kind = Some(MetarReportKind::Metar);
                    reports.push(parsed.into_owned(normalized.clone()));
                    continue;
                }
                if let Some(parsed) =
                    collective_kind.and_then(|kind| parse_bare_metar_report_ref(&normalized, kind))
                {
                    reports.push(parsed.into_owned(normalized.clone()));
                    continue;
                }
                // Each remaining nonempty collective segment failed all applicable decoders.
                // An SA marker also identifies a failed first report before a collective is known.
                if collective_kind.is_some()
                    || normalized.split_ascii_whitespace().nth(1) == Some("SA")
                    || normalized
                        .split_whitespace()
                        .take_while(|token| !starts_remarks(token))
                        .any(|token| token.contains("METAR") || token.contains("SPECI"))
                {
                    issues.push(ProductParseIssue::new(
                        "metar_parse",
                        "invalid_metar_report",
                        "could not parse METAR/SPECI report from bulletin token",
                        Some(match inherited_marker {
                            Some(marker) => format!("{marker} {normalized}"),
                            None => normalized,
                        }),
                    ));
                }
            }
        }
    }

    (!reports.is_empty() || !embedded_forecasts.is_empty()).then_some((
        MetarBulletin {
            reports,
            embedded_forecasts,
        },
        issues,
    ))
}

/// Normalizes whitespace in a segment by compacting ASCII separators in one pass.
fn normalize_metar_segment(segment: &str) -> String {
    let mut normalized = String::with_capacity(segment.len());
    let mut pending_space = false;

    for ch in segment.chars() {
        if ch.is_ascii_control() && !ch.is_ascii_whitespace() {
            continue;
        }
        if ch.is_ascii_whitespace() {
            pending_space = true;
            continue;
        }

        if pending_space && !normalized.is_empty() {
            normalized.push(' ');
        }
        pending_space = false;
        normalized.push(ch);
    }

    normalized
}

fn is_nil_only_station_segment(segment: &str) -> bool {
    let tokens = segment.split_whitespace().collect::<Vec<_>>();
    matches!(
        tokens.as_slice(),
        [_, "NIL"] | ["METAR", _, "NIL"] | ["SPECI", _, "NIL"]
    )
}

/// Parses a normalized METAR/SPECI segment into owned header fields.
fn parse_metar_report_ref(segment: &str) -> Option<ParsedMetarRef> {
    let tokens = segment.split(' ').collect::<Vec<_>>();
    let (kind, start, inline_station) = find_metar_start(&tokens)?;
    let mut index = start + 1;
    let mut correction = false;

    let station = inline_station.unwrap_or_else(|| {
        let token = tokens.get(index).copied().unwrap_or_default();
        index += 1;
        token
    });
    if station.is_empty() {
        return None;
    }
    if station == "COR" {
        correction = true;
        let next = *tokens.get(index)?;
        index += 1;
        if !is_metar_station(next) {
            return None;
        }
        return parse_metar_body(kind, next, &tokens[index..], correction, segment);
    }

    parse_metar_body(kind, station, &tokens[index..], correction, segment)
}

fn parse_bare_metar_report_ref(segment: &str, kind: MetarReportKind) -> Option<ParsedMetarRef> {
    let tokens = segment.split(' ').collect::<Vec<_>>();
    let mut index = 0;
    let mut correction = false;
    let station = *tokens.get(index)?;
    index += 1;
    if station == "COR" {
        correction = true;
        let next = *tokens.get(index)?;
        index += 1;
        if !is_metar_station(next) {
            return None;
        }
        return parse_metar_body(kind, next, &tokens[index..], correction, segment);
    }
    parse_metar_body(kind, station, &tokens[index..], correction, segment)
}

/// Parse a Canadian surface observation header with a valid clock time.
fn parse_surface_sa_report_ref(segment: &str) -> Option<ParsedMetarRef> {
    // Read the positionally coded SA preamble.
    let tokens = segment.split_whitespace().collect::<Vec<_>>();
    // Require the station before the SA marker.
    let station = *tokens.first()?;
    // Distinguish SA from a METAR station.
    let report_marker = *tokens.get(1)?;
    // SA reports carry no day in this field.
    let hhmm = *tokens.get(2)?;
    if !is_sa_station(station)
        || report_marker != "SA"
        || super::parse_hour_minute(hhmm, false).is_none()
    {
        return None;
    }

    Some(ParsedMetarRef {
        kind: MetarReportKind::Metar,
        station: station.to_string(),
        observation_time: format!("{hhmm}00Z"),
        correction: false,
        wind: None,
        visibility: None,
        weather: Vec::new(),
        sky_conditions: Vec::new(),
        temperature_c: None,
        dewpoint_c: None,
        altimeter: None,
        remarks: None,
    })
}

fn is_sa_station(token: &str) -> bool {
    (3..=4).contains(&token.len()) && token.chars().all(|ch| ch.is_ascii_uppercase())
}

fn parse_metar_body(
    kind: MetarReportKind,
    station: &str,
    body_tokens: &[&str],
    mut correction: bool,
    _raw: &str,
) -> Option<ParsedMetarRef> {
    let normalized_tokens = expand_metar_body_tokens(body_tokens);
    let mut index = 0;
    if normalized_tokens
        .get(index)
        .is_some_and(|token| token == "COR")
    {
        correction = true;
        index += 1;
    }
    let observation_time = normalized_tokens.get(index)?;
    index += 1;
    if !is_metar_station(station) || !is_observation_time(observation_time) {
        return None;
    }
    if normalized_tokens
        .get(index)
        .is_some_and(|token| token == "NIL")
    {
        return Some(ParsedMetarRef {
            kind,
            station: station.to_string(),
            observation_time: observation_time.to_string(),
            correction,
            wind: None,
            visibility: None,
            weather: Vec::new(),
            sky_conditions: Vec::new(),
            temperature_c: None,
            dewpoint_c: None,
            altimeter: None,
            remarks: None,
        });
    }

    let mut wind = None;
    let mut visibility = None;
    let mut weather = Vec::new();
    let mut sky_conditions = Vec::new();
    let mut temperature_c = None;
    let mut dewpoint_c = None;
    let mut altimeter = None;
    let mut remarks_tokens = Vec::new();
    // Track trend groups so their conditions are skipped until remarks.
    let mut in_trend = false;
    let mut in_remarks = false;

    // Limit visibility lookbehind to the observation body.
    let conditions = &normalized_tokens[index..];
    for (position, token) in conditions.iter().enumerate() {
        if in_remarks {
            remarks_tokens.push(token.to_string());
            continue;
        }
        // Trend groups precede remarks, so skip their conditions until `RMK`.
        if in_trend {
            if token == "RMK" {
                in_trend = false;
                in_remarks = true;
            }
            continue;
        }
        if token == "COR" {
            correction = true;
            continue;
        }
        if matches!(token.as_str(), "TEMPO" | "BECMG" | "NOSIG") {
            in_trend = true;
            continue;
        }
        if token == "RMK" {
            in_remarks = true;
            continue;
        }
        if wind.is_none()
            && let Some(parsed) = parse_wind(token)
        {
            wind = Some(parsed);
            continue;
        }
        if visibility.is_none()
            && let Some(value) =
                super::aviation_visibility(token, conditions[..position].last().map(String::as_str))
                    .or_else(|| (token == "9999NDV").then(|| token.to_string()))
        {
            visibility = Some(value);
            continue;
        }
        if temperature_c.is_none()
            && dewpoint_c.is_none()
            && let Some((temperature, dewpoint)) = parse_temperature_pair(token)
        {
            temperature_c = Some(temperature);
            dewpoint_c = dewpoint;
            continue;
        }
        if altimeter.is_none() && is_altimeter_token(token) {
            altimeter = Some(token.to_string());
            continue;
        }
        if let Some(condition) = parse_sky_condition(token) {
            sky_conditions.push(condition);
            continue;
        }
        if is_weather_token(token) {
            weather.push(token.to_string());
        }
    }

    Some(ParsedMetarRef {
        kind,
        station: station.to_string(),
        observation_time: observation_time.to_string(),
        correction,
        wind,
        visibility,
        weather,
        sky_conditions,
        temperature_c,
        dewpoint_c,
        altimeter,
        remarks: (!remarks_tokens.is_empty()).then_some(remarks_tokens.join(" ")),
    })
}

fn expand_metar_body_tokens(tokens: &[&str]) -> Vec<String> {
    let mut expanded = Vec::with_capacity(tokens.len());
    for token in tokens {
        if let Some((observation_time, suffix)) = split_observation_suffix(token) {
            expanded.push(observation_time.to_string());
            if !suffix.is_empty() {
                expanded.push(suffix.to_string());
            }
        } else {
            expanded.push((*token).to_string());
        }
    }
    expanded
}

fn split_observation_suffix(token: &str) -> Option<(&str, &str)> {
    let observation = token.get(..7)?;
    if !is_observation_time(observation) || token.len() == 7 {
        return None;
    }
    Some((observation, token.get(7..).unwrap_or_default()))
}

/// Identify a standalone report marker in the header or body.
fn metar_kind(token: &str) -> Option<MetarReportKind> {
    match token {
        "METAR" => Some(MetarReportKind::Metar),
        "SPECI" => Some(MetarReportKind::Speci),
        _ => None,
    }
}

/// Recognize the same standalone or time-attached RMK as the observation parser.
fn starts_remarks(token: &str) -> bool {
    token == "RMK" || matches!(split_observation_suffix(token), Some((_, "RMK")))
}

/// Find a report marker before the free text that follows RMK.
fn find_metar_start<'a>(
    tokens: &'a [&'a str],
) -> Option<(MetarReportKind, usize, Option<&'a str>)> {
    for (index, token) in tokens.iter().copied().enumerate() {
        if starts_remarks(token) {
            break;
        }
        if let Some(kind) = metar_kind(token) {
            return Some((kind, index, None));
        }

        if let Some(station) = token.strip_prefix("METAR")
            && (station == "COR" || is_metar_station(station))
        {
            return Some((MetarReportKind::Metar, index, Some(station)));
        }

        if let Some(station) = token.strip_prefix("SPECI")
            && (station == "COR" || is_metar_station(station))
        {
            return Some((MetarReportKind::Speci, index, Some(station)));
        }
    }

    None
}

/// Recognize weather tokens without absorbing malformed visibility.
fn is_weather_token(token: &str) -> bool {
    // Trim intensity prefixes before checking the weather code.
    let token = token.trim_matches('+').trim_matches('-');
    token.len() >= 2
        && token.len() <= 8
        && token.chars().all(|ch| ch.is_ascii_uppercase())
        && !is_altimeter_token(token)
        && !matches!(
            token,
            "AUTO" | "NOSIG" | "RMK" | "COR" | "AO1" | "AO2" | "CLR" | "SKC"
        )
        && !token.ends_with("SM")
}

fn parse_sky_condition(token: &str) -> Option<MetarSkyCondition> {
    // Vertical visibility uses a two-letter prefix followed by three height digits.
    let (cover, height_start, height_end, modifier_start) = if token.starts_with("VV") {
        ("VV", 2, 5, 5)
    } else {
        let cover = token.get(..3)?;
        if !matches!(cover, "SKC" | "CLR" | "FEW" | "SCT" | "BKN" | "OVC") {
            return None;
        }
        (cover, 3, 6, 6)
    };
    // Height groups are hundreds of feet above ground level.
    let height = token
        .get(height_start..height_end)
        .filter(|digits| digits.len() == 3 && digits.chars().all(|ch| ch.is_ascii_digit()))
        .and_then(|digits| digits.parse::<u32>().ok())
        .map(|height| height * 100);
    // Remaining suffix records cloud-type or damaged height modifiers.
    let modifier = token
        .get(modifier_start..)
        .filter(|suffix| !suffix.is_empty())
        .map(str::to_string);
    Some(MetarSkyCondition {
        cover: cover.to_string(),
        height_ft_agl: height,
        modifier,
    })
}

/// Only project a temperature when the full group has temperature syntax.
fn parse_temperature_pair(token: &str) -> Option<(i16, Option<i16>)> {
    // A slash can also belong to a visibility or runway range.
    let (temperature, dewpoint) = token.split_once('/')?;
    // Omitted dewpoints are empty or marked with two slashes.
    let dewpoint = match dewpoint {
        "" | "//" => None,
        value => Some(parse_signed_temperature(value)?),
    };
    Some((parse_signed_temperature(temperature)?, dewpoint))
}

/// Decode two digits with at most one minus marker.
fn parse_signed_temperature(token: &str) -> Option<i16> {
    // The minus marker is not part of the digit count.
    let digits = token.strip_prefix(['M', '-']).unwrap_or(token);
    if digits.len() != 2 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    // Apply the sign only after the magnitude has passed validation.
    let value = digits.parse::<i16>().ok()?;
    Some(if digits == token { value } else { -value })
}

fn is_altimeter_token(token: &str) -> bool {
    (token.starts_with('Q') && token.len() == 5 || token.starts_with('A') && token.len() == 5)
        && token[1..].chars().all(|ch| ch.is_ascii_digit())
}

fn is_metar_station(token: &str) -> bool {
    token.len() == 4
        && token.starts_with(|ch: char| ch.is_ascii_uppercase())
        && token.chars().all(|ch| ch.is_ascii_alphanumeric())
}

/// Validate a coded observation clock time against calendar bounds.
fn is_observation_time(token: &str) -> bool {
    token.strip_suffix('Z').is_some_and(|digits| {
        digits.len() == 6 && super::parse_day_hour_minute(digits, false).is_some()
    })
}

#[cfg(test)]
mod tests {
    //! Explicit observations keep one-to-one source identity while bare forecast blocks are recovered separately.
    //! The previous decoder counted embedded TAF blocks as observations and dropped the forecasts;
    //! no existing test covered mixed SYNBOU-style bulletins.

    use super::{MetarReportKind, parse_metar_bulletin};

    #[test]
    fn separates_timed_reports_from_wrapped_remarks_and_forecasts() {
        let text = "METAR KFNL 280056Z 05012G20KT RMK AO2\r\r\n   NO SPECI ISSUED\nMETAR KFNL 272356Z NIL\n\nKDEN 280100Z 2801/2901 BKN010\nSPECI COR KDEN 280104ZRMK CORRECTION=KABC 280110Z NIL=";
        let (b, issues) = parse_metar_bulletin(text).unwrap();
        assert!(issues.is_empty());
        assert_eq!(b.reports.len(), 4);
        assert_eq!(b.reports[0].remarks.as_deref(), Some("AO2 NO SPECI ISSUED"));
        assert_eq!(b.reports[1].raw, "METAR KFNL 272356Z NIL");
        assert_eq!(b.reports[2].kind, MetarReportKind::Speci);
        assert!(b.reports[2].correction);
        assert_eq!(b.reports[3].station, "KABC");
    }

    #[test]
    fn parses_collective_with_single_metar() {
        let text = "000 \nSAGL31 BGGH 070200\nMETAR BGKK 070220Z AUTO VRB02KT 9999NDV OVC043/// M03/M08 Q0967=\n";
        let (bulletin, issues) =
            parse_metar_bulletin(text).expect("expected METAR bulletin parsing to succeed");

        assert!(issues.is_empty());
        assert_eq!(bulletin.report_count(), 1);
        assert_eq!(bulletin.reports[0].kind, MetarReportKind::Metar);
        assert_eq!(bulletin.reports[0].station, "BGKK");
        assert_eq!(bulletin.reports[0].observation_time, "070220Z");
        assert_eq!(bulletin.reports[0].visibility.as_deref(), Some("9999NDV"));
        assert_eq!(bulletin.reports[0].temperature_c, Some(-3));
        assert_eq!(bulletin.reports[0].dewpoint_c, Some(-8));
    }

    #[test]
    fn parses_multiple_reports_in_bulletin() {
        let text =
            "METAR BGKK 070220Z AUTO VRB02KT 9999= SPECI KDSM 070254Z 33007KT 10SM CLR RMK AO2=";
        let (bulletin, issues) =
            parse_metar_bulletin(text).expect("expected multiple METAR reports");

        assert!(issues.is_empty());
        assert_eq!(bulletin.report_count(), 2);
        assert_eq!(bulletin.reports[1].kind, MetarReportKind::Speci);
        assert_eq!(bulletin.reports[1].station, "KDSM");
        assert_eq!(bulletin.reports[1].remarks.as_deref(), Some("AO2"));
    }

    #[test]
    fn rejects_non_metar_body() {
        let text = "000 \nFXUS61 KBOX 022101\nAREA FORECAST DISCUSSION\n";
        assert!(parse_metar_bulletin(text).is_none());
    }

    #[test]
    fn parses_corrected_metar_report() {
        let text = "METAR COR UGKO 090030Z 24007KT 9999 SCT030 BKN061 03/01 Q1029 NOSIG=";
        let (bulletin, issues) =
            parse_metar_bulletin(text).expect("expected corrected METAR report");

        assert_eq!(bulletin.report_count(), 1);
        assert_eq!(bulletin.reports[0].station, "UGKO");
        assert!(bulletin.reports[0].correction);
        assert!(issues.is_empty());
    }

    #[test]
    fn parses_corrected_speci_report() {
        let text = "SPECI COR KDSM 070254Z 33007KT 10SM CLR M09/M14 A3017=";
        let (bulletin, issues) =
            parse_metar_bulletin(text).expect("expected corrected SPECI report");

        assert_eq!(bulletin.report_count(), 1);
        assert_eq!(bulletin.reports[0].station, "KDSM");
        assert_eq!(bulletin.reports[0].altimeter.as_deref(), Some("A3017"));
        assert!(issues.is_empty());
    }

    #[test]
    fn parses_station_led_corrected_metar_report() {
        let text = "METAR TBPB COR 172000Z 11021KT 9999 SCT020 28/20 Q1013 NOSIG=";
        let (bulletin, issues) =
            parse_metar_bulletin(text).expect("expected station-led corrected METAR report");

        assert!(issues.is_empty());
        assert_eq!(bulletin.report_count(), 1);
        assert_eq!(bulletin.reports[0].station, "TBPB");
        assert_eq!(bulletin.reports[0].observation_time, "172000Z");
        assert!(bulletin.reports[0].correction);
    }

    #[test]
    fn parses_fused_observation_suffix_token() {
        let text = "METAR SBOI 171800ZAUTO 04011KT 360V080 9999 FEW021 SCT026 28/23 Q1009=";
        let (bulletin, issues) =
            parse_metar_bulletin(text).expect("expected fused observation suffix METAR report");

        assert!(issues.is_empty());
        assert_eq!(bulletin.report_count(), 1);
        assert_eq!(bulletin.reports[0].station, "SBOI");
        assert_eq!(bulletin.reports[0].observation_time, "171800Z");
        assert_eq!(
            bulletin.reports[0].wind.as_ref().map(|wind| wind.speed_kt),
            Some(11)
        );
    }

    #[test]
    fn parses_nil_metar_report() {
        let text = "METAR TGPY 281600Z NIL=";
        let (bulletin, issues) = parse_metar_bulletin(text).expect("expected NIL METAR report");

        assert!(issues.is_empty());
        assert_eq!(bulletin.report_count(), 1);
        assert_eq!(bulletin.reports[0].station, "TGPY");
        assert_eq!(bulletin.reports[0].observation_time, "281600Z");
        assert_eq!(bulletin.reports[0].raw, "METAR TGPY 281600Z NIL");
        assert!(bulletin.reports[0].wind.is_none());
    }

    #[test]
    fn invalid_metar_token_emits_issue() {
        let text = "METAR BAD 070254Z=METAR KDSM 070254Z AUTO CLR=";
        let (_, issues) = parse_metar_bulletin(text)
            .expect("expected issue-bearing bulletin with one valid report");

        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].code, "invalid_metar_report");
    }

    #[test]
    fn skips_nil_only_station_tokens_inside_collective() {
        let text = "METAR MBJT NIL=MBPV 080000Z 11002KT 9999 FEW012 25/22 Q1012=MBSC NIL=";
        let (bulletin, issues) =
            parse_metar_bulletin(text).expect("expected mixed collective bulletin");

        assert!(issues.is_empty());
        assert_eq!(bulletin.report_count(), 1);
        assert_eq!(bulletin.reports[0].station, "MBPV");
    }

    #[test]
    fn raw_report_uses_compacted_whitespace() {
        let text = "METAR   BGKK   070220Z   AUTO   VRB02KT=";
        let (bulletin, _) = parse_metar_bulletin(text).expect("expected METAR bulletin");

        assert_eq!(bulletin.reports[0].raw, "METAR BGKK 070220Z AUTO VRB02KT");
    }

    #[test]
    fn parses_compact_metar_prefix() {
        let text = "METARSBUF 112000Z AUTO 13006KT CAVOK 32/19 Q1009=";
        let (bulletin, issues) =
            parse_metar_bulletin(text).expect("expected compact METAR bulletin");

        assert!(issues.is_empty());
        assert_eq!(bulletin.report_count(), 1);
        assert_eq!(bulletin.reports[0].station, "SBUF");
        assert_eq!(bulletin.reports[0].visibility.as_deref(), Some("CAVOK"));
    }

    #[test]
    fn keeps_zero_visibility_and_vertical_visibility() {
        let text = "METAR KMWN 200350Z 31037G65KT 0000 -SN VV000 M15/M15=";
        let (bulletin, issues) =
            parse_metar_bulletin(text).expect("expected zero-visibility METAR report");

        assert!(issues.is_empty());
        let report = &bulletin.reports[0];
        assert_eq!(report.visibility.as_deref(), Some("0000"));
        assert_eq!(report.sky_conditions[0].cover, "VV");
        assert_eq!(report.sky_conditions[0].height_ft_agl, Some(0));
        assert_eq!(report.temperature_c, Some(-15));
    }

    #[test]
    fn preserves_correction_after_observation_time() {
        let text = "METAR KDSM 070254Z COR 33007KT 10SM CLR=";
        let (bulletin, issues) =
            parse_metar_bulletin(text).expect("expected corrected METAR report");

        assert!(issues.is_empty());
        assert!(bulletin.reports[0].correction);
        assert_eq!(bulletin.reports[0].station, "KDSM");
    }

    #[test]
    fn excludes_trend_groups_from_observed_conditions() {
        let text = "METAR LFBD 020100Z 26006KT 9999 SCT050 TEMPO 4000 SHRA BKN020TCU=";
        let (bulletin, issues) =
            parse_metar_bulletin(text).expect("expected trend-bearing METAR report");

        assert!(issues.is_empty());
        let report = &bulletin.reports[0];
        assert_eq!(report.visibility.as_deref(), Some("9999"));
        assert!(report.weather.is_empty());
        assert_eq!(report.sky_conditions.len(), 1);
        assert_eq!(report.sky_conditions[0].cover, "SCT");
    }

    #[test]
    fn keeps_valid_forecast_when_no_observation_decodes() {
        let (mixed, issues) =
            parse_metar_bulletin("METAR BAD=\nKBJC 280407Z 2804/2824 VRB06KT P6SM SKC").unwrap();
        assert!(mixed.reports.is_empty());
        assert_eq!(mixed.embedded_forecasts[0].station, "KBJC");
        assert_eq!(issues[0].code, "invalid_metar_report");
    }

    #[test]
    fn separates_embedded_forecasts_from_metar_observations() {
        let text = "KBJC 280407Z 2804/2824 VRB06KT P6SM SKC\n\
     FM280800 18008KT P6SM SKC\n\
     FM281800 VRB06KT P6SM FEW200\n\
\n\
METAR KBJC 280245Z 27015G21KT 10SM CLR 03/M14 A3024\n\
KCDX 280430Z 2804/2824 00000KT P6SM SCT020\n\
     FM281200 09006KT P6SM BKN040\n\
METAR KDEN 280453Z AUTO VRB03KT 10SM SKC 01/M05 A3020";
        let (bulletin, issues) =
            parse_metar_bulletin(text).expect("expected mixed observation and forecast bulletin");

        assert!(issues.is_empty());
        assert_eq!(bulletin.reports.len(), 2);
        assert_eq!(bulletin.reports[0].station, "KBJC");
        assert_eq!(bulletin.reports[0].observation_time, "280245Z");
        assert_eq!(bulletin.reports[1].station, "KDEN");
        assert_eq!(bulletin.reports[1].observation_time, "280453Z");
        assert_eq!(bulletin.embedded_forecasts.len(), 2);

        let bjc = &bulletin.embedded_forecasts[0];
        assert_eq!(bjc.station, "KBJC");
        assert_eq!(bjc.issue_time, "280407Z");
        assert_eq!(bjc.valid_from.as_deref(), Some("2804"));
        assert_eq!(bjc.valid_to.as_deref(), Some("2824"));
        assert_eq!(bjc.initial_conditions.visibility.as_deref(), Some("P6SM"));
        assert_eq!(
            bjc.initial_conditions
                .wind
                .as_ref()
                .map(|wind| (wind.speed_kt, wind.is_variable)),
            Some((6, true))
        );
        assert_eq!(bjc.groups.len(), 2);
        assert_eq!(bjc.groups[0].valid_from.as_deref(), Some("280800"));
        assert_eq!(bjc.groups[1].valid_from.as_deref(), Some("281800"));

        let cdx = &bulletin.embedded_forecasts[1];
        assert_eq!(cdx.station, "KCDX");
        assert_eq!(cdx.valid_from.as_deref(), Some("2804"));
        assert_eq!(cdx.valid_to.as_deref(), Some("2824"));
        assert_eq!(cdx.groups.len(), 1);
        assert_eq!(cdx.groups[0].valid_from.as_deref(), Some("281200"));
    }

    #[test]
    fn mixed_synbou_preserves_all_explicit_occurrence_identities() {
        let mut source = String::from("399\nNZUS99 KBOU 280108\nSYNBOU\n");
        let mut expected_speci = 0;
        for index in 0..1526 {
            if index > 0 && index % 50 == 0 && index / 50 <= 30 {
                let station = index / 50;
                source.push_str(&format!(
                    "\nKJ{station:02} 280407Z 2804/2824 VRB06KT P6SM SKC\n     FM280800 18008KT P6SM SKC\n     FM281800 VRB06KT P6SM FEW200\n\n"
                ));
            }
            let kind = if index >= 1512 {
                expected_speci += 1;
                "SPECI"
            } else {
                "METAR"
            };
            let day = 27 + index / 1440;
            let hour = (index % 1440) / 60;
            let minute = index % 60;
            source.push_str(&format!(
                "{kind} K{:03} {day}{hour:02}{minute:02}Z 00000KT 10SM CLR 00/M01 A3000\n",
                index % 1000
            ));
        }

        let result = crate::enrich_product("SYNBOU.TXT", source.as_bytes());
        assert!(result.issues.is_empty(), "{:?}", result.issues);
        let bulletin = result
            .parsed
            .as_ref()
            .and_then(crate::ProductArtifact::as_metar)
            .expect("mixed METAR artifact");
        assert_eq!(bulletin.reports.len(), 1526);
        assert_eq!(
            bulletin
                .reports
                .iter()
                .filter(|report| report.kind == MetarReportKind::Speci)
                .count(),
            expected_speci
        );
        assert_eq!(bulletin.embedded_forecasts.len(), 30);
        assert!(
            bulletin
                .reports
                .iter()
                .all(|report| !report.station.starts_with("KJ"))
        );

        let quality = result.extraction_quality_with_source(source.as_bytes());
        assert_eq!(quality.metar_source_reports, 1526);
        assert_eq!(quality.metar_matched_reports, 1526);
        assert_eq!(quality.metar_missing_reports, 0);
        assert_eq!(quality.outcome, crate::ExtractionOutcome::Parsed);
    }

    #[test]
    fn audit_metric_surface_winds() {
        let wind = super::parse_wind("12005G10MPS").unwrap();
        assert_eq!(
            (wind.direction_degrees, wind.speed_kt, wind.gust_kt),
            (Some(120), 10, Some(19))
        );
        assert!(super::parse_wind("12005G9999MPS").is_none());
        assert!(super::parse_wind("99005KT").is_none());
    }

    #[test]
    fn retain_wrapped_embedded_forecast_preamble() {
        let text = "METAR LFBD 020100Z 26006KT 9999 SCT050\nTAF AMD\nKDEN 020000Z 0201/0212 01030KT 1SM SN BKN010=";
        let (bulletin, issues) = parse_metar_bulletin(text).unwrap();
        assert!(issues.is_empty(), "{issues:?}");
        assert!(bulletin.embedded_forecasts[0].amendment);
    }

    #[test]
    fn damaged_forecast_is_a_boundary_not_observed_weather() {
        let observation = "METAR LFBD 020100Z 26006KT 9999 SCT050";
        for header in [
            "TAF KDEN 322300Z 0201/0212",
            "KDEN 020000Z 0201/0299",
            "KDEN 02X000 0201/0212",
            "KDEN 0200000Z 0201/0212",
            "KDEN 020X000Z 0201/0212",
            "KDEN 020000Z 02X01/0212",
            "KDEN 020000Z 02X1/0212",
            "KDEN 020000Z 020199",
            "KDENN 020000Z 0201/0212",
            "KD$EN 020000Z 0201/0212",
            "K$EN 020000Z 0201/0212",
            "KD 020000Z 0201/0212",
            "020000Z 0201/0212",
        ] {
            let text = format!(
                "{observation}\n{header} 01030KT 1SM SN BKN010=\nMETAR KSEA 020105Z 18008KT 10SM CLR="
            );
            let (bulletin, issues) = parse_metar_bulletin(&text).unwrap();
            assert_eq!(bulletin.reports.len(), 2);
            assert_eq!(bulletin.reports[0].raw, observation);
            assert!(bulletin.embedded_forecasts.is_empty());
            assert_eq!(issues[0].code, "invalid_taf_report");
        }
    }

    #[test]
    fn captures_remarks_after_trend_groups() {
        for (trend, remark) in [
            ("TEMPO 4000 SHRA BKN020TCU", "AO2"),
            ("BECMG 0102 27010KT 4000 BR", "SLP123"),
            ("NOSIG", "QNH1013"),
        ] {
            let text = format!("METAR LFBD 020100Z 26006KT 9999 SCT050 {trend} RMK {remark}=");
            let (bulletin, issues) = parse_metar_bulletin(&text)
                .expect("expected trend-bearing METAR report with remarks");

            assert!(issues.is_empty());
            let report = &bulletin.reports[0];
            assert_eq!(report.visibility.as_deref(), Some("9999"));
            assert!(report.weather.is_empty());
            assert_eq!(report.sky_conditions.len(), 1);
            assert_eq!(report.remarks.as_deref(), Some(remark));
        }
    }

    #[test]
    fn damaged_time_slots_still_separate_forecasts_from_observations() {
        let observation = "METAR LFBD 020100Z 26006KT 9999 SCT050";
        let header = "020000Z 0201/0212";
        for (index, ch) in header.char_indices() {
            if ch == ' ' {
                continue;
            }
            for replacement in ["X", "", "insert"] {
                // TAF permits omission of Z.
                if ch == 'Z' && replacement.is_empty() {
                    continue;
                }
                let mut slots = header.to_owned();
                if replacement == "insert" {
                    slots.insert(index, 'X');
                } else {
                    slots.replace_range(index..=index, replacement);
                }
                let text = format!("{observation}\nKDEN {slots} 01030KT 1SM SN BKN010=");
                let (bulletin, issues) = parse_metar_bulletin(&text).unwrap();
                assert_eq!(bulletin.reports[0].raw, observation, "{slots}");
                assert!(bulletin.embedded_forecasts.is_empty(), "{slots}");
                assert!(
                    issues
                        .iter()
                        .any(|issue| issue.code == "invalid_taf_report"),
                    "{slots}"
                );
            }
        }
    }

    #[test]
    fn rejects_invalid_metar_clocks_and_validates_sa_times() {
        for clock in ["000000Z", "320000Z", "282400Z", "280060Z", "28000Z"] {
            assert!(!super::is_observation_time(clock), "{clock}");
            let text = format!("METAR KDSM {clock}=METAR KBOS 070254Z 33007KT 10SM CLR=");
            let (bulletin, issues) = parse_metar_bulletin(&text).unwrap();
            assert_eq!(bulletin.reports.len(), 1, "{clock}");
            assert_eq!(bulletin.reports[0].station, "KBOS", "{clock}");
            assert_eq!(issues.len(), 1, "{clock}");
            assert_eq!(issues[0].code, "invalid_metar_report", "{clock}");
        }
        assert!(super::is_observation_time("312359Z"));
        assert_eq!(
            super::parse_surface_sa_report_ref("WXL SA 1400 AUTO8").map(|r| r.observation_time),
            Some("140000Z".to_string())
        );
        assert_eq!(
            super::parse_surface_sa_report_ref("NPL SA 0000 AUTO8").map(|r| r.observation_time),
            Some("000000Z".to_string())
        );
        assert!(super::parse_surface_sa_report_ref("WXL SA 2460 AUTO8").is_none());
        assert!(super::parse_surface_sa_report_ref("WXL SA 1460 AUTO8").is_none());
    }

    #[test]
    fn bare_reports_reject_bad_clocks_without_losing_collective_siblings() {
        for header in [
            "MHRO 991500Z",
            "MHRO 091560Z",
            "MHRO 092500Z",
            "MHRO 09150Z",
            "MHRO 091500",
            "MHRO 0200000Z",
            "MHRO 02X000",
            "MHR 091500Z",
            "MHRRO 091500Z",
        ] {
            let text = format!("METAR KDSM 091455Z 10SM CLR={header} 1500 RA=KSEA 091505Z NIL=");
            let (bulletin, issues) = parse_metar_bulletin(&text).unwrap();
            assert_eq!(bulletin.reports.len(), 2);
            assert_eq!(bulletin.reports[1].station, "KSEA");
            assert_eq!(issues.len(), 1, "{header}");
            assert_eq!(issues[0].code, "invalid_metar_report");
        }
    }

    #[test]
    fn reject_bad_sa_clock_before_or_after_a_valid_sibling() {
        for text in [
            "WXL SA 1400 AUTO8=WZR SA 2460 AUTO8=",
            "WZR SA 2460 AUTO8=WXL SA 1400 AUTO8=",
        ] {
            let (bulletin, issues) = parse_metar_bulletin(text).unwrap();
            assert_eq!(bulletin.reports.len(), 1);
            assert_eq!(bulletin.reports[0].station, "WXL");
            assert_eq!(issues.len(), 1);
            assert_eq!(issues[0].code, "invalid_metar_report");
        }
    }

    #[test]
    fn temperature_requires_a_complete_pair_or_a_missing_dewpoint() {
        for token in ["1/2", "12/X", "12/12SM", "12/M-03", "--12/04", "012/04"] {
            assert_eq!(super::parse_temperature_pair(token), None, "{token}");
        }
        assert_eq!(super::parse_temperature_pair("M03/"), Some((-3, None)));
        assert_eq!(super::parse_temperature_pair("01///"), Some((1, None)));
        assert_eq!(super::parse_temperature_pair("01/M03"), Some((1, Some(-3))));
    }

    #[test]
    fn validates_metar_statute_mile_visibility() {
        for (token, expected) in [
            ("10SM", Some("10SM")),
            ("M1/4SM", Some("M1/4SM")),
            ("P6SM", Some("P6SM")),
            ("<1/4SM", Some("<1/4SM")),
            ("4 SM", Some("4 SM")),
            ("1/SM", None),
            ("M1/SM", None),
            ("12/0SM", None),
            ("/2SM", None),
            ("1/0SM", None),
            ("ABCSM", None),
            ("SM", None),
        ] {
            let text = format!("METAR KDSM 070254Z 33007KT {token} CLR=");
            let (bulletin, issues) = parse_metar_bulletin(&text).unwrap();
            assert!(issues.is_empty(), "{token}");
            assert_eq!(
                bulletin.reports[0].visibility.as_deref(),
                expected,
                "{token}"
            );
            assert_eq!(bulletin.reports[0].temperature_c, None, "{token}");
            assert_eq!(bulletin.reports[0].dewpoint_c, None, "{token}");
            if expected.is_none() {
                assert!(
                    !bulletin.reports[0]
                        .weather
                        .iter()
                        .any(|value| value.as_str() == token),
                    "{token}"
                );
            }
        }
    }
}
