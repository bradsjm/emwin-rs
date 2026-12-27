//! Read each situation response from one PostgreSQL statement snapshot.

use super::{PersistResult, sql::geohash_alphabet_sql};
use emwin_service::{
    IncidentKey, SituationBounds, SituationFeature, SituationHotspot, SituationHotspotsQuery,
    SituationLayer, SituationLayerQuery, SituationSummary, SituationSummaryQuery,
};
use sqlx::{PgPool, Row};

/// Bind the exclusive start, inclusive cutoff, envelope, office and state in that order.
/// Pick the winner before applying any interval, office, state or spatial restriction.
const HISTORY: &str = "WITH params AS (
    SELECT $1::timestamptz AS starts, $2::timestamptz AS ends,
           ST_MakeEnvelope(($3::float8[])[1], $3[2], $3[3], $3[4], 4326) AS bounds,
           $4::text AS office_filter, $5::text AS state_filter
), winners AS (
    SELECT DISTINCT ON (office,phenomena,significance,etn,event_year) h.*
    FROM incident_history h, params
    WHERE source_timestamp_utc <= floor(extract(epoch FROM ends))::bigint
    ORDER BY office,phenomena,significance,etn,event_year,source_timestamp_utc DESC,product_id DESC
), selected AS (
    SELECT w.*,true AS active FROM winners w,params
    WHERE source_status='active' AND (start_utc IS NULL OR start_utc<=ends)
      AND (end_utc IS NULL OR end_utc>=ends)
    UNION ALL
    SELECT h.*,false FROM incident_history h,params
    WHERE source_timestamp_utc > floor(extract(epoch FROM starts))::bigint
      AND source_timestamp_utc <= floor(extract(epoch FROM ends))::bigint
), events AS (
    SELECT h.*, (h.office,h.phenomena,h.significance,h.etn,h.event_year) AS event_key,
           p.states, shape.geom
    FROM selected h JOIN products p ON p.id=h.product_id CROSS JOIN params
    LEFT JOIN LATERAL (
        SELECT ST_Union(ST_CollectionExtract(ST_MakeValid(g.polygon_geom),3)) AS geom
        FROM product_polygons g WHERE g.product_id=h.product_id AND EXISTS (
            SELECT FROM product_vtec v WHERE v.product_id=h.product_id AND v.status='O'
            AND (v.office,v.phenomena,v.significance,v.etn)=(h.office,h.phenomena,h.significance,h.etn)
            AND v.segment_index IS NOT DISTINCT FROM g.segment_index)
    ) shape ON true
    WHERE (office_filter IS NULL OR h.office=office_filter)
      AND (state_filter IS NULL OR state_filter=ANY(p.states))
      AND (bounds IS NULL OR ST_Intersects(bounds,shape.geom))
)";

/// Collect product measures once per bulletin, not once per report or observation.
const BULLETINS: &str = ", bulletins AS (
    SELECT p.id,p.family='lsr_bulletin' AS lsr, EXISTS (
        SELECT FROM product_wind_hail w WHERE w.product_id=p.id AND
          ((kind IN ('legacy_hail','max_hail_size') AND numeric_value>=2) OR
           (kind IN ('legacy_wind','max_wind_gust') AND CASE upper(units)
                WHEN 'KT' THEN numeric_value*1.15078 WHEN 'KTS' THEN numeric_value*1.15078
                WHEN 'MPH' THEN numeric_value END >=70))
    ) AS severe
    FROM products p,params
    WHERE p.source_timestamp_utc > floor(extract(epoch FROM starts))::bigint
      AND p.source_timestamp_utc <= floor(extract(epoch FROM ends))::bigint
      AND (office_filter IS NULL OR p.office_code=office_filter)
      AND (state_filter IS NULL OR state_filter=ANY(p.states))
), shapes AS (
    SELECT b.id,b.lsr,b.severe,s.point_geom AS geom FROM bulletins b
    JOIN product_search_points s ON s.product_id=b.id
    WHERE (b.lsr AND s.source_kind='lsr') OR (b.severe AND b.lsr IS NOT TRUE)
    UNION ALL
    SELECT b.id,false,b.severe,ST_MakeValid(g.polygon_geom) FROM bulletins b
    JOIN product_polygons g ON g.product_id=b.id WHERE b.severe
)";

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
                "SELECT id,product_id,point_geom AS geom FROM product_search_points WHERE source_kind='lsr'",
            ),
        ),
        layer => (
            match layer {
                SituationLayer::Mcd => "mcd_bulletin",
                SituationLayer::Ero => "ero_bulletin",
                _ => "spc_outlook_bulletin",
            },
            Some("SELECT id,product_id,polygon_geom AS geom FROM product_polygons"),
        ),
    };
    // Keep full incident polygons when any matching segment intersects the viewport.
    let features = if let Some(source) = source {
        format!("SELECT g.id AS feature_id,g.geom,p.id AS product_id,p.office_code AS office,
            NULL::text AS phenomena,NULL::text AS significance,NULL::bigint AS etn,NULL::integer AS event_year
            FROM ({source}) g JOIN products p ON p.id=g.product_id CROSS JOIN params
            WHERE p.family=$6 AND p.source_timestamp_utc > floor(extract(epoch FROM starts))::bigint
              AND p.source_timestamp_utc<=floor(extract(epoch FROM ends))::bigint
              AND (bounds IS NULL OR ST_Intersects(bounds,g.geom))")
    } else {
        String::from("SELECT NULL::bigint AS feature_id,geom,product_id,office,phenomena,significance,etn,event_year
            FROM events WHERE active AND significance=$6 AND NOT ST_IsEmpty(geom)")
    };
    // Stable tie order keeps repeated bounded requests deterministic.
    let sql=format!("{HISTORY} SELECT f.*,ST_AsGeoJSON(f.geom)::jsonb AS geometry,p.title,p.family,
            p.source_timestamp_utc,p.issue_count,p.vtec_count FROM ({features}) f JOIN products p ON p.id=f.product_id
            ORDER BY p.source_timestamp_utc DESC,p.id DESC,f.office,f.phenomena,f.significance,f.etn,f.event_year,f.feature_id LIMIT $7");
    // Layer requests have no office or state filter.
    let rows = sqlx::query(&sql)
        .bind(q.start)
        .bind(q.end)
        .bind(
            q.bounds
                .map(SituationBounds::coordinates)
                .as_ref()
                .map(|b| b.as_slice()),
        )
        .bind(None::<&str>)
        .bind(None::<&str>)
        .bind(selector)
        .bind(q.limit)
        .fetch_all(pool)
        .await?;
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
                None => format!("{selector}:{}", r.get::<i64, _>("feature_id")),
            };
            SituationFeature {
                id,
                geometry: r.get("geometry"),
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
        SELECT geom,NULL,false,false,NULL,CASE WHEN lsr THEN id END,CASE WHEN severe THEN id END FROM shapes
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
        SELECT count(*) FILTER (WHERE lsr) AS lsr_count,count(*) FILTER (WHERE severe) AS severe_threshold_count
        FROM bulletins b,params WHERE bounds IS NULL OR EXISTS (
            SELECT FROM shapes s WHERE s.id=b.id AND ST_Intersects(s.geom,bounds))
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
