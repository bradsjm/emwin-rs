use super::super::{
    IncidentChange, IncidentChangeAction, IncidentChangeTrigger, PersistResult, Postgres, query,
};
use sqlx::{Row, Transaction};
use std::collections::BTreeSet;

/// Serialize all years of a reused tracking number as one reconstruction unit.
pub(super) type SourceKey = (String, String, String, i64);

/// Include removed VTEC keys even when a correction no longer contains a warning.
pub(super) async fn lock_keys(
    tx: &mut Transaction<'_, Postgres>,
    product_id: i64,
    rows: &[super::super::prepare::ProductVtecRow],
) -> PersistResult<BTreeSet<SourceKey>> {
    // The product upsert already serializes replacements of this exact product.
    let previous = sqlx::query_as::<_, SourceKey>(
        "SELECT office,phenomena,significance,etn FROM product_vtec WHERE product_id=$1 AND status='O'",
    ).bind(product_id).fetch_all(&mut **tx).await?;
    // Acquire locks in tuple order across all sink instances.
    let keys = previous
        .into_iter()
        .chain(rows.iter().filter(|v| v.status == "O").map(|v| {
            (
                v.office.clone(),
                v.phenomena.clone(),
                v.significance.clone(),
                v.etn,
            )
        }))
        .collect::<BTreeSet<_>>();
    for (office, phenomena, significance, etn) in &keys {
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
            .bind(format!(
                "incident/{office}/{phenomena}/{significance}/{etn}"
            ))
            .execute(&mut **tx)
            .await?;
    }
    Ok(keys)
}

/// Return only changed winners attributable to this product, never historical repairs.
pub(super) async fn reconcile_incidents(
    tx: &mut Transaction<'_, Postgres>,
    product_id: i64,
    keys: BTreeSet<SourceKey>,
    vtec: &[super::super::prepare::ProductVtecRow],
) -> PersistResult<Vec<IncidentChange>> {
    // Keep transaction snapshots in deterministic publication order.
    let mut changes = Vec::new();
    for (office, phenomena, significance, etn) in keys {
        // The migration and live path share one area-history and rollup reducer.
        let rows = sqlx::query(
            "SELECT (snapshot).*, created, previous_areas,current_areas,emergency,damage_threat,cyclone FROM rebuild_incident_history($1,$2,$3,$4,$5)",
        )
        .bind(&office)
        .bind(&phenomena)
        .bind(&significance)
        .bind(etn)
        .bind(product_id)
        .fetch_all(&mut **tx)
        .await?;
        for row in rows {
            // Deserialize snapshots from the same locked reduction.
            let created = row.get("created");
            // Capture the same evidence for the stream and durable alert source.
            let mut facts = emwin_service::ChangeFacts::compare(
                created,
                row.try_get::<sqlx::types::Json<_>, _>("previous_areas")?.0,
                row.try_get::<sqlx::types::Json<_>, _>("current_areas")?.0,
            );
            if created {
                // The reducer assigns all operational rows for this product and key to one event year.
                let actions = vtec
                    .iter()
                    .filter(|v| {
                        v.status == "O"
                            && v.office == office
                            && v.phenomena == phenomena
                            && v.significance == significance
                            && v.etn == etn
                    })
                    .map(|v| v.action.as_str());
                facts.first_observation = emwin_service::FirstObservation::from_actions(actions);
            }
            changes.push(IncidentChange {
                change_facts_v1: Some(facts),
                incident: query::incident_summary_from_row(&row),
                trigger: IncidentChangeTrigger::Persist,
                action: if created {
                    IncidentChangeAction::Created
                } else {
                    IncidentChangeAction::Updated
                },
            });
        }
    }
    Ok(changes)
}
