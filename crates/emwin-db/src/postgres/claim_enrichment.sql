-- Only inspect the selected family and revisions. Never advance a persistent cursor.
WITH candidates AS (
    SELECT p.id, p.enrichment_generation, p.content_sha256, s.profile, s.source_index,
           $3::jsonb->>s.profile AS pack, p.ingested_at
    FROM products p
    CROSS JOIN LATERAL (
        SELECT 'lsr-v1' AS profile, point.source_index
        FROM product_search_points point
        WHERE $3::jsonb ? 'lsr-v1' AND p.family='lsr_bulletin'
          AND p.transmission IN ('operational','unknown')
          AND point.product_id=p.id AND point.source_kind='lsr'
        UNION ALL
        SELECT lower(v.phenomena)||'-w-v1', v.segment_index
        FROM product_vtec v
        WHERE v.transmission='operational' AND v.product_id=p.id AND v.segment_index IS NOT NULL
          AND v.status='O' AND v.significance='W' AND v.phenomena IN ('FF','TO','SV')
          AND $3::jsonb ? (lower(v.phenomena)||'-w-v1')
        GROUP BY v.phenomena,v.segment_index
    ) s
    LEFT JOIN enrichment_results r ON r.product_id=p.id AND r.enrichment_generation=p.enrichment_generation
      AND r.profile=s.profile AND r.source_index=s.source_index AND r.model=$2
      AND r.pack_sha256=$3::jsonb->>s.profile
    WHERE p.content_sha256 IS NOT NULL AND p.ingested_at >= $1
      AND (r.product_id IS NULL OR r.next_attempt_at<=now() OR (r.lease_until<=now() AND r.attempts<4))
    ORDER BY p.ingested_at, p.id, s.source_index, s.profile LIMIT 32
), candidate AS (
    SELECT * FROM candidates ORDER BY ingested_at,id,source_index,profile LIMIT 1
), claimed AS (
    INSERT INTO enrichment_results AS r
        (product_id,enrichment_generation,profile,source_index,model,pack_sha256,content_sha256,state,attempts,lease_until)
    SELECT id,enrichment_generation,profile,source_index,$2,pack,content_sha256,'running',1,now()+interval '180 seconds'
    FROM candidate
    ON CONFLICT (product_id,enrichment_generation,profile,source_index,model,pack_sha256)
    DO UPDATE SET state='running',attempts=r.attempts+1,lease_until=EXCLUDED.lease_until,
                  next_attempt_at=NULL,failure_code=NULL
    WHERE r.next_attempt_at<=now() OR (r.lease_until<=now() AND r.attempts<4)
    RETURNING *
)
SELECT c.*,p.source_timestamp_utc,
    CASE WHEN c.profile='lsr-v1' THEN p.product_json->'artifact'->'data'->'reports'->c.source_index
         ELSE (SELECT jsonb_agg(jsonb_build_array(v.office,v.phenomena,v.significance,v.etn,v.action) ORDER BY v.id)
               FROM product_vtec v WHERE v.product_id=p.id AND v.segment_index=c.source_index)
    END AS subject
-- A NULL claim means another worker won. Only an empty candidate means idle.
FROM candidate LEFT JOIN claimed c ON true JOIN products p ON p.id=candidate.id
