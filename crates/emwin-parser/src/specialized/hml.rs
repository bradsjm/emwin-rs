//! Parsing for Hydrological Markup Language products.

use quick_xml::Reader;
use quick_xml::events::Event;
use serde::Serialize;

use crate::ProductParseIssue;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HmlBulletin {
    pub documents: Vec<HmlDocument>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HmlDocument {
    pub station_id: String,
    pub station_name: Option<String>,
    pub originator: Option<String>,
    pub generation_time: Option<String>,
    /// Quality description from the document disclaimers, when present.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quality: Option<String>,
    /// Quality trace category such as `observed`, when present.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quality_trace: Option<String>,
    pub observed: Option<HmlSeries>,
    pub forecast: Option<HmlSeries>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HmlSeries {
    pub issued: Option<String>,
    pub primary_name: Option<String>,
    pub primary_units: Option<String>,
    pub secondary_name: Option<String>,
    pub secondary_units: Option<String>,
    pub rows: Vec<HmlDatum>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HmlDatum {
    pub valid: String,
    pub primary: Option<f64>,
    pub secondary: Option<f64>,
}

/// Parses an HML bulletin and returns diagnostics for rejected documents and rows.
pub(crate) fn parse_hml_bulletin_with_issues(
    text: &str,
) -> Option<(HmlBulletin, Vec<ProductParseIssue>)> {
    // Accepted documents remain available even when other documents fail.
    let mut documents = Vec::new();
    // Diagnostics retain rejected document and row details for callers.
    let mut issues = Vec::new();
    for token in text
        .split("<?xml")
        .skip(1)
        .filter(|chunk| !chunk.trim().is_empty())
    {
        // Restore the declaration removed by the split before XML parsing.
        let xml = format!("<?xml{token}");
        match parse_hml_document(&xml) {
            Ok((doc, row_issues)) => {
                documents.push(doc);
                issues.extend(row_issues);
            }
            Err(issue) => issues.push(issue),
        }
    }
    (!documents.is_empty()).then_some((HmlBulletin { documents }, issues))
}

fn parse_hml_document(
    xml: &str,
) -> Result<(HmlDocument, Vec<ProductParseIssue>), ProductParseIssue> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut buf = Vec::new();
    let mut doc = HmlDocument {
        station_id: String::new(),
        station_name: None,
        originator: None,
        generation_time: None,
        quality: None,
        quality_trace: None,
        observed: None,
        forecast: None,
    };
    // Row diagnostics are retained alongside the accepted document.
    let mut issues = Vec::new();
    // Parser state tracks the active series, element text and datum number.
    let mut current_series: Option<HmlSeries> = None;
    let mut current_tag: Option<String> = None;
    let mut current_valid: Option<String> = None;
    let mut current_primary: Option<String> = None;
    let mut current_secondary: Option<String> = None;
    let mut current_kind: Option<String> = None;
    let mut datum_index = 0_usize;

    loop {
        let event = reader.read_event_into(&mut buf).map_err(|error| {
            hml_document_issue(format!("could not parse HML document: {error}"), xml)
        })?;
        match event {
            Event::Start(event) => {
                let name = String::from_utf8_lossy(event.local_name().as_ref()).to_string();
                match name.as_str() {
                    "site" => {
                        for attr in event.attributes().flatten() {
                            let key = String::from_utf8_lossy(attr.key.as_ref()).to_string();
                            let value = attr
                                .unescape_value()
                                .map_err(|error| {
                                    hml_document_issue(
                                        format!("could not decode HML site attribute: {error}"),
                                        xml,
                                    )
                                })?
                                .to_string();
                            match key.as_str() {
                                "id" => doc.station_id = value,
                                "name" => doc.station_name = Some(value.trim().to_string()),
                                "originator" => doc.originator = Some(value),
                                "generationtime" => doc.generation_time = Some(value),
                                _ => {}
                            }
                        }
                    }
                    "observed" | "forecast" => {
                        current_kind = Some(name.clone());
                        let mut series = HmlSeries {
                            issued: None,
                            primary_name: None,
                            primary_units: None,
                            secondary_name: None,
                            secondary_units: None,
                            rows: Vec::new(),
                        };
                        for attr in event.attributes().flatten() {
                            let key = String::from_utf8_lossy(attr.key.as_ref()).to_string();
                            let value = attr
                                .unescape_value()
                                .map_err(|error| {
                                    hml_document_issue(
                                        format!("could not decode HML series attribute: {error}"),
                                        xml,
                                    )
                                })?
                                .to_string();
                            match key.as_str() {
                                "issued" => series.issued = Some(value),
                                "primaryName" => series.primary_name = Some(value),
                                "primaryUnits" => series.primary_units = Some(value),
                                "secondaryName" => series.secondary_name = Some(value),
                                "secondaryUnits" => series.secondary_units = Some(value),
                                _ => {}
                            }
                        }
                        current_series = Some(series);
                    }
                    "quality" => {
                        for attr in event.attributes().flatten() {
                            let key = String::from_utf8_lossy(attr.key.as_ref()).to_string();
                            let value = attr
                                .unescape_value()
                                .map_err(|error| {
                                    hml_document_issue(
                                        format!("could not decode HML quality attribute: {error}"),
                                        xml,
                                    )
                                })?
                                .to_string();
                            if key == "trace" {
                                doc.quality_trace = Some(value);
                            }
                        }
                        current_tag = Some(name);
                    }
                    "datum" => {
                        current_valid = None;
                        current_primary = None;
                        current_secondary = None;
                        datum_index += 1;
                    }
                    "valid" | "primary" | "secondary" => current_tag = Some(name),
                    _ => {}
                }
            }
            Event::Text(text) => {
                let value = String::from_utf8_lossy(text.as_ref()).to_string();
                match current_tag.as_deref() {
                    Some("quality") => doc.quality = Some(value.trim().to_string()),
                    Some("valid") => {
                        let trimmed = value.trim();
                        if !trimmed.is_empty() {
                            current_valid = Some(trimmed.to_string());
                        }
                    }
                    Some("primary") => current_primary = Some(value),
                    Some("secondary") => current_secondary = Some(value),
                    _ => {}
                }
            }
            Event::End(event) => {
                let name = String::from_utf8_lossy(event.local_name().as_ref()).to_string();
                match name.as_str() {
                    "datum" => {
                        if let Some(series) = current_series.as_mut() {
                            match build_hml_datum(
                                current_valid.take(),
                                current_primary.take(),
                                current_secondary.take(),
                                &doc.station_id,
                                datum_index,
                            ) {
                                Ok(datum) => series.rows.push(datum),
                                Err(issue) => issues.push(issue),
                            }
                        } else {
                            issues.push(ProductParseIssue::new(
                                "hml_parse",
                                "invalid_hml_row",
                                "HML datum row appeared outside an observed or forecast series",
                                Some(format!("station={} row={datum_index}", doc.station_id)),
                            ));
                        }
                        current_tag = None;
                    }
                    "observed" | "forecast" => {
                        let series = current_series.take().ok_or_else(|| {
                            hml_document_issue("HML series ended without a start tag", xml)
                        })?;
                        match current_kind.take().as_deref() {
                            Some("observed") => doc.observed = Some(series),
                            Some("forecast") => doc.forecast = Some(series),
                            _ => {}
                        }
                    }
                    "quality" | "valid" | "primary" | "secondary" => current_tag = None,
                    _ => {}
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }

    if doc.station_id.is_empty() {
        return Err(hml_document_issue("HML document is missing a site id", xml));
    }
    Ok((doc, issues))
}

/// Builds one datum row or reports why its required fields were rejected.
fn build_hml_datum(
    valid: Option<String>,
    primary: Option<String>,
    secondary: Option<String>,
    station: &str,
    row: usize,
) -> Result<HmlDatum, ProductParseIssue> {
    // Every retained row needs an explicit valid instant.
    let Some(valid) = valid.filter(|value| !value.trim().is_empty()) else {
        return Err(hml_row_issue(
            station,
            row,
            None,
            "HML datum row is missing a valid instant",
        ));
    };
    let primary = parse_hml_value(primary.as_deref()).map_err(|_| {
        hml_row_issue(
            station,
            row,
            Some(&valid),
            "HML datum row has an invalid primary value",
        )
    })?;
    let secondary = parse_hml_value(secondary.as_deref()).map_err(|_| {
        hml_row_issue(
            station,
            row,
            Some(&valid),
            "HML datum row has an invalid secondary value",
        )
    })?;
    Ok(HmlDatum {
        valid,
        primary,
        secondary,
    })
}

/// Parses one numeric HML value while preserving missing sentinels as `None`.
fn parse_hml_value(value: Option<&str>) -> Result<Option<f64>, ()> {
    // Missing elements and empty text represent an unavailable value.
    let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    // Account for sentinel values printed with decimal positions.
    let parsed = value.parse::<f64>().map_err(|_| ())?;
    if matches!(parsed, -999.0 | -9999.0) {
        return Ok(None);
    }
    parsed.is_finite().then_some(Some(parsed)).ok_or(())
}

/// Builds a document-level diagnostic with a bounded XML excerpt.
fn hml_document_issue(message: impl Into<String>, xml: &str) -> ProductParseIssue {
    ProductParseIssue::new(
        "hml_parse",
        "invalid_hml_document",
        message,
        Some(source_excerpt(xml)),
    )
}

/// Builds a row-level diagnostic identifying the station, row and instant.
fn hml_row_issue(
    station: &str,
    row: usize,
    valid: Option<&str>,
    message: &'static str,
) -> ProductParseIssue {
    // Keep the source line useful without copying the complete document.
    let line = match valid {
        Some(valid) => format!("station={station} row={row} valid={valid}"),
        None => format!("station={station} row={row}"),
    };
    ProductParseIssue::new("hml_parse", "invalid_hml_row", message, Some(line))
}

/// Keeps a compact excerpt of rejected XML for issue diagnostics.
fn source_excerpt(xml: &str) -> String {
    // Collapse whitespace before truncating to a diagnostic-sized excerpt.
    let compact = xml.split_whitespace().collect::<Vec<_>>().join(" ");
    if compact.len() <= 160 {
        compact
    } else {
        let mut end = 160;
        while !compact.is_char_boundary(end) {
            end -= 1;
        }
        format!("{}…", &compact[..end])
    }
}

#[cfg(test)]
mod tests {
    use super::parse_hml_bulletin_with_issues;

    #[test]
    fn parses_local_hml_document() {
        let text = r#"<?xml version="1.0"?>
<site id="AAMC1" name="ARROYO SECO" originator="MTR" generationtime="2026-03-10T00:02:00Z">
  <observed issued="2026-03-10T00:00:00Z" primaryName="Stage" primaryUnits="FT">
    <datum><valid>2026-03-10T00:00:00Z</valid><primary>2.5</primary></datum>
  </observed>
  <forecast issued="2026-03-10T00:00:00Z" primaryName="Stage" primaryUnits="FT">
    <datum><valid>2026-03-10T06:00:00Z</valid><primary>3.0</primary></datum>
  </forecast>
</site>"#;
        let (bulletin, issues) = parse_hml_bulletin_with_issues(text).expect("hml bulletin");
        assert!(issues.is_empty());
        assert_eq!(bulletin.documents.len(), 1);
        assert_eq!(bulletin.documents[0].station_id, "AAMC1");
        assert!(bulletin.documents[0].observed.is_some());
    }

    #[test]
    fn preserves_quality_units_missing_and_zero_values() {
        let text = r#"<?xml version="1.0"?>
<site id="AAMC1" name="AT Alameda" originator="MTR" generationtime="2026-03-09T23:54:18+00:00">
  <disclaimers><quality trace="observed">not manually quality-controlled</quality></disclaimers>
  <observed primaryName="Tide Height" primaryUnits="ft" secondaryName="Flow" secondaryUnits="kcfs">
    <datum><valid>2026-03-09T23:24:00-00:00</valid><primary>4.22</primary><secondary>-999</secondary></datum>
    <datum><valid>2026-03-09T23:30:00-00:00</valid><primary>0</primary><secondary>-9999</secondary></datum>
  </observed>
</site>"#;
        let (bulletin, issues) = parse_hml_bulletin_with_issues(text).expect("hml bulletin");

        assert!(issues.is_empty());
        let document = &bulletin.documents[0];
        assert_eq!(document.quality_trace.as_deref(), Some("observed"));
        assert_eq!(
            document.quality.as_deref(),
            Some("not manually quality-controlled")
        );
        let series = document.observed.as_ref().expect("observed series");
        assert_eq!(series.primary_name.as_deref(), Some("Tide Height"));
        assert_eq!(series.primary_units.as_deref(), Some("ft"));
        assert_eq!(series.secondary_name.as_deref(), Some("Flow"));
        assert_eq!(series.secondary_units.as_deref(), Some("kcfs"));
        assert_eq!(series.rows[0].primary, Some(4.22));
        assert_eq!(series.rows[0].secondary, None);
        assert_eq!(series.rows[1].primary, Some(0.0));
        assert_eq!(series.rows[1].secondary, None);
    }

    #[test]
    fn missing_values_are_numeric_sentinels() {
        for token in ["-999.0", "-9999.00"] {
            assert_eq!(super::parse_hml_value(Some(token)), Ok(None));
        }
        assert_eq!(super::parse_hml_value(Some("-999.1")), Ok(Some(-999.1)));
    }

    #[test]
    fn reports_rejected_documents_and_rows() {
        let text = concat!(
            "<?xml version=\"1.0\"?><site id=\"BROKEN\"><observed><datum></site>",
            "<?xml version=\"1.0\"?>",
            "<site id=\"GOOD\"><observed primaryName=\"Stage\" primaryUnits=\"ft\">",
            "<datum><valid>2026-03-10T00:00:00Z</valid><primary>1.5</primary></datum>",
            "<datum><primary>2.0</primary></datum>",
            "<datum><valid>2026-03-10T01:00:00Z</valid><primary>bad</primary></datum>",
            "</observed></site>"
        );
        let (bulletin, issues) = parse_hml_bulletin_with_issues(text).expect("hml bulletin");

        assert_eq!(bulletin.documents.len(), 1);
        assert_eq!(bulletin.documents[0].station_id, "GOOD");
        let rows = &bulletin.documents[0]
            .observed
            .as_ref()
            .expect("observed series")
            .rows;
        assert_eq!(rows.len(), 1);
        assert!(
            issues
                .iter()
                .any(|issue| issue.code == "invalid_hml_document")
        );
        assert_eq!(
            issues
                .iter()
                .filter(|issue| issue.code == "invalid_hml_row")
                .count(),
            2
        );
    }
}
