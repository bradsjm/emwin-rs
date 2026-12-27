use super::super::{IncidentChange, PersistError, PersistResult, Postgres, QueryBuilder};
use crate::metadata::CompletedFileMetadata;
use chrono::TimeZone;
use emwin_service::{AlertSourceKind, FilterFactsV1};
use sqlx::Transaction;

pub(super) async fn insert_product_source_event(
    tx: &mut Transaction<'_, Postgres>,
    product_id: i64,
    metadata: &CompletedFileMetadata,
) -> PersistResult<()> {
    let source_timestamp = chrono::Utc
        .timestamp_opt(
            i64::try_from(metadata.timestamp_utc).map_err(|_| {
                PersistError::InvalidRequest(format!(
                    "invalid product source timestamp `{}`",
                    metadata.timestamp_utc
                ))
            })?,
            0,
        )
        .single()
        .ok_or_else(|| {
            PersistError::InvalidRequest(format!(
                "invalid product source timestamp `{}`",
                metadata.timestamp_utc
            ))
        })?;

    // Freeze filter facts with the event so delayed evaluation never reads mutable product state.
    let filter_facts = serde_json::to_value(FilterFactsV1::from(metadata)).map_err(|err| {
        PersistError::InvalidRequest(format!("invalid product filter facts: {err}"))
    })?;

    sqlx::query(
        "INSERT INTO alerting.source_events (
            source_kind,
            source_id,
            payload_json,
            source_timestamp
        ) VALUES ($1, $2, $3, $4)",
    )
    .bind(serde_label(AlertSourceKind::ProductAvailable)?)
    .bind(product_id.to_string())
    .bind(serde_json::json!({
        "filename": metadata.filename,
        "content_sha256":metadata.content_sha256,
        "size": metadata.size,
        "timestamp_utc": metadata.timestamp_utc,
        "origin": metadata.origin,
        "product": metadata.product,
        "product_summary": metadata.product_summary(),
        "product_detail": metadata.product_detail(),
        "filter_facts_v1": filter_facts,
    }))
    .bind(source_timestamp)
    .execute(&mut **tx)
    .await?;

    Ok(())
}

/// Batch the snapshots in publication order within the projection's transaction.
pub(in crate::postgres) async fn insert_incident_source_events(
    tx: &mut Transaction<'_, Postgres>,
    changes: &[IncidentChange],
) -> PersistResult<()> {
    // Limit message size and bind count even for a full archive cleanup.
    for batch in changes.chunks(512) {
        // Keep the existing stable event identity for alert matching and cooldowns.
        let kind = serde_label(AlertSourceKind::IncidentChange)?;
        // Build the fallible labels before binding the batch.
        let mut ids = Vec::with_capacity(batch.len());
        for change in batch {
            // Stable keys tie successive updates to the same cooldown window.
            let incident = &change.incident;
            ids.push(format!(
                "{}/{}/{}/{}/{}:{}",
                incident.office,
                incident.phenomena,
                incident.significance,
                incident.etn,
                incident.event_year,
                serde_label(change.action)?
            ));
        }
        // Bind snapshots directly instead of creating intermediate JSON trees.
        let mut builder = QueryBuilder::<Postgres>::new(
            "INSERT INTO alerting.source_events (source_kind, source_id, payload_json, source_timestamp) ",
        );
        builder.push_values(batch.iter().zip(ids), |mut row, (change, id)| {
            row.push_bind(&kind)
                .push_bind(id)
                .push_bind(sqlx::types::Json(change))
                .push_bind(change.incident.last_updated_at);
        });
        builder.build().execute(&mut **tx).await?;
    }
    Ok(())
}

fn serde_label<T: serde::Serialize>(value: T) -> PersistResult<String> {
    serde_json::to_value(value)
        .map_err(|err| PersistError::InvalidRequest(err.to_string()))?
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| {
            PersistError::InvalidRequest("serde value did not serialize to string".into())
        })
}
