//! Incident query entrypoints.

use super::mappers::{archived_product_summary_from_row, incident_summary_from_row};
use super::{
    IncidentCursor, IncidentKey, IncidentListQuery, IncidentProductsCursor, IncidentProductsQuery,
    IncidentSummary, PaginatedResponse, PersistResult, archived_product_summary_select_sql,
    decode_optional_cursor, encode_cursor, incident_select_sql, normalize_page_limit,
};
use emwin_service::ArchivedProductSummary;
use sqlx::{PgPool, Postgres, QueryBuilder, Row};

/// Resolve group membership and one-hop links in one PostgreSQL snapshot.
pub(crate) async fn get_incident_context(
    pool: &PgPool,
    key: &IncidentKey,
    at: chrono::DateTime<chrono::Utc>,
) -> PersistResult<Option<emwin_service::IncidentContext>> {
    // Missing anchors represent incidents not yet issued at this cutoff.
    let Some(row) = sqlx::query(include_str!("incident_context.sql"))
        .bind(&key.office)
        .bind(&key.phenomena)
        .bind(&key.significance)
        .bind(key.etn)
        .bind(key.event_year)
        .bind(at)
        .fetch_optional(pool)
        .await?
    else {
        return Ok(None);
    };
    // Fetch one extra entry from each capped list.
    let timeline: Vec<sqlx::types::Json<emwin_service::ContextEntry>> = row.try_get("timeline")?;
    // Suggestions arrive closest first.
    let links: Vec<sqlx::types::Json<emwin_service::MotionLink>> = row.try_get("links")?;
    Ok(Some(emwin_service::IncidentContext {
        cyclone: row
            .try_get::<Option<sqlx::types::Json<_>>, _>("cyclone")?
            .map(|v| v.0),
        truncated: timeline.len() > 500 || links.len() > 10,
        timeline: timeline.into_iter().take(500).rev().map(|v| v.0).collect(),
        possible_links: links.into_iter().take(10).map(|v| v.0).collect(),
    }))
}

pub(crate) async fn list_incidents_query(
    pool: &PgPool,
    query: IncidentListQuery,
) -> PersistResult<PaginatedResponse<IncidentSummary>> {
    let limit = normalize_page_limit(query.limit);
    let cursor = decode_optional_cursor::<IncidentCursor>(query.cursor.as_deref())?;
    // A historical query must not read newer cancellations or wall-clock expiry.
    let mut builder = if let Some(at) = query.active_at {
        // Select the winning transition per UGC before applying its validity.
        let mut sql = QueryBuilder::<Postgres>::new("WITH cutoff AS (SELECT ");
        sql.push_bind(at).push("::timestamptz AS at_time),
            sources AS (
              SELECT DISTINCT ON (office,phenomena,significance,etn,event_year) h.*
              FROM incident_history h,cutoff WHERE to_timestamp(h.source_timestamp_utc)<=at_time
              ORDER BY office,phenomena,significance,etn,event_year,source_timestamp_utc DESC,product_id DESC
            ), areas AS (
              SELECT DISTINCT ON (office,phenomena,significance,etn,event_year,ugc_code) a.*
              FROM incident_area_history a,cutoff WHERE to_timestamp(a.source_timestamp_utc)<=at_time
              ORDER BY office,phenomena,significance,etn,event_year,ugc_code,source_timestamp_utc DESC,
                product_id DESC,segment_index DESC NULLS LAST
            ), active AS (
              SELECT office,phenomena,significance,etn,event_year,min(start_utc) AS start_utc,
                CASE WHEN count(*)=count(end_utc) THEN max(end_utc) END AS end_utc
              FROM areas,cutoff WHERE source_status='active'
                AND (start_utc IS NULL OR start_utc<=at_time) AND (end_utc IS NULL OR end_utc>=at_time)
              GROUP BY office,phenomena,significance,etn,event_year
            ) SELECT * FROM (
              SELECT active.*,e.*,s.latest_vtec_action,'active'::text AS current_status,
                to_timestamp(s.source_timestamp_utc) AS issued_at,to_timestamp(s.source_timestamp_utc) AS last_updated_at,
                s.product_id AS latest_product_id,s.first_product_id,to_timestamp(s.source_timestamp_utc) AS latest_product_timestamp_utc
              FROM sources s JOIN active USING(office,phenomena,significance,etn,event_year),cutoff
              CROSS JOIN LATERAL incident_evidence(s.office,s.phenomena,s.significance,s.etn,s.event_year,at_time) e
            ) snapshot");
        sql
    } else {
        QueryBuilder::new(incident_select_sql())
    };
    builder.push(" WHERE 1 = 1");

    if let Some(office) = query.office.as_deref() {
        builder
            .push(" AND office = ")
            .push_bind(office.trim().to_ascii_uppercase());
    }
    if let Some(phenomena) = query.phenomena.as_deref() {
        builder
            .push(" AND phenomena = ")
            .push_bind(phenomena.trim().to_ascii_uppercase());
    }
    if let Some(significance) = query.significance.as_deref() {
        builder
            .push(" AND significance = ")
            .push_bind(significance.trim().to_ascii_uppercase());
    }
    if let Some(etn) = query.etn {
        builder.push(" AND etn = ").push_bind(etn);
    }
    if let Some(year) = query.event_year {
        builder.push(" AND event_year = ").push_bind(year);
    }
    if let Some(status) = query.status.as_deref() {
        builder
            .push(" AND current_status = ")
            .push_bind(status.trim().to_ascii_lowercase());
    }
    if let Some(updated_after) = query.updated_after {
        builder
            .push(" AND last_updated_at >= ")
            .push_bind(updated_after);
    }
    if let Some(updated_before) = query.updated_before {
        builder
            .push(" AND last_updated_at <= ")
            .push_bind(updated_before);
    }
    // Time sorts descending, then the five non-null key columns sort ascending.
    if let Some(cursor) = cursor.as_ref() {
        builder
            .push(" AND (latest_product_timestamp_utc < ")
            .push_bind(cursor.latest_product_timestamp_utc)
            .push(" OR (latest_product_timestamp_utc = ")
            .push_bind(cursor.latest_product_timestamp_utc)
            .push(" AND (office, phenomena, significance, etn, event_year) > (")
            .push_bind(&cursor.office)
            .push(", ")
            .push_bind(&cursor.phenomena)
            .push(", ")
            .push_bind(&cursor.significance)
            .push(", ")
            .push_bind(cursor.etn)
            .push(", ")
            .push_bind(cursor.event_year)
            .push(")))");
    }

    builder.push(
        " ORDER BY latest_product_timestamp_utc DESC, office ASC, phenomena ASC, significance ASC, etn ASC, event_year ASC LIMIT ",
    );
    builder.push_bind(i64::try_from(limit + 1).expect("limit should fit in i64"));

    let mut items = builder
        .build()
        .fetch_all(pool)
        .await?
        .into_iter()
        .map(|row| incident_summary_from_row(&row))
        .collect::<Vec<_>>();

    let next_cursor = if items.len() > limit {
        items.pop().expect("overflow item should exist");
        let tail = items
            .last()
            .expect("page with next cursor should retain at least one item");
        Some(encode_cursor(&IncidentCursor {
            latest_product_timestamp_utc: tail.latest_product_timestamp_utc,
            office: tail.office.clone(),
            phenomena: tail.phenomena.clone(),
            significance: tail.significance.clone(),
            etn: tail.etn,
            // Complete the ascending tie breaker.
            event_year: tail.event_year,
        })?)
    } else {
        None
    };

    Ok(PaginatedResponse { items, next_cursor })
}

pub(crate) async fn list_incident_products_query(
    pool: &PgPool,
    key: &IncidentKey,
    query: IncidentProductsQuery,
) -> PersistResult<PaginatedResponse<ArchivedProductSummary>> {
    let limit = normalize_page_limit(query.limit);
    let cursor = decode_optional_cursor::<IncidentProductsCursor>(query.cursor.as_deref())?;
    // Aggregate only this incident's transitions without losing product pagination.
    let mut builder = QueryBuilder::<Postgres>::new(format!("SELECT products.*,changes FROM ({}) products
         CROSS JOIN LATERAL (
             SELECT jsonb_agg(jsonb_build_object('ugc_code',ugc_code,'action',action,
                 'source_status',source_status,'segment_index',segment_index,
                 'start_utc',start_utc,'end_utc',end_utc,'emergency',emergency,'damage_threat',damage_threat,
                 'cyclone',CASE WHEN cyclone_id IS NOT NULL THEN jsonb_build_object('id',cyclone_id,'name',cyclone_name) END) ORDER BY segment_index,ugc_code) AS changes
             FROM incident_area_history a WHERE a.product_id=products.product_id AND office = ",
             archived_product_summary_select_sql()),
    );
    builder
        .push_bind(&key.office)
        .push(" AND phenomena = ")
        .push_bind(&key.phenomena)
        .push(" AND significance = ")
        .push_bind(&key.significance)
        .push(" AND etn = ")
        .push_bind(key.etn)
        .push(" AND event_year = ")
        .push_bind(key.event_year)
        .push(") history WHERE changes IS NOT NULL");

    if let Some(cursor) = cursor.as_ref() {
        builder
            .push(" AND (source_timestamp_utc > ")
            .push_bind(cursor.source_timestamp_utc)
            .push(" OR (source_timestamp_utc = ")
            .push_bind(cursor.source_timestamp_utc)
            .push(" AND product_id > ")
            .push_bind(cursor.product_id)
            .push("))");
    }

    builder.push(" ORDER BY source_timestamp_utc ASC, product_id ASC LIMIT ");
    builder.push_bind(i64::try_from(limit + 1).expect("limit should fit in i64"));

    // Keep page boundaries and predecessor evidence in one archive snapshot.
    let mut tx = pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *tx)
        .await?;
    // Fetch the ordinary page plus one cursor lookahead.
    let mut items = builder
        .build()
        .fetch_all(&mut *tx)
        .await?
        .into_iter()
        .map(|row| {
            // The same product can have transitions for other incidents.
            let mut item = archived_product_summary_from_row(&row);
            item.area_changes = row.try_get::<sqlx::types::Json<_>, _>("changes")?.0;
            Ok(item)
        })
        .collect::<PersistResult<Vec<_>>>()?;

    let next_cursor = if items.len() > limit {
        items.pop().expect("overflow item should exist");
        let tail = items
            .last()
            .expect("page with next cursor should retain at least one item");
        Some(encode_cursor(&IncidentProductsCursor {
            source_timestamp_utc: tail.source_timestamp_utc,
            product_id: tail.product_id,
        })?)
    } else {
        None
    };

    super::evolution::compare_narratives(&mut tx, key, &mut items).await?;
    tx.commit().await?;
    Ok(PaginatedResponse { items, next_cursor })
}
