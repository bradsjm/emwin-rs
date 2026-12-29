//! Parse and enrich EMWIN text products.
//!
//! `emwin-parser` turns raw bulletin bytes into structured headers, body features, and catalog
//! lookups used elsewhere in the workspace. The crate prefers explicit parsing steps and borrowed
//! views internally so higher-level code can opt into owned data only at stable API boundaries.
//!
//! # Features
//!
//! - **Generic parsing**: VTEC, UGC, HVTEC, LAT...LON polygons, TIME...MOT...LOC
//! - **Specialized parsers**: METAR, TAF, SIGMET, PIREP, FD, and more
//! - **Catalog lookups**: Text product metadata, WMO offices, UGC locations, NWSLID sites
//! - **Issue tracking**: Non-fatal parse problems collected alongside successful parses
//!
//! # Example
//!
//! Enrich a text product to extract headers and body features:
//!
//! ```
//! use emwin_parser::enrich_product;
//!
//! let enrichment = enrich_product(
//!     "AFDBOX.TXT",
//!     b"000 \nFTUS41 KBOX 070303\nAFDBOX\nZone Forecast Product\nMassachusetts\nBox 123 456",
//! );
//!
//! assert_eq!(enrichment.pil.as_deref(), Some("AFD"));
//! assert_eq!(enrichment.office.as_ref().map(|o| o.code), Some("BOX"));
//! assert_eq!(enrichment.title, Some("Area Forecast Discussion"));
//! ```

#![deny(missing_docs)]

mod body;
mod data;
mod enrichment;
mod enrichment_artifact;
mod geo;
mod header;
mod issue;
mod pipeline;
mod projection;
mod quality;
mod specialized;
mod time;

pub use body::{
    BodyExtractorId, CapAreaMetadata, CapInfoMetadata, CapMetadata, Cyclone, GenericBody,
    HvtecCause, HvtecCode, HvtecRecord, HvtecSeverity, LatLonPolygon, ProductBody, RecordRainfall,
    TimeMotLocEntry, UgcArea, UgcClass, UgcCode, UgcSection, VtecCode, VtecEventBody,
    VtecEventSegment, WindHailEntry, WindHailKind, WindHailThreat, enrich_body, parse_hvtec_codes,
    parse_hvtec_codes_with_issues, parse_latlon_polygons, parse_latlon_polygons_with_issues,
    parse_time_mot_loc_entries, parse_time_mot_loc_entries_with_issues, parse_ugc_sections,
    parse_ugc_sections_with_issues, parse_vtec_codes, parse_vtec_codes_with_issues,
    parse_wind_hail_entries, parse_wind_hail_entries_with_issues,
};
pub use data::{
    NWSLID_ENTRY_COUNT, NWSLID_GENERATED_AT_UTC, NwslidEntry, TEXT_PRODUCT_ENTRY_COUNT,
    TEXT_PRODUCT_GENERATED_AT_UTC, TextProductBodyBehavior, TextProductCatalogEntry,
    TextProductRouting, UGC_COUNTY_ENTRY_COUNT, UGC_COUNTY_SOURCE_PATH, UGC_GENERATED_AT_UTC,
    UGC_ZONE_ENTRY_COUNT, UGC_ZONE_SOURCE_PATH, UgcLocationEntry, WMO_OFFICE_ENTRY_COUNT,
    WMO_OFFICE_GENERATED_AT_UTC, WMO_OFFICE_SOURCE_PATH, WmoOfficeEntry, nwslid_entry,
    pil_description, text_product_catalog_entry, ugc_county_entry, ugc_zone_entry,
    wmo_office_entry, wmo_prefix_for_pil,
};
pub use enrichment::{
    ProductArtifact, ProductEnrichment, ProductEnrichmentSource, enrich_product, enrich_product_at,
    vtec_segment_texts_at,
};
pub use geo::{
    GeoBounds, GeoPoint, bounds_contains, distance_miles, point_in_polygon, polygon_bounds,
};
pub use header::{
    BbbKind, ParserError, TextProductEnrichment, TextProductHeader, WmoHeader, enrich_header,
    parse_text_product,
};
pub use issue::ProductParseIssue;
pub use projection::{
    ProductArtifactDetailV2, ProductDetailV2, ProductHeaderV2, ProductOfficeV2,
    ProductSummaryFacetsV2, ProductSummaryIssuesV2, ProductSummaryKeysV2, ProductSummaryV2,
    detail_product_v2, summarize_product_v2,
};
pub use quality::{
    ExtractionMetrics, ExtractionOutcome, ExtractionQuality, FamilyExtractionMetrics,
};
pub use specialized::{
    AagBulletin, AagPeriod, Cf6Amount, Cf6Bulletin, Cf6DayRow, CliBulletin, CliReport,
    CoastGuardReport, CoastalObservation, CwaBulletin, CwaGeometry, CwaGeometryKind, DcpBulletin,
    DsmBulletin, DsmSummary, EroBulletin, EroOutlook, FdBulletin, FdForecast, FdLevelForecast,
    HawaiiWindObservation, HdobObservation, HmlBulletin, HmlDatum, HmlDocument, HmlSeries,
    HourlyReport, HrrBulletin, HrrStation, HrrTemperatures, HurricaneRecon, LakeObservation,
    LocalObservationSection, LocalObservations, LsrBulletin, LsrReport, MarineObservation,
    MarineSiteObservation, McdBulletin, McdCenter, McdMostProbableTags, MesonetObservation,
    MetarBulletin, MetarReport, MetarReportKind, MetarSkyCondition, MetarWind, MosBulletin,
    MosForecastRow, MosSection, PirepBulletin, PirepKind, PirepReport, PressureStation,
    PressureValues, RainfallAmount, RainfallBulletin, RainfallStation, ReccoObservation,
    RwrBulletin, RwrMarineObservation, RwrObservation, RwrPrecipitation, RwrSection, RwrWind,
    SawAction, SawBulletin, SelBulletin, SftBulletin, SftForecast, SftPeriod, SftSection,
    SftStation, ShefBulletin, ShefFormat, ShefObservation, ShefValue, SigmetBulletin,
    SigmetSection, SoilTemperatureObservation, SpcOutlookArea, SpcOutlookBulletin, SpcOutlookDay,
    SpcOutlookFormat, SpcOutlookKind, SpcWatchType, TafBulletin, TafConditions, TafForecastGroup,
    TafForecastGroupKind, TafReport, TafSkyCondition, TafWind, TafWindShear, VftBulletin,
    VftRecord, WaterTemperatureObservation, WwpBulletin,
};
