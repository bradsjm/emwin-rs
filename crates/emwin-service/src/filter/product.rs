use super::FilterFactsV1;
use super::shared::{matches_option_set, normalize_lower, normalize_upper};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ProductFilter {
    pub(crate) source: Option<BTreeSet<String>>,
    pub(crate) pil: Option<BTreeSet<String>>,
    pub(crate) family: Option<BTreeSet<String>>,
    pub(crate) container: Option<BTreeSet<String>>,
    pub(crate) wmo_prefix: Option<BTreeSet<String>>,
    pub(crate) office: Option<BTreeSet<String>>,
    pub(crate) office_city: Option<BTreeSet<String>>,
    pub(crate) office_state: Option<BTreeSet<String>>,
    pub(crate) bbb_kind: Option<BTreeSet<String>>,
}

impl ProductFilter {
    pub(crate) fn has_constraints(&self) -> bool {
        self.source.is_some()
            || self.pil.is_some()
            || self.family.is_some()
            || self.container.is_some()
            || self.wmo_prefix.is_some()
            || self.office.is_some()
            || self.office_city.is_some()
            || self.office_state.is_some()
            || self.bbb_kind.is_some()
    }

    /// Match only fields common to the whole product.
    pub(crate) fn matches(&self, p: &FilterFactsV1) -> bool {
        matches_option_set(&self.source, Some(&p.source), normalize_lower)
            && matches_option_set(&self.pil, p.pil.as_deref(), normalize_upper)
            && matches_option_set(&self.family, p.family.as_deref(), normalize_lower)
            && matches_option_set(&self.container, Some(&p.container), normalize_lower)
            && matches_option_set(&self.wmo_prefix, p.wmo_prefix.as_deref(), normalize_upper)
            && matches_option_set(&self.office, p.office.as_deref(), normalize_upper)
            && matches_option_set(&self.office_city, p.office_city.as_deref(), normalize_lower)
            && matches_option_set(
                &self.office_state,
                p.office_state.as_deref(),
                normalize_upper,
            )
            && matches_option_set(&self.bbb_kind, p.bbb_kind.as_deref(), normalize_lower)
    }
}
