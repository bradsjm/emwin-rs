use super::FilterFactsV1;
use super::shared::{matches_option_set, normalize_upper};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct HeaderFilter {
    pub(crate) cccc: Option<BTreeSet<String>>,
    pub(crate) ttaaii: Option<BTreeSet<String>>,
    pub(crate) afos: Option<BTreeSet<String>>,
    pub(crate) bbb: Option<BTreeSet<String>>,
}

impl HeaderFilter {
    pub(crate) fn has_constraints(&self) -> bool {
        self.cccc.is_some() || self.ttaaii.is_some() || self.afos.is_some() || self.bbb.is_some()
    }

    /// Match the same normalized header used by the archive.
    pub(crate) fn matches(&self, p: &FilterFactsV1) -> bool {
        matches_option_set(&self.cccc, p.cccc.as_deref(), normalize_upper)
            && matches_option_set(&self.ttaaii, p.ttaaii.as_deref(), normalize_upper)
            && matches_option_set(&self.afos, p.afos.as_deref(), normalize_upper)
            && matches_option_set(&self.bbb, p.bbb.as_deref(), normalize_upper)
    }
}
