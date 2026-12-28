//! Alaska aviation guidance preserves printed periods and flags contradictory issue dates.

use crate::ProductParseIssue;
use chrono::{NaiveDateTime, TimeDelta};
use serde::Serialize;

/// Parsed Alaska aviation guidance bulletin with forecast periods in transmission order.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AagBulletin {
    /// ICAO identifier printed after the station label.
    pub station: String,
    /// Place and state from the parenthesized heading.
    pub location: String,
    /// Issue text with the original calendar year.
    pub issued: String,
    /// Explicitly labeled groups in the source.
    pub periods: Vec<AagPeriod>,
}

/// Labeled fields retain units, ranges and explicit missing values.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AagPeriod {
    /// Printed UTC range and date.
    pub period: String,
    /// Forecast change indicator and explanation.
    pub forecast_type: String,
    /// Direction, speeds, gusts or a missing marker.
    pub winds: String,
    /// Visibility in the source units.
    pub visibility: String,
    /// Ceiling description.
    pub ceiling: String,
    /// Cloud layers as printed.
    pub clouds: String,
    /// Optional weather code and explanation.
    pub weather: Option<String>,
}

/// Parse a printed UTC clock and calendar date without inferring a year.
fn parse_issue_time(text: &str) -> Option<NaiveDateTime> {
    NaiveDateTime::parse_from_str(text, "%H%M UTC %d %B %Y").ok()
}

/// Check only periods that carry a single explicit calendar date.
fn parse_period_start(text: &str) -> Option<NaiveDateTime> {
    // The end clock is not the date anchor.
    let (start, range) = text.split_once(" to ")?;
    // Accept the clock range only with a valid end time.
    let (end, date) = range.split_once(' ')?;
    chrono::NaiveTime::parse_from_str(end, "%H%M").ok()?;
    parse_issue_time(&format!("{start} {date}"))
}

/// Split only the label colon, since the values include colons of their own.
fn field(line: &str, label: &str) -> Option<String> {
    line.strip_prefix(label)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

/// Decode an entire block or reject it without borrowing fields from the next period.
fn period(lines: &[&str]) -> Option<AagPeriod> {
    // Six required fields and one optional weather line.
    let [time, kind, winds, visibility, ceiling, clouds, tail @ ..] = lines else {
        return None;
    };
    Some(AagPeriod {
        period: field(time, "Forecast period:")?,
        forecast_type: field(kind, "Forecast type:")?,
        winds: field(winds, "Winds:")?,
        visibility: field(visibility, "Visibility:")?,
        ceiling: field(ceiling, "Ceiling:")?,
        clouds: field(clouds, "Clouds:")?,
        weather: match tail {
            [] => None,
            [line] => Some(field(line, "Weather:")?),
            _ => return None,
        },
    })
}

/// Keep valid periods even if another block is damaged.
pub(crate) fn parse(text: &str, issues: &mut Vec<ProductParseIssue>) -> Option<AagBulletin> {
    // Blank lines do not determine forecast boundaries.
    let mut lines = text
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "$$");
    // Guidance has its own station identity, distinct from the office.
    let (station, rest) = lines
        .next()?
        .strip_prefix("Guidance for:")?
        .trim()
        .split_once(" (")?;
    // Keep printed issue time independent of the forecast period years.
    let (location, issued) = rest.split_once(") issued at ")?;
    if station.len() != 4
        || !station.bytes().all(|b| b.is_ascii_alphanumeric())
        || location.trim().is_empty()
        || issued.trim().is_empty()
    {
        return None;
    }
    // Start a new block at each period marker, even without a blank line.
    let mut blocks = Vec::<Vec<&str>>::new();
    for line in lines {
        if blocks.is_empty() || line.starts_with("Forecast period:") {
            blocks.push(Vec::new());
        }
        if let Some(block) = blocks.last_mut() {
            block.push(line);
        }
    }
    // An incomplete block is not a usable forecast.
    let periods: Vec<_> = blocks
        .iter()
        .filter_map(|block| {
            period(block).or_else(|| {
                issues.push(ProductParseIssue::new(
                    "aag_parse",
                    "invalid_aag_period",
                    "Incomplete or unrecognized aviation guidance period.",
                    block.first().map(|s| s.to_string()),
                ));
                None
            })
        })
        .collect();
    // Compare preserved printed timestamps without rewriting any output field.
    if let Some(issue_time) = parse_issue_time(issued) {
        for period in &periods {
            if let Some(period_start) = parse_period_start(&period.period)
                && !(TimeDelta::zero()..=TimeDelta::hours(24))
                    .contains(&(period_start - issue_time))
            {
                issues.push(ProductParseIssue::new(
                    "aag_parse",
                    "aag_temporal_conflict",
                    "Forecast period starts before the printed issue time or more than 24 hours after it.",
                    Some(format!("Forecast period: {}", period.period)),
                ));
            }
        }
    }
    (!periods.is_empty()).then(|| AagBulletin {
        station: station.into(),
        location: location.into(),
        issued: issued.into(),
        periods,
    })
}

#[cfg(test)]
mod tests {
    //! Printed issue and period dates remain unchanged while contradictions are reported.
    //! The previous decoder preserved the source-year mismatch silently and had no AAG tests;
    //! no existing test covered rollover or contradictory issue years.

    use super::parse;

    const BODY_FIELDS: &str = "Forecast type: FROM: standard forecast or significant change\nWinds: calm\nVisibility: 6 or more sm (10+ km)\nCeiling: at least 12,000 feet AGL\nClouds: clear skies";

    #[test]
    fn flags_contradictory_issue_and_period_years_without_rewriting() {
        for (issued, period) in [
            ("0545 UTC 28 Dec 2027", "0600 to 0700 UTC 28 December 2026"),
            ("0545 UTC 28 Dec 2026", "0600 to 0700 UTC 28 December 2027"),
        ] {
            let text = format!(
                "Guidance for: PATG (TOGIAK VILLAGE, AK) issued at {issued}\n\nForecast period: {period}\n{BODY_FIELDS}\n"
            );
            let mut issues = Vec::new();
            let bulletin = parse(&text, &mut issues).expect("expected parsed AAG bulletin");

            assert_eq!(bulletin.issued, issued);
            assert_eq!(bulletin.periods[0].period, period);
            assert_eq!(issues.len(), 1);
            assert_eq!(issues[0].kind, "aag_parse");
            assert_eq!(issues[0].code, "aag_temporal_conflict");
        }
    }

    #[test]
    fn accepts_forward_calendar_rollover_without_conflict() {
        for (issued, period) in [
            ("2345 UTC 31 Dec 2026", "0000 to 0600 UTC 1 January 2027"),
            ("2345 UTC 31 Jan 2026", "0000 to 0600 UTC 1 February 2026"),
            ("0545 UTC 28 Dec 2026", "0600 to 1200 UTC 28 December 2026"),
        ] {
            let text = format!(
                "Guidance for: PANN (NENANA MUNI, AK) issued at {issued}\n\nForecast period: {period}\n{BODY_FIELDS}\n"
            );
            let mut issues = Vec::new();
            let bulletin = parse(&text, &mut issues).expect("expected parsed AAG bulletin");

            assert_eq!(bulletin.issued, issued);
            assert_eq!(bulletin.periods[0].period, period);
            assert!(issues.is_empty());
        }
    }
}
