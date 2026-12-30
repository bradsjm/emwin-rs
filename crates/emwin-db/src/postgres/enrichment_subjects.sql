-- Shared by review and publication. Never accept an answer from superseded text.
SELECT r.product_id,r.source_index,r.completed_at,r.content_sha256,p.filename,p.cccc AS office,
       p.source_timestamp_utc,
       CASE WHEN r.profile='lsr-v1' THEN
           p.product_json->'artifact'->'data'->'reports'->r.source_index->>'remark'
       END AS remark, decision.findings
FROM enrichment_results r
JOIN products p ON p.id=r.product_id AND p.enrichment_generation=r.enrichment_generation
    AND p.content_sha256=r.content_sha256
-- As in migration 0018, prefer an existing legacy road answer over independent labels.
CROSS JOIN LATERAL (
    SELECT CASE WHEN $4='road_condition' AND NOT (r.result_json ? 'road_condition')
        THEN ARRAY['road_closed','road_obstructed','road_water','road_hazardous_surface']
        ELSE ARRAY[$4::text] END AS ids
) keys
CROSS JOIN LATERAL (
    -- Project only the selected decisions. The raw assessment also contains private forecast data.
    SELECT jsonb_object_agg(id,jsonb_strip_nulls(jsonb_build_object(
        'value',answer->'value','score',answer->'score',
        'paragraph_id',answer#>>'{evidence,paragraph_id}','text',answer#>>'{evidence,text}'
    ))) AS findings
    FROM unnest(keys.ids) id
    CROSS JOIN LATERAL (SELECT r.result_json->id AS answer) src
    WHERE jsonb_typeof(answer->'value')='string'
      AND jsonb_typeof(answer->'answer')='object'
      AND jsonb_typeof(answer->'score')='number'
      AND answer->'score' BETWEEN '0'::jsonb AND '1'::jsonb
    HAVING count(*)=cardinality(keys.ids)
) decision
WHERE r.profile=$1 AND r.model=$2 AND r.pack_sha256=$3
  AND r.state='complete' AND r.returned_model=r.model
