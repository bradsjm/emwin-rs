//! Regional precipitation summaries with explicit accumulation periods.
use crate::ProductParseIssue;
use serde::Serialize;

/// Distinguish a trace from zero and missing totals.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RainfallAmount {
    /// A published accumulation.
    Measured(f64),
    /// A trace below the reporting precision.
    Trace,
}

/// A station's published precipitation totals in header order.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RainfallStation {
    /// Station label including any network suffix.
    pub station: String,
    /// Totals at 1, 3, 6, 12, 24, 48 and 72 hours. MSG means unavailable.
    pub totals: [Option<RainfallAmount>; 7],
}

/// Preserve the source periods and values without inferring units from an unlabeled heading.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RainfallBulletin {
    /// Durations for the aligned station totals.
    pub hours: [u8; 7],
    /// Station rows in source order.
    pub stations: Vec<RainfallStation>,
}

/// Recognize a regional precipitation summary by its full set of duration columns.
pub(crate) fn parse(text: &str) -> Option<(Option<RainfallBulletin>, Vec<ProductParseIssue>)> {
    // Collect consecutive regions in one bulletin.
    let mut stations = Vec::new();
    // Keep damaged rows visible without losing other stations.
    let mut issues = Vec::new();
    // Start only after the duration header.
    let mut started = false;
    for line in text.lines().map(str::trim) {
        // Separate the label from the seven trailing values.
        let fields: Vec<_> = line.split_whitespace().collect();
        if fields.ends_with(&["1H", "3H", "6H", "12H", "24H", "48H", "72H"]) {
            started = true;
            continue;
        }
        if !started {
            continue;
        }
        if line.starts_with("Notice...") || line.starts_with("$$") {
            break;
        }
        // A regional name can contain digits. Look for a trailing amount or multiple data cells.
        let is_cell = |word: &str| {
            matches!(word, "T" | "M" | "MSG" | "MM")
                || word
                    .bytes()
                    .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'/' | b'-'))
        };
        if line.ends_with("...")
            || !(fields.last().is_some_and(|word| is_cell(word))
                || fields
                    .iter()
                    .skip(1)
                    .filter(|word| is_cell(word))
                    .nth(1)
                    .is_some())
        {
            continue;
        }
        if let Some(split) = fields.len().checked_sub(7).filter(|n| *n > 0) {
            // All seven columns must be numeric or explicitly missing.
            let mut totals = [None; 7];
            if fields[split..]
                .iter()
                .zip(&mut totals)
                .all(|(&token, slot)| {
                    // MSG and M both mark a missing accumulation.
                    if token == "MSG" || token == "M" {
                        return true;
                    }
                    if token == "T" {
                        *slot = Some(RainfallAmount::Trace);
                        return true;
                    }
                    *slot = token
                        .parse::<f64>()
                        .ok()
                        .filter(|v| v.is_finite() && *v >= 0.)
                        .map(RainfallAmount::Measured);
                    slot.is_some()
                })
            {
                stations.push(RainfallStation {
                    station: fields[..split]
                        .strip_suffix(&["'"])
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&fields[..split])
                        .join(" "),
                    totals,
                });
                continue;
            }
        }
        issues.push(ProductParseIssue::new(
            "rainfall_parse",
            "invalid_rainfall_row",
            "Expected seven columns with precipitation totals, T, M, or MSG.",
            Some(line.to_owned()),
        ));
    }
    if !started {
        return None;
    }
    if stations.is_empty() && issues.is_empty() {
        issues.push(ProductParseIssue::new(
            "rainfall_parse",
            "missing_rainfall_rows",
            "No station totals follow the precipitation heading.",
            None,
        ));
    }
    Some((
        (!stations.is_empty()).then_some(RainfallBulletin {
            hours: [1, 3, 6, 12, 24, 48, 72],
            stations,
        }),
        issues,
    ))
}

#[cfg(test)]
mod tests {
    use super::{RainfallAmount, parse};

    // Literal Seattle rows cover M missing values, dotted headings and damaged rows.
    #[test]
    fn accepts_m_missing_values_and_dotted_regional_headings() {
        let text = "\
Precipitation amounts in Western Washington
  North Highlands...      1H     3H     6H    12H    24H    48H    72H
  North Highlands...
Nooksack River          M    MSG   0.00      T   0.12   0.15   0.18
Broken M MSG 0
  Western Foothills / River Basins
  Zone 3 Summary
Damaged MM MM //// //// MM //// MM
Bellingham            0.00   M    T     0.00   0.02   0.03   0.04
Notice...This report contains provisional data from automated gauges.
Ignored 1 1 1 1 1 1 1
";
        let (bulletin, issues) = parse(text).expect("rainfall bulletin");
        let bulletin = bulletin.expect("parsed stations");
        assert_eq!(issues.len(), 2);
        assert!(issues[1].line.as_deref().unwrap().starts_with("Damaged "));
        assert_eq!(issues[0].code, "invalid_rainfall_row");
        assert_eq!(bulletin.stations.len(), 2);
        assert_eq!(bulletin.stations[0].station, "Nooksack River");
        assert_eq!(bulletin.stations[0].totals[0], None);
        assert_eq!(bulletin.stations[0].totals[1], None);
        assert_eq!(
            bulletin.stations[0].totals[2],
            Some(RainfallAmount::Measured(0.0))
        );
        assert_eq!(bulletin.stations[0].totals[3], Some(RainfallAmount::Trace));
        assert_eq!(
            bulletin.stations[0].totals[4],
            Some(RainfallAmount::Measured(0.12))
        );
        assert_eq!(
            bulletin.stations[0].totals[5],
            Some(RainfallAmount::Measured(0.15))
        );
        assert_eq!(
            bulletin.stations[0].totals[6],
            Some(RainfallAmount::Measured(0.18))
        );
        assert_eq!(bulletin.stations[1].station, "Bellingham");
        assert_eq!(bulletin.stations[1].totals[1], None);
        assert_eq!(bulletin.stations[1].totals[2], Some(RainfallAmount::Trace));
        assert_eq!(
            bulletin.stations[1].totals[6],
            Some(RainfallAmount::Measured(0.04))
        );
    }
}
