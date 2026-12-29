use super::{ProductEnrichmentSource, SupportedFamilySpec};

pub(crate) const FD_TEXT_SPEC: SupportedFamilySpec = SupportedFamilySpec {
    source: ProductEnrichmentSource::TextHeader,
    family: "fd_bulletin",
    title: "Winds and temperatures aloft",
    issue_kind: "fd_parse",
    invalid_code: "invalid_fd_bulletin",
    invalid_message: "recognized FD bulletin, but structured parsing failed",
    missing_reference_code: Some("missing_reference_time"),
    missing_reference_message: Some(
        "recognized FD bulletin, but header timestamp could not be resolved",
    ),
    malformed_pil: None,
};

pub(crate) const METAR_TEXT_SPEC: SupportedFamilySpec = SupportedFamilySpec {
    source: ProductEnrichmentSource::TextHeader,
    family: "metar_collective",
    title: "METAR bulletin",
    issue_kind: "metar_parse",
    invalid_code: "invalid_metar_bulletin",
    invalid_message: "recognized METAR bulletin, but structured parsing failed",
    missing_reference_code: None,
    missing_reference_message: None,
    malformed_pil: None,
};

pub(crate) const TAF_TEXT_SPEC: SupportedFamilySpec = SupportedFamilySpec {
    source: ProductEnrichmentSource::TextHeader,
    family: "taf_bulletin",
    title: "Terminal Aerodrome Forecast",
    issue_kind: "taf_parse",
    invalid_code: "invalid_taf_bulletin",
    invalid_message: "recognized TAF bulletin, but structured parsing failed",
    missing_reference_code: None,
    missing_reference_message: None,
    malformed_pil: None,
};

pub(crate) const PIREP_TEXT_SPEC: SupportedFamilySpec = SupportedFamilySpec {
    source: ProductEnrichmentSource::TextHeader,
    family: "pirep_bulletin",
    title: "Pilot report bulletin",
    issue_kind: "pirep_parse",
    invalid_code: "invalid_pirep_bulletin",
    invalid_message: "recognized PIREP bulletin, but structured parsing failed",
    missing_reference_code: None,
    missing_reference_message: None,
    malformed_pil: None,
};

pub(crate) const SIGMET_TEXT_SPEC: SupportedFamilySpec = SupportedFamilySpec {
    source: ProductEnrichmentSource::TextHeader,
    family: "sigmet_bulletin",
    title: "SIGMET bulletin",
    issue_kind: "sigmet_parse",
    invalid_code: "invalid_sigmet_bulletin",
    invalid_message: "recognized SIGMET bulletin, but structured parsing failed",
    missing_reference_code: None,
    missing_reference_message: None,
    malformed_pil: None,
};

pub(crate) const LSR_TEXT_SPEC: SupportedFamilySpec = SupportedFamilySpec {
    source: ProductEnrichmentSource::TextHeader,
    family: "lsr_bulletin",
    title: "Local storm report bulletin",
    issue_kind: "lsr_parse",
    invalid_code: "invalid_lsr_bulletin",
    invalid_message: "recognized LSR bulletin, but structured parsing failed",
    missing_reference_code: Some("missing_reference_time"),
    missing_reference_message: Some(
        "recognized LSR bulletin, but header timestamp could not be resolved",
    ),
    malformed_pil: None,
};

pub(crate) const CWA_TEXT_SPEC: SupportedFamilySpec = SupportedFamilySpec {
    source: ProductEnrichmentSource::TextHeader,
    family: "cwa_bulletin",
    title: "Center Weather Advisory",
    issue_kind: "cwa_parse",
    invalid_code: "invalid_cwa_bulletin",
    invalid_message: "recognized CWA bulletin, but structured parsing failed",
    missing_reference_code: Some("missing_reference_time"),
    missing_reference_message: Some(
        "recognized CWA bulletin, but header timestamp could not be resolved",
    ),
    malformed_pil: None,
};

/// Watch headers establish the family before validation of dates and actions.
pub(crate) const SAW_TEXT_SPEC: SupportedFamilySpec = SupportedFamilySpec {
    source: ProductEnrichmentSource::TextHeader,
    family: "saw_bulletin",
    title: "SPC preliminary notice of watch",
    issue_kind: "saw_parse",
    invalid_code: "invalid_saw_bulletin",
    invalid_message: "Watch bulletin does not match a supported watch format.",
    missing_reference_code: Some("missing_reference_time"),
    missing_reference_message: Some("Watch validity requires a UTC reference time."),
    malformed_pil: None,
};

pub(crate) const WWP_TEXT_SPEC: SupportedFamilySpec = SupportedFamilySpec {
    source: ProductEnrichmentSource::TextHeader,
    family: "wwp_bulletin",
    title: "Watch probability table",
    issue_kind: "wwp_parse",
    invalid_code: "invalid_wwp_bulletin",
    invalid_message: "recognized WWP bulletin, but structured parsing failed",
    missing_reference_code: None,
    missing_reference_message: None,
    malformed_pil: None,
};

pub(crate) const CF6_TEXT_SPEC: SupportedFamilySpec = SupportedFamilySpec {
    source: ProductEnrichmentSource::TextHeader,
    family: "cf6_bulletin",
    title: "Climate summary bulletin",
    issue_kind: "cf6_parse",
    invalid_code: "invalid_cf6_bulletin",
    invalid_message: "recognized CF6 bulletin, but structured parsing failed",
    missing_reference_code: None,
    missing_reference_message: None,
    malformed_pil: None,
};

pub(crate) const DSM_TEXT_SPEC: SupportedFamilySpec = SupportedFamilySpec {
    source: ProductEnrichmentSource::TextHeader,
    family: "dsm_bulletin",
    title: "Daily summary message",
    issue_kind: "dsm_parse",
    invalid_code: "invalid_dsm_bulletin",
    invalid_message: "recognized DSM bulletin, but structured parsing failed",
    missing_reference_code: Some("missing_reference_time"),
    missing_reference_message: Some("Daily summary date requires a UTC reference time."),
    malformed_pil: None,
};

pub(crate) const HML_TEXT_SPEC: SupportedFamilySpec = SupportedFamilySpec {
    source: ProductEnrichmentSource::TextHeader,
    family: "hml_bulletin",
    title: "Hydrological Markup Language bulletin",
    issue_kind: "hml_parse",
    invalid_code: "invalid_hml_bulletin",
    invalid_message: "recognized HML bulletin, but structured parsing failed",
    missing_reference_code: None,
    missing_reference_message: None,
    malformed_pil: None,
};

pub(crate) const MOS_TEXT_SPEC: SupportedFamilySpec = SupportedFamilySpec {
    source: ProductEnrichmentSource::TextHeader,
    family: "mos_bulletin",
    title: "Model output statistics guidance",
    issue_kind: "mos_parse",
    invalid_code: "invalid_mos_bulletin",
    invalid_message: "recognized MOS bulletin, but structured parsing failed",
    missing_reference_code: Some("missing_reference_time"),
    missing_reference_message: Some(
        "recognized MOS bulletin, but header timestamp could not be resolved",
    ),
    malformed_pil: None,
};

pub(crate) const MCD_TEXT_SPEC: SupportedFamilySpec = SupportedFamilySpec {
    source: ProductEnrichmentSource::TextHeader,
    family: "mcd_bulletin",
    title: "Mesoscale discussion bulletin",
    issue_kind: "mcd_parse",
    invalid_code: "invalid_mcd_bulletin",
    invalid_message: "recognized MCD bulletin, but structured parsing failed",
    missing_reference_code: Some("missing_reference_time"),
    missing_reference_message: Some(
        "recognized MCD bulletin, but header timestamp could not be resolved",
    ),
    malformed_pil: None,
};

pub(crate) const ERO_TEXT_SPEC: SupportedFamilySpec = SupportedFamilySpec {
    source: ProductEnrichmentSource::TextHeader,
    family: "ero_bulletin",
    title: "Excessive rainfall outlook",
    issue_kind: "ero_parse",
    invalid_code: "invalid_ero_bulletin",
    invalid_message: "recognized ERO bulletin, but structured parsing failed",
    missing_reference_code: None,
    missing_reference_message: None,
    malformed_pil: None,
};

pub(crate) const SPC_OUTLOOK_TEXT_SPEC: SupportedFamilySpec = SupportedFamilySpec {
    source: ProductEnrichmentSource::TextHeader,
    family: "spc_outlook_bulletin",
    title: "SPC outlook bulletin",
    issue_kind: "spc_outlook_parse",
    invalid_code: "invalid_spc_outlook_bulletin",
    invalid_message: "recognized SPC outlook bulletin, but structured parsing failed",
    missing_reference_code: None,
    missing_reference_message: None,
    malformed_pil: None,
};

pub(crate) const RWR_TEXT_SPEC: SupportedFamilySpec = SupportedFamilySpec {
    source: ProductEnrichmentSource::TextHeader,
    family: "rwr_bulletin",
    title: "Weather Roundup",
    issue_kind: "rwr_parse",
    invalid_code: "invalid_rwr_bulletin",
    invalid_message: "recognized weather roundup bulletin, but structured parsing failed",
    missing_reference_code: None,
    missing_reference_message: None,
    malformed_pil: None,
};

pub(crate) const LOCAL_TEXT_SPEC: SupportedFamilySpec = SupportedFamilySpec {
    source: ProductEnrichmentSource::TextHeader,
    family: "local_observations_bulletin",
    title: "Local observations",
    issue_kind: "local_parse",
    invalid_code: "invalid_local_observations_bulletin",
    invalid_message: "recognized local observations bulletin, but structured parsing failed",
    missing_reference_code: None,
    missing_reference_message: None,
    malformed_pil: None,
};

pub(crate) const SHEF_TEXT_SPEC: SupportedFamilySpec = SupportedFamilySpec {
    source: ProductEnrichmentSource::TextHeader,
    family: "shef_bulletin",
    title: "SHEF observations",
    issue_kind: "shef_parse",
    invalid_code: "invalid_shef_bulletin",
    invalid_message: "recognized SHEF observation bulletin, but structured parsing failed",
    missing_reference_code: Some("missing_reference_time"),
    missing_reference_message: Some("SHEF observation dates require a UTC reference time."),
    malformed_pil: None,
};
