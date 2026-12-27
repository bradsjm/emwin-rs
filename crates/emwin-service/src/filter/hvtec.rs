use super::body::Scope;
use super::shared::{matches_option_set, normalize_lower, normalize_upper};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct HvtecFilter {
    pub(crate) nwslid: Option<BTreeSet<String>>,
    pub(crate) severity: Option<BTreeSet<String>>,
    pub(crate) cause: Option<BTreeSet<String>>,
    pub(crate) record: Option<BTreeSet<String>>,
}

impl HvtecFilter {
    pub(crate) fn has_constraints(&self) -> bool {
        self.nwslid.is_some()
            || self.severity.is_some()
            || self.cause.is_some()
            || self.record.is_some()
    }

    /// A compound hydrologic query must match one gauge.
    pub(super) fn matches(&self, s: &Scope) -> bool {
        !self.has_constraints()
            || s.gauges.iter().any(|g| {
                matches_option_set(&self.nwslid, Some(&g.nwslid), normalize_upper)
                    && matches_option_set(&self.severity, Some(&g.severity), normalize_lower)
                    && matches_option_set(&self.cause, Some(&g.cause), normalize_lower)
                    && matches_option_set(&self.record, Some(&g.record), normalize_lower)
            })
    }
}
