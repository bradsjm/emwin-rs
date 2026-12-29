//! Structured TAF bulletin parsing for WMO bulletins without AFOS PIL lines.

use crate::ProductParseIssue;
use serde::Serialize;
use winnow::Parser;
use winnow::combinator::alt;
use winnow::error::ContextError;

/// Wind block from a TAF forecast.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TafWind {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direction_degrees: Option<u16>,
    pub speed_kt: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gust_kt: Option<u16>,
    pub is_variable: bool,
}

/// Sky condition group from a TAF forecast.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TafSkyCondition {
    pub cover: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height_ft_agl: Option<u32>,
}

/// Low-level wind-shear group from a TAF forecast.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TafWindShear {
    pub height_ft_agl: u32,
    pub direction_degrees: u16,
    pub speed_kt: u16,
}

/// Parsed conditions attached to the initial TAF or a change group.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Default)]
pub struct TafConditions {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wind: Option<TafWind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub visibility: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub weather: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sky_conditions: Vec<TafSkyCondition>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wind_shear: Option<TafWindShear>,
}

/// TAF change-group type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TafForecastGroupKind {
    Fm,
    Tempo,
    Prob,
    Becmg,
    Inter,
}

/// Forecast or change group contained within a TAF bulletin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TafForecastGroup {
    pub change_kind: TafForecastGroupKind,
    /// Group start in `DDHH` for range groups or `DDHHMM` for FM groups.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub valid_from: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub valid_to: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub probability_percent: Option<u8>,
    pub conditions: TafConditions,
    pub raw: String,
}

/// Complete terminal aerodrome forecast report inside a bulletin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TafReport {
    /// ICAO station identifier (e.g., `KBOS`).
    pub station: String,
    /// Issue time as published (`DDHHMM` or `DDHHMMZ`).
    pub issue_time: String,
    /// Validity period start in `DDHH` when published.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub valid_from: Option<String>,
    /// Validity period end in `DDHH` when published.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub valid_to: Option<String>,
    /// True when the report or its bulletin preamble marks an amendment.
    pub amendment: bool,
    /// True when the report or its bulletin preamble marks a correction.
    pub correction: bool,
    /// True when the report body is `NIL` rather than an empty forecast.
    pub nil: bool,
    /// Initial forecast conditions before any explicit change group.
    pub initial_conditions: TafConditions,
    /// Ordered change groups attached to this report.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<TafForecastGroup>,
    /// Published text of this individual report.
    pub raw: String,
}

/// TAF bulletin containing one or more complete terminal aerodrome forecasts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TafBulletin {
    /// ICAO station identifier of the first report (e.g., `KBOS`)
    pub station: String,
    /// Issue time of the first report as published
    pub issue_time: String,
    /// Validity period start of the first report (`DDHH`)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub valid_from: Option<String>,
    /// Validity period end of the first report (`DDHH`)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub valid_to: Option<String>,
    /// True if the first report or bulletin is an amended forecast (`TAF AMD`)
    pub amendment: bool,
    /// True if the first report or bulletin is a corrected forecast (`TAF COR`)
    pub correction: bool,
    /// Initial forecast conditions before any explicit change group
    pub initial_conditions: TafConditions,
    /// Ordered change groups
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<TafForecastGroup>,
    /// Complete raw bulletin text
    pub raw: String,
    /// Individual complete reports, including the first report.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reports: Vec<TafReport>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Preamble {
    amendment: bool,
    correction: bool,
}

impl Preamble {
    fn normalized_prefix(self) -> &'static str {
        match (self.amendment, self.correction) {
            (true, false) => "TAF AMD",
            (false, true) => "TAF COR",
            (false, false) => "TAF",
            (true, true) => unreachable!("TAF preamble cannot be both amended and corrected"),
        }
    }
}

/// Issue clock used to resolve legacy hour-only time groups.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TafClock {
    /// Issue day of month used for legacy hour resolution.
    day: u32,
    /// Issue hour used to choose the first matching hour.
    hour: u32,
}

impl TafClock {
    /// Reads the day and hour from a published `DDHHMM` issue time.
    fn from_issue_time(issue_time: &str) -> Option<Self> {
        // Ignore the optional UTC suffix before reading fixed-width digits.
        let digits = issue_time.trim_end_matches('Z');
        // Shared validation rejects invalid days, hours and minutes.
        let (day, hour, _minute) = super::parse_day_hour_minute(digits, false)?;
        Some(Self { day, hour })
    }

    /// Resolves a legacy hour to its day relative to the issue hour.
    fn resolve_hour(self, hour: u32) -> (u32, u32) {
        // Hours before the issue hour belong to the following day.
        let day = if hour >= self.hour {
            self.day
        } else {
            next_day(self.day)
        };
        (day, hour)
    }
}

/// Parses a TAF bulletin and any dropped-report diagnostics from text content.
pub(crate) fn parse_taf_bulletin(text: &str) -> Option<(TafBulletin, Vec<ProductParseIssue>)> {
    // Normalize separators once so report chunks share identical spacing.
    let compact = compact_ascii_whitespace(text);
    let compact = compact.trim().trim_end_matches('=');
    // Collect every completed report before mirroring the first into the bulletin fields.
    let mut reports = Vec::new();
    // Retain rejected chunks as diagnostics alongside accepted reports.
    let mut issues = Vec::new();
    // Only the first bulletin prefix applies to bare station continuations.
    let mut inherited_preamble = None;

    for chunk in compact
        .split('=')
        .map(str::trim)
        .filter(|chunk| !chunk.is_empty())
    {
        match parse_taf_report(chunk, &mut inherited_preamble, &mut issues) {
            Some(report) => reports.push(report),
            None => issues.push(ProductParseIssue::new(
                "taf_parse",
                "invalid_taf_report",
                "could not parse TAF report from bulletin chunk",
                Some(chunk.to_string()),
            )),
        }
    }

    // Legacy single-report consumers read the mirrored top-level fields.
    let first = reports.first()?.clone();
    // Preserve normalized source text for single reports and the full bulletin for collectives.
    let raw = if reports.len() == 1 {
        first.raw.clone()
    } else {
        compact.to_string()
    };
    Some((
        TafBulletin {
            station: first.station,
            issue_time: first.issue_time,
            valid_from: first.valid_from,
            valid_to: first.valid_to,
            amendment: first.amendment,
            correction: first.correction,
            initial_conditions: first.initial_conditions,
            groups: first.groups,
            raw,
            reports,
        },
        issues,
    ))
}

/// Preserve the collective prefix even when the first station report is damaged.
fn parse_taf_report(
    chunk: &str,
    inherited_preamble: &mut Option<Preamble>,
    issues: &mut Vec<ProductParseIssue>,
) -> Option<TafReport> {
    // Remove a duplicate bulletin marker line before parsing the prefix.
    let stripped = strip_leading_marker_line(chunk);
    // A failed prefix parse must not consume the station token.
    let mut input = stripped;
    // An explicit prefix overrides the inherited marker for this report only.
    let explicit_prefix = parse_taf_prefix(&mut input);
    if explicit_prefix.is_none() {
        input = stripped;
    }
    // Save the first prefix before validating the station. Station-level AMD and COR stay local.
    let preamble = explicit_prefix.or(*inherited_preamble).unwrap_or_default();
    inherited_preamble.get_or_insert(preamble);
    // Keep the body after any consumed prefix for normalized report text.
    let report_body = input;
    // Normalize duplicated markers while leaving station-led reports as published.
    let raw = match explicit_prefix {
        Some(prefix) if report_body.is_empty() => prefix.normalized_prefix().to_string(),
        Some(prefix) => format!("{} {}", prefix.normalized_prefix(), report_body),
        None => chunk.to_string(),
    };

    // The station is the first token after any consumed report prefix.
    let station = next_token(&mut input)?;
    if !is_station_token(station) {
        return None;
    }

    // Per-station markers can amend or correct the inherited bulletin preamble.
    let mut amendment = preamble.amendment;
    // A station correction does not change subsequent reports.
    let mut correction = preamble.correction;
    // Skip optional station-level markers before reading the issue time.
    let issue_time = loop {
        let token = next_token(&mut input)?;
        match token {
            "AMD" => amendment = true,
            "COR" => correction = true,
            "TAF" => {}
            other => break other,
        }
    };
    if !is_issue_time_token(issue_time) {
        return None;
    }

    // Peek the next token so conditions are not consumed as a missing validity range.
    let (valid_from, valid_to) = match first_token(input) {
        Some((candidate, rest)) => {
            if let Some((from, to)) = parse_validity_range(candidate) {
                input = rest;
                (Some(from.to_string()), Some(to.to_string()))
            } else if let Some((from, to)) = parse_compact_validity_range(candidate) {
                input = rest;
                (Some(from), Some(to))
            } else if looks_like_validity(candidate) {
                // A damaged validity field is not a missing field or weather condition.
                return None;
            } else {
                (None, None)
            }
        }
        None => (None, None),
    };

    // Remaining tokens hold initial conditions and change groups.
    let remainder = input.trim();
    // A NIL report can follow the issue time or an explicit validity range.
    let nil = remainder.split_whitespace().next() == Some("NIL");
    // Never interpret NIL or its trailing remarks as forecast conditions.
    let (initial_conditions, groups) = if nil {
        (TafConditions::default(), Vec::new())
    } else {
        parse_forecast_groups(remainder, TafClock::from_issue_time(issue_time), issues)
    };
    Some(TafReport {
        station: station.to_string(),
        issue_time: issue_time.to_string(),
        valid_from,
        valid_to,
        amendment,
        correction,
        nil,
        initial_conditions,
        groups,
        raw,
    })
}

/// Returns the first whitespace-delimited token and the unconsumed remainder.
fn first_token(input: &str) -> Option<(&str, &str)> {
    let trimmed = input.trim_start();
    if trimmed.is_empty() {
        return None;
    }
    match trimmed.split_once(' ') {
        Some((token, rest)) => Some((token, rest)),
        None => Some((trimmed, "")),
    }
}

fn strip_leading_marker_line(text: &str) -> &str {
    let Some((first, rest)) = text.split_once(' ') else {
        return text;
    };
    if first.len() > 3
        && first.starts_with("TAF")
        && first
            .chars()
            .all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit())
        && rest.starts_with("TAF")
    {
        rest
    } else {
        text
    }
}

/// Compacts ASCII whitespace in one pass.
fn compact_ascii_whitespace(text: &str) -> String {
    let mut compacted = String::with_capacity(text.len());
    let mut pending_space = false;

    for ch in text.chars() {
        if ch.is_ascii_whitespace() {
            pending_space = true;
            continue;
        }

        if pending_space && !compacted.is_empty() {
            compacted.push(' ');
        }
        pending_space = false;
        compacted.push(ch);
    }

    compacted
}

/// Parses the TAF preamble and absorbs duplicated marker patterns.
fn parse_taf_prefix(input: &mut &str) -> Option<Preamble> {
    let preamble = alt::<_, Preamble, ContextError, _>((
        "TAF TAF AMD".value(Preamble {
            amendment: true,
            correction: false,
        }),
        "TAF TAF COR".value(Preamble {
            amendment: false,
            correction: true,
        }),
        "TAF AMD TAF AMD".value(Preamble {
            amendment: true,
            correction: false,
        }),
        "TAF COR TAF COR".value(Preamble {
            amendment: false,
            correction: true,
        }),
        "TAF AMD TAF".value(Preamble {
            amendment: true,
            correction: false,
        }),
        "TAF COR TAF".value(Preamble {
            amendment: false,
            correction: true,
        }),
        "TAF TAF".value(Preamble {
            amendment: false,
            correction: false,
        }),
        "TAF AMD".value(Preamble {
            amendment: true,
            correction: false,
        }),
        "TAF COR".value(Preamble {
            amendment: false,
            correction: true,
        }),
        "TAF".value(Preamble {
            amendment: false,
            correction: false,
        }),
    ))
    .parse_next(input)
    .ok()?;

    if input.starts_with(' ') {
        *input = &input[1..];
    }

    Some(preamble)
}

/// Splits only the forecast portion into initial conditions and change groups.
fn parse_forecast_groups(
    remainder: &str,
    clock: Option<TafClock>,
    issues: &mut Vec<ProductParseIssue>,
) -> (TafConditions, Vec<TafForecastGroup>) {
    if remainder.is_empty() {
        return (TafConditions::default(), Vec::new());
    }

    let mut segments = Vec::<Vec<&str>>::new();
    let mut current = Vec::new();

    // Remarks and amendment trailers can contain pressures and apparent group markers.
    for token in remainder
        .split_whitespace()
        .take_while(|token| !matches!(*token, "RMK" | "AMD"))
    {
        if is_group_marker(token) && !current.is_empty() {
            segments.push(std::mem::take(&mut current));
        }
        current.push(token);
    }
    if !current.is_empty() {
        segments.push(current);
    }

    let mut merged_segments = Vec::<Vec<&str>>::new();
    for segment in segments {
        if segment.len() == 1
            && segment[0].starts_with("PROB")
            && merged_segments
                .last()
                .and_then(|previous| previous.first().copied())
                .is_some_and(|token| matches!(token, "TEMPO" | "INTER" | "BECMG"))
        {
            merged_segments
                .last_mut()
                .expect("previous segment exists")
                .push(segment[0]);
            continue;
        }
        merged_segments.push(segment);
    }

    let mut index = 0;
    while index + 1 < merged_segments.len() {
        if merged_segments[index].len() == 1
            && merged_segments[index][0].starts_with("PROB")
            && merged_segments[index + 1]
                .first()
                .is_some_and(|token| matches!(*token, "TEMPO" | "INTER"))
        {
            let mut combined = vec![merged_segments[index][0]];
            combined.extend(merged_segments[index + 1].iter().copied());
            merged_segments[index] = combined;
            merged_segments.remove(index + 1);
            continue;
        }
        index += 1;
    }

    // A leading change group has no unconditional conditions.
    let mut segments = merged_segments.into_iter().peekable();
    // Parse an initial group only when the first segment is not time-qualified.
    let initial = segments
        .next_if(|s| !is_group_marker(s[0]))
        .map(|s| parse_conditions(&s))
        .unwrap_or_default();
    // A malformed change does not invalidate adjacent independent groups.
    let groups = segments
        .filter_map(|segment| {
            parse_group(&segment, clock).or_else(|| {
                issues.push(ProductParseIssue::new(
                    "taf_parse",
                    "invalid_taf_group",
                    "Cannot parse forecast change group.",
                    Some(segment.join(" ")),
                ));
                None
            })
        })
        .collect();

    (initial, groups)
}

/// Resolves a group validity token in either standard or legacy form.
fn parse_group_validity(token: &str, clock: Option<TafClock>) -> Option<(String, String)> {
    if let Some((from, to)) = parse_validity_range(token) {
        return Some((from.to_string(), to.to_string()));
    }
    // Legacy four-digit groups encode start and end hours only.
    let (start_hour, end_hour) = super::parse_hour_pair(token)?;
    // The issue clock anchors both days for compact hour-only groups.
    let clock = clock?;
    let (start_day, start_hour) = clock.resolve_hour(start_hour);
    Some(legacy_hours(start_day, start_hour, end_hour))
}

/// Convert compact forecast hours to day/hour pairs, rolling midnight to the next day.
fn legacy_hours(start_day: u32, start_hour: u32, end_hour: u32) -> (String, String) {
    // An explicit hour of 24 denotes midnight.
    let end_day = if end_hour == 24 || end_hour <= start_hour {
        next_day(start_day)
    } else {
        start_day
    };
    (
        format!("{start_day:02}{start_hour:02}"),
        format!("{end_day:02}{:02}", end_hour % 24),
    )
}

/// Advances a day-of-month value to the next day without a calendar month.
fn next_day(day: u32) -> u32 {
    if day >= 31 { 1 } else { day + 1 }
}

/// Resolves an FM group prefix in modern `DDHHMM` or legacy `HHMM` form.
fn parse_fm_validity(from: &str, clock: Option<TafClock>) -> Option<String> {
    // FM validity fields must contain ASCII digits only.
    if !from.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    match from.len() {
        // Modern FM groups carry a validated day, hour and minute.
        6 => super::parse_day_hour_minute(from, false).map(|_| from.to_string()),
        4 => {
            // Legacy FM groups carry clock time only and need the issue day.
            let (hour, _minute) = super::parse_hour_minute(from, false)?;
            // The issue clock anchors the resolved day.
            let clock = clock?;
            // Resolve the legacy hour against the issue day.
            let (day, _) = clock.resolve_hour(hour);
            Some(format!("{day:02}{from}"))
        }
        _ => None,
    }
}

fn parse_group(tokens: &[&str], clock: Option<TafClock>) -> Option<TafForecastGroup> {
    let first = *tokens.first()?;
    let mut index = 1;
    let (change_kind, valid_from, valid_to, probability_percent, body_end) =
        if let Some(from) = first.strip_prefix("FM") {
            let valid_from = parse_fm_validity(from, clock)?;
            (
                TafForecastGroupKind::Fm,
                Some(valid_from),
                None,
                None,
                tokens.len(),
            )
        } else if matches!(first, "TEMPO" | "BECMG" | "INTER") {
            let validity = *tokens.get(index)?;
            let (from, to) = parse_group_validity(validity, clock)?;
            index += 1;
            let mut body_end = tokens.len();
            let probability_percent = tokens
                .last()
                .and_then(|token| token.strip_prefix("PROB"))
                .and_then(|token| token.parse::<u8>().ok())
                .filter(|_| body_end > index)
                .inspect(|_| body_end -= 1);
            (
                match first {
                    "TEMPO" => TafForecastGroupKind::Tempo,
                    "BECMG" => TafForecastGroupKind::Becmg,
                    "INTER" => TafForecastGroupKind::Inter,
                    _ => unreachable!("matched TAF group marker"),
                },
                Some(from),
                Some(to),
                probability_percent,
                body_end,
            )
        } else {
            // Only a probability marker can introduce the remaining group form.
            let probability_percent = first.strip_prefix("PROB")?.parse::<u8>().ok()?;
            let next = *tokens.get(index)?;
            let (change_kind, valid_from, valid_to) = if matches!(next, "TEMPO" | "INTER") {
                index += 1;
                let validity = *tokens.get(index)?;
                let (from, to) = parse_group_validity(validity, clock)?;
                index += 1;
                (
                    if next == "TEMPO" {
                        TafForecastGroupKind::Tempo
                    } else {
                        TafForecastGroupKind::Inter
                    },
                    Some(from),
                    Some(to),
                )
            } else {
                let (from, to) = parse_group_validity(next, clock)?;
                index += 1;
                (TafForecastGroupKind::Prob, Some(from), Some(to))
            };
            (
                change_kind,
                valid_from,
                valid_to,
                Some(probability_percent),
                tokens.len(),
            )
        };

    let body = tokens[index..body_end].join(" ");
    Some(TafForecastGroup {
        change_kind,
        valid_from,
        valid_to,
        probability_percent,
        conditions: parse_conditions(&tokens[index..body_end]),
        raw: body,
    })
}

fn parse_conditions(tokens: &[&str]) -> TafConditions {
    let mut conditions = TafConditions::default();

    for (position, token) in tokens.iter().enumerate() {
        if conditions.wind.is_none()
            && let Some(wind) = parse_wind(token)
        {
            conditions.wind = Some(wind);
            continue;
        }
        if conditions.visibility.is_none()
            && let Some(value) =
                super::aviation_visibility(token, tokens[..position].last().copied())
        {
            conditions.visibility = Some(value);
            continue;
        }
        if conditions.wind_shear.is_none()
            && let Some(shear) = parse_wind_shear(token)
        {
            conditions.wind_shear = Some(shear);
            continue;
        }
        if let Some(sky) = parse_sky_condition(token) {
            conditions.sky_conditions.push(sky);
            continue;
        }
        if is_weather_token(token) {
            conditions.weather.push((*token).to_string());
        }
    }

    conditions
}

fn is_group_marker(token: &str) -> bool {
    token.starts_with("FM")
        || token == "TEMPO"
        || token == "BECMG"
        || token == "INTER"
        || token
            .strip_prefix("PROB")
            .is_some_and(|digits| digits.len() == 2 && digits.bytes().all(|b| b.is_ascii_digit()))
}

/// Project the common wind fields into the forecast artifact.
fn parse_wind(token: &str) -> Option<TafWind> {
    // Both products use the same coded wind group.
    let wind = super::aviation_wind(token)?;
    Some(TafWind {
        direction_degrees: wind.direction_degrees,
        speed_kt: wind.speed_kt,
        gust_kt: wind.gust_kt,
        is_variable: wind.is_variable,
    })
}

/// Decode winds at a specified height with the same unit conversion as surface winds.
fn parse_wind_shear(token: &str) -> Option<TafWindShear> {
    // Height is given in hundreds of feet above ground.
    let (height, group) = token.strip_prefix("WS")?.split_once('/')?;
    if height.len() != 3 || !height.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    // Shear requires a direction and a sustained speed, not a gust.
    let wind = super::aviation_wind(group)?;
    if wind.gust_kt.is_some() {
        return None;
    }
    Some(TafWindShear {
        height_ft_agl: height.parse::<u32>().ok()? * 100,
        direction_degrees: wind.direction_degrees?,
        speed_kt: wind.speed_kt,
    })
}

fn parse_sky_condition(token: &str) -> Option<TafSkyCondition> {
    // Vertical visibility uses a two-letter prefix followed by three height digits.
    let (cover, height_start, height_end) = if token.starts_with("VV") {
        ("VV", 2, 5)
    } else {
        let cover = token.get(..3)?;
        if !matches!(cover, "SKC" | "NSC" | "FEW" | "SCT" | "BKN" | "OVC") {
            return None;
        }
        (cover, 3, 6)
    };
    // Height groups are hundreds of feet above ground level.
    let height_ft_agl = token
        .get(height_start..height_end)
        .filter(|digits| digits.len() == 3 && digits.chars().all(|ch| ch.is_ascii_digit()))
        .and_then(|digits| digits.parse::<u32>().ok())
        .map(|height| height * 100);
    Some(TafSkyCondition {
        cover: cover.to_string(),
        height_ft_agl,
    })
}

/// Recognize weather tokens without absorbing malformed visibility.
fn is_weather_token(token: &str) -> bool {
    // Trim intensity prefixes before checking the weather code.
    let trimmed = token.trim_matches('+').trim_matches('-');
    trimmed.len() >= 2
        && trimmed.len() <= 8
        && trimmed.chars().all(|ch| ch.is_ascii_uppercase())
        && !matches!(trimmed, "RMK" | "AMD" | "COR" | "TX" | "TN" | "QNH")
        && !trimmed.starts_with("QNH")
        && !trimmed.ends_with("SM")
}

fn next_token<'a>(input: &mut &'a str) -> Option<&'a str> {
    if input.is_empty() {
        return None;
    }

    if let Some((token, rest)) = input.split_once(' ') {
        *input = rest;
        Some(token)
    } else {
        let token = *input;
        *input = "";
        Some(token)
    }
}

/// Recognize station tokens in standalone and mixed bulletins.
pub(super) fn is_station_token(token: &str) -> bool {
    (3..=4).contains(&token.len()) && token.chars().all(|ch| ch.is_ascii_alphanumeric())
}

/// Recognize an issue time before a forecast validity range.
pub(super) fn is_issue_time_token(token: &str) -> bool {
    // The optional UTC suffix must be the only trailing character.
    let digits = token.strip_suffix('Z').unwrap_or(token);
    // Coded issue times use valid day, hour and minute bounds.
    (token.len() == 6 || token.len() == 7) && super::parse_day_hour_minute(digits, false).is_some()
}

/// Distinguish a damaged validity slot from the start of weather conditions.
pub(super) fn looks_like_validity(token: &str) -> bool {
    // One complete DDHH field and a divider identify the range even if the other bound is short.
    if let Some((start, end)) = token.split_once('/') {
        return (start.len() == 4 && end.len() == 4)
            || (start.len() == 4 && super::ascii_digits(start))
            || (end.len() == 4 && super::ascii_digits(end) && super::ascii_digits(start));
    }
    // Missing or substituted dividers leave both four-digit fields intact.
    if let Some((start, tail)) = token.split_at_checked(4)
        && matches!(tail.len(), 4 | 5)
        && super::ascii_digits(start)
        && tail.get(tail.len() - 4..).is_some_and(super::ascii_digits)
    {
        return true;
    }
    // A single corrupted digit still leaves five digits in a compact DDHHhh field.
    token.len() == 6 && token.bytes().filter(u8::is_ascii_digit).count() >= 5
}

/// Split the day and hour bounds of a modern forecast.
fn parse_validity_range(token: &str) -> Option<(&str, &str)> {
    // Both bounds must contain a slash-separated day and hour.
    let (valid_from, valid_to) = token.split_once('/')?;
    // The start bound rejects hour 24 while the end bound accepts it.
    (super::parse_day_hour(valid_from, false).is_some()
        && super::parse_day_hour(valid_to, true).is_some())
    .then_some((valid_from, valid_to))
}

/// Parses the legacy six-digit `DDHHhh` validity token into `DDHH/DDHH` bounds.
fn parse_compact_validity_range(token: &str) -> Option<(String, String)> {
    if token.len() != 6 || !token.is_ascii() {
        return None;
    }
    // The first four digits carry the start day and hour.
    let (start_day, start_hour) = super::parse_day_hour(&token[..4], false)?;
    // The end hour uses the shared boundary validation.
    let (_start_hour, end_hour) = super::parse_hour_pair(&token[2..])?;
    Some(legacy_hours(start_day, start_hour, end_hour))
}

#[cfg(test)]
mod tests {
    use super::{TafForecastGroupKind, parse_taf_bulletin};

    #[test]
    fn damaged_validity_is_not_an_omitted_range() {
        for token in [
            "02X1/0212",
            "0201/02X2",
            "020X12",
            "0201X0212",
            "201/0212",
            "02010212",
        ] {
            let text = format!("TAF KDEN 020000Z {token} 01030KT 1SM SN BKN010=");
            assert!(super::parse_taf_bulletin(&text).is_none(), "{token}");
        }
    }

    #[test]
    fn parses_amended_taf_bulletin() {
        let text = "TAF AMD\nWBCF 070244Z 0703/0803 18012KT P6SM SCT050\n";
        let (taf, _) = parse_taf_bulletin(text).expect("expected TAF bulletin parsing to succeed");

        assert_eq!(taf.station, "WBCF");
        assert_eq!(taf.issue_time, "070244Z");
        assert_eq!(taf.valid_from.as_deref(), Some("0703"));
        assert_eq!(taf.valid_to.as_deref(), Some("0803"));
        assert!(taf.amendment);
        assert!(!taf.correction);
        assert_eq!(
            taf.initial_conditions
                .wind
                .as_ref()
                .map(|wind| wind.speed_kt),
            Some(12)
        );
    }

    #[test]
    fn parses_corrected_taf_bulletin() {
        let text = "TAF COR KBOS 090520Z 0906/1012 28012KT P6SM FEW250\n";
        let (taf, _) = parse_taf_bulletin(text).expect("expected TAF COR parsing to succeed");

        assert_eq!(taf.station, "KBOS");
        assert_eq!(taf.issue_time, "090520Z");
        assert!(taf.correction);
        assert!(!taf.amendment);
    }

    #[test]
    fn parses_bulletin_with_marker_line_before_taf_report() {
        let text = "TAF\nTAF SVJC 070400Z 0706/0806 07005KT 9999 FEW013 TX33/0718Z\n      TN23/0708Z\n      TEMPO 0706/0710 08004KT CAVOK\n     FM071100 09006KT 9999 FEW013=\n";
        let (taf, _) = parse_taf_bulletin(text).expect("expected TAF bulletin parsing to succeed");

        assert_eq!(taf.station, "SVJC");
        assert_eq!(taf.issue_time, "070400Z");
        assert_eq!(taf.valid_from.as_deref(), Some("0706"));
        assert_eq!(taf.valid_to.as_deref(), Some("0806"));
        assert_eq!(taf.groups.len(), 2);
        assert_eq!(taf.groups[0].change_kind, TafForecastGroupKind::Tempo);
        assert_eq!(taf.groups[1].change_kind, TafForecastGroupKind::Fm);
    }

    #[test]
    fn ignores_non_taf_body() {
        let text = "000 \nSAGL31 BGGH 070200\nMETAR BGKK 070220Z AUTO VRB02KT 9999NDV OVC043/// M03/M08 Q0967=\n";
        assert!(parse_taf_bulletin(text).is_none());
    }

    #[test]
    fn parses_probability_group() {
        let text =
            "TAF KDSM 090520Z 0906/1012 28012KT P6SM FEW250 PROB30 0910/0914 2SM TSRA BKN040CB";
        let (taf, _) = parse_taf_bulletin(text).expect("expected probability taf");

        assert_eq!(taf.groups.len(), 1);
        assert_eq!(taf.groups[0].change_kind, TafForecastGroupKind::Prob);
        assert_eq!(taf.groups[0].probability_percent, Some(30));
        assert!(
            taf.groups[0]
                .conditions
                .weather
                .contains(&"TSRA".to_string())
        );
    }

    #[test]
    fn parses_duplicated_amended_taf_prefix() {
        let text = "TAF AMD\nTAF AMD MMAS 090101Z 0901/0918 23008KT P6SM SCT100 BKN200\n";
        let (taf, _) =
            parse_taf_bulletin(text).expect("expected duplicated TAF AMD parsing to succeed");

        assert_eq!(taf.station, "MMAS");
        assert_eq!(taf.issue_time, "090101Z");
        assert_eq!(taf.valid_from.as_deref(), Some("0901"));
        assert_eq!(taf.valid_to.as_deref(), Some("0918"));
        assert!(taf.amendment);
        assert!(!taf.correction);
        assert!(taf.raw.starts_with("TAF AMD MMAS 090101Z"));
    }

    #[test]
    fn parses_station_led_taf_without_explicit_taf_prefix() {
        let text = "KPAM 061900Z 0619/0801 36009KT 9999 SCT030 QNH3007INS";
        let (taf, _) =
            parse_taf_bulletin(text).expect("expected station-led TAF parsing to succeed");

        assert_eq!(taf.station, "KPAM");
        assert_eq!(taf.issue_time, "061900Z");
        assert_eq!(taf.valid_from.as_deref(), Some("0619"));
        assert_eq!(taf.valid_to.as_deref(), Some("0801"));
    }

    #[test]
    fn parses_inter_group_and_trailing_probability_tempo() {
        let text = "TAF\nTAF YWLM 172013Z 1721/1818 17006KT 9999 -SHRA SCT010 BKN020\n     FM180200 15012KT 9999 -SHRA SCT012 BKN025\n      INTER 1721/1807 3000 SHRA BKN008 FEW025TCU\n      TEMPO 1807/1818 3000 SHRA BKN008 FEW025TCU PROB30=\n";
        let (taf, _) = parse_taf_bulletin(text).expect("expected INTER TAF parsing to succeed");

        assert_eq!(taf.station, "YWLM");
        assert_eq!(taf.groups.len(), 3);
        assert_eq!(taf.groups[0].change_kind, TafForecastGroupKind::Fm);
        assert_eq!(taf.groups[1].change_kind, TafForecastGroupKind::Inter);
        assert_eq!(taf.groups[1].valid_from.as_deref(), Some("1721"));
        assert_eq!(taf.groups[1].valid_to.as_deref(), Some("1807"));
        assert_eq!(taf.groups[2].change_kind, TafForecastGroupKind::Tempo);
        assert_eq!(taf.groups[2].probability_percent, Some(30));
        assert!(
            taf.groups[2]
                .conditions
                .weather
                .contains(&"SHRA".to_string())
        );
    }

    #[test]
    fn parses_probability_prefixed_tempo_group() {
        let text = "TAF EGDG 011206Z 0112/0212 04012KT 9999 FEW015 BKN040 PROB30 TEMPO 0200/0206 7000 HZ SCT010=";
        let (taf, _) = parse_taf_bulletin(text)
            .expect("expected probability-prefixed TEMPO parsing to succeed");

        assert_eq!(taf.groups.len(), 1);
        assert_eq!(taf.groups[0].change_kind, TafForecastGroupKind::Tempo);
        assert_eq!(taf.groups[0].probability_percent, Some(30));
        assert_eq!(taf.groups[0].valid_from.as_deref(), Some("0200"));
        assert_eq!(taf.groups[0].valid_to.as_deref(), Some("0206"));
    }

    #[test]
    fn preserves_fm_group_minute_precision() {
        let text = "TAF AMD\nKHPN 200931Z 2010/2106 16005KT 6SM BR VCSH SCT008 OVC010\n     FM201030 13005KT 2SM BR VCSH OVC004 WS020/23030KT\n       TEMPO 2011/2012 1/2SM FG VV002=";
        let (taf, _) = parse_taf_bulletin(text).expect("expected minute-precision TAF parsing");

        assert_eq!(taf.groups[0].change_kind, TafForecastGroupKind::Fm);
        assert_eq!(taf.groups[0].valid_from.as_deref(), Some("201030"));
        assert_eq!(taf.groups[1].valid_from.as_deref(), Some("2011"));
        assert_eq!(taf.groups[1].conditions.sky_conditions[0].cover, "VV");
        assert_eq!(
            taf.groups[1].conditions.sky_conditions[0].height_ft_agl,
            Some(200)
        );
    }

    #[test]
    fn resolves_legacy_compact_time_groups_against_issue_time() {
        let text = "TAF AMD\nPAGK 061909Z 061918 01006KT P6SM SCT020 BKN040 TEMPO 1904 5SM\n      -SHSN BKN020\n     FM0400 01006KT P6SM SCT035 BKN070 TEMPO 0409 BKN035\n     FM0900 VRB03KT P6SM SCT020 BKN040 TEMPO 0918 3SM -SHSN BR\n      SCT010 BKN020=";
        let (taf, _) = parse_taf_bulletin(text).expect("expected legacy TAF parsing");

        assert_eq!(taf.valid_from.as_deref(), Some("0619"));
        assert_eq!(taf.valid_to.as_deref(), Some("0718"));
        assert_eq!(taf.groups.len(), 5);
        assert_eq!(taf.groups[0].valid_from.as_deref(), Some("0619"));
        assert_eq!(taf.groups[0].valid_to.as_deref(), Some("0704"));
        assert_eq!(taf.groups[1].valid_from.as_deref(), Some("070400"));
        assert_eq!(taf.groups[3].valid_from.as_deref(), Some("070900"));
        assert_eq!(taf.groups[4].valid_to.as_deref(), Some("0718"));
    }

    #[test]
    fn preserves_independent_complete_reports_with_nil() {
        let text = "TAF\nTTPP 281600Z 2818/2918 10005KT 8000 SCT016\n      TEMPO 2818/2912 5000 SHRA SCT015 SCT036=\nTAF\nTTCP 281600Z 2818/2918 10008KT 9999 FEW016\n      TEMPO 2818/2912 5000 SHRA SCT015 SCT036=\nTAF TGPY 281600Z NIL=\n";
        let (taf, _) = parse_taf_bulletin(text).expect("expected collective TAF parsing");

        assert_eq!(taf.reports.len(), 3);
        assert_eq!(taf.station, "TTPP");
        assert_eq!(taf.reports[1].station, "TTCP");
        assert_eq!(taf.reports[2].station, "TGPY");
        assert!(taf.reports[2].nil);
        assert!(taf.reports[2].groups.is_empty());
    }

    #[test]
    fn collective_preamble_survives_a_damaged_first_report() {
        for marker in ["AMD", "COR"] {
            let text = format!(
                "TAF {marker}\nPAGK BAD=PAKN 061909Z 061918 01009KT P6SM SCT010=TAF PANC 061909Z NIL="
            );
            let (taf, issues) = parse_taf_bulletin(&text).unwrap();
            assert_eq!(issues.len(), 1);
            assert_eq!(taf.station, "PAKN");
            assert_eq!(taf.amendment, marker == "AMD");
            assert_eq!(taf.correction, marker == "COR");
            assert!(!taf.reports[1].amendment && !taf.reports[1].correction);
        }
        let (taf, _) = parse_taf_bulletin("TAF PAGK AMD 061909Z NIL=PAKN 061909Z NIL=").unwrap();
        assert!(taf.reports[0].amendment);
        assert!(!taf.reports[1].amendment);
    }

    #[test]
    fn reports_dropped_collective_report_as_issue() {
        let text = "TAF\nTTPP 281600Z 2818/2918 10005KT 8000 SCT016=\nTAF BAD=\nTAF\nTTCP 281600Z 2818/2918 10008KT 9999 FEW016=\n";
        let (taf, issues) = parse_taf_bulletin(text).expect("expected collective TAF parsing");

        assert_eq!(taf.reports.len(), 2);
        assert_eq!(
            taf.reports
                .iter()
                .map(|report| report.station.as_str())
                .collect::<Vec<_>>(),
            ["TTPP", "TTCP"]
        );
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].kind, "taf_parse");
        assert_eq!(issues[0].code, "invalid_taf_report");
        assert_eq!(issues[0].line.as_deref(), Some("TAF BAD"));
    }

    #[test]
    fn audit_forecast_winds_and_probability_markers() {
        let wind = super::parse_wind("VRB37KMH").unwrap();
        assert!(wind.is_variable);
        assert_eq!(wind.speed_kt, 20);
        let shear = super::parse_wind_shear("WS020/12010MPS").unwrap();
        assert_eq!(
            (shear.height_ft_agl, shear.direction_degrees, shear.speed_kt),
            (2000, 120, 19)
        );
        assert_eq!(
            super::parse_wind_shear("WS015/36037KMH").unwrap().speed_kt,
            20
        );
        assert!(super::parse_wind_shear("WS020/12010G19MPS").is_none());
        assert!(super::parse_wind_shear("WS020/VRB10KT").is_none());
        assert!(super::is_group_marker("PROB20"));
        assert!(!super::is_group_marker("PROB30X"));
    }

    #[test]
    fn preserves_station_level_amendment_marker() {
        let text = "TAF AMD\nPAED AMD 010021 VRB04KT 0400 SN SCT015 BKN025\n      BECMG 0405 03008KT 4800 -SN BR=";
        let (taf, _) = parse_taf_bulletin(text).expect("expected amended station TAF parsing");

        assert_eq!(taf.station, "PAED");
        assert_eq!(taf.issue_time, "010021");
        assert!(taf.amendment);
        assert_eq!(taf.groups[0].valid_from.as_deref(), Some("0104"));
    }

    #[test]
    fn rejects_invalid_taf_clocks_and_fm_groups() {
        for issue in ["000000Z", "320000Z", "282400Z", "280060Z", "28000Z"] {
            let text = format!("TAF KDSM {issue} 0906/1012 28012KT P6SM FEW250");
            assert!(parse_taf_bulletin(&text).is_none(), "{issue}");
        }
        for validity in [
            "0006/1012",
            "3206/1012",
            "2824/3000",
            "2806/1025",
            "2806/1024X",
        ] {
            assert!(
                super::parse_validity_range(validity).is_none(),
                "{validity}"
            );
        }
        assert_eq!(
            super::parse_validity_range("3112/0124"),
            Some(("3112", "0124"))
        );
        for fm in [
            "FM000000", "FM320000", "FM012400", "FM012360", "FM2460", "FM2400",
        ] {
            let text =
                format!("TAF KDSM 010000Z 0100/0124 28012KT P6SM FEW250 {fm} 28012KT P6SM FEW250");
            let (taf, _) = parse_taf_bulletin(&text).unwrap();
            assert!(taf.groups.is_empty(), "{fm}");
        }
        let (taf, _) = parse_taf_bulletin(
            "TAF KDSM 010000Z 0100/0124 28012KT P6SM FEW250 FM012359 28012KT P6SM FEW250",
        )
        .unwrap();
        assert_eq!(taf.groups[0].valid_from.as_deref(), Some("012359"));
        for validity in ["2400", "2423", "2806/3025", "3206/0124"] {
            let text =
                format!("TAF KDSM 010000Z 0100/0124 28012KT P6SM FEW250 TEMPO {validity} 2SM BR");
            let (taf, _) = parse_taf_bulletin(&text).unwrap();
            assert!(taf.groups.is_empty(), "{validity}");
        }
    }

    #[test]
    fn change_marker_never_supplies_unconditional_forecast() {
        let (taf, issues) =
            parse_taf_bulletin("TAF KDSM 010000Z 0100/0124 FM256300 25012KT FM010300 13015KT=")
                .unwrap();
        assert!(taf.initial_conditions.wind.is_none());
        assert_eq!(issues[0].code, "invalid_taf_group");
        assert_eq!(taf.groups[0].valid_from.as_deref(), Some("010300"));
    }

    #[test]
    fn validates_taf_statute_mile_visibility() {
        for (tokens, expected) in [
            (vec!["P6SM"], Some("P6SM")),
            (vec!["M1/4SM"], Some("M1/4SM")),
            (vec!["1", "1/2SM"], Some("1 1/2SM")),
            (vec!["1/SM"], None),
            (vec!["/2SM"], None),
            (vec!["1/0SM"], None),
            (vec!["ABCSM"], None),
            (vec!["SM"], None),
        ] {
            let conditions = super::parse_conditions(&tokens);
            assert_eq!(conditions.visibility.as_deref(), expected, "{tokens:?}");
            if expected.is_none() {
                assert!(conditions.weather.is_empty(), "{tokens:?}");
            }
        }
    }
}
