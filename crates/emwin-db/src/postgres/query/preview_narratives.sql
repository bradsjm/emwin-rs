-- Include earlier pages, but only for official incidents represented on this review page.
WITH limits AS (
    SELECT office,phenomena,significance,etn,event_year,max(source_timestamp_utc) AS cutoff
    FROM unnest($5::bigint[], $6::integer[]) page(product_id,segment_index)
    JOIN incident_area_history USING (product_id,segment_index)
    WHERE lower(phenomena)||'-w-v1'=$1 AND significance='W'
    GROUP BY office,phenomena,significance,etn,event_year
), history AS (
    -- Match the public timeline's last effective segment per product and area.
    SELECT DISTINCT ON (office,phenomena,significance,etn,event_year,source_timestamp_utc,product_id,ugc_code)
        office,phenomena,significance,etn,event_year,source_timestamp_utc,product_id,ugc_code,
        segment_index,action,source_status,end_utc
    FROM limits JOIN incident_area_history USING (office,phenomena,significance,etn,event_year)
    WHERE source_timestamp_utc<=cutoff
    ORDER BY office,phenomena,significance,etn,event_year,source_timestamp_utc,product_id,ugc_code,
             segment_index DESC NULLS LAST
)
SELECT h.*,r.profile,r.model,r.pack_sha256,r.content_sha256,r.result_json->$4::text AS finding,
       round((r.result_json->$4::text->'score')::numeric * 100)::integer AS confidence_percent
FROM history h JOIN products p ON p.id=h.product_id
LEFT JOIN enrichment_results r ON r.product_id=h.product_id AND r.source_index=h.segment_index
    AND r.profile=$1 AND r.model=$2 AND r.pack_sha256=$3
    AND r.content_sha256=p.content_sha256 AND r.enrichment_generation=p.enrichment_generation
    AND r.state='complete' AND r.returned_model=r.model
    AND jsonb_typeof(r.result_json->$4::text->'value')='string'
    AND jsonb_typeof(r.result_json->$4::text->'answer')='object'
    AND jsonb_typeof(r.result_json->$4::text->'score')='number'
    AND r.result_json->$4::text->'score' BETWEEN '0.90'::jsonb AND '1'::jsonb
ORDER BY h.source_timestamp_utc,h.product_id,h.segment_index NULLS FIRST,h.ugc_code
