-- Preserve the single road_condition publication gate and the original choice format.
-- Expand only a published pack's independent road answers, never its shadow topics.
CREATE OR REPLACE VIEW published_enrichment AS
SELECT r.product_id,r.source_index,r.profile,r.model,r.pack_sha256,r.content_sha256,
       pub.topic,f.finding,
       CASE WHEN r.profile='lsr-v1' THEN CASE
          WHEN pub.topic='road_condition' AND k.id='road_condition' AND f.finding->>'value' IN ('closed','obstructed','water','hazardous_surface')
               AND f.finding#>>'{answer,choice}'=f.finding->>'value'
               AND f.finding#>'{answer,confidence}'=f.finding->'score'
               THEN 'road_'||(f.finding->>'value')
          WHEN ((pub.topic='road_condition' AND k.id<>'road_condition')
                OR pub.topic IN ('tree_damage','building_damage','power_equipment_damage','power_outage',
                                 'human_harm','delayed_report','estimated_time'))
               AND f.finding->>'value'='affirmed' AND f.finding#>'{answer,noul}'=f.finding->'score'
               THEN k.id
       END END AS lsr_label,
       round((f.finding->'score')::numeric * 100)::integer AS confidence_percent
FROM enrichment_publications pub
JOIN enrichment_results r USING(profile,model,pack_sha256)
JOIN products p ON p.id=r.product_id AND p.enrichment_generation=r.enrichment_generation
    AND p.content_sha256=r.content_sha256
CROSS JOIN LATERAL unnest(CASE
    WHEN r.profile='lsr-v1' AND pub.topic='road_condition' AND NOT (r.result_json ? 'road_condition')
        THEN ARRAY['road_closed','road_obstructed','road_water','road_hazardous_surface']
    ELSE ARRAY[pub.topic] END) AS k(id)
CROSS JOIN LATERAL (SELECT r.result_json->k.id AS finding) f
WHERE r.state='complete' AND r.returned_model=r.model
    AND jsonb_typeof(f.finding->'value')='string'
    AND jsonb_typeof(f.finding->'answer')='object'
    AND jsonb_typeof(f.finding->'score')='number'
    AND f.finding->'score' BETWEEN '0.90'::jsonb AND '1'::jsonb;
