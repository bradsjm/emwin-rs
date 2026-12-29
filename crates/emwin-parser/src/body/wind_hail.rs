//! NWS WIND/HAIL tag parsing module.
//!
//! This module supports both legacy combined `WIND... HAIL...` tags and modern
//! line-oriented severe threat tags using the same measurement rules.

use crate::ProductParseIssue;

/// Type of wind/hail tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WindHailKind {
    LegacyWind,
    LegacyHail,
    WindThreat,
    MaxWindGust,
    HailThreat,
    MaxHailSize,
}

/// Threat basis carried by a wind or hail tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WindHailThreat {
    Observed,
    RadarIndicated,
    Possible,
    Unknown,
}

impl WindHailThreat {
    /// Normalizes a source threat label such as `RADAR INDICATED` or `OBSERVED`.
    pub(crate) fn from_label(value: &str) -> Option<Self> {
        let normalized: String = value
            .chars()
            .filter(|character| !character.is_whitespace())
            .map(|character| character.to_ascii_uppercase())
            .collect();
        if normalized.is_empty() {
            return None;
        }
        Some(match normalized.as_str() {
            "OBSERVED" => Self::Observed,
            "RADARINDICATED" => Self::RadarIndicated,
            "POSSIBLE" => Self::Possible,
            _ => Self::Unknown,
        })
    }
}

/// Parsed wind/hail tag entry with threat information.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct WindHailEntry {
    pub kind: WindHailKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub numeric_value: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub units: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comparison: Option<char>,
    /// Observed, radar-indicated, or other threat basis when the source tag carries one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub threat: Option<WindHailThreat>,
}

impl WindHailEntry {
    pub(crate) fn new(
        kind: WindHailKind,
        numeric_value: Option<f64>,
        units: Option<String>,
        comparison: Option<char>,
        threat: Option<WindHailThreat>,
    ) -> Self {
        Self {
            kind,
            numeric_value,
            units,
            comparison,
            threat,
        }
    }

    /// Returns the guaranteed lower bound in canonical units: inches for hail and mph for wind.
    ///
    /// A `<` or `≤` comparison only supplies an upper bound, so it returns `None`. Missing numeric
    /// values, unsupported units, non-finite values, and negative values also return `None`.
    /// Knots are converted to miles per hour for wind measurements.
    pub fn guaranteed_lower_bound(&self) -> Option<f64> {
        let numeric_value = self.numeric_value?;
        if !numeric_value.is_finite() || numeric_value < 0.0 {
            return None;
        }
        if !matches!(self.comparison, None | Some('>')) {
            return None;
        }

        let units = self.units.as_deref()?.trim().to_ascii_uppercase();
        match self.kind {
            WindHailKind::MaxHailSize | WindHailKind::LegacyHail => match units.as_str() {
                "IN" | "INCH" | "INCHES" => Some(numeric_value),
                _ => None,
            },
            WindHailKind::MaxWindGust | WindHailKind::LegacyWind => match units.as_str() {
                "MPH" => Some(numeric_value),
                "KT" | "KTS" | "KN" | "KNOT" | "KNOTS" => Some(numeric_value * 1.150_779),
                _ => None,
            },
            WindHailKind::WindThreat | WindHailKind::HailThreat => None,
        }
    }
}

/// Parses all wind and hail tags found in the given text.
pub fn parse_wind_hail_entries(text: &str) -> Vec<WindHailEntry> {
    parse_wind_hail_entries_with_issues(text).0
}

/// Parses wind and hail tags and returns any parsing issues encountered.
pub fn parse_wind_hail_entries_with_issues(
    text: &str,
) -> (Vec<WindHailEntry>, Vec<ProductParseIssue>) {
    let mut entries = Vec::new();
    let mut issues = Vec::new();

    for raw_line in text.lines().filter(|line| line.contains("...")) {
        // A legacy pair consumes its entire line. Never parse it again as a modern wind tag.
        // Preserve offsets in the original text while recognizing both legacy headings.
        let upper = raw_line.to_ascii_uppercase();
        // Only complete wind/hail pairs take precedence over modern tags.
        let mut paired = false;
        for (index, _) in upper.match_indices("WIND...") {
            if upper[..index].ends_with(|c: char| c.is_alphanumeric() || c == '_') {
                continue;
            }
            let Some((wind, hail)) = legacy_pair(&upper[index + "WIND...".len()..]) else {
                continue;
            };
            paired = true;
            // Keep original source evidence for malformed numeric fields.
            let raw = raw_line;
            for measurement in [
                parse_numeric_value(
                    wind,
                    WindHailKind::LegacyWind,
                    WIND_UNITS,
                    None,
                    "invalid_wind_hail_wind_value",
                    raw,
                ),
                parse_numeric_value(
                    hail,
                    WindHailKind::LegacyHail,
                    &["IN"],
                    None,
                    "invalid_wind_hail_hail_value",
                    raw,
                ),
            ] {
                match measurement {
                    Ok(entry) => entries.push(entry),
                    Err(issue) => issues.push(issue),
                }
            }
        }
        if paired {
            continue;
        }
        match parse_modern_wind_hail_line(raw_line.trim()) {
            Ok(Some(entry)) => entries.push(entry),
            Ok(None) => {}
            Err(issue) => issues.push(issue),
        }
    }

    (entries, issues)
}

/// Wind suffixes accepted by both text formats and the warning threshold calculation.
const WIND_UNITS: &[&str] = &["MPH", "KTS", "KT", "KNOTS", "KNOT", "KN"];

/// Consume WIND...value HAIL...value or the compact WIND...HAIL value value form.
fn legacy_pair(text: &str) -> Option<(&str, &str)> {
    // A compact heading places both labels before the measurements.
    let text = text.trim_start();
    // Require whitespace before the first value under a combined heading.
    let compact = text
        .strip_prefix("HAIL")
        .filter(|rest| rest.starts_with(char::is_whitespace));
    // Both styles require an explicit wind unit and a separator.
    let (wind, rest) = take_measurement(compact.unwrap_or(text), WIND_UNITS)?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    // Otherwise the second measurement starts with its own label.
    let rest = if compact.is_some() {
        rest
    } else {
        rest.trim_start().strip_prefix("HAIL...")?
    };
    // Do not consume prose or a following pair.
    let (hail, tail) = take_measurement(rest, &["IN"])?;
    (!tail.starts_with(|c: char| c.is_alphanumeric() || c == '_')).then_some((wind, hail))
}

/// Locate a bounded measurement; numeric validation belongs to the shared value parser.
fn take_measurement<'a>(text: &'a str, units: &[&str]) -> Option<(&'a str, &'a str)> {
    // Ignore spaces around an optional comparison sign, retaining it in the returned span.
    let start = text.trim_start();
    // Numeric fields can include leading-dot decimal sizes.
    let number = start.strip_prefix(['<', '>']).unwrap_or(start).trim_start();
    // Only an explicit allowed suffix ends the measurement.
    let suffix = number.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.');
    if suffix.len() == number.len() {
        return None;
    }
    // Keep the remainder for the next label or field.
    let rest = units
        .iter()
        .find_map(|unit| suffix.trim_start().strip_prefix(*unit))?;
    Some(start.split_at(start.len() - rest.len()))
}

/// Parses one modern wind/hail line by splitting on the literal `...`.
fn parse_modern_wind_hail_line(line: &str) -> Result<Option<WindHailEntry>, ProductParseIssue> {
    let Some((label, value)) = line.split_once("...") else {
        return Err(invalid_wind_hail_issue(line));
    };

    let label = normalize_modern_label(label);
    let value = value.trim();

    let entry = match label.as_str() {
        "HAILTHREAT" => WindHailEntry {
            kind: WindHailKind::HailThreat,
            numeric_value: None,
            units: None,
            comparison: None,
            threat: WindHailThreat::from_label(&normalize_modern_value(value)),
        },
        "WINDTHREAT" => WindHailEntry {
            kind: WindHailKind::WindThreat,
            numeric_value: None,
            units: None,
            comparison: None,
            threat: WindHailThreat::from_label(&normalize_modern_value(value)),
        },
        "HAIL" | "MAXHAILSIZE" => parse_numeric_value(
            value,
            WindHailKind::MaxHailSize,
            &["IN"],
            None,
            "invalid_wind_hail_hail_value",
            line,
        )?,
        "WIND" | "MAXWINDGUST" => parse_numeric_value(
            value,
            WindHailKind::MaxWindGust,
            WIND_UNITS,
            None,
            "invalid_wind_hail_wind_value",
            line,
        )?,
        _ => return Ok(None),
    };

    Ok(Some(entry))
}

fn normalize_modern_label(label: &str) -> String {
    label
        .chars()
        .filter(|character| !character.is_whitespace())
        .map(|character| character.to_ascii_uppercase())
        .collect()
}

/// Parses one numeric wind or hail measurement with optional comparison and default units.
pub(crate) fn parse_numeric_value(
    value: &str,
    kind: WindHailKind,
    allowed_units: &[&str],
    default_units: Option<&str>,
    error_code: &'static str,
    raw: &str,
) -> Result<WindHailEntry, ProductParseIssue> {
    let normalized = normalize_modern_value(value);
    let value = normalized.as_str();
    let (comparison, remainder) = if kind == WindHailKind::MaxHailSize
        && value
            .get(..6)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("up to "))
    {
        (Some('≤'), value[6..].trim())
    } else if let Some(rest) = value.strip_prefix('<') {
        (Some('<'), rest.trim())
    } else if let Some(rest) = value.strip_prefix('>') {
        (Some('>'), rest.trim())
    } else {
        (None, value)
    };

    let (numeric_str, units) = split_numeric_and_units(remainder, allowed_units, default_units)
        .ok_or_else(|| invalid_numeric_issue(error_code, raw))?;

    let numeric_value = numeric_str
        .parse::<f64>()
        .map_err(|_| invalid_numeric_issue(error_code, raw))?;
    if !numeric_value.is_finite() || numeric_value < 0.0 {
        return Err(invalid_numeric_issue(error_code, raw));
    }

    Ok(WindHailEntry {
        kind,
        numeric_value: Some(numeric_value),
        units: Some(units.to_string()),
        comparison,
        threat: None,
    })
}

fn normalize_modern_value(value: &str) -> String {
    let mut normalized = value.trim().to_string();

    loop {
        let stripped = normalized
            .strip_suffix("$$")
            .or_else(|| normalized.strip_suffix("&&"));
        let Some(stripped) = stripped else {
            break;
        };
        normalized = stripped.trim_end().to_string();
    }

    normalized
        .trim_end_matches(['.', ',', ';', ':'])
        .trim_end()
        .to_string()
}

/// Splits a numeric token and its allowed units, using a default unit when omitted.
fn split_numeric_and_units<'a>(
    value: &'a str,
    allowed_units: &[&'a str],
    default_units: Option<&'a str>,
) -> Option<(&'a str, &'a str)> {
    let mut parts = value.split_whitespace();
    let first = parts.next()?;

    if let Some(second) = parts.next() {
        if parts.next().is_some() {
            return None;
        }
        let units = second.to_ascii_uppercase();
        return allowed_units
            .iter()
            .copied()
            .find(|allowed| *allowed == units)
            .map(|allowed| (first, allowed));
    }

    if let Some(default_units) = default_units
        && first
            .chars()
            .all(|character| character.is_ascii_digit() || character == '.')
        && first.chars().any(|character| character.is_ascii_digit())
    {
        return Some((first, default_units));
    }

    let split_index = first
        .find(|character: char| character.is_ascii_alphabetic())
        .filter(|index| *index > 0)?;
    let numeric = &first[..split_index];
    let units = first[split_index..].to_ascii_uppercase();
    allowed_units
        .iter()
        .copied()
        .find(|allowed| *allowed == units)
        .map(|allowed| (numeric, allowed))
}

fn invalid_numeric_issue(code: &'static str, raw: &str) -> ProductParseIssue {
    ProductParseIssue::new(
        "wind_hail_parse",
        code,
        format!("could not parse wind/hail value from line: `{raw}`"),
        Some(raw.to_string()),
    )
}

fn invalid_wind_hail_issue(raw: &str) -> ProductParseIssue {
    ProductParseIssue::new(
        "wind_hail_parse",
        "invalid_wind_hail_format",
        format!("could not parse wind/hail line: `{raw}`"),
        Some(raw.to_string()),
    )
}

#[cfg(test)]
mod tests {
    use super::{
        WindHailKind, WindHailThreat, parse_wind_hail_entries, parse_wind_hail_entries_with_issues,
    };

    #[test]
    fn parse_legacy_wind_hail_tags() {
        let text = "WIND...>60MPH HAIL...<1.00IN";
        let entries = parse_wind_hail_entries(text);

        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].kind, WindHailKind::LegacyWind);
        assert_eq!(entries[0].comparison, Some('>'));
        assert_eq!(entries[1].kind, WindHailKind::LegacyHail);
        assert_eq!(entries[1].comparison, Some('<'));
    }

    #[test]
    fn legacy_measurements_are_parsed_once_per_line() {
        for text in [
            "WIND...HAIL 60MPH 1.00IN",
            "WIND...60MPH HAIL...1.00IN",
            "WIND...60MPH\nHAIL...1.00IN",
        ] {
            let (entries, issues) = parse_wind_hail_entries_with_issues(text);
            assert!(issues.is_empty(), "{text}: {issues:?}");
            assert_eq!(entries.len(), 2);
            assert_eq!(entries[0].guaranteed_lower_bound(), Some(60.0));
            assert_eq!(entries[1].guaranteed_lower_bound(), Some(1.0));
        }
    }

    #[test]
    fn parse_modern_wind_hail_tags() {
        let text = "HAILTHREAT...RADARINDICATED\nMAXHAILSIZE...1.00 IN\nWINDTHREAT...OBSERVED\nMAXWINDGUST...60 MPH";
        let entries = parse_wind_hail_entries(text);

        assert_eq!(entries.len(), 4);
        assert_eq!(entries[0].kind, WindHailKind::HailThreat);
        assert_eq!(entries[1].kind, WindHailKind::MaxHailSize);
        assert_eq!(entries[2].kind, WindHailKind::WindThreat);
        assert_eq!(entries[3].kind, WindHailKind::MaxWindGust);
    }

    #[test]
    fn parse_invalid_modern_wind_hail_reports_issue() {
        let text = "MAXWINDGUST...FAST";
        let (entries, issues) = parse_wind_hail_entries_with_issues(text);

        assert!(entries.is_empty());
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].code, "invalid_wind_hail_wind_value");
    }

    #[test]
    fn parse_modern_hail_with_leading_dot_decimal() {
        let text = "MAX HAIL SIZE...<.75 IN";
        let entries = parse_wind_hail_entries(text);

        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].kind, WindHailKind::MaxHailSize);
        assert_eq!(entries[0].comparison, Some('<'));
        assert_eq!(entries[0].numeric_value, Some(0.75));
        assert_eq!(entries[0].units.as_deref(), Some("IN"));
    }

    #[test]
    fn lowercase_modern_labels_parse() {
        let text = "max wind gust...60 mph";
        let entries = parse_wind_hail_entries(text);

        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].kind, WindHailKind::MaxWindGust);
    }

    #[test]
    fn spaced_modern_labels_parse() {
        let text = "MAX   HAIL  SIZE...1.50 IN";
        let entries = parse_wind_hail_entries(text);

        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].kind, WindHailKind::MaxHailSize);
        assert_eq!(entries[0].numeric_value, Some(1.5));
    }

    #[test]
    fn legacy_embedded_in_longer_sentence_still_parses() {
        let text = "EXPECT WIND...>60MPH HAIL...<1.00IN WITH THIS STORM";
        let entries = parse_wind_hail_entries(text);

        assert_eq!(entries.len(), 2);
    }

    #[test]
    fn mixed_modern_and_legacy_tags_parse() {
        let text = "WIND...>60MPH HAIL...<1.00IN\nMAX HAIL SIZE...1.25 IN";
        let entries = parse_wind_hail_entries(text);

        assert_eq!(entries.len(), 3);
        assert!(
            entries
                .iter()
                .any(|entry| entry.kind == WindHailKind::LegacyWind)
        );
        assert!(
            entries
                .iter()
                .any(|entry| entry.kind == WindHailKind::MaxHailSize)
        );
    }

    #[test]
    fn invalid_units_keep_existing_issue_code() {
        let text = "MAX WIND GUST...60 MPS";
        let (_entries, issues) = parse_wind_hail_entries_with_issues(text);

        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].code, "invalid_wind_hail_wind_value");
    }

    #[test]
    fn compact_hail_value_parses() {
        let text = "HAIL...0.00IN";
        let entries = parse_wind_hail_entries(text);

        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].kind, WindHailKind::MaxHailSize);
        assert_eq!(entries[0].numeric_value, Some(0.0));
        assert_eq!(entries[0].units.as_deref(), Some("IN"));
    }

    #[test]
    fn compact_wind_value_parses() {
        let text = "WIND...>34KTS";
        let entries = parse_wind_hail_entries(text);

        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].kind, WindHailKind::MaxWindGust);
        assert_eq!(entries[0].comparison, Some('>'));
        assert_eq!(entries[0].numeric_value, Some(34.0));
        assert_eq!(entries[0].units.as_deref(), Some("KTS"));
    }

    #[test]
    fn trailing_bulletin_terminator_is_ignored() {
        let text = "MAX WIND GUST...60 MPH$$";
        let entries = parse_wind_hail_entries(text);

        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].kind, WindHailKind::MaxWindGust);
        assert_eq!(entries[0].numeric_value, Some(60.0));
        assert_eq!(entries[0].units.as_deref(), Some("MPH"));
    }

    #[test]
    fn modern_threat_values_retain_observed_and_radar_indicated_basis() {
        let text = "HAIL THREAT...RADAR INDICATED\nWIND THREAT...OBSERVED\nHAILTHREAT...POSSIBLE";
        let entries = parse_wind_hail_entries(text);

        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].kind, WindHailKind::HailThreat);
        assert_eq!(entries[0].threat, Some(WindHailThreat::RadarIndicated));
        assert_eq!(entries[1].kind, WindHailKind::WindThreat);
        assert_eq!(entries[1].threat, Some(WindHailThreat::Observed));
        assert_eq!(entries[2].threat, Some(WindHailThreat::Possible));
    }

    #[test]
    fn audit_knot_variants_in_both_tag_layouts() {
        for unit in ["KN", "KNOT", "KNOTS"] {
            let text = format!("MAXWINDGUST...34 {unit}\nWIND...34{unit} HAIL...1.00IN");
            let (entries, issues) = parse_wind_hail_entries_with_issues(&text);
            assert!(issues.is_empty(), "{issues:?}");
            assert_eq!(entries.len(), 3);
        }
    }

    #[test]
    fn guaranteed_lower_bound_canonicalizes_units_and_drops_unbounded_measurements() {
        let text = "WIND...>60MPH HAIL...<1.00IN\nMAX WIND GUST...<30 MPH\nMAX WIND GUST...34KTS\nMAX WIND GUST...50 KT\nMAX HAIL SIZE...1.25 IN\nWINDTHREAT...OBSERVED";
        let entries = parse_wind_hail_entries(text);

        assert_eq!(entries.len(), 7);
        assert_eq!(entries[0].guaranteed_lower_bound(), Some(60.0));
        assert_eq!(entries[1].guaranteed_lower_bound(), None);
        assert_eq!(entries[2].guaranteed_lower_bound(), None);
        assert_eq!(entries[3].guaranteed_lower_bound(), Some(34.0 * 1.150779));
        assert_eq!(entries[4].guaranteed_lower_bound(), Some(50.0 * 1.150779));
        assert_eq!(entries[5].guaranteed_lower_bound(), Some(1.25));
        assert_eq!(entries[6].guaranteed_lower_bound(), None);
    }
}
