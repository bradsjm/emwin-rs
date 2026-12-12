use super::payloads::IncidentEventPayload;
use super::query::{EventsQuery, IncidentEventsQuery};
use emwin_service::IncidentChangeAction;
use emwin_service::{CompletedFileMetadata, FileEventFilter, FileFilterInput, parse_archive_bool};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct EventFilter {
    pub(crate) event_names: Option<BTreeSet<String>>,
    pub(crate) file: FileEventFilter,
}

impl EventFilter {
    #[cfg(test)]
    pub(crate) fn from_query(query: EventsQuery) -> Self {
        Self::try_from_query(query).expect("query should compile")
    }

    /// Compile the subscription before accepting a connection.
    pub(crate) fn try_from_query(query: EventsQuery) -> Result<Self, String> {
        let event_names = csv_values(query.event.as_deref(), normalize_lower);
        // Apply the same input checks to subscriptions and new alert criteria.
        let file = product_filter(&FileFilterInput::from(query))?;
        Ok(Self { event_names, file })
    }

    /// Match borrowed metadata before building a product summary.
    pub(crate) fn matches(&self, name: &str, metadata: Option<&CompletedFileMetadata>) -> bool {
        self.event_names
            .as_ref()
            .is_none_or(|names| names.contains(name))
            && (!self.file.has_constraints()
                || metadata.is_some_and(|file| self.file.matches_metadata(file)))
    }
}

/// Reject malformed HTTP criteria instead of silently dropping a constraint.
pub(super) fn product_filter(input: &FileFilterInput) -> Result<FileEventFilter, String> {
    // Check all presence filters, including their numeric boolean spellings.
    for (name, raw) in [
        ("has_issues", &input.has_issues),
        ("has_vtec", &input.has_vtec),
        ("has_ugc", &input.has_ugc),
        ("has_hvtec", &input.has_hvtec),
        ("has_latlon", &input.has_latlon),
        ("has_time_mot_loc", &input.has_time_mot_loc),
        ("has_wind_hail", &input.has_wind_hail),
    ] {
        parse_archive_bool(name, raw.as_deref()).map_err(|err| err.to_string())?;
    }
    // NaN defeats comparisons in the live matcher.
    for (name, threshold) in [
        ("min_wind_mph", input.min_wind_mph),
        ("min_hail_inches", input.min_hail_inches),
    ] {
        if threshold.is_some_and(|value| !value.is_finite()) {
            return Err(format!("{name} must be a finite number"));
        }
    }
    event_numbers::<u32>(input.etn.as_deref())?;
    FileEventFilter::try_from_input(input).map_err(|err| err.message)
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct IncidentEventFilter {
    pub(crate) actions: Option<BTreeSet<String>>,
    pub(crate) offices: Option<BTreeSet<String>>,
    pub(crate) phenomena: Option<BTreeSet<String>>,
    pub(crate) significance: Option<BTreeSet<String>>,
    pub(crate) statuses: Option<BTreeSet<String>>,
    pub(crate) etns: Option<BTreeSet<i64>>,
}

impl IncidentEventFilter {
    /// Reject invalid incident numbers instead of opening an unfiltered stream.
    pub(crate) fn try_from_query(query: IncidentEventsQuery) -> Result<Self, String> {
        Ok(Self {
            actions: csv_values(query.action.as_deref(), normalize_lower),
            offices: csv_values(query.office.as_deref(), normalize_upper),
            phenomena: csv_values(query.phenomena.as_deref(), normalize_upper),
            significance: csv_values(query.significance.as_deref(), normalize_upper),
            statuses: csv_values(query.status.as_deref(), normalize_lower),
            etns: event_numbers(query.etn.as_deref())?,
        })
    }

    pub(crate) fn matches(&self, event: &IncidentEventPayload) -> bool {
        if let Some(actions) = &self.actions
            && !actions
                .contains(normalize_lower(incident_change_action_name(event.action)).as_str())
        {
            return false;
        }
        if let Some(offices) = &self.offices
            && !offices.contains(event.incident.office.as_str())
        {
            return false;
        }
        if let Some(phenomena) = &self.phenomena
            && !phenomena.contains(event.incident.phenomena.as_str())
        {
            return false;
        }
        if let Some(significance) = &self.significance
            && !significance.contains(event.incident.significance.as_str())
        {
            return false;
        }
        if let Some(statuses) = &self.statuses
            && !statuses.contains(event.incident.current_status.as_str())
        {
            return false;
        }
        if let Some(etns) = &self.etns
            && !etns.contains(&event.incident.etn)
        {
            return false;
        }
        true
    }
}

fn csv_values(raw: Option<&str>, normalize: fn(&str) -> String) -> Option<BTreeSet<String>> {
    let values = raw
        .into_iter()
        .flat_map(|value| value.split(','))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(normalize)
        .collect::<BTreeSet<_>>();

    (!values.is_empty()).then_some(values)
}

fn normalize_lower(value: &str) -> String {
    value.trim().to_ascii_lowercase()
}

fn normalize_upper(value: &str) -> String {
    value.trim().to_ascii_uppercase()
}

fn incident_change_action_name(action: IncidentChangeAction) -> &'static str {
    match action {
        IncidentChangeAction::Created => "created",
        IncidentChangeAction::Updated => "updated",
    }
}

/// Parse event tracking numbers using the product or incident number type.
pub(super) fn event_numbers<T: Ord + std::str::FromStr>(
    raw: Option<&str>,
) -> Result<Option<BTreeSet<T>>, String> {
    // Only omission means that the subscription or alert has no ETN constraint.
    let Some(raw) = raw else { return Ok(None) };
    // Ignore empty separators between numbers, but require at least one number.
    let values = raw
        .split(',')
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::parse)
        .collect::<Result<BTreeSet<_>, _>>()
        .map_err(|_| "etn must contain comma-separated integers".to_string())?;
    if values.is_empty() {
        return Err("Specify at least one event number or omit etn.".into());
    }
    Ok(Some(values))
}
