//! Alaska aviation guidance preserves the printed periods rather than inferring times.

use crate::ProductParseIssue;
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
    (!periods.is_empty()).then(|| AagBulletin {
        station: station.into(),
        location: location.into(),
        issued: issued.into(),
        periods,
    })
}
