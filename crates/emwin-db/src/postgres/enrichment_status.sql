-- One row per revision, including a release that outlived its last source.
WITH current_results AS NOT MATERIALIZED (
    SELECT r.* FROM enrichment_results r
    JOIN products p ON p.id=r.product_id AND p.enrichment_generation=r.enrichment_generation
        AND p.content_sha256=r.content_sha256
), coverage AS (
    SELECT profile,model,pack_sha256,
           count(*) FILTER (WHERE state='running') AS running,
           count(*) FILTER (WHERE state='retry') AS retry,
           count(*) FILTER (WHERE state='skipped') AS skipped,
           count(*) FILTER (WHERE state='failed') AS failed,
           count(*) FILTER (WHERE state='complete') AS complete
    FROM current_results GROUP BY profile,model,pack_sha256
), counts AS (
    -- Count decisions separately: a single LSR can have four road answers.
    SELECT profile,model,pack_sha256,f.key,
           COALESCE(f.value->>'value','missing') AS outcome, count(*) AS n
    FROM current_results r CROSS JOIN LATERAL jsonb_each(r.result_json) f
    WHERE state='complete' AND returned_model=model
    GROUP BY profile,model,pack_sha256,f.key,outcome
), questions AS (
    SELECT profile,model,pack_sha256,key,jsonb_object_agg(outcome,n) AS outcomes
    FROM counts GROUP BY profile,model,pack_sha256,key
), totals AS (
    SELECT profile,model,pack_sha256,jsonb_object_agg(key,outcomes) AS outcomes
    FROM questions GROUP BY profile,model,pack_sha256
), releases AS (
    SELECT profile,model,pack_sha256,array_agg(topic ORDER BY topic) AS topics
    FROM enrichment_publications GROUP BY profile,model,pack_sha256
)
SELECT profile,model,pack_sha256,COALESCE(running,0) AS running,COALESCE(retry,0) AS retry,
       COALESCE(skipped,0) AS skipped,COALESCE(failed,0) AS failed,COALESCE(complete,0) AS complete,
       COALESCE(outcomes,'{}') AS outcomes,COALESCE(topics,'{}') AS published_topics
FROM coverage FULL JOIN releases USING(profile,model,pack_sha256)
LEFT JOIN totals USING(profile,model,pack_sha256)
ORDER BY profile,model,pack_sha256
