-- Parameters: exclusive activity start, inclusive cutoff, envelope, office, state.
WITH params AS (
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
           shape.incomplete, shape.states, coalesce(shape.geom,watch.geom) AS geom,
           jsonb_build_object('areas',shape.areas, 'start_utc',shape.valid_from, 'end_utc',shape.valid_to,
             'cyclone',incident_cyclone(h.office,h.phenomena,h.significance,h.etn,h.event_year,
                CASE WHEN h.active THEN ends ELSE to_timestamp(h.source_timestamp_utc) END),
             'emergency',shape.emergency,'damage_threat',shape.damage_threat,'motion',shape.motion,'measurements',shape.measurements, 'watch_product_id',watch.id,
             'geometry_sources',CASE WHEN shape.geom IS NULL AND watch.geom IS NOT NULL
                              THEN ARRAY['approximate_watch'] ELSE shape.sources END) AS weather
    FROM selected h CROSS JOIN params
    CROSS JOIN LATERAL (
        -- Resolve each area's last action before filtering by status, location or time.
        -- Activity rows describe only the transitions on that particular bulletin.
        WITH latest AS (
            SELECT DISTINCT ON (a.ugc_code) a.*
            FROM incident_area_history a
            WHERE (a.office,a.phenomena,a.significance,a.etn,a.event_year)
                = (h.office,h.phenomena,h.significance,h.etn,h.event_year)
              AND (a.source_timestamp_utc,a.product_id)<=(h.source_timestamp_utc,h.product_id)
              AND (h.active OR a.product_id=h.product_id)
            ORDER BY a.ugc_code,a.source_timestamp_utc DESC,a.product_id DESC,a.segment_index DESC NULLS LAST
        ), areas AS (
            SELECT a.*,b.geom,b.edition FROM latest a
            LEFT JOIN nws_boundaries b ON b.ugc_code=a.ugc_code AND b.fire=(
                substr(a.ugc_code,3,1)='F' OR (a.phenomena='FW' AND substr(a.ugc_code,3,1)='Z'))
            WHERE NOT h.active OR (a.source_status='active' AND
                (a.start_utc IS NULL OR a.start_utc<=ends) AND (a.end_utc IS NULL OR a.end_utc>=ends))
        ), segments AS (
            SELECT a.product_id,a.segment_index, ST_Union(a.geom) AS coverage,
                   count(*) AS remaining, bool_or(a.geom IS NULL) AS missing_boundary,
                   jsonb_agg(jsonb_build_object('ugc_code',a.ugc_code,'action',a.action,
                       'emergency',a.emergency,'damage_threat',a.damage_threat,
                       'product_id',a.product_id,'segment',a.segment_index,'boundary_edition',a.edition,
                       'start_utc',a.start_utc,'end_utc',a.end_utc) ORDER BY a.ugc_code) AS details
            FROM areas a GROUP BY a.product_id,a.segment_index
        ), measurement_sources AS (
            SELECT product_id,segment_index,false AS supplement,product_id AS winner,segment_index AS winning_segment
            FROM segments
            UNION ALL
            -- Only a simultaneous text rendition of the entire original active CAP segment qualifies.
            SELECT peer.product_id,peer.segment_index,true,s.product_id,s.segment_index
            FROM segments s JOIN products p ON p.id=s.product_id AND p.pil='CAP'
            CROSS JOIN LATERAL (
                SELECT a.product_id,a.segment_index
                FROM incident_area_history a JOIN products t ON t.id=a.product_id AND t.pil<>'CAP'
                WHERE (a.office,a.phenomena,a.significance,a.etn,a.event_year)
                     =(h.office,h.phenomena,h.significance,h.etn,h.event_year)
                  AND a.source_timestamp_utc=p.source_timestamp_utc
                  AND EXISTS (SELECT FROM product_wind_hail w
                              WHERE w.product_id=a.product_id AND w.segment_index=a.segment_index)
                GROUP BY a.product_id,a.segment_index
                HAVING bool_and(a.source_status='active' AND a.ugc_code IS NOT NULL)
                   AND array_agg((a.ugc_code,a.action,a.start_utc,a.end_utc) ORDER BY a.ugc_code)
                     = (SELECT array_agg((b.ugc_code,b.action,b.start_utc,b.end_utc) ORDER BY b.ugc_code)
                        FROM incident_area_history b
                        WHERE b.product_id=s.product_id AND b.segment_index=s.segment_index
                          AND (b.office,b.phenomena,b.significance,b.etn,b.event_year)
                             =(h.office,h.phenomena,h.significance,h.etn,h.event_year)
                        HAVING bool_and(b.source_status='active'))
                ORDER BY a.product_id DESC,a.segment_index LIMIT 1
            ) peer WHERE h.active
        ), outlines AS (
            SELECT s.*, product.outline, (product.partial OR product.outline IS NULL) AND s.missing_boundary AS incomplete,
                   CASE WHEN product.outline IS NULL THEN 'administrative'
                        WHEN product.partial THEN 'clipped_product'
                        WHEN product.repaired THEN 'repaired_product'
                        ELSE 'product' END AS provenance,
                   CASE WHEN product.outline IS NULL THEN s.coverage
                        WHEN product.partial THEN ST_CollectionExtract(ST_Intersection(product.outline,s.coverage),3)
                        ELSE product.outline END AS geom
            FROM segments s CROSS JOIN LATERAL (
                -- A polygon from an older shared segment must not reintroduce cancelled areas.
                SELECT ST_Union(ST_CollectionExtract(ST_MakeValid(g.polygon_geom),3)) AS outline,
                       bool_or(NOT ST_IsValid(g.polygon_geom)) AS repaired,
                       s.remaining < (SELECT count(*) FROM incident_area_history t
                          WHERE t.product_id=s.product_id AND t.segment_index IS NOT DISTINCT FROM s.segment_index
                            AND (t.office,t.phenomena,t.significance,t.etn,t.event_year)
                              = (h.office,h.phenomena,h.significance,h.etn,h.event_year)) AS partial
                FROM product_polygons g WHERE g.product_id=s.product_id
                  AND g.segment_index IS NOT DISTINCT FROM s.segment_index
            ) product
        )
        SELECT (SELECT array_agg(DISTINCT left(ugc_code,2)) FILTER (WHERE ugc_code IS NOT NULL) FROM areas) AS states,
               (SELECT jsonb_agg(detail ORDER BY detail->>'ugc_code') FROM segments s,
                   jsonb_array_elements(s.details) detail) AS areas,
               (SELECT bool_or(emergency) FROM areas WHERE source_status='active') AS emergency,
               (SELECT damage_threat FROM areas WHERE source_status='active'
                  ORDER BY threat_rank(damage_threat) DESC NULLS LAST LIMIT 1) AS damage_threat,
               (SELECT min(start_utc) FROM areas) AS valid_from,
               (SELECT CASE WHEN count(end_utc)=count(*) THEN max(end_utc) END FROM areas) AS valid_to,
               (SELECT jsonb_agg(jsonb_build_object('time_utc',m.time_utc,'direction_degrees',m.direction_degrees,
                     'speed_kt',m.speed_kt,'path',ST_AsGeoJSON(m.path_geom)::jsonb,
                     'product_id',s.product_id,'segment',s.segment_index) ORDER BY m.id)
                FROM segments s JOIN product_time_mot_loc m ON s.product_id=m.product_id
                   AND s.segment_index IS NOT DISTINCT FROM m.segment_index) AS motion,
               (SELECT jsonb_agg(jsonb_build_object('kind',w.kind,'value',w.numeric_value,'units',w.units,
                       'comparison',w.comparison,'threat',w.threat,'product_id',s.product_id,'segment',s.segment_index)
                       ORDER BY w.id) FROM measurement_sources s JOIN product_wind_hail w ON s.product_id=w.product_id
                       AND s.segment_index IS NOT DISTINCT FROM w.segment_index
                WHERE NOT s.supplement OR NOT EXISTS (
                    SELECT FROM product_wind_hail native WHERE native.product_id=s.winner
                      AND native.segment_index=s.winning_segment AND native.kind=w.kind
                )) AS measurements,
               array_agg(DISTINCT provenance ORDER BY provenance) FILTER (WHERE geom IS NOT NULL) AS sources,
               bool_or(incomplete OR geom IS NULL OR ST_IsEmpty(geom)) AS incomplete, ST_Union(geom) AS geom FROM outlines
    ) shape
    LEFT JOIN LATERAL (
        -- SAW is national. Use number, type, issuance year and overlapping validity, never WFO.
        SELECT n.id, ST_MakePolygon((SELECT ST_MakeLine(ST_SetSRID(ST_Point(
                   (pt->>'lon')::float8,(pt->>'lat')::float8),4326) ORDER BY ord)
                   FROM jsonb_array_elements(n.outline) WITH ORDINALITY AS ring(pt,ord))) AS geom
        FROM watch_notices n
        WHERE h.significance='A' AND n.phenomena=h.phenomena AND n.number=h.etn
          AND n.action='issue' AND n.outline IS NOT NULL
          AND extract(year FROM to_timestamp(n.source_timestamp_utc) AT TIME ZONE 'UTC')=h.event_year
          AND n.source_timestamp_utc<=extract(epoch FROM ends)
          AND ends BETWEEN n.valid_from AND n.valid_to
          AND NOT EXISTS (SELECT FROM watch_notices newer WHERE
              (newer.source_timestamp_utc,newer.id)>(n.source_timestamp_utc,n.id)
              AND newer.source_timestamp_utc<=extract(epoch FROM ends)
              AND ((newer.number=n.number AND newer.phenomena=n.phenomena) OR newer.replaces=n.number))
        ORDER BY n.source_timestamp_utc DESC,n.id DESC LIMIT 1
    ) watch ON h.active
    WHERE shape.areas IS NOT NULL
      AND (office_filter IS NULL OR h.office=office_filter)
      AND (state_filter IS NULL OR state_filter=ANY(shape.states))
      AND (bounds IS NULL OR ST_Intersects(bounds,coalesce(shape.geom,watch.geom)))
)