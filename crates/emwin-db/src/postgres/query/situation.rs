//! Read each situation response from one PostgreSQL snapshot.

use super::{PersistResult, sql::geohash_alphabet_sql};
use emwin_service::{
    IncidentKey, SituationBounds, SituationFeature, SituationHotspot, SituationHotspotsQuery,
    SituationLayer, SituationLayerQuery, SituationSummary, SituationSummaryQuery,
};
use sqlx::{PgPool, Row};

/// Bind the exclusive start, inclusive cutoff, envelope, office and state in that order.
/// Pick the winner before applying any interval, office, state or spatial restriction.
const HISTORY: &str = include_str!("situation_history.sql");

/// Count reports by observation, but deduplicate severe measurements by source bulletin.
const BULLETINS: &str = ", severe_segments AS (
    SELECT DISTINCT p.id,w.segment_index
    FROM products p JOIN product_wind_hail w ON w.product_id=p.id CROSS JOIN params
    WHERE p.source_timestamp_utc > floor(extract(epoch FROM starts))::bigint
      AND p.source_timestamp_utc <= floor(extract(epoch FROM ends))::bigint
      AND (office_filter IS NULL OR p.office_code=office_filter)
      AND p.transmission IN ('operational','unknown')
      AND (NOT p.has_vtec OR EXISTS (SELECT FROM product_vtec v WHERE v.product_id=p.id
            AND v.segment_index IS NOT DISTINCT FROM w.segment_index AND v.status='O'))
      AND (state_filter IS NULL OR EXISTS (SELECT FROM product_ugc_areas a WHERE a.product_id=p.id
            AND a.segment_index IS NOT DISTINCT FROM w.segment_index AND a.state=state_filter))
      AND ((w.kind IN ('legacy_hail','max_hail_size') AND w.guaranteed_lower_bound>=2) OR
           (w.kind IN ('legacy_wind','max_wind_gust') AND w.guaranteed_lower_bound>=70))
), shapes AS (
    SELECT s.id AS lsr_id,NULL::bigint AS severe_id,s.point_geom AS geom
    FROM product_search_points s JOIN products p ON p.id=s.product_id CROSS JOIN params
    WHERE s.source_kind='lsr' AND s.observed_at>starts AND s.observed_at<=ends
      AND p.source_timestamp_utc<=floor(extract(epoch FROM ends))::bigint
      AND (office_filter IS NULL OR p.office_code=office_filter)
      AND (state_filter IS NULL OR s.report_state=state_filter)
    UNION ALL
    SELECT NULL,b.id,local.geom FROM severe_segments b LEFT JOIN LATERAL (
        SELECT s.point_geom AS geom FROM product_search_points s
        WHERE s.product_id=b.id AND s.segment_index IS NOT DISTINCT FROM b.segment_index
        UNION ALL
        SELECT ST_MakeValid(g.polygon_geom) FROM product_polygons g
        WHERE g.product_id=b.id AND g.segment_index IS NOT DISTINCT FROM b.segment_index
    ) local ON true
)";

/// Compare complete active sets before limiting the response to 200 keys.
pub(crate) async fn get_point_context(
    pool: &PgPool,
    q: emwin_service::PointContextQuery,
) -> PersistResult<emwin_service::PointContext> {
    // Reuse the map's clipped active geometries without activity rows or filters.
    let sql = format!(
        "{HISTORY} SELECT office,phenomena,significance,etn,event_year,
        CASE WHEN ST_Covers(geom,ST_SetSRID(ST_Point($6,$7),4326)) THEN true
             WHEN NOT incomplete THEN false END AS covered
        FROM events WHERE active AND significance='W'"
    );
    // One stable view prevents a concurrent update from fabricating a transition.
    let mut tx = pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *tx)
        .await?;
    // Missing keys mean no active warning, unlike present rows with unknown geometry.
    let mut comparison = std::collections::BTreeMap::new();
    for (i, cutoff) in [q.since, q.at].into_iter().enumerate() {
        // A zero activity interval leaves only the active winners.
        let rows = sqlx::query(&sql)
            .bind(cutoff)
            .bind(cutoff)
            .bind(None::<Vec<f64>>)
            .bind(None::<String>)
            .bind(None::<String>)
            .bind(q.lon)
            .bind(q.lat)
            .fetch_all(&mut *tx)
            .await?;
        for row in rows {
            // Compare by the complete official identity.
            let key = IncidentKey {
                office: row.get("office"),
                phenomena: row.get("phenomena"),
                significance: row.get("significance"),
                etn: row.get("etn"),
                event_year: row.get("event_year"),
            };
            comparison.entry(key).or_insert([Some(false); 2])[i] = row.get("covered");
        }
    }
    tx.commit().await?;
    // Classify unknowns before computing definitive changes.
    let mut result = emwin_service::PointContext {
        since: q.since,
        at: q.at,
        entered: vec![],
        remaining: vec![],
        left: vec![],
        unknown: vec![],
        truncated: false,
    };
    // Apply one response budget across all four lists, in full incident-key order.
    comparison.retain(|_, pair| *pair != [Some(false), Some(false)]);
    result.truncated = comparison.len() > 200;
    for (key, pair) in comparison.into_iter().take(200) {
        // A positive match on a known component already proved coverage.
        let list = match pair {
            [Some(false), Some(false)] => continue,
            [Some(true), Some(true)] => &mut result.remaining,
            [Some(false), Some(true)] => &mut result.entered,
            [Some(true), Some(false)] => &mut result.left,
            _ => &mut result.unknown,
        };
        list.push(key);
    }
    Ok(result)
}

/// Fetch a layer without synthesizing geometry from bulletin text.
pub(crate) async fn list_situation_layer(
    pool: &PgPool,
    q: SituationLayerQuery,
) -> PersistResult<Vec<SituationFeature>> {
    // Bind the layer discriminator instead of interpolating user input into SQL.
    let (selector, source) = match q.layer {
        SituationLayer::Warnings => ("W", None),
        SituationLayer::Watches => ("A", None),
        SituationLayer::Lsr => (
            "lsr_bulletin",
            Some(
                "SELECT s.source_index AS id,s.product_id,s.point_geom AS geom,
                  (p.product_json#>'{artifact,data,reports}'->s.source_index) ||
                   jsonb_build_object('observed_at',s.observed_at,'geometry_sources',ARRAY['report']) ||
                   CASE WHEN labels IS NULL THEN '{}'::jsonb ELSE jsonb_build_object('lsr_labels',labels) END AS weather
                 FROM product_search_points s JOIN products p ON p.id=s.product_id CROSS JOIN params
                 LEFT JOIN (SELECT product_id,source_index,jsonb_agg(lsr_label ORDER BY lsr_label) AS labels
                    FROM published_enrichment WHERE lsr_label IS NOT NULL
                    GROUP BY product_id,source_index) published
                   ON published.product_id=s.product_id AND published.source_index=s.source_index
                 WHERE s.source_kind='lsr' AND s.observed_at>starts AND s.observed_at<=ends
                   AND ($8::jsonb IS NULL OR labels @> $8::jsonb)",
            ),
        ),
        layer => (
            match layer {
                SituationLayer::Mcd => "mcd_bulletin",
                SituationLayer::Ero => "ero_bulletin",
                _ => "spc_outlook_bulletin",
            },
            Some("SELECT polygon_index AS id,product_id,polygon_geom AS geom,forecast AS weather
                FROM product_polygons g JOIN products p ON p.id=g.product_id CROSS JOIN params
                WHERE forecast IS NOT NULL
                  AND (forecast->>'valid_from')::timestamptz <= coalesce($8::timestamptz,ends)
                  AND (forecast->>'valid_to')::timestamptz > coalesce($8::timestamptz,starts)
                  AND NOT EXISTS (
                    SELECT FROM products newer
                    CROSS JOIN LATERAL jsonb_array_elements(coalesce(
                       newer.product_json#>'{artifact,data,days}',
                       jsonb_build_array(newer.product_json#>'{artifact,data}'))) AS other(slot)
                    WHERE newer.family=p.family AND newer.afos=p.afos
                      AND (newer.source_timestamp_utc,newer.id)>(p.source_timestamp_utc,p.id)
                      AND newer.source_timestamp_utc<=floor(extract(epoch FROM ends))::bigint
                      AND newer.transmission IN ('operational','unknown')
                      AND ((other.slot->>'discussion_number'=g.forecast->>'discussion_number'
                           AND newer.source_timestamp_utc-p.source_timestamp_utc<86400)
                          OR (other.slot->>'day'=g.forecast->>'day'
                           AND other.slot->>'valid_to'=g.forecast->>'valid_to')))"),
        ),
    };
    // Keep full incident polygons when any matching segment intersects the viewport.
    let features = if let Some(source) = source {
        format!("SELECT g.id::bigint AS feature_id,g.geom,g.weather,p.id AS product_id,p.office_code AS office,
            NULL::text AS phenomena,NULL::text AS significance,NULL::bigint AS etn,NULL::integer AS event_year
            FROM ({source}) g JOIN products p ON p.id=g.product_id CROSS JOIN params
            WHERE p.family=$6 AND p.transmission IN ('operational','unknown')
              AND p.source_timestamp_utc<=floor(extract(epoch FROM ends))::bigint
              AND (bounds IS NULL OR ST_Intersects(bounds,g.geom))")
    } else {
        String::from("SELECT NULL::bigint AS feature_id,geom,weather,product_id,office,phenomena,significance,etn,event_year
            FROM events WHERE active AND significance=$6 AND NOT ST_IsEmpty(geom)")
    };
    // Stable tie order keeps repeated bounded requests deterministic.
    let sql=format!("{HISTORY} SELECT f.*,ST_AsGeoJSON(f.geom)::jsonb AS geometry,p.title,p.family,
            p.source_timestamp_utc,p.issue_count,p.vtec_count FROM ({features}) f JOIN products p ON p.id=f.product_id
            ORDER BY p.source_timestamp_utc DESC,p.id DESC,f.office,f.phenomena,f.significance,f.etn,f.event_year,f.feature_id LIMIT $7");
    // Layer requests have no office or state filter.
    let bounds = q.bounds.map(SituationBounds::coordinates);
    // Supply only the parameters required by this layer.
    let mut request = sqlx::query(&sql)
        .bind(q.start)
        .bind(q.end)
        .bind(bounds.as_ref().map(|b| b.as_slice()))
        .bind(None::<&str>)
        .bind(None::<&str>)
        .bind(selector)
        .bind(q.limit);
    if matches!(
        q.layer,
        SituationLayer::Mcd | SituationLayer::Ero | SituationLayer::SpcOutlook
    ) {
        request = request.bind(q.valid_at);
    }
    if q.layer == SituationLayer::Lsr {
        request = request.bind(q.lsr_label.map(sqlx::types::Json));
    }
    // Apply either optional selector before the ordered layer limit.
    let rows = request.fetch_all(pool).await?;
    Ok(rows
        .into_iter()
        .map(|r| {
            // The qualified key identifies one merged incident feature.
            let incident = r
                .get::<Option<i32>, _>("event_year")
                .map(|event_year| IncidentKey {
                    event_year,
                    office: r.get("office"),
                    phenomena: r.get("phenomena"),
                    significance: r.get("significance"),
                    etn: r.get("etn"),
                });
            // Product features have independent row IDs within their source table.
            let id = match &incident {
                Some(k) => format!(
                    "{}/{}/{}/{}/{}",
                    k.office, k.phenomena, k.significance, k.etn, k.event_year
                ),
                None => format!(
                    "{selector}:{}:{}",
                    r.get::<i64, _>("product_id"),
                    r.get::<i64, _>("feature_id")
                ),
            };
            SituationFeature {
                id,
                geometry: r.get("geometry"),
                weather: r.get("weather"),
                product_id: r.get("product_id"),
                title: r.get("title"),
                office: r.get("office"),
                family: r.get("family"),
                source_timestamp_utc: r.get("source_timestamp_utc"),
                issue_count: r.get("issue_count"),
                vtec_count: r.get("vtec_count"),
                incident,
            }
        })
        .collect())
}

/// Clip first so cells outside the viewport cannot enter the ranking.
pub(crate) async fn list_situation_hotspots(
    pool: &PgPool,
    q: SituationHotspotsQuery,
) -> PersistResult<Vec<SituationHotspot>> {
    // Traverse only geohash prefixes intersecting a qualifying clipped feature.
    let alphabet = geohash_alphabet_sql();
    // Deduplicate incident keys and product IDs independently in each cell.
    let sql=format!("{HISTORY}{BULLETINS}, features AS (
        SELECT geom, event_key,active,NOT active AND first_product_id<>product_id AS updated,
               CASE WHEN NOT active AND significance='W' THEN product_id END AS warning_id,
               NULL::bigint AS lsr_id,NULL::bigint AS severe_id FROM events
        WHERE active OR first_product_id<>product_id OR significance='W'
        UNION ALL
        SELECT geom,NULL,false,false,NULL,lsr_id,severe_id FROM shapes
    ), clipped AS MATERIALIZED (
        SELECT f.*,ST_Intersection(geom,bounds) AS clipped_geom FROM features f,params
        WHERE ST_Intersects(geom,bounds)
    ) SELECT cell,ST_AsGeoJSON(ST_SetSRID(ST_GeomFromGeoHash(cell),4326))::jsonb AS geometry,
          count(DISTINCT event_key) FILTER (WHERE active) AS active_incident_count,
          count(DISTINCT event_key) FILTER (WHERE updated) AS updated_incident_count,
          count(DISTINCT warning_id) AS warning_product_count,count(DISTINCT lsr_id) AS lsr_count,
          count(DISTINCT severe_id) AS severe_threshold_count
        FROM clipped CROSS JOIN LATERAL (
            WITH RECURSIVE prefixes(cell) AS (
                VALUES (''::text) UNION ALL SELECT cell||chars.ch FROM prefixes CROSS JOIN {alphabet} AS chars(ch)
                WHERE char_length(cell)<$6 AND ST_Intersects(clipped_geom,ST_SetSRID(ST_GeomFromGeoHash(cell||chars.ch),4326))
            ) SELECT cell FROM prefixes WHERE char_length(cell)=$6
        ) hits GROUP BY cell ORDER BY 3 DESC,4 DESC,5 DESC,6 DESC,7 DESC,cell LIMIT $7");
    // Bind the validated viewport and cell budget.
    let rows = sqlx::query(&sql)
        .bind(q.start)
        .bind(q.end)
        .bind(q.bounds.coordinates().as_slice())
        .bind(None::<&str>)
        .bind(None::<&str>)
        .bind(q.precision)
        .bind(q.limit)
        .fetch_all(pool)
        .await?;
    Ok(rows
        .into_iter()
        .map(|r| SituationHotspot {
            cell: r.get("cell"),
            geometry: r.get("geometry"),
            active_incident_count: r.get("active_incident_count"),
            updated_incident_count: r.get("updated_incident_count"),
            warning_product_count: r.get("warning_product_count"),
            lsr_count: r.get("lsr_count"),
            severe_threshold_count: r.get("severe_threshold_count"),
        })
        .collect())
}

/// Count current state separately from new and updated events in the window.
pub(crate) async fn get_situation_summary(
    pool: &PgPool,
    q: SituationSummaryQuery,
) -> PersistResult<SituationSummary> {
    // Without a viewport, bulletins and incidents need not have any geometry.
    let sql=format!("{HISTORY}{BULLETINS}, totals AS (
        SELECT count(*) FILTER (WHERE active) AS active_incident_count,
          count(DISTINCT event_key) FILTER (WHERE NOT active AND product_id=first_product_id) AS new_incident_count,
          count(DISTINCT event_key) FILTER (WHERE NOT active AND product_id<>first_product_id) AS updated_incident_count,
          count(*) FILTER (WHERE active AND significance='A') AS active_watch_count FROM events
    ), products_in_view AS (
        SELECT count(DISTINCT lsr_id) AS lsr_count,count(DISTINCT severe_id) AS severe_threshold_count
        FROM shapes,params WHERE bounds IS NULL OR ST_Intersects(geom,bounds)
    ), groups AS (
        SELECT 'phenomena' AS kind,phenomena AS value,count(*) AS count FROM events WHERE active GROUP BY phenomena
        UNION ALL SELECT 'offices',office,count(DISTINCT event_key) FROM events WHERE NOT active GROUP BY office
        UNION ALL SELECT 'states',state,count(DISTINCT event_key) FROM events,unnest(states) state WHERE NOT active GROUP BY state
    ), ranked AS (
        SELECT *,row_number() OVER (PARTITION BY kind ORDER BY count DESC,value) AS rank FROM groups
    ), lists AS (
        SELECT kind,jsonb_agg(jsonb_build_object('value',value,'count',count) ORDER BY rank) AS items
        FROM ranked WHERE kind='phenomena' OR rank<=$6 GROUP BY kind
    ) SELECT to_jsonb(totals)||to_jsonb(products_in_view)||jsonb_build_object(
        'start',starts,'end',ends,
        'active_incidents_by_phenomena',coalesce((SELECT items FROM lists WHERE kind='phenomena'),'[]'),
        'top_offices',coalesce((SELECT items FROM lists WHERE kind='offices'),'[]'),
        'top_states',coalesce((SELECT items FROM lists WHERE kind='states'),'[]'))
        FROM totals,products_in_view,params");
    // Decode grouped counts with the same service contract returned over HTTP.
    let summary = sqlx::query_scalar::<_, sqlx::types::Json<SituationSummary>>(&sql)
        .bind(q.start)
        .bind(q.end)
        .bind(
            q.bounds
                .map(SituationBounds::coordinates)
                .as_ref()
                .map(|b| b.as_slice()),
        )
        .bind(q.office)
        .bind(q.state)
        .bind(q.top_n)
        .fetch_one(pool)
        .await?;
    Ok(summary.0)
}
