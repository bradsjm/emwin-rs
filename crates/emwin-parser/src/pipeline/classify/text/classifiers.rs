use crate::ProductEnrichmentSource;
use crate::data::TextProductRouting;
use crate::pipeline::candidate::{
    Cf6Candidate, ClassificationCandidate, CliCandidate, CwaCandidate, DsmCandidate, EroCandidate,
    FdCandidate, HmlCandidate, LsrCandidate, MalformedFamilyCandidate, McdCandidate,
    MetarCandidate, MosCandidate, PirepCandidate, SawCandidate, SelCandidate, ShefCandidate,
    SigmetCandidate, SpcOutlookCandidate, TafCandidate, WeatherTableCandidate, WwpCandidate,
};
use crate::specialized::cf6::parse_cf6_bulletin;
use crate::specialized::cli::parse_cli_bulletin;
use crate::specialized::cwa::parse_cwa_bulletin;
use crate::specialized::dsm::parse_dsm_bulletin;
use crate::specialized::ero::parse_ero_bulletin;
use crate::specialized::fd::parse_fd_bulletin;
use crate::specialized::hml::parse_hml_bulletin_with_issues;
use crate::specialized::local::parse as parse_local;
use crate::specialized::lsr::parse_lsr_bulletin;
use crate::specialized::mcd::parse_mcd_bulletin;
use crate::specialized::metar::parse_metar_with_header;
use crate::specialized::mos::parse_mos_bulletin;
use crate::specialized::pirep::parse_pirep_bulletin;
use crate::specialized::rwr::parse_rwr_bulletin;
use crate::specialized::saw::parse_saw_bulletin;
use crate::specialized::sel::parse_sel_bulletin;
use crate::specialized::shef::parse_shef_bulletin;
use crate::specialized::sigmet::parse_sigmet_bulletin;
use crate::specialized::spc_outlook::parse_spc_outlook_bulletin;
use crate::specialized::taf::parse_taf_bulletin;
use crate::specialized::wwp::parse_wwp_bulletin;

use super::super::common::{
    SupportedFamilyFailure, classify_supported_text, classify_supported_text_guarded,
    first_nonempty_line, looks_like_multipart_taf_bulletin, malformed_supported_family, parsed,
    parsed_with_issues, require_reference_time,
};
use super::super::context::TextClassificationContext;
use super::guards::*;
use super::specs::{
    CF6_TEXT_SPEC, CWA_TEXT_SPEC, DSM_TEXT_SPEC, ERO_TEXT_SPEC, FD_TEXT_SPEC, HML_TEXT_SPEC,
    LOCAL_TEXT_SPEC, LSR_TEXT_SPEC, MCD_TEXT_SPEC, METAR_TEXT_SPEC, MOS_TEXT_SPEC, PIREP_TEXT_SPEC,
    RWR_TEXT_SPEC, SAW_TEXT_SPEC, SHEF_TEXT_SPEC, SIGMET_TEXT_SPEC, SPC_OUTLOOK_TEXT_SPEC,
    TAF_TEXT_SPEC, WWP_TEXT_SPEC,
};

pub(crate) fn classify_text_fd(
    context: &TextClassificationContext<'_>,
) -> Option<ClassificationCandidate> {
    classify_supported_text(
        context,
        TextProductRouting::Fd,
        looks_like_fd_text_product,
        &FD_TEXT_SPEC,
        |context| {
            let reference_time = require_reference_time(context.reference_time)?;
            parsed(
                parse_fd_bulletin(
                    context.body_text,
                    Some(context.header.afos.as_str()),
                    reference_time,
                )
                .ok_or(SupportedFamilyFailure::ParseFailure)?,
            )
        },
        |parts, bulletin, _issues| {
            ClassificationCandidate::Fd(FdCandidate {
                source: ProductEnrichmentSource::TextHeader,
                family: FD_TEXT_SPEC.family,
                title: FD_TEXT_SPEC.title,
                header: Some(parts.header),
                wmo_header: None,
                pil: parts.pil,
                bbb_kind: parts.bbb_kind,
                body_request: parts.body_request,
                bulletin,
            })
        },
    )
}

pub(crate) fn classify_text_metar(
    context: &TextClassificationContext<'_>,
) -> Option<ClassificationCandidate> {
    classify_supported_text_guarded(
        context,
        looks_like_metar_text_product,
        &METAR_TEXT_SPEC,
        |context| {
            parsed_with_issues(
                parse_metar_with_header(context.body_text, Some(&context.header.afos))
                    .ok_or(SupportedFamilyFailure::ParseFailure)?,
            )
        },
        |parts, bulletin, issues| {
            ClassificationCandidate::Metar(MetarCandidate {
                source: ProductEnrichmentSource::TextHeader,
                header: Some(parts.header),
                wmo_header: None,
                pil: parts.pil,
                bbb_kind: parts.bbb_kind,
                body_request: None,
                bulletin,
                issues,
            })
        },
    )
}

pub(crate) fn classify_text_taf(
    context: &TextClassificationContext<'_>,
) -> Option<ClassificationCandidate> {
    if context.header.afos.starts_with("TAF")
        && looks_like_multipart_taf_bulletin(context.body_text)
    {
        return Some(malformed_supported_family(
            ProductEnrichmentSource::TextHeader,
            "multipart_taf_bulletin",
            "Multipart terminal aerodrome forecast",
            Some(context.header.clone()),
            None,
            context.pil.clone(),
            context.bbb_kind,
            None,
            "taf_parse",
            "unsupported_multipart_taf_bulletin",
            "recognized multipart TAF bulletin, but multipart TAF assembly is not implemented",
            first_nonempty_line(context.body_text),
        ));
    }
    classify_supported_text_guarded(
        context,
        looks_like_taf_text_product,
        &TAF_TEXT_SPEC,
        |context| {
            parsed_with_issues(
                parse_taf_bulletin(context.body_text)
                    .ok_or(SupportedFamilyFailure::ParseFailure)?,
            )
        },
        |parts, bulletin, issues| {
            ClassificationCandidate::Taf(TafCandidate {
                source: ProductEnrichmentSource::TextHeader,
                header: Some(parts.header),
                wmo_header: None,
                pil: parts.pil,
                bbb_kind: parts.bbb_kind,
                body_request: None,
                bulletin,
                issues,
            })
        },
    )
}

pub(crate) fn classify_text_pirep(
    context: &TextClassificationContext<'_>,
) -> Option<ClassificationCandidate> {
    if context.header.afos.starts_with("PIR")
        && looks_like_international_pirep_text_product(&context.header.afos, context.body_text)
    {
        return Some(malformed_supported_family(
            ProductEnrichmentSource::TextHeader,
            "international_pirep_bulletin",
            "International pilot report bulletin",
            Some(context.header.clone()),
            None,
            context.pil.clone(),
            context.bbb_kind,
            context.body_request(),
            "pirep_parse",
            "unsupported_international_pirep_bulletin",
            "recognized international PIREP bulletin, but this parser only supports domestic slash-tag PIREP structure",
            first_nonempty_line(context.body_text),
        ));
    }
    classify_supported_text(
        context,
        TextProductRouting::Pirep,
        looks_like_pirep_text_product,
        &PIREP_TEXT_SPEC,
        |context| {
            parsed(
                parse_pirep_bulletin(context.body_text)
                    .ok_or(SupportedFamilyFailure::ParseFailure)?,
            )
        },
        |parts, bulletin, _issues| {
            ClassificationCandidate::Pirep(PirepCandidate {
                source: ProductEnrichmentSource::TextHeader,
                header: Some(parts.header),
                wmo_header: None,
                pil: parts.pil,
                bbb_kind: parts.bbb_kind,
                body_request: parts.body_request,
                bulletin,
            })
        },
    )
}

pub(crate) fn classify_text_sigmet(
    context: &TextClassificationContext<'_>,
) -> Option<ClassificationCandidate> {
    classify_supported_text(
        context,
        TextProductRouting::Sigmet,
        looks_like_sigmet_text_product,
        &SIGMET_TEXT_SPEC,
        |context| {
            parsed(
                parse_sigmet_bulletin(context.body_text)
                    .ok_or(SupportedFamilyFailure::ParseFailure)?,
            )
        },
        |parts, bulletin, _issues| {
            ClassificationCandidate::Sigmet(SigmetCandidate {
                source: ProductEnrichmentSource::TextHeader,
                header: Some(parts.header),
                wmo_header: None,
                pil: parts.pil,
                bbb_kind: parts.bbb_kind,
                body_request: parts.body_request,
                bulletin,
                issues: Vec::new(),
            })
        },
    )
}

pub(crate) fn classify_text_lsr(
    context: &TextClassificationContext<'_>,
) -> Option<ClassificationCandidate> {
    classify_supported_text(
        context,
        TextProductRouting::Lsr,
        looks_like_lsr_text_product,
        &LSR_TEXT_SPEC,
        |context| {
            let reference_time = require_reference_time(context.reference_time)?;
            parsed_with_issues(
                parse_lsr_bulletin(context.body_text, reference_time)
                    .ok_or(SupportedFamilyFailure::ParseFailure)?,
            )
        },
        |parts, bulletin, issues| {
            ClassificationCandidate::Lsr(LsrCandidate {
                header: parts.header,
                pil: parts.pil,
                bbb_kind: parts.bbb_kind,
                body_request: parts.body_request,
                bulletin,
                issues,
            })
        },
    )
}

pub(crate) fn classify_text_cli(
    context: &TextClassificationContext<'_>,
) -> Option<ClassificationCandidate> {
    if !matches_routed_text_family(
        context,
        TextProductRouting::Cli,
        looks_like_cli_text_product,
    ) {
        return None;
    }
    let bulletin = parse_cli_bulletin(context.body_text)?;
    Some(ClassificationCandidate::Cli(CliCandidate {
        header: context.header.clone(),
        pil: context.pil.clone(),
        bbb_kind: context.bbb_kind,
        body_request: context.body_request(),
        bulletin,
        issues: Vec::new(),
    }))
}

pub(crate) fn classify_text_cwa(
    context: &TextClassificationContext<'_>,
) -> Option<ClassificationCandidate> {
    classify_supported_text(
        context,
        TextProductRouting::Cwa,
        looks_like_cwa_text_product,
        &CWA_TEXT_SPEC,
        |context| {
            let reference_time = require_reference_time(context.reference_time)?;
            parsed(
                parse_cwa_bulletin(context.body_text, reference_time)
                    .ok_or(SupportedFamilyFailure::ParseFailure)?,
            )
        },
        |parts, bulletin, _issues| {
            ClassificationCandidate::Cwa(CwaCandidate {
                header: Some(parts.header),
                wmo_header: None,
                pil: parts.pil,
                bbb_kind: parts.bbb_kind,
                body_request: parts.body_request,
                bulletin,
                issues: Vec::new(),
            })
        },
    )
}

pub(crate) fn classify_text_wwp(
    context: &TextClassificationContext<'_>,
) -> Option<ClassificationCandidate> {
    classify_supported_text(
        context,
        TextProductRouting::Wwp,
        looks_like_wwp_text_product,
        &WWP_TEXT_SPEC,
        |context| {
            parsed(
                parse_wwp_bulletin(context.body_text)
                    .ok_or(SupportedFamilyFailure::ParseFailure)?,
            )
        },
        |parts, bulletin, _issues| {
            ClassificationCandidate::Wwp(WwpCandidate {
                header: parts.header,
                pil: parts.pil,
                bbb_kind: parts.bbb_kind,
                body_request: parts.body_request,
                bulletin,
                issues: Vec::new(),
            })
        },
    )
}

pub(crate) fn classify_text_cf6(
    context: &TextClassificationContext<'_>,
) -> Option<ClassificationCandidate> {
    classify_supported_text(
        context,
        TextProductRouting::Cf6,
        looks_like_cf6_text_product,
        &CF6_TEXT_SPEC,
        |context| {
            parsed(
                parse_cf6_bulletin(context.body_text)
                    .ok_or(SupportedFamilyFailure::ParseFailure)?,
            )
        },
        |parts, bulletin, _issues| {
            ClassificationCandidate::Cf6(Cf6Candidate {
                header: parts.header,
                pil: parts.pil,
                bbb_kind: parts.bbb_kind,
                body_request: parts.body_request,
                bulletin,
                issues: Vec::new(),
            })
        },
    )
}

pub(crate) fn classify_text_saw(
    context: &TextClassificationContext<'_>,
) -> Option<ClassificationCandidate> {
    classify_supported_text(
        context,
        TextProductRouting::Saw,
        looks_like_saw_text_product,
        &SAW_TEXT_SPEC,
        |context| {
            parsed(
                parse_saw_bulletin(
                    context.body_text,
                    Some(&context.header.afos),
                    require_reference_time(context.reference_time)?,
                )
                .ok_or(SupportedFamilyFailure::ParseFailure)?,
            )
        },
        |parts, bulletin, issues| {
            ClassificationCandidate::Saw(SawCandidate {
                header: parts.header,
                pil: parts.pil,
                bbb_kind: parts.bbb_kind,
                body_request: parts.body_request,
                bulletin,
                issues,
            })
        },
    )
}

pub(crate) fn classify_text_sel(
    context: &TextClassificationContext<'_>,
) -> Option<ClassificationCandidate> {
    if !matches_routed_text_family(
        context,
        TextProductRouting::Sel,
        looks_like_sel_text_product,
    ) {
        return None;
    }
    let bulletin = parse_sel_bulletin(context.body_text)?;
    Some(ClassificationCandidate::Sel(SelCandidate {
        header: context.header.clone(),
        pil: context.pil.clone(),
        bbb_kind: context.bbb_kind,
        body_request: context.body_request(),
        bulletin,
        issues: Vec::new(),
    }))
}

pub(crate) fn classify_text_dsm(
    context: &TextClassificationContext<'_>,
) -> Option<ClassificationCandidate> {
    classify_supported_text(
        context,
        TextProductRouting::Dsm,
        looks_like_dsm_text_product,
        &DSM_TEXT_SPEC,
        |context| {
            // Preserve the outer identity and issue time when the original DSM header repeats.
            let summary = crate::header::strip_matching_header(
                context.body_text,
                &context.header.ttaaii,
                &context.header.cccc,
                Some(&context.header.afos),
            )
            .unwrap_or(context.body_text);
            parsed_with_issues(
                parse_dsm_bulletin(
                    summary,
                    require_reference_time(
                        context.reference_time.or(context.source_reference_time),
                    )?,
                )
                .ok_or(SupportedFamilyFailure::ParseFailure)?,
            )
        },
        |parts, bulletin, issues| {
            ClassificationCandidate::Dsm(DsmCandidate {
                source: ProductEnrichmentSource::TextHeader,
                header: Some(parts.header),
                wmo_header: None,
                pil: parts.pil,
                bbb_kind: parts.bbb_kind,
                body_request: parts.body_request,
                bulletin,
                issues,
            })
        },
    )
}

pub(crate) fn classify_text_hml(
    context: &TextClassificationContext<'_>,
) -> Option<ClassificationCandidate> {
    classify_supported_text(
        context,
        TextProductRouting::Hml,
        looks_like_hml_text_product,
        &HML_TEXT_SPEC,
        |context| {
            parsed_with_issues(
                parse_hml_bulletin_with_issues(context.body_text)
                    .ok_or(SupportedFamilyFailure::ParseFailure)?,
            )
        },
        |parts, bulletin, issues| {
            ClassificationCandidate::Hml(HmlCandidate {
                header: parts.header,
                pil: parts.pil,
                bbb_kind: parts.bbb_kind,
                body_request: parts.body_request,
                bulletin,
                issues,
            })
        },
    )
}

pub(crate) fn classify_text_mos(
    context: &TextClassificationContext<'_>,
) -> Option<ClassificationCandidate> {
    classify_supported_text(
        context,
        TextProductRouting::Mos,
        looks_like_mos_text_product,
        &MOS_TEXT_SPEC,
        |context| {
            let reference_time = require_reference_time(context.reference_time)?;
            parsed(
                parse_mos_bulletin(context.body_text, reference_time)
                    .ok_or(SupportedFamilyFailure::ParseFailure)?,
            )
        },
        |parts, bulletin, _issues| {
            ClassificationCandidate::Mos(MosCandidate {
                header: parts.header,
                pil: parts.pil,
                bbb_kind: parts.bbb_kind,
                body_request: parts.body_request,
                bulletin,
                issues: Vec::new(),
            })
        },
    )
}

/// Routes MCD products to structured parsing and keeps the family on failure.
pub(crate) fn classify_text_mcd(
    context: &TextClassificationContext<'_>,
) -> Option<ClassificationCandidate> {
    classify_supported_text(
        context,
        TextProductRouting::Mcd,
        looks_like_mcd_text_product,
        &MCD_TEXT_SPEC,
        |context| {
            let reference_time = require_reference_time(context.reference_time)?;
            parsed(
                parse_mcd_bulletin(context.body_text, &context.header.afos, reference_time)
                    .ok_or(SupportedFamilyFailure::ParseFailure)?,
            )
        },
        |parts, bulletin, _issues| {
            ClassificationCandidate::Mcd(McdCandidate {
                header: parts.header,
                pil: parts.pil,
                bbb_kind: parts.bbb_kind,
                body_request: parts.body_request,
                bulletin,
                issues: Vec::new(),
            })
        },
    )
}

pub(crate) fn classify_text_ero(
    context: &TextClassificationContext<'_>,
) -> Option<ClassificationCandidate> {
    classify_supported_text(
        context,
        TextProductRouting::Ero,
        looks_like_ero_text_product,
        &ERO_TEXT_SPEC,
        |context| {
            parsed(
                parse_ero_bulletin(context.body_text, Some(context.header.afos.as_str()))
                    .ok_or(SupportedFamilyFailure::ParseFailure)?,
            )
        },
        |parts, bulletin, _issues| {
            ClassificationCandidate::Ero(EroCandidate {
                header: parts.header,
                pil: parts.pil,
                bbb_kind: parts.bbb_kind,
                body_request: parts.body_request,
                issues: bulletin
                    .outlooks
                    .iter()
                    .filter(|area| area.polygons.is_empty())
                    .map(|area| {
                        crate::ProductParseIssue::new(
                            "ero_parse",
                            "unresolved_ero_geometry",
                            format!(
                                "Cannot resolve the day {} rainfall boundary for {}.",
                                bulletin.day, area.threshold
                            ),
                            None,
                        )
                    })
                    .collect(),
                bulletin,
            })
        },
    )
}

pub(crate) fn classify_text_spc_outlook(
    context: &TextClassificationContext<'_>,
) -> Option<ClassificationCandidate> {
    classify_supported_text(
        context,
        TextProductRouting::SpcOutlook,
        looks_like_spc_outlook_text_product,
        &SPC_OUTLOOK_TEXT_SPEC,
        |context| {
            parsed_with_issues(
                parse_spc_outlook_bulletin(
                    context.body_text,
                    Some(context.header.afos.as_str()),
                    require_reference_time(
                        context.reference_time.or(context.source_reference_time),
                    )?,
                )
                .ok_or(SupportedFamilyFailure::ParseFailure)?,
            )
        },
        |parts, bulletin, issues| {
            ClassificationCandidate::SpcOutlook(SpcOutlookCandidate {
                header: parts.header,
                pil: parts.pil,
                bbb_kind: parts.bbb_kind,
                body_request: parts.body_request,
                issues: issues.into_iter().chain(bulletin
                    .days
                    .iter()
                    .flat_map(|day| {
                        day.outlooks
                            .iter()
                            .filter(|area| area.polygons.is_empty() || area.partial_boundary)
                            .map(move |area| {
                                if area.partial_boundary {
                                    return crate::ProductParseIssue::new("spc_parse","partial_spc_geometry",format!("Day {}: retained only the overlapping thunderstorm area because the boundary directions conflict.",day.day),None);
                                }
                                crate::ProductParseIssue::new(
                                    "spc_parse",
                                    "unresolved_spc_geometry",
                                    format!(
                                        "Cannot resolve the day {} {} boundary for {}.",
                                        day.day, area.category, area.threshold
                                    ),
                                    None,
                                )
                            })
                    }))
                    .collect(),
                bulletin,
            })
        },
    )
}

/// Preserve the selected table family even when no usable rows remain.
fn table_candidate(
    context: &TextClassificationContext<'_>,
    family: &'static str,
    title: &'static str,
    parsed: Option<crate::ProductArtifact>,
    mut issues: Vec<crate::ProductParseIssue>,
) -> ClassificationCandidate {
    if let Some(parsed) = parsed {
        return ClassificationCandidate::WeatherTable(WeatherTableCandidate {
            family,
            title,
            header: context.header.clone(),
            pil: context.pil.clone(),
            bbb_kind: context.bbb_kind,
            body_request: context.body_request(),
            parsed,
            issues,
        });
    }
    if issues.is_empty() {
        // A recognized header with no rows still needs a diagnostic.
        let (kind, code, message) = match family {
            "aag_bulletin" => (
                "aag_parse",
                "invalid_aag_bulletin",
                "Invalid guidance heading or missing forecast periods.",
            ),
            "hrr_bulletin" => (
                "hrr_parse",
                "invalid_hrr_bulletin",
                "Missing temperature and moisture readings.",
            ),
            "sft_bulletin" => (
                "sft_parse",
                "invalid_sft_bulletin",
                "No valid tabular state forecast stations.",
            ),
            "vft_bulletin" => (
                "vft_parse",
                "invalid_vft_bulletin",
                "No valid TAF verification records.",
            ),
            "local_observations_bulletin" => (
                LOCAL_TEXT_SPEC.issue_kind,
                LOCAL_TEXT_SPEC.invalid_code,
                LOCAL_TEXT_SPEC.invalid_message,
            ),
            _ => (
                RWR_TEXT_SPEC.issue_kind,
                RWR_TEXT_SPEC.invalid_code,
                RWR_TEXT_SPEC.invalid_message,
            ),
        };
        issues.push(crate::ProductParseIssue::new(
            kind,
            code,
            message,
            first_nonempty_line(context.body_text).map(str::to_string),
        ));
    }
    ClassificationCandidate::MalformedFamily(MalformedFamilyCandidate {
        source: ProductEnrichmentSource::TextHeader,
        family,
        title,
        header: Some(context.header.clone()),
        wmo_header: None,
        pil: context.pil.clone(),
        bbb_kind: context.bbb_kind,
        body_request: context.body_request(),
        issues,
    })
}

/// Require the guidance marker before treating an AAG as a forecast.
pub(crate) fn classify_aag(
    context: &TextClassificationContext<'_>,
) -> Option<ClassificationCandidate> {
    if context.pil.as_deref() != Some("AAG")
        || !context.body_text.trim_start().starts_with("Guidance for:")
    {
        return None;
    }
    // A damaged period does not invalidate adjacent forecasts.
    let mut issues = Vec::new();
    // Retain forecast dates exactly as issued.
    let data = crate::specialized::aag::parse(context.body_text, &mut issues);
    Some(table_candidate(
        context,
        "aag_bulletin",
        "Alaska aviation guidance",
        data.map(crate::ProductArtifact::Aag),
        issues,
    ))
}

/// Route only the temperature layout here; city roundups use RWR.
pub(crate) fn classify_hrr(
    context: &TextClassificationContext<'_>,
) -> Option<ClassificationCandidate> {
    if context.pil.as_deref() != Some("HRR") {
        return None;
    }
    // Both header rows are mandatory.
    let rows = crate::specialized::hrr::table(context.body_text)?;
    // Preserve station-level failures alongside valid data.
    let mut issues = Vec::new();
    // Read station and elevation pairs together.
    let data = crate::specialized::hrr::parse(rows, &mut issues);
    Some(table_candidate(
        context,
        "hrr_bulletin",
        "Regional temperature and moisture",
        data.map(crate::ProductArtifact::Hrr),
        issues,
    ))
}

/// Routes verified tabular state forecasts into typed SFT parsing.
pub(crate) fn classify_text_sft(
    context: &TextClassificationContext<'_>,
) -> Option<ClassificationCandidate> {
    // Require both the SFT identifier and a verified table header.
    if context.pil.as_deref() != Some("SFT")
        || !crate::specialized::sft::looks_like(context.body_text)
    {
        return None;
    }
    // Preserve damaged station diagnostics alongside valid rows.
    let mut issues = Vec::new();
    // Decode the verified table without inferring missing values.
    let data = crate::specialized::sft::parse(context.body_text, &mut issues);
    // Prefer the catalog title when available.
    let title = context.title.unwrap_or("Tabular State Forecast");
    Some(table_candidate(
        context,
        "sft_bulletin",
        title,
        data.map(crate::ProductArtifact::Sft),
        issues,
    ))
}

/// Routes verified TAF verification bulletins into typed VFT parsing.
pub(crate) fn classify_text_vft(
    context: &TextClassificationContext<'_>,
) -> Option<ClassificationCandidate> {
    // Require both the VFT identifier and a verified record heading.
    if context.pil.as_deref() != Some("VFT")
        || !crate::specialized::vft::looks_like(context.body_text)
    {
        return None;
    }
    // Preserve damaged record diagnostics alongside valid records.
    let mut issues = Vec::new();
    // Decode records in transmission order without interpreting the trailing value.
    let data = crate::specialized::vft::parse(context.body_text, &mut issues);
    // Prefer the catalog title when available.
    let title = context
        .title
        .unwrap_or("Terminal Aerodrome Forecast Verification");
    Some(table_candidate(
        context,
        "vft_bulletin",
        title,
        data.map(crate::ProductArtifact::Vft),
        issues,
    ))
}

/// Routes generic-routed weather roundup products into typed RWR parsing.
pub(crate) fn classify_text_rwr(
    context: &TextClassificationContext<'_>,
) -> Option<ClassificationCandidate> {
    // MAROBS has no catalog PIL. Only its observed roundup layout qualifies.
    if !(context.has_routing(TextProductRouting::Generic) || context.header.afos == "MAROBS")
        || !looks_like_rwr_text_product(&context.header.afos, context.body_text)
    {
        return None;
    }
    let title = context.title.unwrap_or(RWR_TEXT_SPEC.title);
    // Infer each marine layout from its published columns and observations.
    let (bulletin, issues) = parse_rwr_bulletin(context.body_text);
    Some(table_candidate(
        context,
        RWR_TEXT_SPEC.family,
        title,
        bulletin.map(crate::ProductArtifact::Rwr),
        issues,
    ))
}

/// Routes exact local observation headers into typed table parsing.
pub(crate) fn classify_text_local(
    context: &TextClassificationContext<'_>,
) -> Option<ClassificationCandidate> {
    // Keep matched layouts with broken rows distinct from unrelated reports.
    let mut issues = Vec::new();
    // Use the same layout decision to select and decode the table.
    let parsed = parse_local(&context.header.afos, context.body_text, &mut issues)?;
    // Prefer the catalog title when available.
    let title = context.title.unwrap_or(LOCAL_TEXT_SPEC.title);
    Some(table_candidate(
        context,
        LOCAL_TEXT_SPEC.family,
        title,
        parsed.map(crate::ProductArtifact::LocalObservations),
        issues,
    ))
}

/// Routes generic-routed RR-series products with SHEF statements into typed parsing.
pub(crate) fn classify_text_shef(
    context: &TextClassificationContext<'_>,
) -> Option<ClassificationCandidate> {
    if context.pil.as_deref() == Some("RRM")
        && let Some((data, issues)) = crate::specialized::rainfall::parse(context.body_text)
    {
        return Some(table_candidate(
            context,
            "rainfall_bulletin",
            "Regional Precipitation Summary",
            data.map(crate::ProductArtifact::Rainfall),
            issues,
        ));
    }
    // FTP also carries MOS tables. Only explicit forecast series use the SHEF path.
    let afos = &context.header.afos;
    if !(context.has_routing(TextProductRouting::Generic) || afos.starts_with("FTP"))
        || !looks_like_shef_text_product(afos, context.body_text)
    {
        return None;
    }
    let title = context.title.unwrap_or(SHEF_TEXT_SPEC.title);
    // Relative SHEF controls require a source calendar.
    let Some(reference_time) = context.reference_time.or(context.source_reference_time) else {
        return Some(super::super::common::text_missing_reference_time(
            context,
            &SHEF_TEXT_SPEC,
        ));
    };
    let (bulletin, issues) = parse_shef_bulletin(context.body_text, reference_time);
    match bulletin {
        Some(bulletin) => Some(ClassificationCandidate::Shef(ShefCandidate {
            header: context.header.clone(),
            pil: context.pil.clone(),
            title,
            bbb_kind: context.bbb_kind,
            body_request: context.body_request(),
            bulletin,
            issues,
        })),
        None => Some(malformed_shef(context, title, issues)),
    }
}

/// Builds a degraded SHEF candidate while retaining collected statement issues.
fn malformed_shef(
    context: &TextClassificationContext<'_>,
    title: &'static str,
    mut issues: Vec<crate::ProductParseIssue>,
) -> ClassificationCandidate {
    if issues.is_empty() {
        issues.push(crate::ProductParseIssue::new(
            SHEF_TEXT_SPEC.issue_kind,
            SHEF_TEXT_SPEC.invalid_code,
            SHEF_TEXT_SPEC.invalid_message,
            first_nonempty_line(context.body_text).map(str::to_string),
        ));
    }
    ClassificationCandidate::MalformedFamily(MalformedFamilyCandidate {
        source: ProductEnrichmentSource::TextHeader,
        family: SHEF_TEXT_SPEC.family,
        title,
        header: Some(context.header.clone()),
        wmo_header: None,
        pil: context.pil.clone(),
        bbb_kind: context.bbb_kind,
        body_request: context.body_request(),
        issues,
    })
}
