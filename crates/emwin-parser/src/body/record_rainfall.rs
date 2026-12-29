//! Rainfall records in the two-sentence RER comparison format.

use crate::ProductParseIssue;
use regex::Regex;
use std::sync::LazyLock;

/// A reported rainfall record and the earlier record it broke.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct RecordRainfall {
    /// New rainfall amount in inches.
    pub amount_inches: f64,
    /// Printed location, not an inferred station or issuing office.
    pub location: String,
    /// Previous rainfall amount in inches.
    pub previous_amount_inches: f64,
    /// Printed year of the previous record.
    pub previous_year: u16,
}

/// Keep a damaged comparison from consuming another location's record.
pub(super) fn parse(text: &str, issues: &mut Vec<ProductParseIssue>) -> Vec<RecordRainfall> {
    // A headline or mention in prose is not a record statement.
    let starts_record = |line: &str| {
        // Leave unrelated record formats to their own extractors.
        const PREFIX: &str = "A RECORD RAINFALL OF ";
        line.get(..PREFIX.len())
            .is_some_and(|s| s.eq_ignore_ascii_case(PREFIX))
    };
    // Restrict wrapping to adjacent nonblank lines in the same statement.
    let mut lines = text
        .lines()
        .map(|line| line.trim_matches([' ', '\t', '\r']))
        .peekable();
    // Preserve source order, including repeated records.
    let mut records = Vec::new();
    while let Some(line) = lines.next() {
        if !starts_record(line) {
            continue;
        }
        // A comparison may wrap inside either sentence.
        let mut statement = line.to_owned();
        while (!statement.ends_with('.')
            || statement
                .split_ascii_whitespace()
                .next_back()
                .is_some_and(|word| word.eq_ignore_ascii_case("TODAY.")))
            && let Some(next) =
                lines.next_if(|s| !s.is_empty() && !s.starts_with(['.', '$']) && !starts_record(s))
        {
            statement.push(' ');
            statement.push_str(next);
        }
        if let Some(record) = comparison(&statement) {
            records.push(record);
        } else {
            issues.push(ProductParseIssue::new(
                "record_rainfall_parse",
                "invalid_record_rainfall",
                "Could not parse the rainfall record or its previous value.",
                Some(line.to_owned()),
            ));
        }
    }
    records
}

/// Require both values, their units and the previous year in one complete comparison.
fn comparison(statement: &str) -> Option<RecordRainfall> {
    // Limit the grammar to the observed daily format. TODAY does not imply a UTC date.
    static COMPARISON: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i-u)^A RECORD RAINFALL OF ([0-9]{1,3}\.[0-9]{2}) INCHES WAS SET AT ",
            r"([A-Z]+(?:[ '-][A-Z]+)*) TODAY\. THIS BREAKS THE OLD RECORD OF ",
            r"([0-9]{1,3}\.[0-9]{2}) INCHES SET IN ([1-9][0-9]{3})\.$",
        ))
        .unwrap_or_else(|_| unreachable!())
    });
    // Keep both decimal tokens intact; a broken record must exceed the old amount.
    let fields = COMPARISON.captures(statement)?;
    // Convert only bounded decimal amounts in the printed units.
    let amount_inches = fields[1].parse().ok()?;
    // Reject equal or lower values instead of guessing a different type of record.
    let previous_amount_inches = fields[3].parse().ok()?;
    if amount_inches <= previous_amount_inches {
        return None;
    }
    Some(RecordRainfall {
        amount_inches,
        location: fields[2].to_owned(),
        previous_amount_inches,
        previous_year: fields[4].parse().ok()?,
    })
}
