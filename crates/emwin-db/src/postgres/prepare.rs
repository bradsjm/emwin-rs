use super::{PersistError, PersistResult};
use crate::metadata::CompletedFileMetadata;
use crate::writer::{BlobRole, StoredBlob};
use emwin_parser::{
    GenericBody, HvtecCause, HvtecCode, HvtecRecord, HvtecSeverity, ProductArtifact, ProductBody,
    ProductHeaderV2, TimeMotLocEntry, UgcArea, UgcSection, VtecCode, VtecEventBody,
};
use emwin_service::SourceKind;
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug)]
pub(super) struct PreparedProduct {
    pub(super) row: ProductRow,
    pub(super) issues: Vec<ProductIssueRow>,
    pub(super) vtec: Vec<ProductVtecRow>,
    pub(super) ugc_areas: Vec<ProductUgcAreaRow>,
    pub(super) hvtec: Vec<ProductHvtecRow>,
    pub(super) time_mot_loc: Vec<ProductTimeMotLocRow>,
    pub(super) polygons: Vec<ProductPolygonRow>,
    pub(super) wind_hail: Vec<ProductWindHailRow>,
    pub(super) search_points: Vec<ProductSearchPointRow>,
}

#[derive(Debug)]
pub(super) struct ProductRow {
    /// Transmission class when no VTEC is present.
    pub(super) transmission: &'static str,
    pub(super) filename: String,
    pub(super) source_timestamp_utc: i64,
    pub(super) source_receiver: String,
    pub(super) source_message_id: Option<String>,
    pub(super) size_bytes: i64,
    pub(super) payload_location: String,
    pub(super) metadata_location: Option<String>,
    pub(super) source: String,
    pub(super) family: Option<String>,
    pub(super) artifact_kind: Option<String>,
    pub(super) title: Option<String>,
    pub(super) container: String,
    pub(super) pil: Option<String>,
    pub(super) wmo_prefix: Option<String>,
    pub(super) bbb_kind: Option<String>,
    pub(super) office_code: Option<String>,
    pub(super) office_city: Option<String>,
    pub(super) office_state: Option<String>,
    pub(super) header_kind: Option<String>,
    pub(super) ttaaii: Option<String>,
    pub(super) cccc: Option<String>,
    pub(super) ddhhmm: Option<String>,
    pub(super) bbb: Option<String>,
    pub(super) afos: Option<String>,
    pub(super) has_body: bool,
    pub(super) has_artifact: bool,
    pub(super) has_issues: bool,
    pub(super) has_vtec: bool,
    pub(super) has_ugc: bool,
    pub(super) has_hvtec: bool,
    pub(super) has_latlon: bool,
    pub(super) has_time_mot_loc: bool,
    pub(super) has_wind_hail: bool,
    pub(super) vtec_count: i32,
    pub(super) ugc_count: i32,
    pub(super) hvtec_count: i32,
    pub(super) latlon_count: i32,
    pub(super) time_mot_loc_count: i32,
    pub(super) wind_hail_count: i32,
    pub(super) issue_count: i32,
    pub(super) states: Vec<String>,
    pub(super) ugc_codes: Vec<String>,
    pub(super) product_json: Value,
}

#[derive(Debug)]
pub(super) struct ProductIssueRow {
    pub(super) kind: String,
    pub(super) code: String,
    pub(super) message: String,
    pub(super) line: Option<String>,
}

#[derive(Debug)]
pub(super) struct ProductVtecRow {
    /// Resolved class for compound status and action selectors.
    pub(super) transmission: &'static str,
    pub(super) segment_index: Option<i32>,
    pub(super) status: String,
    pub(super) action: String,
    pub(super) office: String,
    pub(super) phenomena: String,
    pub(super) significance: String,
    pub(super) etn: i64,
    pub(super) begin_utc: Option<chrono::DateTime<chrono::Utc>>,
    pub(super) end_utc: Option<chrono::DateTime<chrono::Utc>>,
}

#[derive(Debug)]
pub(super) struct ProductUgcAreaRow {
    pub(super) segment_index: Option<i32>,
    pub(super) section_index: i32,
    pub(super) area_kind: String,
    pub(super) state: String,
    pub(super) ugc_code: String,
    pub(super) name: Option<String>,
    pub(super) expires_utc: chrono::DateTime<chrono::Utc>,
    pub(super) latitude: Option<f64>,
    pub(super) longitude: Option<f64>,
}

#[derive(Debug)]
pub(super) struct ProductHvtecRow {
    pub(super) segment_index: Option<i32>,
    pub(super) hvtec_index: i32,
    pub(super) nwslid: String,
    pub(super) location_name: Option<String>,
    pub(super) severity: String,
    pub(super) cause: String,
    pub(super) record: String,
    pub(super) begin_utc: Option<chrono::DateTime<chrono::Utc>>,
    pub(super) crest_utc: Option<chrono::DateTime<chrono::Utc>>,
    pub(super) end_utc: Option<chrono::DateTime<chrono::Utc>>,
    pub(super) latitude: Option<f64>,
    pub(super) longitude: Option<f64>,
}

#[derive(Debug)]
pub(super) struct ProductTimeMotLocRow {
    pub(super) segment_index: Option<i32>,
    pub(super) entry_index: i32,
    pub(super) time_utc: chrono::DateTime<chrono::Utc>,
    pub(super) direction_degrees: i32,
    pub(super) speed_kt: i32,
    pub(super) path_wkt: String,
}

#[derive(Debug)]
pub(super) struct ProductPolygonRow {
    pub(super) segment_index: Option<i32>,
    pub(super) polygon_index: i32,
    pub(super) polygon_wkt: String,
    /// Preserve forecast labels even when the polygon occurs on multiple days.
    pub(super) forecast: Option<Value>,
}

#[derive(Debug)]
pub(super) struct ProductWindHailRow {
    /// Canonical minimum supported by the measurement.
    pub(super) guaranteed_lower_bound: Option<f64>,
    /// Observed or indicated evidence on a threat tag.
    pub(super) threat: Option<String>,
    pub(super) segment_index: Option<i32>,
    pub(super) entry_index: i32,
    pub(super) kind: String,
    pub(super) numeric_value: Option<f64>,
    pub(super) units: Option<String>,
    pub(super) comparison: Option<String>,
}

#[derive(Debug)]
pub(super) struct ProductSearchPointRow {
    /// Correlate bulletin points with their hazard segment.
    pub(super) segment_index: Option<i32>,
    /// Resolve report time before applying map windows.
    pub(super) observed_at: Option<chrono::DateTime<chrono::Utc>>,
    /// Keep the state on the reporting point for spatial matching.
    pub(super) report_state: Option<String>,
    pub(super) source_kind: String,
    pub(super) source_index: i32,
    pub(super) latitude: f64,
    pub(super) longitude: f64,
}

#[derive(Debug)]
pub(super) struct UgcBucketSpec<'a> {
    pub(super) area_kind: &'a str,
    pub(super) bucket: &'a BTreeMap<String, Vec<UgcArea>>,
    pub(super) code_prefix: char,
}

#[derive(Debug)]
pub(super) struct HeaderColumns {
    pub(super) header_kind: Option<String>,
    pub(super) ttaaii: Option<String>,
    pub(super) cccc: Option<String>,
    pub(super) ddhhmm: Option<String>,
    pub(super) bbb: Option<String>,
    pub(super) afos: Option<String>,
}

impl PreparedProduct {
    pub(super) fn prepare(
        metadata: &CompletedFileMetadata,
        blobs: &[StoredBlob],
    ) -> PersistResult<Self> {
        let payload = find_blob(blobs, BlobRole::Payload)?;
        let sidecar = find_blob_optional(blobs, BlobRole::MetadataSidecar);
        let product_summary = metadata.product_summary();
        let product_detail = metadata.product_detail();
        let header = product_summary.header.as_ref();
        let HeaderColumns {
            header_kind,
            ttaaii,
            cccc,
            ddhhmm,
            bbb,
            afos,
        } = flatten_header(header);

        let row = ProductRow {
            transmission: emwin_service::transmission_class(&metadata.product, None),
            filename: metadata.filename.clone(),
            source_timestamp_utc: i64::try_from(metadata.timestamp_utc).map_err(|_| {
                PersistError::InvalidRequest(format!(
                    "timestamp `{}` does not fit in bigint",
                    metadata.timestamp_utc
                ))
            })?,
            source_receiver: source_receiver(&metadata.origin).to_string(),
            source_message_id: source_message_id(&metadata.origin),
            size_bytes: i64::try_from(metadata.size).map_err(|_| {
                PersistError::InvalidRequest(format!(
                    "size `{}` does not fit in bigint",
                    metadata.size
                ))
            })?,
            payload_location: payload.location.clone(),
            metadata_location: sidecar.map(|blob| blob.location.clone()),
            source: serde_label(&product_summary.source)?,
            family: product_summary.family.map(str::to_string),
            artifact_kind: product_summary.artifact_kind.map(str::to_string),
            title: product_summary.title.map(str::to_string),
            container: product_summary.container.to_string(),
            pil: product_summary.pil.clone(),
            wmo_prefix: product_summary.wmo_prefix.map(str::to_string),
            bbb_kind: product_summary
                .bbb_kind
                .as_ref()
                .map(serde_label)
                .transpose()?,
            office_code: product_summary
                .office
                .as_ref()
                .map(|office| office.code.to_string()),
            office_city: product_summary
                .office
                .as_ref()
                .map(|office| office.city.to_string()),
            office_state: product_summary
                .office
                .as_ref()
                .map(|office| office.state.to_string()),
            header_kind,
            ttaaii,
            cccc,
            ddhhmm,
            bbb,
            afos,
            has_body: product_summary.facets.has_body,
            has_artifact: product_summary.facets.has_artifact,
            has_issues: product_summary.facets.has_issues,
            has_vtec: product_summary.facets.vtec_count > 0,
            has_ugc: product_summary.facets.ugc_count > 0,
            has_hvtec: product_summary.facets.hvtec_count > 0,
            // Finalize spatial flags after collecting body and artifact geometry.
            has_latlon: false,
            has_time_mot_loc: product_summary.facets.time_mot_loc_count > 0,
            has_wind_hail: product_summary.facets.wind_hail_count > 0,
            vtec_count: usize_to_i32(product_summary.facets.vtec_count, "vtec_count")?,
            ugc_count: usize_to_i32(product_summary.facets.ugc_count, "ugc_count")?,
            hvtec_count: usize_to_i32(product_summary.facets.hvtec_count, "hvtec_count")?,
            latlon_count: 0,
            time_mot_loc_count: usize_to_i32(
                product_summary.facets.time_mot_loc_count,
                "time_mot_loc_count",
            )?,
            wind_hail_count: usize_to_i32(
                product_summary.facets.wind_hail_count,
                "wind_hail_count",
            )?,
            issue_count: usize_to_i32(product_summary.issues.count, "issue_count")?,
            states: product_summary.keys.states.clone(),
            ugc_codes: product_summary.keys.ugc_codes.clone(),
            product_json: serde_json::to_value(&product_detail)?,
        };

        let issues = metadata
            .product
            .issues
            .iter()
            .map(|issue| ProductIssueRow {
                kind: issue.kind.to_string(),
                code: issue.code.to_string(),
                message: issue.message.clone(),
                line: issue.line.clone(),
            })
            .collect();

        let mut prepared = Self {
            row,
            issues,
            vtec: Vec::new(),
            ugc_areas: Vec::new(),
            hvtec: Vec::new(),
            time_mot_loc: Vec::new(),
            polygons: Vec::new(),
            wind_hail: Vec::new(),
            search_points: Vec::new(),
        };

        if let Some(body) = metadata.product.body.as_ref() {
            collect_body_rows(&mut prepared, body)?;
            for event in &mut prepared.vtec {
                event.transmission = emwin_service::transmission_class(
                    &metadata.product,
                    event.status.chars().next(),
                );
                // The incident reducer reads this status. Keep the unmodified wire code in product_json.
                if event.status == "O" && event.transmission != "operational" {
                    event.status = if event.transmission == "test" {
                        "T"
                    } else {
                        "?"
                    }
                    .into();
                }
            }
        }

        if let Some(artifact) = &metadata.product.parsed {
            collect_artifact_geometry(&mut prepared, artifact)?;
        }
        prepared.row.has_latlon = !prepared.polygons.is_empty();
        prepared.row.latlon_count = usize_to_i32(prepared.polygons.len(), "latlon_count")?;
        Ok(prepared)
    }
}

/// Persist typed report points and polygons not already represented by the body.
fn collect_artifact_geometry(
    prepared: &mut PreparedProduct,
    artifact: &ProductArtifact,
) -> PersistResult<()> {
    // A shared ring can carry several forecast thresholds. Do not collapse those records.
    let mut add_polygon = |wkt: &str, weather: Value| -> PersistResult<()> {
        prepared.polygons.push(ProductPolygonRow {
            segment_index: None,
            polygon_index: usize_to_i32(prepared.polygons.len(), "polygon_index")?,
            polygon_wkt: wkt.to_owned(),
            forecast: Some(weather),
        });
        Ok(())
    };
    match artifact {
        ProductArtifact::Lsr(lsr) => {
            // Surface states from reports without attributing a UGC to them.
            prepared
                .row
                .states
                .extend(lsr.reports.iter().filter_map(|r| r.state.clone()));
            prepared.row.states.sort();
            prepared.row.states.dedup();
            for (index, report) in lsr.reports.iter().enumerate() {
                prepared.search_points.push(ProductSearchPointRow {
                    source_kind: "lsr".into(),
                    source_index: usize_to_i32(index, "report_index")?,
                    segment_index: None,
                    observed_at: report.valid.as_deref().and_then(|value| value.parse().ok()),
                    report_state: report.state.clone(),
                    latitude: report.latitude,
                    longitude: report.longitude,
                });
            }
        }
        ProductArtifact::Mcd(mcd) => {
            if let Some(p) = &mcd.polygon {
                add_polygon(
                    &p.wkt,
                    serde_json::json!({
                        "geometry_sources":["product"], "center":mcd.center,
                        "discussion_number":mcd.discussion_number,"concerning":mcd.concerning,
                        "is_correction":mcd.is_correction,"watch_probability_percent":mcd.watch_probability_percent,
                        "valid_from":mcd.valid_from,"valid_to":mcd.valid_to
                    }),
                )?;
            }
        }
        ProductArtifact::Ero(ero) => {
            for area in &ero.outlooks {
                for p in &area.polygons {
                    add_polygon(
                        &p.wkt,
                        serde_json::json!({
                            "geometry_sources":["station_boundary"], "day":ero.day,"cycle":ero.cycle,
                            "category":area.category,"threshold":area.threshold,
                            "valid_from":ero.valid_from,"valid_to":ero.valid_to
                        }),
                    )?;
                }
            }
        }
        ProductArtifact::SpcOutlook(spc) => {
            for day in &spc.days {
                for area in &day.outlooks {
                    for (index, p) in area.polygons.iter().enumerate() {
                        // A border closure comes from the forecast domain, not the wire contour.
                        let provenance = if area.boundary_closures.contains(&index) {
                            "forecast_boundary"
                        } else {
                            "product"
                        };
                        add_polygon(
                            &p.wkt,
                            serde_json::json!({
                                "geometry_sources":[provenance],"product_kind":spc.product_kind,
                                "day":day.day,"cycle":day.cycle,"category":area.category,
                                "threshold":area.threshold,"valid_from":day.valid_from,"valid_to":day.valid_to
                            }),
                        )?;
                    }
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn collect_body_rows(prepared: &mut PreparedProduct, body: &ProductBody) -> PersistResult<()> {
    match body {
        ProductBody::VtecEvent(body) => collect_vtec_event_rows(prepared, body)?,
        ProductBody::Generic(body) => collect_generic_rows(prepared, None, body)?,
    }
    Ok(())
}

fn collect_vtec_event_rows(
    prepared: &mut PreparedProduct,
    body: &VtecEventBody,
) -> PersistResult<()> {
    for segment in &body.segments {
        let segment_index = Some(usize_to_i32(segment.segment_index, "segment_index")?);
        for vtec in &segment.vtec {
            push_vtec_row(&mut prepared.vtec, segment_index, vtec);
        }
        for (hvtec_index, hvtec) in segment.hvtec.iter().enumerate() {
            push_hvtec_row(
                &mut prepared.hvtec,
                &mut prepared.search_points,
                segment_index,
                usize_to_i32(hvtec_index, "hvtec_index")?,
                hvtec,
            );
        }
        for (polygon_index, polygon) in segment.polygons.iter().enumerate() {
            prepared.polygons.push(ProductPolygonRow {
                segment_index,
                polygon_index: usize_to_i32(polygon_index, "polygon_index")?,
                polygon_wkt: polygon.wkt.clone(),
                forecast: None,
            });
        }
        for (entry_index, entry) in segment.time_mot_loc.iter().enumerate() {
            push_time_mot_loc_row(
                &mut prepared.time_mot_loc,
                &mut prepared.search_points,
                segment_index,
                usize_to_i32(entry_index, "time_mot_loc_index")?,
                entry,
            )?;
        }
        for (entry_index, entry) in segment.wind_hail.iter().enumerate() {
            prepared.wind_hail.push(ProductWindHailRow {
                segment_index,
                entry_index: usize_to_i32(entry_index, "wind_hail_index")?,
                kind: serde_label(&entry.kind)?,
                numeric_value: entry.numeric_value,
                units: entry.units.clone(),
                comparison: entry.comparison.map(|value| value.to_string()),
                guaranteed_lower_bound: entry.guaranteed_lower_bound(),
                threat: entry.threat.as_ref().map(serde_label).transpose()?,
            });
        }
        collect_ugc_rows(
            &mut prepared.ugc_areas,
            &mut prepared.search_points,
            segment_index,
            &segment.ugc_sections,
        )?;
    }
    Ok(())
}

fn collect_generic_rows(
    prepared: &mut PreparedProduct,
    segment_index: Option<i32>,
    body: &GenericBody,
) -> PersistResult<()> {
    if let Some(sections) = body.ugc.as_ref() {
        collect_ugc_rows(
            &mut prepared.ugc_areas,
            &mut prepared.search_points,
            segment_index,
            sections,
        )?;
    }
    if let Some(polygons) = body.latlon.as_ref() {
        for (polygon_index, polygon) in polygons.iter().enumerate() {
            prepared.polygons.push(ProductPolygonRow {
                segment_index,
                polygon_index: usize_to_i32(polygon_index, "polygon_index")?,
                polygon_wkt: polygon.wkt.clone(),
                forecast: None,
            });
        }
    }
    if let Some(entries) = body.time_mot_loc.as_ref() {
        for (entry_index, entry) in entries.iter().enumerate() {
            push_time_mot_loc_row(
                &mut prepared.time_mot_loc,
                &mut prepared.search_points,
                segment_index,
                usize_to_i32(entry_index, "time_mot_loc_index")?,
                entry,
            )?;
        }
    }
    if let Some(entries) = body.wind_hail.as_ref() {
        for (entry_index, entry) in entries.iter().enumerate() {
            prepared.wind_hail.push(ProductWindHailRow {
                segment_index,
                entry_index: usize_to_i32(entry_index, "wind_hail_index")?,
                kind: serde_label(&entry.kind)?,
                numeric_value: entry.numeric_value,
                units: entry.units.clone(),
                comparison: entry.comparison.map(|value| value.to_string()),
                guaranteed_lower_bound: entry.guaranteed_lower_bound(),
                threat: entry.threat.as_ref().map(serde_label).transpose()?,
            });
        }
    }
    Ok(())
}

fn collect_ugc_rows(
    target: &mut Vec<ProductUgcAreaRow>,
    search_points: &mut Vec<ProductSearchPointRow>,
    segment_index: Option<i32>,
    sections: &[UgcSection],
) -> PersistResult<()> {
    for (section_index, section) in sections.iter().enumerate() {
        let section_index = usize_to_i32(section_index, "ugc_section_index")?;
        for spec in [
            UgcBucketSpec {
                area_kind: "county",
                bucket: &section.counties,
                code_prefix: 'C',
            },
            UgcBucketSpec {
                area_kind: "zone",
                bucket: &section.zones,
                code_prefix: 'Z',
            },
            UgcBucketSpec {
                area_kind: "fire_zone",
                bucket: &section.fire_zones,
                code_prefix: 'F',
            },
            UgcBucketSpec {
                area_kind: "marine_zone",
                bucket: &section.marine_zones,
                // Marine bulletins and public product summaries use the NWS zone code.
                code_prefix: 'Z',
            },
        ] {
            push_ugc_bucket(
                target,
                search_points,
                segment_index,
                section_index,
                section,
                spec,
            );
        }
    }
    Ok(())
}

fn push_ugc_bucket(
    target: &mut Vec<ProductUgcAreaRow>,
    search_points: &mut Vec<ProductSearchPointRow>,
    segment_index: Option<i32>,
    section_index: i32,
    section: &UgcSection,
    spec: UgcBucketSpec<'_>,
) {
    for (state, areas) in spec.bucket {
        for area in areas {
            let ugc_code = format!("{state}{}{:03}", spec.code_prefix, area.id);
            target.push(ProductUgcAreaRow {
                segment_index,
                section_index,
                area_kind: spec.area_kind.to_string(),
                state: state.clone(),
                ugc_code,
                name: area.name.map(str::to_string),
                expires_utc: section.expires,
                latitude: area.lat,
                longitude: area.lon,
            });
            if let (Some(latitude), Some(longitude)) = (area.lat, area.lon) {
                search_points.push(ProductSearchPointRow {
                    source_kind: spec.area_kind.to_string(),
                    segment_index,
                    observed_at: None,
                    report_state: None,
                    source_index: section_index,
                    latitude,
                    longitude,
                });
            }
        }
    }
}

fn push_vtec_row(target: &mut Vec<ProductVtecRow>, segment_index: Option<i32>, vtec: &VtecCode) {
    target.push(ProductVtecRow {
        segment_index,
        transmission: "unknown",
        status: vtec.status.to_string(),
        action: vtec.action.clone(),
        office: vtec.office.clone(),
        phenomena: vtec.phenomena.clone(),
        significance: vtec.significance.to_string(),
        etn: i64::from(vtec.etn),
        begin_utc: vtec.begin,
        end_utc: vtec.end,
    });
}

/// Map HVTEC severity to the snake_case label used by archive filters.
fn hvtec_severity_label(value: HvtecSeverity) -> &'static str {
    match value {
        HvtecSeverity::None => "none",
        HvtecSeverity::Minor => "minor",
        HvtecSeverity::Moderate => "moderate",
        HvtecSeverity::Major => "major",
        HvtecSeverity::Unknown => "unknown",
    }
}

/// Map HVTEC cause to the snake_case label used by archive filters.
fn hvtec_cause_label(value: HvtecCause) -> &'static str {
    match value {
        HvtecCause::ExcessiveRainfall => "excessive_rainfall",
        HvtecCause::Snowmelt => "snowmelt",
        HvtecCause::RainAndSnowmelt => "rain_and_snowmelt",
        HvtecCause::DamFailure => "dam_failure",
        HvtecCause::GlacierOutburst => "glacier_outburst",
        HvtecCause::IceJam => "ice_jam",
        HvtecCause::RainSnowmeltIceJam => "rain_snowmelt_ice_jam",
        HvtecCause::UpstreamFloodingStormSurge => "upstream_flooding_storm_surge",
        HvtecCause::UpstreamFloodingTidalEffects => "upstream_flooding_tidal_effects",
        HvtecCause::ElevatedUpstreamFlowTidalEffects => "elevated_upstream_flow_tidal_effects",
        HvtecCause::WindTidalEffects => "wind_tidal_effects",
        HvtecCause::UpstreamDamRelease => "upstream_dam_release",
        HvtecCause::MultipleCauses => "multiple_causes",
        HvtecCause::OtherEffects => "other_effects",
        HvtecCause::Unknown => "unknown",
        HvtecCause::Other => "other",
    }
}

/// Map HVTEC record status to the snake_case label used by archive filters.
fn hvtec_record_label(value: HvtecRecord) -> &'static str {
    match value {
        HvtecRecord::NoRecord => "no_record",
        HvtecRecord::NearRecord => "near_record",
        HvtecRecord::NotApplicable => "not_applicable",
        HvtecRecord::Unavailable => "unavailable",
        HvtecRecord::Unknown => "unknown",
    }
}

/// Store one HVTEC gauge using the same snake_case vocabulary as filter facts.
fn push_hvtec_row(
    target: &mut Vec<ProductHvtecRow>,
    search_points: &mut Vec<ProductSearchPointRow>,
    segment_index: Option<i32>,
    hvtec_index: i32,
    hvtec: &HvtecCode,
) {
    // Store the severity in the snake_case archive filter spelling.
    let severity = hvtec_severity_label(hvtec.severity);
    // Store the cause in the snake_case archive filter spelling.
    let cause = hvtec_cause_label(hvtec.cause);
    // Store the record status in the snake_case archive filter spelling.
    let record = hvtec_record_label(hvtec.record);
    let latitude = hvtec.location.as_ref().map(|location| location.latitude);
    let longitude = hvtec.location.as_ref().map(|location| location.longitude);

    target.push(ProductHvtecRow {
        segment_index,
        hvtec_index,
        nwslid: hvtec.nwslid.clone(),
        location_name: hvtec
            .location
            .as_ref()
            .map(|location| location.place_name.to_string()),
        severity: severity.to_string(),
        cause: cause.to_string(),
        record: record.to_string(),
        begin_utc: hvtec.begin,
        crest_utc: hvtec.crest,
        end_utc: hvtec.end,
        latitude,
        longitude,
    });

    if let (Some(latitude), Some(longitude)) = (latitude, longitude) {
        search_points.push(ProductSearchPointRow {
            source_kind: "hvtec".to_string(),
            segment_index,
            observed_at: None,
            report_state: None,
            source_index: hvtec_index,
            latitude,
            longitude,
        });
    }
}

fn push_time_mot_loc_row(
    target: &mut Vec<ProductTimeMotLocRow>,
    search_points: &mut Vec<ProductSearchPointRow>,
    segment_index: Option<i32>,
    entry_index: i32,
    entry: &TimeMotLocEntry,
) -> PersistResult<()> {
    target.push(ProductTimeMotLocRow {
        segment_index,
        entry_index,
        time_utc: entry.time_utc,
        direction_degrees: i32::from(entry.direction_degrees),
        speed_kt: i32::from(entry.speed_kt),
        path_wkt: entry.wkt.clone(),
    });

    for point in &entry.points {
        search_points.push(ProductSearchPointRow {
            source_kind: "time_mot_loc".to_string(),
            segment_index,
            observed_at: None,
            report_state: None,
            source_index: entry_index,
            latitude: point.0,
            longitude: point.1,
        });
    }

    Ok(())
}

fn flatten_header(header: Option<&ProductHeaderV2>) -> HeaderColumns {
    match header {
        Some(ProductHeaderV2::Afos {
            ttaaii,
            cccc,
            ddhhmm,
            bbb,
            afos,
        }) => HeaderColumns {
            header_kind: Some("afos".to_string()),
            ttaaii: Some(ttaaii.clone()),
            cccc: Some(cccc.clone()),
            ddhhmm: Some(ddhhmm.clone()),
            bbb: bbb.clone(),
            afos: Some(afos.clone()),
        },
        Some(ProductHeaderV2::Wmo {
            ttaaii,
            cccc,
            ddhhmm,
            bbb,
        }) => HeaderColumns {
            header_kind: Some("wmo".to_string()),
            ttaaii: Some(ttaaii.clone()),
            cccc: Some(cccc.clone()),
            ddhhmm: Some(ddhhmm.clone()),
            bbb: bbb.clone(),
            afos: None,
        },
        None => HeaderColumns {
            header_kind: None,
            ttaaii: None,
            cccc: None,
            ddhhmm: None,
            bbb: None,
            afos: None,
        },
    }
}

fn source_receiver(origin: &SourceKind) -> &'static str {
    match origin {
        SourceKind::Qbt => "qbt",
        SourceKind::WxWire { .. } => "wxwire",
        _ => "unknown",
    }
}

fn source_message_id(origin: &SourceKind) -> Option<String> {
    match origin {
        SourceKind::Qbt => None,
        SourceKind::WxWire { message_id, .. } => Some(message_id.clone()),
        _ => None,
    }
}

fn find_blob(blobs: &[StoredBlob], role: BlobRole) -> PersistResult<&StoredBlob> {
    blobs.iter().find(|blob| blob.role == role).ok_or_else(|| {
        PersistError::InvalidRequest(format!("missing required `{role:?}` blob reference"))
    })
}

fn find_blob_optional(blobs: &[StoredBlob], role: BlobRole) -> Option<&StoredBlob> {
    blobs.iter().find(|blob| blob.role == role)
}

fn usize_to_i32(value: usize, field: &str) -> PersistResult<i32> {
    i32::try_from(value).map_err(|_| {
        PersistError::InvalidRequest(format!("{field} value `{value}` exceeds i32 range"))
    })
}

fn serde_label<T: Serialize>(value: &T) -> PersistResult<String> {
    match serde_json::to_value(value)? {
        Value::String(value) => Ok(value),
        Value::Number(value) => Ok(value.to_string()),
        Value::Bool(value) => Ok(value.to_string()),
        other => Err(PersistError::InvalidRequest(format!(
            "expected scalar label, found {other}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::PreparedProduct;
    use crate::build_completed_file_metadata;
    use crate::writer::{BlobRole, StoredBlob};
    use emwin_service::SourceKind;

    #[test]
    fn prepared_hvtec_rows_use_snake_case_filter_labels() {
        let bulletin = include_bytes!(
            "../../../emwin-parser/tests/fixtures/products/generic/flood_warning/FLWSHVLA.TXT"
        );
        let metadata =
            build_completed_file_metadata("FLWSHVLA.TXT", 1_773_257_880, SourceKind::Qbt, bulletin);
        let blobs = [StoredBlob {
            role: BlobRole::Payload,
            location: "file:///tmp/FLWSHVLA.TXT".to_string(),
            size_bytes: 1,
            content_type: None,
        }];

        let prepared = PreparedProduct::prepare(&metadata, &blobs).expect("prepare should succeed");
        assert_eq!(prepared.hvtec.len(), 1);
        assert_eq!(prepared.hvtec[0].nwslid, "DIBT2");
        assert_eq!(prepared.hvtec[0].severity, "minor");
        assert_eq!(prepared.hvtec[0].cause, "excessive_rainfall");
        assert_eq!(prepared.hvtec[0].record, "no_record");
    }
}
