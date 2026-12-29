//! CAP XML body projection into existing generic body shapes.

use crate::body::WindHailThreat;
use crate::body::enrich::{
    BodyExtractionOutcome, BodyExtractionPlan, BodyExtractorId, GenericBody, ProductBody,
};
use crate::body::support::ascii_find_case_insensitive;
use crate::body::vtec_events::{VtecEventBody, VtecEventSegment, validate_vtec_event_segments};
use crate::body::wind_hail::parse_numeric_value;
use crate::{
    LatLonPolygon, ProductParseIssue, TimeMotLocEntry, UgcClass, UgcCode, UgcSection, VtecCode,
    WindHailEntry, WindHailKind, parse_vtec_codes_with_issues,
};
use chrono::{DateTime, Utc};
use quick_xml::de::from_str;
use serde::Deserialize;

/// Retained CAP alert envelope metadata for projected bodies.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize)]
pub struct CapMetadata {
    /// CAP alert identifier from the XML envelope.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub identifier: Option<String>,
    /// CAP sender address from the XML envelope.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sender: Option<String>,
    /// CAP sent timestamp preserved from the XML envelope.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sent: Option<String>,
    /// CAP status such as `Actual`, `Test`, or `Exercise`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    /// CAP message type such as `Alert`, `Update`, or `Cancel`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub msg_type: Option<String>,
    /// CAP scope such as `Public` or `Restricted`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    /// CAP references split into individual source reference entries.
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub references: Vec<String>,
    /// Retained CAP info blocks with area-to-segment links.
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub infos: Vec<CapInfoMetadata>,
}

impl CapMetadata {
    /// Reports whether the CAP envelope status is `Test`.
    pub fn is_test(&self) -> bool {
        self.status
            .as_deref()
            .is_some_and(|status| status.eq_ignore_ascii_case("Test"))
    }
}

/// Retained CAP info-block metadata with links to projected areas.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize)]
pub struct CapInfoMetadata {
    /// CAP info event name when present.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event: Option<String>,
    /// CAP info effective timestamp when present.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effective: Option<String>,
    /// CAP info onset timestamp when present.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub onset: Option<String>,
    /// CAP info expiration timestamp when present.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires: Option<String>,
    /// Retained CAP areas in source order.
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub areas: Vec<CapAreaMetadata>,
}

/// Retained CAP area metadata with the projected VTEC segment link when present.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize)]
pub struct CapAreaMetadata {
    /// Zero-based source info-block index.
    pub info_index: usize,
    /// Zero-based area index within the source info block.
    pub area_index: usize,
    /// CAP area description when present.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Projected VTEC segment index when this area became a segment.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub segment_index: Option<usize>,
}

#[derive(Debug, Default)]
struct CapAlert {
    identifier: Option<String>,
    sender: Option<String>,
    sent: Option<String>,
    status: Option<String>,
    msg_type: Option<String>,
    scope: Option<String>,
    references: Vec<String>,
    infos: Vec<CapInfo>,
}

#[derive(Debug, Deserialize)]
struct CapAlertXml {
    #[serde(default)]
    identifier: Option<String>,
    #[serde(default)]
    sender: Option<String>,
    #[serde(default)]
    sent: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default, rename = "msgType")]
    msg_type: Option<String>,
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    references: Option<String>,
    #[serde(rename = "info", default)]
    infos: Vec<CapInfoXml>,
}

#[derive(Debug, Deserialize)]
struct CapInfoXml {
    #[serde(default)]
    event: Option<String>,
    #[serde(default)]
    effective: Option<String>,
    #[serde(default)]
    onset: Option<String>,
    #[serde(default)]
    expires: Option<String>,
    #[serde(rename = "parameter", default)]
    parameters: Vec<CapValuePairXml>,
    #[serde(rename = "area", default)]
    areas: Vec<CapAreaXml>,
}

#[derive(Debug, Default, Clone)]
struct CapInfo {
    event: Option<String>,
    effective: Option<String>,
    onset: Option<String>,
    expires_raw: Option<String>,
    expires: Option<DateTime<Utc>>,
    parameters: Vec<CapValuePair>,
    areas: Vec<CapArea>,
}

#[derive(Debug, Default, Clone)]
struct CapArea {
    description: Option<String>,
    polygon: Option<String>,
    geocodes: Vec<CapValuePair>,
}

#[derive(Debug, Deserialize)]
struct CapAreaXml {
    #[serde(default, rename = "areaDesc")]
    description: Option<String>,
    #[serde(default)]
    polygon: Option<String>,
    #[serde(rename = "geocode", default)]
    geocodes: Vec<CapValuePairXml>,
}

#[derive(Debug, Default, Clone)]
struct CapValuePair {
    name: String,
    value: String,
}

#[derive(Debug, Deserialize)]
struct CapValuePairXml {
    #[serde(rename = "valueName")]
    name: String,
    value: String,
}

pub(crate) fn parse_cap_body_with_issues(
    text: &str,
    plan: &BodyExtractionPlan,
) -> BodyExtractionOutcome {
    let Some(xml) = extract_cap_xml(text) else {
        return BodyExtractionOutcome {
            body: None,
            issues: vec![ProductParseIssue::new(
                "cap_parse",
                "missing_cap_xml",
                "could not locate CAP XML payload in the body text",
                None,
            )],
        };
    };

    let alert = match parse_cap_alert(&xml) {
        Ok(alert) => alert,
        Err(issue) => {
            return BodyExtractionOutcome {
                body: None,
                issues: vec![issue],
            };
        }
    };

    project_cap_alert(alert, plan)
}

fn extract_cap_xml(text: &str) -> Option<String> {
    let end = text.rfind("</alert>")?;
    let xml_start = ascii_find_case_insensitive(text, "<?xml").filter(|start| *start < end);
    let alert_start = ascii_find_case_insensitive(text, "<alert").filter(|start| *start < end);
    let start = match (xml_start, alert_start) {
        (Some(xml), Some(alert)) => xml.min(alert),
        (Some(xml), None) => xml,
        (None, Some(alert)) => alert,
        (None, None) => return None,
    };
    Some(text[start..end + "</alert>".len()].trim().to_string())
}

/// Trims an optional XML element and drops empty values.
fn trimmed_element(value: Option<String>) -> Option<String> {
    value.and_then(|value| {
        let trimmed = value.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    })
}

fn parse_cap_alert(xml: &str) -> Result<CapAlert, ProductParseIssue> {
    let alert_xml: CapAlertXml = from_str(xml).map_err(|error| {
        ProductParseIssue::new(
            "cap_parse",
            "invalid_cap_xml",
            format!("could not parse CAP XML payload: {error}"),
            None,
        )
    })?;

    let alert = CapAlert {
        identifier: trimmed_element(alert_xml.identifier),
        sender: trimmed_element(alert_xml.sender),
        sent: trimmed_element(alert_xml.sent),
        status: trimmed_element(alert_xml.status),
        msg_type: trimmed_element(alert_xml.msg_type),
        scope: trimmed_element(alert_xml.scope),
        references: alert_xml
            .references
            .map(|references| references.split_whitespace().map(str::to_string).collect())
            .unwrap_or_default(),
        infos: alert_xml
            .infos
            .into_iter()
            .map(|info| {
                let expires_raw = trimmed_element(info.expires);
                CapInfo {
                    event: trimmed_element(info.event),
                    effective: trimmed_element(info.effective),
                    onset: trimmed_element(info.onset),
                    expires: expires_raw.as_deref().and_then(parse_cap_time),
                    expires_raw,
                    parameters: info
                        .parameters
                        .into_iter()
                        .map(|pair| CapValuePair {
                            name: pair.name,
                            value: pair.value,
                        })
                        .collect(),
                    areas: info
                        .areas
                        .into_iter()
                        .map(|area| CapArea {
                            description: trimmed_element(area.description),
                            polygon: trimmed_element(area.polygon),
                            geocodes: area
                                .geocodes
                                .into_iter()
                                .map(|pair| CapValuePair {
                                    name: pair.name,
                                    value: pair.value,
                                })
                                .collect(),
                        })
                        .collect(),
                }
            })
            .collect(),
    };

    if alert.infos.is_empty() {
        return Err(ProductParseIssue::new(
            "cap_parse",
            "missing_cap_info",
            "CAP XML did not contain any info blocks",
            None,
        ));
    }

    Ok(alert)
}

fn project_cap_alert(alert: CapAlert, plan: &BodyExtractionPlan) -> BodyExtractionOutcome {
    let mut issues = Vec::new();
    let mut vtec_segments = Vec::new();
    let mut generic = GenericBody::default();
    let CapAlert {
        identifier,
        sender,
        sent,
        status,
        msg_type,
        scope,
        references,
        infos,
    } = alert;
    let mut metadata = CapMetadata {
        identifier,
        sender,
        sent,
        status,
        msg_type,
        scope,
        references,
        infos: Vec::new(),
    };

    for (info_index, info) in infos.into_iter().enumerate() {
        let mut info_metadata = CapInfoMetadata {
            event: info.event.clone(),
            effective: info.effective.clone(),
            onset: info.onset.clone(),
            expires: info.expires_raw.clone(),
            areas: Vec::new(),
        };
        let vtec_codes = project_vtec(&info, &mut issues);
        let time_mot_loc = project_time_mot_loc(&info, &mut issues);
        let wind_hail = project_wind_hail(&info, &mut issues);
        let expires = preferred_expiry(&info);

        let areas = if info.areas.is_empty() {
            vec![CapArea::default()]
        } else {
            info.areas
        };

        for (area_index, area) in areas.into_iter().enumerate() {
            let description = area.description.clone();
            // Fire weather uses a distinct zone map within each CAP information block.
            let ugc_sections = project_ugc(
                &area,
                expires,
                vtec_codes.iter().any(|c| c.phenomena == "FW"),
                &mut issues,
            );
            let polygons = project_polygons(&area, &mut issues);
            let mut segment_index = None;

            if !vtec_codes.is_empty() && plan.extractors.contains(&BodyExtractorId::VtecEvents) {
                let next_segment_index = vtec_segments.len();
                segment_index = Some(next_segment_index);
                vtec_segments.push(VtecEventSegment {
                    segment_index: next_segment_index,
                    vtec: vtec_codes.clone(),
                    ugc_sections,
                    hvtec: Vec::new(),
                    polygons,
                    time_mot_loc: time_mot_loc.clone(),
                    wind_hail: wind_hail.clone(),
                });
                info_metadata.areas.push(CapAreaMetadata {
                    info_index,
                    area_index,
                    description,
                    segment_index,
                });
                continue;
            }

            if !ugc_sections.is_empty() && plan.extractors.contains(&BodyExtractorId::Ugc) {
                generic
                    .ugc
                    .get_or_insert_with(Vec::new)
                    .extend(ugc_sections);
            }
            if !polygons.is_empty() && plan.extractors.contains(&BodyExtractorId::LatLon) {
                generic.latlon.get_or_insert_with(Vec::new).extend(polygons);
            }
            if !time_mot_loc.is_empty() && plan.extractors.contains(&BodyExtractorId::TimeMotLoc) {
                generic
                    .time_mot_loc
                    .get_or_insert_with(Vec::new)
                    .extend(time_mot_loc.clone());
            }
            if !wind_hail.is_empty() && plan.extractors.contains(&BodyExtractorId::WindHail) {
                generic
                    .wind_hail
                    .get_or_insert_with(Vec::new)
                    .extend(wind_hail.clone());
            }
            info_metadata.areas.push(CapAreaMetadata {
                info_index,
                area_index,
                description,
                segment_index,
            });
        }
        metadata.infos.push(info_metadata);
    }

    let generic_has_content = generic.ugc.is_some()
        || generic.latlon.is_some()
        || generic.time_mot_loc.is_some()
        || generic.wind_hail.is_some();

    let body = if !vtec_segments.is_empty() {
        if generic_has_content {
            issues.push(ProductParseIssue::new(
                "cap_parse",
                "cap_mixed_projection_omitted",
                "CAP payload contained both VTEC and non-VTEC projected content; non-VTEC generic content was omitted to preserve the existing body contract",
                None,
            ));
        }
        issues.extend(validate_vtec_event_segments(&vtec_segments));
        Some(ProductBody::VtecEvent(VtecEventBody {
            segments: vtec_segments,
            cyclone: None,
            cap: Some(metadata),
        }))
    } else {
        generic.cap = Some(metadata);
        Some(ProductBody::Generic(generic))
    };

    BodyExtractionOutcome { body, issues }
}

fn preferred_expiry(info: &CapInfo) -> Option<DateTime<Utc>> {
    parameter_value(info, "eventEndingTime")
        .and_then(parse_cap_time)
        .or(info.expires)
}

fn project_vtec(info: &CapInfo, issues: &mut Vec<ProductParseIssue>) -> Vec<VtecCode> {
    let mut codes = Vec::new();
    for pair in info.parameters.iter().filter(|pair| pair.name == "VTEC") {
        let (mut parsed, mut parse_issues) = parse_vtec_codes_with_issues(&pair.value);
        codes.append(&mut parsed);
        issues.append(&mut parse_issues);
    }
    codes
}

/// Project source geocodes with their information block's zone policy.
fn project_ugc(
    area: &CapArea,
    expires: Option<DateTime<Utc>>,
    fire_weather: bool,
    issues: &mut Vec<ProductParseIssue>,
) -> Vec<UgcSection> {
    let Some(expires) = expires else {
        if area.geocodes.iter().any(|pair| pair.name == "UGC") {
            issues.push(ProductParseIssue::new(
                "ugc_parse",
                "missing_reference_time",
                "CAP UGC codes require a valid expiration time.",
                None,
            ));
        }
        return Vec::new();
    };

    let mut codes = Vec::new();
    for value in area
        .geocodes
        .iter()
        .filter(|pair| pair.name == "UGC")
        .map(|pair| pair.value.trim())
    {
        match parse_cap_ugc_code(value) {
            Some(code) => codes.push(code),
            None => issues.push(ProductParseIssue::new(
                "ugc_parse",
                "invalid_ugc_codes",
                format!("could not parse CAP UGC value `{value}`"),
                Some(value.to_string()),
            )),
        }
    }

    if codes.is_empty() {
        Vec::new()
    } else {
        vec![UgcSection::from_codes(codes, expires, fire_weather)]
    }
}

fn parse_cap_ugc_code(value: &str) -> Option<UgcCode> {
    let characters: Vec<char> = value.chars().collect();
    if characters.len() != 6
        || !characters[0].is_ascii_uppercase()
        || !characters[1].is_ascii_uppercase()
        || !characters[3..]
            .iter()
            .all(|character| character.is_ascii_digit())
    {
        return None;
    }

    let geoclass = UgcClass::from_char(characters[2]);
    if geoclass == UgcClass::Unknown {
        return None;
    }
    let state: String = characters[..2].iter().collect();
    let number: u16 = characters[3..].iter().collect::<String>().parse().ok()?;
    Some(UgcCode {
        state,
        geoclass,
        number,
    })
}

fn project_polygons(area: &CapArea, issues: &mut Vec<ProductParseIssue>) -> Vec<LatLonPolygon> {
    let Some(raw) = area.polygon.as_deref() else {
        return Vec::new();
    };
    let mut points = Vec::new();
    for token in raw.split_whitespace() {
        let Some((lat, lon)) = token.split_once(',') else {
            issues.push(ProductParseIssue::new(
                "latlon_parse",
                "invalid_latlon_coordinate_format",
                format!("could not parse CAP polygon coordinate `{token}`"),
                Some(raw.to_string()),
            ));
            return Vec::new();
        };
        let Some(lat) = lat.trim().parse::<f64>().ok() else {
            issues.push(ProductParseIssue::new(
                "latlon_parse",
                "invalid_latlon_latitude",
                format!("could not parse CAP polygon latitude `{lat}`"),
                Some(raw.to_string()),
            ));
            return Vec::new();
        };
        let Some(lon) = lon.trim().parse::<f64>().ok() else {
            issues.push(ProductParseIssue::new(
                "latlon_parse",
                "invalid_latlon_longitude",
                format!("could not parse CAP polygon longitude `{lon}`"),
                Some(raw.to_string()),
            ));
            return Vec::new();
        };
        points.push((lat, lon));
    }
    match LatLonPolygon::from_points(points) {
        Ok(polygon) => vec![polygon],
        Err(issue) => {
            issues.push(issue);
            Vec::new()
        }
    }
}

fn project_time_mot_loc(
    info: &CapInfo,
    issues: &mut Vec<ProductParseIssue>,
) -> Vec<TimeMotLocEntry> {
    let Some(raw) = parameter_value(info, "eventMotionDescription") else {
        return Vec::new();
    };
    match parse_cap_event_motion(raw) {
        Ok(entry) => vec![entry],
        Err(issue) => {
            issues.push(issue);
            Vec::new()
        }
    }
}

fn parse_cap_event_motion(raw: &str) -> Result<TimeMotLocEntry, ProductParseIssue> {
    let tokens: Vec<&str> = raw.split("...").collect();
    if tokens.len() < 5 {
        return Err(ProductParseIssue::new(
            "time_mot_loc_parse",
            "invalid_time_mot_loc_format",
            format!("could not parse CAP eventMotionDescription `{raw}`"),
            Some(raw.to_string()),
        ));
    }

    let time_utc = parse_cap_time(tokens[0]).ok_or_else(|| {
        ProductParseIssue::new(
            "time_mot_loc_parse",
            "invalid_time_mot_loc_time",
            format!("could not parse CAP event motion time from `{raw}`"),
            Some(raw.to_string()),
        )
    })?;
    let direction_degrees = tokens[2]
        .strip_suffix("DEG")
        .and_then(|value| value.parse::<u16>().ok())
        .ok_or_else(|| {
            ProductParseIssue::new(
                "time_mot_loc_parse",
                "invalid_time_mot_loc_direction",
                format!("could not parse CAP event motion direction from `{raw}`"),
                Some(raw.to_string()),
            )
        })?;
    let speed_kt = tokens[3]
        .strip_suffix("KT")
        .and_then(|value| value.parse::<u16>().ok())
        .ok_or_else(|| {
            ProductParseIssue::new(
                "time_mot_loc_parse",
                "invalid_time_mot_loc_speed",
                format!("could not parse CAP event motion speed from `{raw}`"),
                Some(raw.to_string()),
            )
        })?;

    let mut points = Vec::new();
    for token in tokens[4].split_whitespace() {
        let Some((lat, lon)) = token.split_once(',') else {
            return Err(ProductParseIssue::new(
                "time_mot_loc_parse",
                "invalid_time_mot_loc_coordinate_count",
                format!("could not parse CAP event motion coordinate `{token}`"),
                Some(raw.to_string()),
            ));
        };
        let Some(lat) = lat.parse::<f64>().ok() else {
            return Err(ProductParseIssue::new(
                "time_mot_loc_parse",
                "invalid_time_mot_loc_latitude",
                format!("could not parse CAP event motion latitude `{lat}`"),
                Some(raw.to_string()),
            ));
        };
        let Some(lon) = lon.parse::<f64>().ok() else {
            return Err(ProductParseIssue::new(
                "time_mot_loc_parse",
                "invalid_time_mot_loc_longitude",
                format!("could not parse CAP event motion longitude `{lon}`"),
                Some(raw.to_string()),
            ));
        };
        points.push((lat, lon));
    }

    Ok(TimeMotLocEntry::from_parts(
        time_utc,
        direction_degrees,
        speed_kt,
        points,
    ))
}

fn project_wind_hail(info: &CapInfo, issues: &mut Vec<ProductParseIssue>) -> Vec<WindHailEntry> {
    let mut entries = Vec::new();

    if let Some(value) = parameter_value(info, "windThreat") {
        entries.push(WindHailEntry::new(
            WindHailKind::WindThreat,
            None,
            None,
            None,
            WindHailThreat::from_label(value),
        ));
    }
    if let Some(value) = parameter_value(info, "maxWindGust") {
        match parse_numeric_value(
            value,
            WindHailKind::MaxWindGust,
            &["MPH", "KT", "KTS", "KN", "KNOT", "KNOTS"],
            Some("MPH"),
            "invalid_wind_hail_wind_value",
            value,
        ) {
            Ok(entry) => entries.push(entry),
            Err(issue) => issues.push(issue),
        }
    }
    if let Some(value) = parameter_value(info, "hailThreat") {
        entries.push(WindHailEntry::new(
            WindHailKind::HailThreat,
            None,
            None,
            None,
            WindHailThreat::from_label(value),
        ));
    }
    if let Some(value) = parameter_value(info, "maxHailSize") {
        match parse_numeric_value(
            value,
            WindHailKind::MaxHailSize,
            &["IN", "INCH", "INCHES"],
            Some("IN"),
            "invalid_wind_hail_hail_value",
            value,
        ) {
            Ok(entry) => entries.push(entry),
            Err(issue) => issues.push(issue),
        }
    }

    entries
}

fn parameter_value<'a>(info: &'a CapInfo, name: &str) -> Option<&'a str> {
    info.parameters
        .iter()
        .find(|pair| pair.name == name)
        .map(|pair| pair.value.as_str())
}

fn parse_cap_time(value: &str) -> Option<DateTime<Utc>> {
    chrono::DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|value| value.with_timezone(&Utc))
}

#[cfg(test)]
mod tests {
    use chrono::Utc;

    use super::{parse_cap_body_with_issues, parse_cap_event_motion};
    use crate::body::{BodyExtractorId, WindHailKind, WindHailThreat};

    const FULL_PLAN: &[BodyExtractorId] = &[
        BodyExtractorId::VtecEvents,
        BodyExtractorId::Ugc,
        BodyExtractorId::LatLon,
        BodyExtractorId::TimeMotLoc,
        BodyExtractorId::WindHail,
    ];

    const CAP_WARNING: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<alert xmlns="urn:oasis:names:tc:emergency:cap:1.2">
    <info>
        <expires>2026-03-15T22:00:00-05:00</expires>
        <parameter><valueName>eventMotionDescription</valueName><value>2026-03-16T02:03:00-00:00...storm...264DEG...59KT...37.02,-87.86 36.66,-87.83</value></parameter>
        <parameter><valueName>windThreat</valueName><value>RADAR INDICATED</value></parameter>
        <parameter><valueName>maxWindGust</valueName><value>60 MPH</value></parameter>
        <parameter><valueName>hailThreat</valueName><value>RADAR INDICATED</value></parameter>
        <parameter><valueName>maxHailSize</valueName><value>0.75</value></parameter>
        <parameter><valueName>VTEC</valueName><value>/O.NEW.KPAH.SV.W.0040.260316T0203Z-260316T0300Z/</value></parameter>
        <parameter><valueName>eventEndingTime</valueName><value>2026-03-15T22:00:00-05:00</value></parameter>
        <area>
            <polygon>36.64,-87.06 36.63,-87.85 36.94,-87.91 36.97,-87.77 36.99,-87.75 37.21,-87.04 36.64,-87.06</polygon>
            <geocode><valueName>UGC</valueName><value>KYC047</value></geocode>
            <geocode><valueName>UGC</valueName><value>KYC177</value></geocode>
            <geocode><valueName>UGC</valueName><value>KYC219</value></geocode>
            <geocode><valueName>UGC</valueName><value>KYC221</value></geocode>
        </area>
    </info>
</alert>"#;

    const CAP_KEEPALIVE: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<alert xmlns="urn:oasis:names:tc:emergency:cap:1.2">
    <identifier>urn:oid:2.49.0.1.840.0-KEEPALIVE-1</identifier>
    <sender>w-nws.webmaster@noaa.gov</sender>
    <sent>2026-03-16T01:57:42-00:00</sent>
    <status>Test</status>
    <msgType>Alert</msgType>
    <scope>Public</scope>
    <info>
        <expires>2026-03-16T02:07:42-00:00</expires>
        <area>
            <geocode><valueName>UGC</valueName><value>MDC031</value></geocode>
        </area>
    </info>
</alert>"#;

    const CAP_TEST_MULTI_AREA: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<alert xmlns="urn:oasis:names:tc:emergency:cap:1.2">
    <identifier>urn:oid:test-multi-area</identifier>
    <sender>w-nws.webmaster@noaa.gov</sender>
    <sent>2026-03-16T01:57:42-00:00</sent>
    <status>Test</status>
    <msgType>Update</msgType>
    <scope>Public</scope>
    <references>sender1,id1,2026-03-16T00:00:00-00:00 sender2,id2,2026-03-16T01:00:00-00:00</references>
    <info>
        <event>Special Weather Statement</event>
        <effective>2026-03-16T01:57:42-00:00</effective>
        <onset>2026-03-16T02:00:00-00:00</onset>
        <expires>2026-03-16T02:07:42-00:00</expires>
        <parameter><valueName>VTEC</valueName><value>/T.NEW.KPAH.SV.W.0041.260316T0203Z-260316T0300Z/</value></parameter>
        <parameter><valueName>windThreat</valueName><value>OBSERVED</value></parameter>
        <parameter><valueName>maxWindGust</valueName><value>45 KTS</value></parameter>
        <parameter><valueName>hailThreat</valueName><value>RADAR INDICATED</value></parameter>
        <parameter><valueName>maxHailSize</valueName><value>1.00 IN</value></parameter>
        <area>
            <areaDesc>Area One</areaDesc>
            <polygon>36.64,-87.06 36.63,-87.85 36.94,-87.91 36.64,-87.06</polygon>
            <geocode><valueName>UGC</valueName><value>KYC047</value></geocode>
        </area>
        <area>
            <areaDesc>Area Two</areaDesc>
            <polygon>36.64,-87.06 36.63,-87.85 36.94,-87.91 36.64,-87.06</polygon>
            <geocode><valueName>UGC</valueName><value>KYC177</value></geocode>
        </area>
    </info>
</alert>"#;

    const CAP_UNICODE_UGC: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<alert xmlns="urn:oasis:names:tc:emergency:cap:1.2">
    <identifier>urn:oid:unicode-ugc</identifier>
    <status>Actual</status>
    <info>
        <expires>2026-03-16T02:07:42-00:00</expires>
        <parameter><valueName>VTEC</valueName><value>/O.NEW.KPAH.SV.W.0042.260316T0203Z-260316T0300Z/</value></parameter>
        <area>
            <geocode><valueName>UGC</valueName><value>ééé</value></geocode>
        </area>
        <area>
            <geocode><valueName>UGC</valueName><value>KYC047</value></geocode>
        </area>
    </info>
</alert>"#;

    #[test]
    fn fire_alert_uses_fire_metadata_for_transmitted_zones() {
        let xml = CAP_WARNING
            .replace(".SV.W.", ".FW.W.")
            .replace("KYC047", "MEZ101")
            .replace("</alert>", r#"<info>
              <expires>2026-03-16T03:00:00Z</expires>
              <parameter><valueName>VTEC</valueName><value>/O.NEW.KPAH.SV.W.0042.260316T0203Z-260316T0300Z/</value></parameter>
              <area><geocode><valueName>UGC</valueName><value>MEZ101</value></geocode></area>
            </info></alert>"#);
        let plan = crate::body::body_extraction_plan(FULL_PLAN);
        let result = parse_cap_body_with_issues(&xml, &plan);
        let event = result.body.as_ref().unwrap().as_vtec_event().unwrap();
        assert_eq!(
            event.segments[0].ugc_sections[0].zones["ME"][0].name,
            Some("Quebec-Maine Borderlands")
        );
        assert_eq!(event.segments[1].ugc_sections[0].zones["ME"][0].name, None);
        let explicit = crate::parse_ugc_sections("MEF101-161500-", Utc::now());
        assert_eq!(
            explicit[0].fire_zones["ME"][0].name,
            Some("Quebec-Maine Borderlands")
        );
    }

    #[test]
    fn marine_knots_match_the_text_threshold() {
        for unit in ["knots", "KNOT", "kt", "KTS", "kn"] {
            let plan = crate::body::body_extraction_plan(FULL_PLAN);
            let sample = CAP_WARNING.replace("60 MPH", &format!("34 {unit}"));
            let result = parse_cap_body_with_issues(&sample, &plan);
            let body = result.body.unwrap();
            let entries = &body.as_vtec_event().unwrap().segments[0].wind_hail;
            let gust = entries
                .iter()
                .find(|e| e.kind == WindHailKind::MaxWindGust)
                .unwrap();
            assert_eq!(gust.guaranteed_lower_bound(), Some(34.0 * 1.150_779));
        }
    }

    #[test]
    fn hail_upper_limit_is_not_an_observed_minimum() {
        let plan = crate::body::body_extraction_plan(FULL_PLAN);
        for value in ["Up to .75", "UP TO 0.75 inches"] {
            let xml = CAP_WARNING.replace(">0.75<", &format!(">{value}<"));
            let result = parse_cap_body_with_issues(&xml, &plan);
            let hail = result
                .body
                .as_ref()
                .unwrap()
                .as_vtec_event()
                .unwrap()
                .segments[0]
                .wind_hail
                .iter()
                .find(|v| v.kind == WindHailKind::MaxHailSize)
                .unwrap();
            assert_eq!(hail.comparison, Some('≤'));
            assert_eq!(
                hail.units.as_deref(),
                Some(if value.ends_with("inches") {
                    "INCHES"
                } else {
                    "IN"
                })
            );
            assert_eq!(hail.numeric_value, Some(0.75));
            assert_eq!(hail.guaranteed_lower_bound(), None);
        }
    }

    #[test]
    fn cap_ugc_requires_an_explicit_expiration() {
        let plan = crate::body::body_extraction_plan(FULL_PLAN);
        let alert = CAP_WARNING.replace("2026-03-15T22:00:00-05:00", "invalid");
        let result = parse_cap_body_with_issues(&alert, &plan);
        assert!(
            result
                .issues
                .iter()
                .any(|issue| issue.code == "missing_reference_time")
        );
        let body = result.body.unwrap();
        assert!(
            body.as_vtec_event().unwrap().segments[0]
                .ugc_sections
                .is_empty()
        );
    }

    #[test]
    fn cap_warning_projects_to_vtec_body() {
        let plan = crate::body::body_extraction_plan(FULL_PLAN);

        let outcome = parse_cap_body_with_issues(CAP_WARNING, &plan);

        let body = outcome.body.expect("expected body");
        let vtec = body.as_vtec_event().expect("expected vtec body");
        assert_eq!(vtec.segments.len(), 1);
        assert_eq!(vtec.segments[0].vtec.len(), 1);
        assert_eq!(vtec.segments[0].ugc_sections.len(), 1);
        assert_eq!(vtec.segments[0].polygons.len(), 1);
        assert_eq!(vtec.segments[0].time_mot_loc.len(), 1);
        assert_eq!(vtec.segments[0].wind_hail.len(), 4);

        let entries = &vtec.segments[0].wind_hail;
        let wind_threat = entries
            .iter()
            .find(|entry| entry.kind == WindHailKind::WindThreat)
            .expect("expected wind threat");
        assert_eq!(wind_threat.threat, Some(WindHailThreat::RadarIndicated));
        let hail_threat = entries
            .iter()
            .find(|entry| entry.kind == WindHailKind::HailThreat)
            .expect("expected hail threat");
        assert_eq!(hail_threat.threat, Some(WindHailThreat::RadarIndicated));
        let wind_gust = entries
            .iter()
            .find(|entry| entry.kind == WindHailKind::MaxWindGust)
            .expect("expected max wind gust");
        assert_eq!(wind_gust.guaranteed_lower_bound(), Some(60.0));
        let hail_size = entries
            .iter()
            .find(|entry| entry.kind == WindHailKind::MaxHailSize)
            .expect("expected max hail size");
        assert_eq!(hail_size.guaranteed_lower_bound(), Some(0.75));
    }

    #[test]
    fn cap_keepalive_projects_to_generic_body() {
        let plan = crate::body::body_extraction_plan(FULL_PLAN);

        let outcome = parse_cap_body_with_issues(CAP_KEEPALIVE, &plan);

        let body = outcome.body.expect("expected body");
        let generic = body.as_generic().expect("expected generic body");
        assert!(generic.ugc.is_some());
        assert!(generic.latlon.is_none());
        let cap = generic
            .cap
            .as_ref()
            .expect("expected retained CAP metadata");
        assert_eq!(
            cap.identifier.as_deref(),
            Some("urn:oid:2.49.0.1.840.0-KEEPALIVE-1")
        );
        assert_eq!(cap.sender.as_deref(), Some("w-nws.webmaster@noaa.gov"));
        assert_eq!(cap.sent.as_deref(), Some("2026-03-16T01:57:42-00:00"));
        assert_eq!(cap.status.as_deref(), Some("Test"));
        assert!(cap.is_test());
        assert_eq!(cap.msg_type.as_deref(), Some("Alert"));
        assert_eq!(cap.scope.as_deref(), Some("Public"));
    }

    #[test]
    fn cap_test_envelope_and_area_segments_are_retained() {
        let plan = crate::body::body_extraction_plan(FULL_PLAN);

        let outcome = parse_cap_body_with_issues(CAP_TEST_MULTI_AREA, &plan);

        assert!(
            outcome.issues.is_empty(),
            "unexpected issues: {:?}",
            outcome.issues
        );
        let body = outcome.body.expect("expected body");
        let vtec = body.as_vtec_event().expect("expected vtec body");
        assert_eq!(vtec.segments.len(), 2);
        assert_eq!(vtec.segments[0].vtec[0].status, 'T');
        assert_eq!(vtec.segments[0].ugc_sections[0].counties["KY"][0].id, 47);
        assert_eq!(vtec.segments[1].ugc_sections[0].counties["KY"][0].id, 177);

        let entries = &vtec.segments[0].wind_hail;
        assert!(entries.iter().any(|entry| {
            entry.kind == WindHailKind::WindThreat && entry.threat == Some(WindHailThreat::Observed)
        }));
        assert!(entries.iter().any(|entry| {
            entry.kind == WindHailKind::HailThreat
                && entry.threat == Some(WindHailThreat::RadarIndicated)
        }));
        let wind_gust = entries
            .iter()
            .find(|entry| entry.kind == WindHailKind::MaxWindGust)
            .expect("expected max wind gust");
        assert_eq!(wind_gust.guaranteed_lower_bound(), Some(45.0 * 1.150779));
        let hail_size = entries
            .iter()
            .find(|entry| entry.kind == WindHailKind::MaxHailSize)
            .expect("expected max hail size");
        assert_eq!(hail_size.guaranteed_lower_bound(), Some(1.0));

        let cap = vtec.cap.as_ref().expect("expected retained CAP metadata");
        assert_eq!(cap.identifier.as_deref(), Some("urn:oid:test-multi-area"));
        assert_eq!(cap.status.as_deref(), Some("Test"));
        assert_eq!(cap.msg_type.as_deref(), Some("Update"));
        assert_eq!(cap.scope.as_deref(), Some("Public"));
        assert_eq!(cap.sender.as_deref(), Some("w-nws.webmaster@noaa.gov"));
        assert_eq!(cap.sent.as_deref(), Some("2026-03-16T01:57:42-00:00"));
        assert_eq!(
            cap.references,
            vec![
                "sender1,id1,2026-03-16T00:00:00-00:00".to_string(),
                "sender2,id2,2026-03-16T01:00:00-00:00".to_string(),
            ]
        );
        let info = &cap.infos[0];
        assert_eq!(info.event.as_deref(), Some("Special Weather Statement"));
        assert_eq!(info.effective.as_deref(), Some("2026-03-16T01:57:42-00:00"));
        assert_eq!(info.onset.as_deref(), Some("2026-03-16T02:00:00-00:00"));
        assert_eq!(info.expires.as_deref(), Some("2026-03-16T02:07:42-00:00"));
        assert_eq!(info.areas.len(), 2);
        assert_eq!(info.areas[0].info_index, 0);
        assert_eq!(info.areas[0].area_index, 0);
        assert_eq!(info.areas[0].description.as_deref(), Some("Area One"));
        assert_eq!(info.areas[0].segment_index, Some(0));
        assert_eq!(info.areas[1].area_index, 1);
        assert_eq!(info.areas[1].description.as_deref(), Some("Area Two"));
        assert_eq!(info.areas[1].segment_index, Some(1));
    }

    #[test]
    fn cap_unicode_ugc_reports_issue_and_keeps_sibling_area() {
        let plan = crate::body::body_extraction_plan(FULL_PLAN);

        let outcome = parse_cap_body_with_issues(CAP_UNICODE_UGC, &plan);

        assert!(
            outcome
                .issues
                .iter()
                .any(|issue| issue.code == "invalid_ugc_codes")
        );
        let body = outcome.body.expect("expected body");
        let vtec = body.as_vtec_event().expect("expected vtec body");
        assert_eq!(vtec.segments.len(), 2);
        assert!(vtec.segments[0].ugc_sections.is_empty());
        assert_eq!(vtec.segments[1].ugc_sections[0].counties["KY"][0].id, 47);
        let cap = vtec.cap.as_ref().expect("expected retained CAP metadata");
        assert_eq!(cap.infos[0].areas[0].segment_index, Some(0));
        assert_eq!(cap.infos[0].areas[1].segment_index, Some(1));
    }

    #[test]
    fn invalid_event_motion_reports_issue() {
        let raw = "2026-03-16T02:03:00-00:00...storm...BAD...59KT...37.02,-87.86";
        let issue = parse_cap_event_motion(raw).expect_err("expected invalid motion");
        assert_eq!(issue.code, "invalid_time_mot_loc_direction");
    }
}
