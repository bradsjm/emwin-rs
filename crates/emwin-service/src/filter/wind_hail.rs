use super::body::Scope;
use std::collections::BTreeSet;

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct WindHailFilter {
    pub(crate) kinds: Option<BTreeSet<String>>,
    pub(crate) min_wind_mph: Option<f64>,
    pub(crate) min_hail_inches: Option<f64>,
}

impl Eq for WindHailFilter {}

impl WindHailFilter {
    pub(crate) fn has_constraints(&self) -> bool {
        self.kinds.is_some() || self.min_wind_mph.is_some() || self.min_hail_inches.is_some()
    }

    /// Require a guaranteed value for each requested minimum.
    pub(super) fn matches(&self, s: &Scope) -> bool {
        // The requested kind qualifies the observation, not an unrelated tag.
        let selected = |kind: &str| self.kinds.as_ref().is_none_or(|k| k.contains(kind));
        // Wind and hail may come from separate observations on the same segment.
        let meets = |minimum: Option<f64>, kinds: [&str; 2]| {
            minimum.is_none_or(|m| {
                s.measurements.iter().any(|(kind, bound)| {
                    kinds.contains(&kind.as_str())
                        && selected(kind)
                        && bound.is_some_and(|v| v >= m)
                })
            })
        };
        (self.kinds.is_none() || s.measurements.iter().any(|(kind, _)| selected(kind)))
            && meets(self.min_wind_mph, ["legacy_wind", "max_wind_gust"])
            && meets(self.min_hail_inches, ["legacy_hail", "max_hail_size"])
    }
}
