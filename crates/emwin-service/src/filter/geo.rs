use super::body::Scope;
use std::collections::BTreeSet;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct GeoFilter {
    pub(crate) states: Option<BTreeSet<String>>,
    pub(crate) counties: Option<BTreeSet<String>>,
    pub(crate) zones: Option<BTreeSet<String>>,
    pub(crate) fire_zones: Option<BTreeSet<String>>,
    pub(crate) marine_zones: Option<BTreeSet<String>>,
}

impl GeoFilter {
    pub(crate) fn has_constraints(&self) -> bool {
        self.states.is_some()
            || self.counties.is_some()
            || self.zones.is_some()
            || self.fire_zones.is_some()
            || self.marine_zones.is_some()
    }

    /// Match a state on the selected UGC row or on the individual report.
    pub(super) fn matches(&self, s: &Scope) -> bool {
        // A requested area type must exist in the matching state.
        let state = |v: &str| self.states.as_ref().is_none_or(|states| states.contains(v));
        // Without UGC selectors, individual reports can also supply the state.
        let requested = [
            ("county", &self.counties),
            ("zone", &self.zones),
            ("fire_zone", &self.fire_zones),
            ("marine_zone", &self.marine_zones),
        ];
        if requested.iter().all(|(_, codes)| codes.is_none()) {
            return self.states.is_none()
                || s.report_state.as_deref().is_some_and(state)
                || s.areas
                    .iter()
                    .any(|(kind, code)| kind != "dispatch" && code.get(..2).is_some_and(state));
        }
        requested.into_iter().all(|(kind, codes)| {
            codes.as_ref().is_none_or(|codes| {
                s.areas
                    .iter()
                    .any(|(k, c)| k == kind && codes.contains(c) && c.get(..2).is_some_and(state))
            })
        })
    }
}
