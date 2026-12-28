#![allow(missing_docs)]

/// Parse aviation guidance for Alaska.
pub mod aag;
/// Parse paired temperature and humidity observations.
pub mod hrr;
pub use aag::{AagBulletin, AagPeriod};
pub use hrr::{HrrBulletin, HrrStation, HrrTemperatures};
/// Decode regional rainfall totals.
pub mod rainfall;
pub use rainfall::{RainfallAmount, RainfallBulletin, RainfallStation};
/// Decode typed local observation tables.
pub mod local;
pub use local::{
    CoastalObservation, HawaiiWindObservation, HourlyReport, LakeObservation,
    LocalObservationSection, LocalObservations, MarineObservation, MesonetObservation,
    PressureStation, PressureValues, SoilTemperatureObservation, WaterTemperatureObservation,
};
pub mod cf6;
pub mod cli;
pub mod cwa;
pub mod dcp;
pub mod dsm;
pub mod ero;
pub mod fd;
pub mod hml;
pub mod lsr;
pub mod mcd;
pub mod metar;
pub mod mos;
/// Reconstruct directed contours within the outlook domain.
mod outlook_geometry;
pub mod pirep;
/// Decode Atlantic hurricane reconnaissance reports.
pub mod recon;
/// Regional weather roundup observation parser.
pub mod rwr;
pub mod saw;
pub mod sel;
/// Tabular state forecast parser with printed periods and station groups.
pub mod sft;
/// SHEF observation text parser for hydrology and ASOS roundups.
pub mod shef;
pub mod sigmet;
pub mod spc_outlook;
pub mod taf;
/// TAF verification record parser for VFT bulletins.
pub mod vft;
pub mod wwp;

/// Preserves metric visibility and joins whole miles to an adjacent SM fraction.
fn aviation_visibility(token: &str, previous: Option<&str>) -> Option<String> {
    if token == "CAVOK" || (token.len() == 4 && token.bytes().all(|b| b.is_ascii_digit())) {
        return Some(token.to_owned());
    }
    // A separate whole-mile count belongs only to a numeric fraction.
    let miles = token.strip_suffix("SM")?;
    if let Some((numerator, denominator)) = miles.split_once('/')
        && let Some(whole) = previous
        && [whole, numerator, denominator]
            .iter()
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
    {
        return Some(format!("{whole} {token}"));
    }
    Some(token.to_owned())
}

pub use cf6::{Cf6Amount, Cf6Bulletin, Cf6DayRow};
pub use cli::{CliBulletin, CliReport};
pub use cwa::{CwaBulletin, CwaGeometry, CwaGeometryKind};
pub use dcp::DcpBulletin;
pub use dsm::{DsmBulletin, DsmSummary};
pub use ero::{EroBulletin, EroOutlook};
pub use fd::{FdBulletin, FdForecast, FdLevelForecast};
pub use hml::{HmlBulletin, HmlDatum, HmlDocument, HmlSeries};
pub use lsr::{LsrBulletin, LsrReport};
pub use mcd::{McdBulletin, McdCenter, McdMostProbableTags};
pub use metar::{MetarBulletin, MetarReport, MetarReportKind, MetarSkyCondition, MetarWind};
pub use mos::{MosBulletin, MosForecastRow, MosSection};
pub use pirep::{PirepBulletin, PirepKind, PirepReport};
pub use recon::{HdobObservation, HurricaneRecon, ReccoObservation};
pub use rwr::{
    RwrBulletin, RwrMarineObservation, RwrObservation, RwrPrecipitation, RwrSection, RwrWind,
};
pub use saw::{SawAction, SawBulletin};
pub use sel::SelBulletin;
pub use sft::{SftBulletin, SftForecast, SftPeriod, SftSection, SftStation};
pub use shef::{ShefBulletin, ShefFormat, ShefObservation, ShefValue};
pub use sigmet::{SigmetBulletin, SigmetSection};
pub use spc_outlook::{
    SpcOutlookArea, SpcOutlookBulletin, SpcOutlookDay, SpcOutlookFormat, SpcOutlookKind,
};
pub use taf::{
    TafBulletin, TafConditions, TafForecastGroup, TafForecastGroupKind, TafReport, TafSkyCondition,
    TafWind, TafWindShear,
};
pub use vft::{VftBulletin, VftRecord};
pub use wwp::{SpcWatchType, WwpBulletin};
