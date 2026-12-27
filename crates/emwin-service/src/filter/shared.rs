#![allow(missing_docs)]

use emwin_parser::{
    BbbKind, HvtecCause, HvtecRecord, HvtecSeverity, ProductEnrichmentSource, WindHailKind,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[macro_export]
macro_rules! emwin_file_filter_fields {
    ($callback:ident $(, $args:expr )* $(,)?) => {
        $callback! {
            $($args,)*
            filename, string;
            source, string;
            pil, string;
            family, string;
            container, string;
            wmo_prefix, string;
            office, string;
            office_city, string;
            office_state, string;
            bbb_kind, string;
            cccc, string;
            ttaaii, string;
            afos, string;
            bbb, string;
            has_issues, string;
            issue_kind, string;
            issue_code, string;
            has_vtec, string;
            has_ugc, string;
            has_hvtec, string;
            has_latlon, string;
            has_time_mot_loc, string;
            has_wind_hail, string;
            state, string;
            county, string;
            zone, string;
            fire_zone, string;
            marine_zone, string;
            vtec_phenomena, string;
            vtec_significance, string;
            // Select the effective CAP or VTEC transmission status.
            transmission, string;
            vtec_action, string;
            vtec_office, string;
            etn, string;
            hvtec_nwslid, string;
            hvtec_severity, string;
            hvtec_cause, string;
            hvtec_record, string;
            wind_hail_kind, string;
            lat, f64;
            lon, f64;
            distance_miles, f64;
            min_lat, f64;
            max_lat, f64;
            min_lon, f64;
            max_lon, f64;
            min_wind_mph, f64;
            min_hail_inches, f64;
            min_size, usize;
            max_size, usize;
        }
    };
}

macro_rules! file_filter_input_type {
    (string) => {
        Option<String>
    };
    (f64) => {
        Option<f64>
    };
    (usize) => {
        Option<usize>
    };
}

macro_rules! define_file_filter_input {
    ($( $field:ident, $kind:ident; )*) => {
        /// Raw filter parameters collected from CLI flags or HTTP query strings.
        #[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
        pub struct FileFilterInput {
            $(pub $field: file_filter_input_type!($kind),)*
        }
    };
}

emwin_file_filter_fields!(define_file_filter_input);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileFilterInputError {
    pub message: String,
}

impl FileFilterInputError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

pub(crate) fn matches_option_set(
    allowed: &Option<BTreeSet<String>>,
    value: Option<&str>,
    normalize: fn(&str) -> String,
) -> bool {
    match allowed {
        Some(allowed) => value
            .map(normalize)
            .map(|normalized| allowed.contains(&normalized))
            .unwrap_or(false),
        None => true,
    }
}

pub(crate) fn matches_number_set(allowed: &Option<BTreeSet<u32>>, value: u32) -> bool {
    match allowed {
        Some(allowed) => allowed.contains(&value),
        None => true,
    }
}

pub(crate) fn csv_values(
    raw: Option<&str>,
    normalize: fn(&str) -> String,
) -> Option<BTreeSet<String>> {
    let values = raw
        .into_iter()
        .flat_map(|value| value.split(','))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(normalize)
        .collect::<BTreeSet<_>>();

    (!values.is_empty()).then_some(values)
}

/// Parse comma-delimited ETN numbers and reject invalid tokens instead of dropping them.
pub(crate) fn csv_numbers(
    raw: Option<&str>,
) -> Result<Option<BTreeSet<u32>>, FileFilterInputError> {
    // Collect unique ETN values while ignoring empty separators.
    let mut values = BTreeSet::new();
    // Inspect each comma-delimited segment instead of dropping failures.
    for token in raw.into_iter().flat_map(|value| value.split(',')) {
        // Trim whitespace and skip empty comma segments.
        let token = token.trim();
        if token.is_empty() {
            continue;
        }
        // Reject tokens that cannot be represented by the live ETN filter type.
        let value = token.parse::<u32>().map_err(|err| {
            FileFilterInputError::new(format!("invalid etn value `{token}`: {err}"))
        })?;
        values.insert(value);
    }

    Ok((!values.is_empty()).then_some(values))
}

/// Parse an optional boolean filter and reject values the archive path also rejects.
pub(crate) fn parse_optional_bool(
    name: &str,
    raw: Option<&str>,
) -> Result<Option<bool>, FileFilterInputError> {
    match raw.map(str::trim).filter(|value| !value.is_empty()) {
        Some(value) if value.eq_ignore_ascii_case("true") || value == "1" => Ok(Some(true)),
        Some(value) if value.eq_ignore_ascii_case("false") || value == "0" => Ok(Some(false)),
        Some(value) => Err(FileFilterInputError::new(format!(
            "{name} must be one of: true, false, 1, 0; got `{value}`"
        ))),
        None => Ok(None),
    }
}

pub(crate) fn product_source_name(value: ProductEnrichmentSource) -> &'static str {
    match value {
        ProductEnrichmentSource::TextHeader => "text_header",
        ProductEnrichmentSource::WmoBulletin => "wmo_bulletin",
        ProductEnrichmentSource::FilenameNonText => "filename_non_text",
        ProductEnrichmentSource::Unknown => "unknown",
    }
}

pub(crate) fn bbb_kind_name(value: BbbKind) -> &'static str {
    match value {
        BbbKind::Amendment => "amendment",
        BbbKind::Correction => "correction",
        BbbKind::DelayedRepeat => "delayed_repeat",
        BbbKind::Other => "other",
    }
}

pub(crate) fn hvtec_severity_name(value: HvtecSeverity) -> &'static str {
    match value {
        HvtecSeverity::None => "none",
        HvtecSeverity::Minor => "minor",
        HvtecSeverity::Moderate => "moderate",
        HvtecSeverity::Major => "major",
        HvtecSeverity::Unknown => "unknown",
    }
}

pub(crate) fn hvtec_cause_name(value: HvtecCause) -> &'static str {
    match value {
        HvtecCause::ExcessiveRainfall => "excessive_rainfall",
        HvtecCause::Snowmelt => "snowmelt",
        HvtecCause::RainAndSnowmelt => "rain_and_snowmelt",
        HvtecCause::DamFailure => "dam_failure",
        HvtecCause::GlacierOutburst => "glacier_outburst",
        HvtecCause::IceJam => "ice_jam",
        HvtecCause::RainSnowmeltIceJam => "rain_snowmelt_ice_jam",
        HvtecCause::UpstreamFloodingStormSurge => "upstream_flooding_storm_surge",
        HvtecCause::UpstreamFloodingTidalEffects => "upstream_flooding_tidal_effects",
        HvtecCause::ElevatedUpstreamFlowTidalEffects => "elevated_upstream_flow_tidal_effects",
        HvtecCause::WindTidalEffects => "wind_tidal_effects",
        HvtecCause::UpstreamDamRelease => "upstream_dam_release",
        HvtecCause::MultipleCauses => "multiple_causes",
        HvtecCause::OtherEffects => "other_effects",
        HvtecCause::Unknown => "unknown",
        HvtecCause::Other => "other",
    }
}

pub(crate) fn hvtec_record_name(value: HvtecRecord) -> &'static str {
    match value {
        HvtecRecord::NoRecord => "no_record",
        HvtecRecord::NearRecord => "near_record",
        HvtecRecord::NotApplicable => "not_applicable",
        HvtecRecord::Unavailable => "unavailable",
        HvtecRecord::Unknown => "unknown",
    }
}

pub(crate) fn wind_hail_kind_name(value: WindHailKind) -> &'static str {
    match value {
        WindHailKind::LegacyWind => "legacy_wind",
        WindHailKind::LegacyHail => "legacy_hail",
        WindHailKind::WindThreat => "wind_threat",
        WindHailKind::MaxWindGust => "max_wind_gust",
        WindHailKind::HailThreat => "hail_threat",
        WindHailKind::MaxHailSize => "max_hail_size",
    }
}

pub(crate) fn normalize_upper(value: &str) -> String {
    value.trim().to_ascii_uppercase()
}

pub(crate) fn normalize_lower(value: &str) -> String {
    value.trim().to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::FileFilterInput;
    use crate::filter::FileEventFilter;

    #[test]
    fn input_validation_rejects_distance_without_coords() {
        let err = FileEventFilter::try_from_input(&FileFilterInput {
            distance_miles: Some(5.0),
            ..FileFilterInput::default()
        })
        .expect_err("distance without coords should fail");

        assert_eq!(err.message, "distance_miles requires both lat and lon");
    }

    #[test]
    fn input_validation_rejects_partial_bbox() {
        let err = FileEventFilter::try_from_input(&FileFilterInput {
            min_lat: Some(40.0),
            max_lat: Some(42.0),
            min_lon: Some(-97.0),
            ..FileFilterInput::default()
        })
        .expect_err("partial bbox should fail");

        assert_eq!(
            err.message,
            "min_lat, max_lat, min_lon, and max_lon must be provided together"
        );
    }

    #[test]
    fn input_validation_rejects_invalid_etn_and_boolean_values() {
        let etn_error = FileEventFilter::try_from_input(&FileFilterInput {
            etn: Some("12,abc".to_string()),
            ..FileFilterInput::default()
        })
        .expect_err("invalid etn token should fail");
        assert!(etn_error.message.contains("invalid etn value `abc`"));

        let boolean_cases = [
            (
                "has_issues",
                FileFilterInput {
                    has_issues: Some("yes".to_string()),
                    ..FileFilterInput::default()
                },
            ),
            (
                "has_vtec",
                FileFilterInput {
                    has_vtec: Some("yes".to_string()),
                    ..FileFilterInput::default()
                },
            ),
            (
                "has_ugc",
                FileFilterInput {
                    has_ugc: Some("yes".to_string()),
                    ..FileFilterInput::default()
                },
            ),
            (
                "has_hvtec",
                FileFilterInput {
                    has_hvtec: Some("yes".to_string()),
                    ..FileFilterInput::default()
                },
            ),
            (
                "has_latlon",
                FileFilterInput {
                    has_latlon: Some("yes".to_string()),
                    ..FileFilterInput::default()
                },
            ),
            (
                "has_time_mot_loc",
                FileFilterInput {
                    has_time_mot_loc: Some("yes".to_string()),
                    ..FileFilterInput::default()
                },
            ),
            (
                "has_wind_hail",
                FileFilterInput {
                    has_wind_hail: Some("yes".to_string()),
                    ..FileFilterInput::default()
                },
            ),
        ];
        for (name, input) in boolean_cases {
            let err =
                FileEventFilter::try_from_input(&input).expect_err("invalid boolean should fail");
            assert_eq!(
                err.message,
                format!("{name} must be one of: true, false, 1, 0; got `yes`")
            );
        }
    }

    #[test]
    fn input_validation_accepts_valid_etn_and_boolean_values() {
        let filter = FileEventFilter::try_from_input(&FileFilterInput {
            etn: Some(" 12, ,34 ".to_string()),
            has_vtec: Some("TrUe".to_string()),
            has_ugc: Some("0".to_string()),
            has_hvtec: Some("false".to_string()),
            has_latlon: Some("1".to_string()),
            has_time_mot_loc: Some("".to_string()),
            ..FileFilterInput::default()
        })
        .expect("valid filter values should parse");
        assert!(filter.has_constraints());
    }
}
