//! Parsing for SPC watch probability products.

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SpcWatchType {
    Tornado,
    SevereThunderstorm,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WwpBulletin {
    pub watch_type: SpcWatchType,
    pub watch_number: u16,
    pub prob_tornadoes_2_or_more: u8,
    pub prob_tornadoes_1_or_more_strong: u8,
    pub prob_severe_wind_10_or_more: u8,
    pub prob_wind_1_or_more_65kt: u8,
    pub prob_severe_hail_10_or_more: u8,
    pub prob_hail_1_or_more_2inch: u8,
    pub prob_combined_hail_wind_6_or_more: u8,
    pub max_hail_inches: f32,
    pub max_wind_gust_knots: u16,
    pub max_tops_feet: u32,
    pub storm_motion_degrees: u16,
    pub storm_motion_knots: u16,
    pub is_pds: bool,
}

/// Read a single watch's named fields, independent of row order and padding.
pub(crate) fn parse_wwp_bulletin(text: &str) -> Option<WwpBulletin> {
    // Keep test and correction markers outside the typed heading.
    let mut lines = text.lines();
    // Pair the watch code with its matching type and four-digit number.
    let (watch_type, watch_number) = lines.find_map(|line| {
        // Ellipses delimit annotations on both sides of a heading.
        line.split("...").find_map(|part| {
            // Collapse variable spacing between the heading tokens.
            let words = part.split_ascii_whitespace().collect::<Vec<_>>();
            // Reject contradictory designators.
            let (kind, number) = match words.as_slice() {
                ["TORNADO", "WATCH", "PROBABILITIES", "FOR", "WT", n] => {
                    (SpcWatchType::Tornado, *n)
                }
                [
                    "SEVERE",
                    "THUNDERSTORM",
                    "WATCH",
                    "PROBABILITIES",
                    "FOR",
                    "WS",
                    n,
                ] => (SpcWatchType::SevereThunderstorm, *n),
                _ => return None,
            };
            (number.len() == 4 && number.bytes().all(|b| b.is_ascii_digit()))
                .then_some((kind, number.parse().ok()?))
        })
    })?;
    // One table may contain percentage thresholds as well as physical measurements.
    let mut fields = std::collections::BTreeMap::new();
    for line in lines.take_while(|line| line.trim() != "$$") {
        // Ignore section labels and narrative outside the table.
        let Some((label, value)) = line.split_once(':') else {
            continue;
        };
        if value.trim().is_empty() {
            continue;
        }
        // Normalize spacing, preserving the units and the threshold in each key.
        let label = label.split_ascii_whitespace().collect::<Vec<_>>().join(" ");
        if fields.insert(label, value.trim()).is_some() {
            return None;
        }
    }
    // The existing output records the threshold, not its comparison operator.
    let probability = |label: &str| {
        // Accept at most one bound and require an explicit percent unit.
        let value = fields.get(label)?.strip_suffix('%')?;
        // Only the remaining digits describe the threshold.
        let digits = value.strip_prefix(['<', '>']).unwrap_or(value);
        digits
            .parse::<u8>()
            .ok()
            .filter(|n| *n <= 100 && digits.bytes().all(|b| b.is_ascii_digit()))
    };
    // Motion is a packed three-digit bearing and two-digit speed.
    let motion = fields.get("MEAN STORM MOTION VECTOR /DEGREES AND KNOTS/")?;
    if motion.len() != 5 || !motion.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(WwpBulletin {
        watch_type,
        watch_number,
        prob_tornadoes_2_or_more: probability("PROB OF 2 OR MORE TORNADOES")?,
        prob_tornadoes_1_or_more_strong: probability(
            "PROB OF 1 OR MORE STRONG /EF2-EF5/ TORNADOES",
        )
        .or_else(|| probability("PROB OF 1 OR MORE STRONG /F2-F5/ TORNADOES"))?,
        prob_severe_wind_10_or_more: probability("PROB OF 10 OR MORE SEVERE WIND EVENTS")?,
        prob_wind_1_or_more_65kt: probability("PROB OF 1 OR MORE WIND EVENTS >= 65 KNOTS")?,
        prob_severe_hail_10_or_more: probability("PROB OF 10 OR MORE SEVERE HAIL EVENTS")?,
        prob_hail_1_or_more_2inch: probability("PROB OF 1 OR MORE HAIL EVENTS >= 2 INCHES")?,
        prob_combined_hail_wind_6_or_more: probability(
            "PROB OF 6 OR MORE COMBINED SEVERE HAIL/WIND EVENTS",
        )?,
        max_hail_inches: fields
            .get("MAX HAIL /INCHES/")?
            .parse::<f32>()
            .ok()
            .filter(|n| n.is_finite() && *n >= 0.)?,
        max_wind_gust_knots: fields.get("MAX WIND GUSTS SURFACE /KNOTS/")?.parse().ok()?,
        max_tops_feet: fields
            .get("MAX TOPS /X 100 FEET/")?
            .parse::<u32>()
            .ok()?
            .checked_mul(100)?,
        storm_motion_degrees: motion[..3].parse().ok().filter(|n| *n <= 360)?,
        storm_motion_knots: motion[3..].parse().ok()?,
        is_pds: match *fields.get("PARTICULARLY DANGEROUS SITUATION")? {
            "YES" => true,
            "NO" => false,
            _ => return None,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::{SpcWatchType, parse_wwp_bulletin};

    #[test]
    fn parses_local_wwp_bulletin() {
        let text = "\
TORNADO WATCH PROBABILITIES FOR WT 0031

PROB OF 2 OR MORE TORNADOES : 20%
PROB OF 1 OR MORE STRONG /EF2-EF5/ TORNADOES : 10%
PROB OF 10 OR MORE SEVERE WIND EVENTS : 70%
PROB OF 1 OR MORE WIND EVENTS >= 65 KNOTS : 40%
PROB OF 10 OR MORE SEVERE HAIL EVENTS : 60%
PROB OF 1 OR MORE HAIL EVENTS >= 2 INCHES : 30%
PROB OF 6 OR MORE COMBINED SEVERE HAIL/WIND EVENTS : 95%

MAX HAIL /INCHES/ : 2.0
MAX WIND GUSTS SURFACE /KNOTS/ : 70
MAX TOPS /X 100 FEET/ : 500
MEAN STORM MOTION VECTOR /DEGREES AND KNOTS/ : 24035
PARTICULARLY DANGEROUS SITUATION : NO";
        let bulletin = parse_wwp_bulletin(text).expect("wwp bulletin");
        assert_eq!(bulletin.watch_type, SpcWatchType::Tornado);
        assert_eq!(bulletin.watch_number, 31);
        assert_eq!(bulletin.prob_combined_hail_wind_6_or_more, 95);
        assert!(parse_wwp_bulletin(&text.replace(": 500", ": 50000000")).is_none());
        assert!(parse_wwp_bulletin(&text.replace(": 20%", ": 101%")).is_none());
    }

    #[test]
    fn parses_watch_probabilities_with_ws_header() {
        let text = "\
SEVERE THUNDERSTORM WATCH PROBABILITIES FOR WS 0071

PROB OF 2 OR MORE TORNADOES                        :  20%
PROB OF 1 OR MORE STRONG /EF2-EF5/ TORNADOES       :  05%
PROB OF 10 OR MORE SEVERE WIND EVENTS              :  50%
PROB OF 1 OR MORE WIND EVENTS >= 65 KNOTS          :  20%
PROB OF 10 OR MORE SEVERE HAIL EVENTS              : <05%
PROB OF 1 OR MORE HAIL EVENTS >= 2 INCHES          : <05%
PROB OF 6 OR MORE COMBINED SEVERE HAIL/WIND EVENTS :  70%

MAX HAIL /INCHES/                            : 0.0
MAX WIND GUSTS SURFACE /KNOTS/               : 60
MAX TOPS /X 100 FEET/                        : 200
MEAN STORM MOTION VECTOR /DEGREES AND KNOTS/ : 25040
PARTICULARLY DANGEROUS SITUATION             : NO";
        let bulletin = parse_wwp_bulletin(text).expect("wwp bulletin");

        assert_eq!(bulletin.watch_type, SpcWatchType::SevereThunderstorm);
        assert_eq!(bulletin.watch_number, 71);
        assert_eq!(bulletin.prob_severe_wind_10_or_more, 50);
    }
}
