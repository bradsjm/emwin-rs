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

/// Yield each printed table field and its exclusive right column, preserving blank space.
fn table_fields(line: &str) -> impl Iterator<Item = (&str, usize)> {
    // Separators occupy one byte in these ASCII layouts, including MOS day dividers.
    let mut start = 0;
    line.split([' ', '|', '\t']).filter_map(move |field| {
        // Carry the original column even across consecutive separators.
        let end = start + field.len();
        start = end + 1;
        (!field.is_empty()).then_some((field, end))
    })
}

/// Decode the common METAR and TAF surface wind group into whole knots.
fn aviation_wind(token: &str) -> Option<metar::MetarWind> {
    // One international nautical mile is exactly 1,852 metres.
    let (core, scale) = if let Some(core) = token.strip_suffix("KT") {
        (core, 1.0)
    } else if let Some(core) = token.strip_suffix("MPS") {
        (core, 3600.0 / 1852.0)
    } else {
        (token.strip_suffix("KMH")?, 1000.0 / 1852.0)
    };
    // VRB occupies the same three characters as the numeric bearing.
    let (bearing, speed) = core.split_at_checked(3)?;
    // Reject invalid fields before conversion or rounding.
    let number = |value: &str| {
        value
            .bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| value.parse::<u16>().ok())
            .flatten()
    };
    // Variable wind does not have a reported direction.
    let direction_degrees = if bearing == "VRB" {
        None
    } else {
        Some(number(bearing).filter(|d| *d <= 360)?)
    };
    // Speeds and gusts use two or three digits and share the unit suffix.
    let knots = |value: &str| {
        (2..=3).contains(&value.len()).then_some(())?;
        Some((f64::from(number(value)?) * scale).round() as u16)
    };
    // The gust is optional, but a G marker requires a value.
    let (speed, gust_kt) = match speed.split_once('G') {
        Some((speed, gust)) => (speed, Some(knots(gust)?)),
        None => (speed, None),
    };
    Some(metar::MetarWind {
        direction_degrees,
        speed_kt: knots(speed)?,
        gust_kt,
        is_variable: direction_degrees.is_none(),
    })
}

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
