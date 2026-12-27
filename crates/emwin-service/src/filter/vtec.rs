use super::body::Scope;
use super::shared::{matches_number_set, matches_option_set, normalize_lower, normalize_upper};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct VtecFilter {
    /// Effective CAP or VTEC status.
    pub(crate) transmission: Option<BTreeSet<String>>,
    pub(crate) phenomena: Option<BTreeSet<String>>,
    pub(crate) significance: Option<BTreeSet<String>>,
    pub(crate) action: Option<BTreeSet<String>>,
    pub(crate) office: Option<BTreeSet<String>>,
    pub(crate) etn: Option<BTreeSet<u32>>,
}

impl VtecFilter {
    pub(crate) fn has_constraints(&self) -> bool {
        self.transmission.is_some()
            || self.phenomena.is_some()
            || self.significance.is_some()
            || self.action.is_some()
            || self.office.is_some()
            || self.etn.is_some()
    }

    /// Require one matching event including its operational status.
    pub(super) fn matches(&self, s: &Scope) -> bool {
        if s.events.is_empty() {
            return self.phenomena.is_none()
                && self.significance.is_none()
                && self.action.is_none()
                && self.office.is_none()
                && self.etn.is_none()
                && matches_option_set(&self.transmission, Some(&s.transmission), normalize_lower);
        }
        s.events.iter().any(|e| {
            matches_option_set(&self.transmission, Some(&e.transmission), normalize_lower)
                && matches_option_set(&self.phenomena, Some(&e.phenomena), normalize_upper)
                && matches_option_set(&self.significance, Some(&e.significance), normalize_upper)
                && matches_option_set(&self.action, Some(&e.action), normalize_upper)
                && matches_option_set(&self.office, Some(&e.office), normalize_upper)
                && matches_number_set(&self.etn, e.etn)
        })
    }
}
