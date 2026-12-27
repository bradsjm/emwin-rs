use super::shared::normalize_lower;
use std::collections::BTreeSet;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct IssueFilter {
    pub(crate) has_issues: Option<bool>,
    pub(crate) kinds: Option<BTreeSet<String>>,
    pub(crate) codes: Option<BTreeSet<String>>,
}

impl IssueFilter {
    pub(crate) fn has_constraints(&self) -> bool {
        self.has_issues.is_some() || self.kinds.is_some() || self.codes.is_some()
    }

    /// Require kind and code to describe the same diagnostic.
    pub(crate) fn matches(&self, issues: &[(String, String)]) -> bool {
        self.has_issues
            .is_none_or(|present| present != issues.is_empty())
            && ((self.kinds.is_none() && self.codes.is_none())
                || issues.iter().any(|(kind, code)| {
                    self.kinds
                        .as_ref()
                        .is_none_or(|k| k.contains(&normalize_lower(kind)))
                        && self
                            .codes
                            .as_ref()
                            .is_none_or(|c| c.contains(&normalize_lower(code)))
                }))
    }
}
