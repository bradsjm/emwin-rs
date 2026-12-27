//! Filter completed-file events for server consumers.
//!
//! These filters operate on already-enriched parser output, which keeps query evaluation out of
//! the hot path that assembles files from incoming segments.

mod body;
mod geo;
mod header;
mod hvtec;
mod issues;
mod location;
mod presence;
mod product;
mod shared;
mod size;
mod vtec;
mod wind_hail;

pub use self::body::{FilterFactsV1, transmission_class};
pub use self::shared::{
    FileFilterInput, FileFilterInputError, hvtec_cause_name, hvtec_record_name,
    hvtec_severity_name, parse_filter_etns,
};

use self::geo::GeoFilter;
use self::header::HeaderFilter;
use self::hvtec::HvtecFilter;
use self::issues::IssueFilter;
use self::location::LocationFilter;
use self::presence::BodyPresenceFilter;
use self::product::ProductFilter;
use self::shared::{csv_values, normalize_lower, normalize_upper, parse_optional_bool};
use self::size::SizeRange;
use self::vtec::VtecFilter;
use self::wind_hail::WindHailFilter;
use crate::CompletedFileMetadata;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct FileEventFilter {
    pub(crate) filename_pattern: Option<String>,
    pub(crate) size: SizeRange,
    pub(crate) product: ProductFilter,
    pub(crate) header: HeaderFilter,
    pub(crate) issues: IssueFilter,
    pub(crate) geo: GeoFilter,
    pub(crate) vtec: VtecFilter,
    pub(crate) hvtec: HvtecFilter,
    pub(crate) wind_hail: WindHailFilter,
    pub(crate) location: LocationFilter,
    pub(crate) presence: BodyPresenceFilter,
}

impl Eq for FileEventFilter {}

impl FileEventFilter {
    pub fn try_from_input(input: &FileFilterInput) -> Result<Self, FileFilterInputError> {
        let location = LocationFilter::try_from_input(input)?;

        if input
            .min_size
            .zip(input.max_size)
            .is_some_and(|(min, max)| min > max)
        {
            return Err(FileFilterInputError::new(
                "min_size must be less than or equal to max_size",
            ));
        }

        Ok(Self {
            filename_pattern: input.filename.clone(),
            size: SizeRange {
                min: input.min_size,
                max: input.max_size,
            },
            product: ProductFilter {
                source: csv_values(input.source.as_deref(), normalize_lower),
                pil: csv_values(input.pil.as_deref(), normalize_upper),
                family: csv_values(input.family.as_deref(), normalize_lower),
                container: csv_values(input.container.as_deref(), normalize_lower),
                wmo_prefix: csv_values(input.wmo_prefix.as_deref(), normalize_upper),
                office: csv_values(input.office.as_deref(), normalize_upper),
                office_city: csv_values(input.office_city.as_deref(), normalize_lower),
                office_state: csv_values(input.office_state.as_deref(), normalize_upper),
                bbb_kind: csv_values(input.bbb_kind.as_deref(), normalize_lower),
            },
            header: HeaderFilter {
                cccc: csv_values(input.cccc.as_deref(), normalize_upper),
                ttaaii: csv_values(input.ttaaii.as_deref(), normalize_upper),
                afos: csv_values(input.afos.as_deref(), normalize_upper),
                bbb: csv_values(input.bbb.as_deref(), normalize_upper),
            },
            issues: IssueFilter {
                has_issues: parse_optional_bool("has_issues", input.has_issues.as_deref())?,
                kinds: csv_values(input.issue_kind.as_deref(), normalize_lower),
                codes: csv_values(input.issue_code.as_deref(), normalize_lower),
            },
            geo: GeoFilter {
                states: csv_values(input.state.as_deref(), normalize_upper),
                counties: csv_values(input.county.as_deref(), normalize_upper),
                zones: csv_values(input.zone.as_deref(), normalize_upper),
                fire_zones: csv_values(input.fire_zone.as_deref(), normalize_upper),
                marine_zones: csv_values(input.marine_zone.as_deref(), normalize_upper),
            },
            vtec: VtecFilter {
                transmission: csv_values(input.transmission.as_deref(), normalize_lower),
                phenomena: csv_values(input.vtec_phenomena.as_deref(), normalize_upper),
                significance: csv_values(input.vtec_significance.as_deref(), normalize_upper),
                action: csv_values(input.vtec_action.as_deref(), normalize_upper),
                office: csv_values(input.vtec_office.as_deref(), normalize_upper),
                etn: parse_filter_etns(input.etn.as_deref())?,
            },
            hvtec: HvtecFilter {
                nwslid: csv_values(input.hvtec_nwslid.as_deref(), normalize_upper),
                severity: csv_values(input.hvtec_severity.as_deref(), normalize_lower),
                cause: csv_values(input.hvtec_cause.as_deref(), normalize_lower),
                record: csv_values(input.hvtec_record.as_deref(), normalize_lower),
            },
            wind_hail: WindHailFilter {
                kinds: csv_values(input.wind_hail_kind.as_deref(), normalize_lower),
                min_wind_mph: input.min_wind_mph,
                min_hail_inches: input.min_hail_inches,
            },
            location,
            presence: BodyPresenceFilter {
                has_vtec: parse_optional_bool("has_vtec", input.has_vtec.as_deref())?,
                has_ugc: parse_optional_bool("has_ugc", input.has_ugc.as_deref())?,
                has_hvtec: parse_optional_bool("has_hvtec", input.has_hvtec.as_deref())?,
                has_latlon: parse_optional_bool("has_latlon", input.has_latlon.as_deref())?,
                has_time_mot_loc: parse_optional_bool(
                    "has_time_mot_loc",
                    input.has_time_mot_loc.as_deref(),
                )?,
                has_wind_hail: parse_optional_bool(
                    "has_wind_hail",
                    input.has_wind_hail.as_deref(),
                )?,
            },
        })
    }

    pub fn has_constraints(&self) -> bool {
        self.filename_pattern.is_some()
            || self.size.has_constraints()
            || self.product.has_constraints()
            || self.header.has_constraints()
            || self.issues.has_constraints()
            || self.geo.has_constraints()
            || self.vtec.has_constraints()
            || self.hvtec.has_constraints()
            || self.wind_hail.has_constraints()
            || self.location.has_constraints()
            || self.presence.has_constraints()
    }

    /// Apply the same scoped interpretation to live data and frozen alert facts.
    pub fn matches_metadata(&self, metadata: &CompletedFileMetadata) -> bool {
        !self.has_constraints() || self.matches_facts(&metadata.into())
    }

    /// A positive conjunction must be witnessed by one scope, never different counties' segments.
    pub fn matches_facts(&self, facts: &FilterFactsV1) -> bool {
        self.filename_pattern
            .as_ref()
            .is_none_or(|p| wildcard_match(p, &facts.filename))
            && self.size.matches(facts.size)
            && self.product.matches(facts)
            && self.header.matches(facts)
            && self.issues.matches(&facts.issues)
            && facts.scopes.iter().any(|s| {
                self.presence.matches(s, &facts.scopes)
                    && self.geo.matches(s)
                    && self.vtec.matches(s)
                    && self.hvtec.matches(s)
                    && self.wind_hail.matches(s)
                    && self.location.matches(s)
            })
    }
}

/// Match ASCII case-insensitive globs without allocating lowercase copies.
fn wildcard_match(pattern: &str, text: &str) -> bool {
    // A star is always a wildcard, even opposite a literal star in the filename.
    let p_bytes = pattern.as_bytes();
    // Match every other byte literally apart from ASCII case.
    let t_bytes = text.as_bytes();
    let mut pi = 0usize;
    let mut ti = 0usize;
    let mut star_idx = None;
    let mut match_idx = 0usize;

    while ti < t_bytes.len() {
        if pi < p_bytes.len() && p_bytes[pi] == b'*' {
            star_idx = Some(pi);
            match_idx = ti;
            pi += 1;
        } else if pi < p_bytes.len() && p_bytes[pi].eq_ignore_ascii_case(&t_bytes[ti]) {
            pi += 1;
            ti += 1;
        } else if let Some(star_pos) = star_idx {
            pi = star_pos + 1;
            match_idx += 1;
            ti = match_idx;
        } else {
            return false;
        }
    }

    while pi < p_bytes.len() && p_bytes[pi] == b'*' {
        pi += 1;
    }

    pi == p_bytes.len()
}
