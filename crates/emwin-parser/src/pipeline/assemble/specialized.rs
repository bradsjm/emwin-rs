use super::super::candidate::{
    Cf6Candidate, CliCandidate, CwaCandidate, DsmCandidate, EroCandidate, FdCandidate,
    HmlCandidate, LsrCandidate, McdCandidate, MetarCandidate, MosCandidate, PirepCandidate,
    SawCandidate, SelCandidate, ShefCandidate, SigmetCandidate, SpcOutlookCandidate, TafCandidate,
    TextGenericCandidate, WeatherTableCandidate, WwpCandidate,
};
use super::base::{
    EnrichmentBase, SpecializedAssemblyInput, assemble_optional_body,
    assemble_specialized_enrichment, build_enrichment, office_for_headers,
};
use crate::data::{container_from_filename, wmo_office_entry};
use crate::{ProductArtifact, ProductEnrichment, ProductEnrichmentSource};

/// Assembles a generic AFOS text product and runs body enrichment.
pub(super) fn assemble_from_text_generic(
    candidate: TextGenericCandidate,
    filename: &str,
) -> ProductEnrichment {
    let TextGenericCandidate {
        family,
        header,
        pil,
        title,
        body_request,
        bbb_kind,
        reference_time: _reference_time,
    } = candidate;
    let (body, issues) = assemble_optional_body(body_request);

    build_enrichment(EnrichmentBase {
        source: ProductEnrichmentSource::TextHeader,
        family: Some(family),
        title,
        container: container_from_filename(filename),
        pil,
        wmo_prefix: None,
        office: wmo_office_entry(&header.cccc).copied(),
        header: Some(header),
        wmo_header: None,
        bbb_kind,
        body,
        parsed: None,
        issues,
    })
}

/// Assembles an FD bulletin candidate without reparsing it.
pub(super) fn assemble_from_fd(candidate: FdCandidate, filename: &str) -> ProductEnrichment {
    let FdCandidate {
        source,
        family,
        title,
        header,
        wmo_header,
        pil,
        bbb_kind,
        body_request,
        bulletin,
    } = candidate;
    assemble_specialized_enrichment(SpecializedAssemblyInput {
        source,
        family,
        title,
        filename: filename.to_string(),
        pil,
        header,
        wmo_header,
        bbb_kind,
        body_request,
        issues: Vec::new(),
        parsed: ProductArtifact::Fd(bulletin),
    })
}

/// Assembles a PIREP bulletin candidate without reparsing it.
pub(super) fn assemble_from_pirep(candidate: PirepCandidate, filename: &str) -> ProductEnrichment {
    let PirepCandidate {
        source,
        header,
        wmo_header,
        pil,
        bbb_kind,
        body_request,
        bulletin,
    } = candidate;
    assemble_specialized_enrichment(SpecializedAssemblyInput {
        source,
        family: "pirep_bulletin",
        title: "Pilot report bulletin",
        filename: filename.to_string(),
        pil,
        header,
        wmo_header,
        bbb_kind,
        body_request,
        issues: Vec::new(),
        parsed: ProductArtifact::Pirep(bulletin),
    })
}

/// Assembles a SIGMET candidate without reparsing it.
pub(super) fn assemble_from_sigmet(
    candidate: SigmetCandidate,
    filename: &str,
) -> ProductEnrichment {
    let SigmetCandidate {
        source,
        header,
        wmo_header,
        pil,
        bbb_kind,
        body_request,
        bulletin,
        issues,
    } = candidate;
    assemble_specialized_enrichment(SpecializedAssemblyInput {
        source,
        family: "sigmet_bulletin",
        title: "SIGMET bulletin",
        filename: filename.to_string(),
        pil,
        header,
        wmo_header,
        bbb_kind,
        body_request,
        issues,
        parsed: ProductArtifact::Sigmet(bulletin),
    })
}

pub(super) fn assemble_from_lsr(candidate: LsrCandidate, filename: &str) -> ProductEnrichment {
    assemble_specialized_enrichment(SpecializedAssemblyInput {
        source: ProductEnrichmentSource::TextHeader,
        family: "lsr_bulletin",
        title: "Local Storm Report",
        filename: filename.to_string(),
        pil: candidate.pil,
        header: Some(candidate.header),
        wmo_header: None,
        bbb_kind: candidate.bbb_kind,
        body_request: candidate.body_request,
        issues: candidate.issues,
        parsed: ProductArtifact::Lsr(candidate.bulletin),
    })
}

pub(super) fn assemble_from_cli(candidate: CliCandidate, filename: &str) -> ProductEnrichment {
    assemble_specialized_enrichment(SpecializedAssemblyInput {
        source: ProductEnrichmentSource::TextHeader,
        family: "cli_bulletin",
        title: "Daily climate report",
        filename: filename.to_string(),
        pil: candidate.pil,
        header: Some(candidate.header),
        wmo_header: None,
        bbb_kind: candidate.bbb_kind,
        body_request: candidate.body_request,
        issues: candidate.issues,
        parsed: ProductArtifact::Cli(candidate.bulletin),
    })
}

/// Surface incomplete geometry for both WMO and AFOS advisories.
pub(super) fn assemble_from_cwa(mut candidate: CwaCandidate, filename: &str) -> ProductEnrichment {
    if !candidate.bulletin.is_cancelled && candidate.bulletin.geometry.is_none() {
        candidate.issues.push(crate::ProductParseIssue::new(
            "cwa_parse",
            "unresolved_cwa_geometry",
            "Cannot resolve the advisory boundary; omitted geometry.",
            None,
        ));
    }
    assemble_specialized_enrichment(SpecializedAssemblyInput {
        source: if candidate.header.is_some() {
            ProductEnrichmentSource::TextHeader
        } else {
            ProductEnrichmentSource::WmoBulletin
        },
        family: "cwa_bulletin",
        title: "Center Weather Advisory",
        filename: filename.to_string(),
        pil: candidate.pil,
        header: candidate.header,
        wmo_header: candidate.wmo_header,
        bbb_kind: candidate.bbb_kind,
        body_request: candidate.body_request,
        issues: candidate.issues,
        parsed: ProductArtifact::Cwa(candidate.bulletin),
    })
}

pub(super) fn assemble_from_wwp(candidate: WwpCandidate, filename: &str) -> ProductEnrichment {
    assemble_specialized_enrichment(SpecializedAssemblyInput {
        source: ProductEnrichmentSource::TextHeader,
        family: "wwp_bulletin",
        title: "Severe Thunderstorm Watch Probabilities",
        filename: filename.to_string(),
        pil: candidate.pil,
        header: Some(candidate.header),
        wmo_header: None,
        bbb_kind: candidate.bbb_kind,
        body_request: candidate.body_request,
        issues: candidate.issues,
        parsed: ProductArtifact::Wwp(candidate.bulletin),
    })
}

pub(super) fn assemble_from_saw(candidate: SawCandidate, filename: &str) -> ProductEnrichment {
    assemble_specialized_enrichment(SpecializedAssemblyInput {
        source: ProductEnrichmentSource::TextHeader,
        family: "saw_bulletin",
        title: "SPC preliminary notice of watch",
        filename: filename.to_string(),
        pil: candidate.pil,
        header: Some(candidate.header),
        wmo_header: None,
        bbb_kind: candidate.bbb_kind,
        body_request: candidate.body_request,
        issues: candidate.issues,
        parsed: ProductArtifact::Saw(candidate.bulletin),
    })
}

pub(super) fn assemble_from_sel(candidate: SelCandidate, filename: &str) -> ProductEnrichment {
    assemble_specialized_enrichment(SpecializedAssemblyInput {
        source: ProductEnrichmentSource::TextHeader,
        family: "sel_bulletin",
        title: "SPC watch bulletin",
        filename: filename.to_string(),
        pil: candidate.pil,
        header: Some(candidate.header),
        wmo_header: None,
        bbb_kind: candidate.bbb_kind,
        body_request: candidate.body_request,
        issues: candidate.issues,
        parsed: ProductArtifact::Sel(candidate.bulletin),
    })
}

pub(super) fn assemble_from_cf6(candidate: Cf6Candidate, filename: &str) -> ProductEnrichment {
    assemble_specialized_enrichment(SpecializedAssemblyInput {
        source: ProductEnrichmentSource::TextHeader,
        family: "cf6_bulletin",
        title: "Climate F-6 products",
        filename: filename.to_string(),
        pil: candidate.pil,
        header: Some(candidate.header),
        wmo_header: None,
        bbb_kind: candidate.bbb_kind,
        body_request: candidate.body_request,
        issues: candidate.issues,
        parsed: ProductArtifact::Cf6(candidate.bulletin),
    })
}

pub(super) fn assemble_from_dsm(candidate: DsmCandidate, filename: &str) -> ProductEnrichment {
    assemble_specialized_enrichment(SpecializedAssemblyInput {
        source: candidate.source,
        family: "dsm_bulletin",
        title: "Asos Daily Summary",
        filename: filename.to_string(),
        pil: candidate.pil,
        header: candidate.header,
        wmo_header: candidate.wmo_header,
        bbb_kind: candidate.bbb_kind,
        body_request: candidate.body_request,
        issues: candidate.issues,
        parsed: ProductArtifact::Dsm(candidate.bulletin),
    })
}

pub(super) fn assemble_from_hml(candidate: HmlCandidate, filename: &str) -> ProductEnrichment {
    assemble_specialized_enrichment(SpecializedAssemblyInput {
        source: ProductEnrichmentSource::TextHeader,
        family: "hml_bulletin",
        title: "Hyrdo Obs/Forecasts XML",
        filename: filename.to_string(),
        pil: candidate.pil,
        header: Some(candidate.header),
        wmo_header: None,
        bbb_kind: candidate.bbb_kind,
        body_request: candidate.body_request,
        issues: candidate.issues,
        parsed: ProductArtifact::Hml(candidate.bulletin),
    })
}

pub(super) fn assemble_from_mos(candidate: MosCandidate, filename: &str) -> ProductEnrichment {
    assemble_specialized_enrichment(SpecializedAssemblyInput {
        source: ProductEnrichmentSource::TextHeader,
        family: "mos_bulletin",
        title: "MOS guidance bulletin",
        filename: filename.to_string(),
        pil: candidate.pil,
        header: Some(candidate.header),
        wmo_header: None,
        bbb_kind: candidate.bbb_kind,
        body_request: candidate.body_request,
        issues: candidate.issues,
        parsed: ProductArtifact::Mos(candidate.bulletin),
    })
}

pub(super) fn assemble_from_mcd(candidate: McdCandidate, filename: &str) -> ProductEnrichment {
    assemble_specialized_enrichment(SpecializedAssemblyInput {
        source: ProductEnrichmentSource::TextHeader,
        family: "mcd_bulletin",
        title: "Mesoscale discussion bulletin",
        filename: filename.to_string(),
        pil: candidate.pil,
        header: Some(candidate.header),
        wmo_header: None,
        bbb_kind: candidate.bbb_kind,
        body_request: candidate.body_request,
        issues: candidate.issues,
        parsed: ProductArtifact::Mcd(candidate.bulletin),
    })
}

pub(super) fn assemble_from_ero(candidate: EroCandidate, filename: &str) -> ProductEnrichment {
    assemble_specialized_enrichment(SpecializedAssemblyInput {
        source: ProductEnrichmentSource::TextHeader,
        family: "ero_bulletin",
        title: "Excessive rainfall outlook",
        filename: filename.to_string(),
        pil: candidate.pil,
        header: Some(candidate.header),
        wmo_header: None,
        bbb_kind: candidate.bbb_kind,
        body_request: candidate.body_request,
        issues: candidate.issues,
        parsed: ProductArtifact::Ero(candidate.bulletin),
    })
}

pub(super) fn assemble_from_spc_outlook(
    candidate: SpcOutlookCandidate,
    filename: &str,
) -> ProductEnrichment {
    assemble_specialized_enrichment(SpecializedAssemblyInput {
        source: ProductEnrichmentSource::TextHeader,
        family: "spc_outlook_bulletin",
        title: "SPC outlook bulletin",
        filename: filename.to_string(),
        pil: candidate.pil,
        header: Some(candidate.header),
        wmo_header: None,
        bbb_kind: candidate.bbb_kind,
        body_request: candidate.body_request,
        issues: candidate.issues,
        parsed: ProductArtifact::SpcOutlook(candidate.bulletin),
    })
}

/// Assembles a parsed METAR candidate.
pub(super) fn assemble_from_metar(candidate: MetarCandidate, filename: &str) -> ProductEnrichment {
    let MetarCandidate {
        source,
        header,
        wmo_header,
        pil,
        bbb_kind,
        body_request: _body_request,
        bulletin,
        issues,
    } = candidate;

    build_enrichment(EnrichmentBase {
        source,
        family: Some("metar_collective"),
        title: Some("METAR bulletin"),
        container: container_from_filename(filename),
        pil,
        wmo_prefix: None,
        office: office_for_headers(header.as_ref(), wmo_header.as_ref()),
        header,
        wmo_header,
        bbb_kind,
        body: None,
        parsed: Some(ProductArtifact::Metar(bulletin)),
        issues,
    })
}

/// Assembles a parsed TAF candidate.
pub(super) fn assemble_from_taf(candidate: TafCandidate, filename: &str) -> ProductEnrichment {
    let TafCandidate {
        source,
        header,
        wmo_header,
        pil,
        bbb_kind,
        body_request: _body_request,
        bulletin,
        issues,
    } = candidate;

    build_enrichment(EnrichmentBase {
        source,
        family: Some("taf_bulletin"),
        title: Some("Terminal Aerodrome Forecast"),
        container: container_from_filename(filename),
        pil,
        wmo_prefix: None,
        office: office_for_headers(header.as_ref(), wmo_header.as_ref()),
        header,
        wmo_header,
        bbb_kind,
        body: None,
        parsed: Some(ProductArtifact::Taf(bulletin)),
        issues,
    })
}

/// Attach the source header to the parsed table or aviation guidance.
pub(super) fn assemble_weather_table(
    candidate: WeatherTableCandidate,
    filename: &str,
) -> ProductEnrichment {
    let WeatherTableCandidate {
        family,
        header,
        pil,
        title,
        bbb_kind,
        body_request,
        parsed,
        issues,
    } = candidate;
    assemble_specialized_enrichment(SpecializedAssemblyInput {
        source: ProductEnrichmentSource::TextHeader,
        family,
        title,
        filename: filename.to_string(),
        pil,
        header: Some(header),
        wmo_header: None,
        bbb_kind,
        body_request,
        issues,
        parsed,
    })
}

/// Assembles a parsed SHEF observation candidate without reparsing it.
pub(super) fn assemble_from_shef(candidate: ShefCandidate, filename: &str) -> ProductEnrichment {
    let ShefCandidate {
        header,
        pil,
        title,
        bbb_kind,
        body_request,
        bulletin,
        issues,
    } = candidate;
    assemble_specialized_enrichment(SpecializedAssemblyInput {
        source: ProductEnrichmentSource::TextHeader,
        family: "shef_bulletin",
        title,
        filename: filename.to_string(),
        pil,
        header: Some(header),
        wmo_header: None,
        bbb_kind,
        body_request,
        issues,
        parsed: ProductArtifact::Shef(bulletin),
    })
}

/// Assemble WMO observations that have no generic text-product body.
pub(super) fn assemble_wmo_observations(
    header: crate::WmoHeader,
    filename: &str,
    family: &'static str,
    title: &'static str,
    artifact: ProductArtifact,
    issues: Vec<crate::ProductParseIssue>,
) -> ProductEnrichment {
    build_enrichment(EnrichmentBase {
        source: ProductEnrichmentSource::WmoBulletin,
        family: Some(family),
        title: Some(title),
        container: container_from_filename(filename),
        pil: None,
        wmo_prefix: None,
        office: wmo_office_entry(&header.cccc).copied(),
        header: None,
        wmo_header: Some(header),
        bbb_kind: None,
        body: None,
        parsed: Some(artifact),
        issues,
    })
}
