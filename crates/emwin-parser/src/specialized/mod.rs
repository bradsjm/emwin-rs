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
    CoastGuardReport, CoastalObservation, HawaiiWindObservation, HourlyReport, LakeObservation,
    LocalObservationSection, LocalObservations, MarineObservation, MarineSiteObservation,
    MesonetObservation, PressureStation, PressureValues, SoilTemperatureObservation,
    WaterTemperatureObservation,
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

/// Parse a two-digit unsigned field within inclusive bounds.
fn bounded_digits(value: &str, min: u32, max: u32) -> Option<u32> {
    if value.len() != 2 || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    value
        .parse::<u32>()
        .ok()
        .filter(|number| (min..=max).contains(number))
}

/// Parse a coded DDHH date and hour, allowing hour 24 only at a validity end.
fn parse_day_hour(token: &str, allow_end_hour: bool) -> Option<(u32, u32)> {
    if token.len() != 4 || !token.is_ascii() {
        return None;
    }
    Some((
        bounded_digits(&token[..2], 1, 31)?,
        bounded_digits(&token[2..], 0, if allow_end_hour { 24 } else { 23 })?,
    ))
}

/// Parse a coded DDHHMM time, allowing only a final 24:00 when requested.
fn parse_day_hour_minute(token: &str, allow_end_hour: bool) -> Option<(u32, u32, u32)> {
    if token.len() != 6 {
        return None;
    }
    // The leading day has its own bounds, independent of the clock.
    let (day, time) = token.split_at_checked(2)?;
    // Reject invalid minute fields even at the 24:00 boundary.
    let (hour, minute) = parse_hour_minute(time, allow_end_hour)?;
    Some((bounded_digits(day, 1, 31)?, hour, minute))
}

/// Parse a coded HHMM clock time, allowing 24:00 only for an end boundary.
fn parse_hour_minute(token: &str, allow_end_hour: bool) -> Option<(u32, u32)> {
    if token.len() != 4 || !token.is_ascii() {
        return None;
    }
    Some((
        bounded_digits(&token[..2], 0, if allow_end_hour { 24 } else { 23 })?,
        bounded_digits(&token[2..], 0, 59)?,
    ))
    .filter(|(hour, minute)| *hour < 24 || *minute == 0)
}

/// Parse a legacy HHhh validity pair with hour 24 only at the end.
fn parse_hour_pair(token: &str) -> Option<(u32, u32)> {
    if token.len() != 4 || !token.is_ascii() {
        return None;
    }
    Some((
        bounded_digits(&token[..2], 0, 23)?,
        bounded_digits(&token[2..], 0, 24)?,
    ))
}

/// Require nonempty ASCII digits for a visibility component.
fn ascii_digits(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit())
}

/// Parse statute-mile digits and fractions while rejecting malformed tokens.
fn valid_sm_value(value: &str) -> Option<bool> {
    // Strip an optional less-than or greater-than prefix.
    let core = value.strip_prefix(['P', 'M', '<', '>']).unwrap_or(value);
    // Fractions need two digit groups and a nonzero denominator.
    if let Some((numerator, denominator)) = core.split_once('/') {
        return (ascii_digits(numerator)
            && ascii_digits(denominator)
            && denominator.bytes().any(|b| b != b'0'))
        .then_some(true);
    }
    ascii_digits(core).then_some(false)
}

/// Preserves valid metric visibility and joins whole miles to an adjacent SM fraction.
fn aviation_visibility(token: &str, previous: Option<&str>) -> Option<String> {
    if token == "CAVOK" || (token.len() == 4 && token.bytes().all(|b| b.is_ascii_digit())) {
        return Some(token.to_owned());
    }
    // Validate the SM suffix before accepting a fractional token.
    let miles = token.strip_suffix("SM")?;
    if miles.is_empty() {
        return previous
            .filter(|n| ascii_digits(n) && n.len() <= 2)
            .map(|n| format!("{n} SM"));
    }
    // Only a valid numeric fraction can join a preceding whole mile.
    let is_fraction = valid_sm_value(miles)?;
    // Prefixed values such as P6SM or M1/4SM are complete by themselves.
    let prefixed = miles.starts_with(['P', 'M', '<', '>']);
    // A separate whole-mile count belongs only to an unprefixed fraction.
    if is_fraction
        && !prefixed
        && let Some(whole) = previous
        && ascii_digits(whole)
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
