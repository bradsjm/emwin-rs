use super::body::Scope;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct BodyPresenceFilter {
    pub(crate) has_vtec: Option<bool>,
    pub(crate) has_ugc: Option<bool>,
    pub(crate) has_hvtec: Option<bool>,
    pub(crate) has_latlon: Option<bool>,
    pub(crate) has_time_mot_loc: Option<bool>,
    pub(crate) has_wind_hail: Option<bool>,
}

impl BodyPresenceFilter {
    pub(crate) fn has_constraints(&self) -> bool {
        self.has_vtec.is_some()
            || self.has_ugc.is_some()
            || self.has_hvtec.is_some()
            || self.has_latlon.is_some()
            || self.has_time_mot_loc.is_some()
            || self.has_wind_hail.is_some()
    }

    /// Positive constraints are local; absence means absent from the entire product.
    pub(super) fn matches(&self, s: &Scope, all: &[Scope]) -> bool {
        // Keep negative predicates independent of which segment is being tested.
        let check = |expected: Option<bool>, present: fn(&Scope) -> bool| match expected {
            Some(true) => present(s),
            Some(false) => !all.iter().any(present),
            None => true,
        };
        check(self.has_vtec, |s| !s.events.is_empty())
            && check(self.has_ugc, |s| !s.areas.is_empty())
            && check(self.has_hvtec, |s| !s.gauges.is_empty())
            && check(self.has_latlon, |s| !s.polygons.is_empty())
            && check(self.has_time_mot_loc, |s| !s.paths.is_empty())
            && check(self.has_wind_hail, |s| !s.measurements.is_empty())
    }
}
