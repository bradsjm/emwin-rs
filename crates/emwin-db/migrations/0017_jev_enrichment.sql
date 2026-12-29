-- Legacy rows have no verified payload digest and remain ineligible.
ALTER TABLE products ADD COLUMN content_sha256 text,
    ADD COLUMN enrichment_generation bigint NOT NULL DEFAULT 1;

-- A claim covers one observation or one accepted segment, not one county.
CREATE TABLE enrichment_results (
    product_id bigint NOT NULL REFERENCES products(id) ON DELETE CASCADE,
    enrichment_generation bigint NOT NULL,
    profile text NOT NULL,
    source_index integer NOT NULL CHECK (source_index >= 0),
    model text NOT NULL,
    pack_sha256 text NOT NULL,
    PRIMARY KEY (product_id, enrichment_generation, profile, source_index, model, pack_sha256),
    content_sha256 text NOT NULL,
    state text NOT NULL CHECK (state IN ('running','retry','complete','skipped','failed')),
    attempts integer NOT NULL CHECK (attempts > 0),
    lease_until timestamptz,
    next_attempt_at timestamptz,
    failure_code text,
    input_sha256 text,
    returned_model text,
    input_tokens bigint CHECK (input_tokens >= 0),
    output_tokens bigint CHECK (output_tokens >= 0),
    completed_at timestamptz,
    result_json jsonb,
    CHECK ((state='running') = (lease_until IS NOT NULL)),
    CHECK ((state='retry') = (next_attempt_at IS NOT NULL)),
    CHECK (state <> 'complete' OR (
        completed_at IS NOT NULL AND input_sha256 IS NOT NULL AND returned_model IS NOT NULL
        AND returned_model=model AND input_tokens IS NOT NULL AND output_tokens IS NOT NULL
        AND result_json IS NOT NULL AND jsonb_typeof(result_json)='object'))
);
CREATE INDEX enrichment_due ON enrichment_results(next_attempt_at) WHERE state='retry';
CREATE INDEX enrichment_expiry ON enrichment_results(lease_until) WHERE state='running';

-- An empty publication list keeps every new revision in shadow mode.
CREATE TABLE enrichment_publications (
    profile text NOT NULL, topic text NOT NULL, model text NOT NULL, pack_sha256 text NOT NULL,
    PRIMARY KEY (profile, topic)
);

-- A missing, superseded or malformed answer never suppresses an official row.
CREATE VIEW published_enrichment AS
SELECT r.product_id,r.source_index,r.profile,r.model,r.pack_sha256,r.content_sha256,
       pub.topic,f.finding,
       CASE WHEN r.profile='lsr-v1' THEN CASE
          WHEN pub.topic='road_condition' AND f.finding->>'value' IN ('closed','obstructed','water','hazardous_surface')
               AND f.finding#>>'{answer,choice}'=f.finding->>'value'
               AND f.finding#>'{answer,confidence}'=f.finding->'score'
               THEN 'road_'||(f.finding->>'value')
          WHEN pub.topic IN ('tree_damage','building_damage','power_equipment_damage','power_outage',
                             'human_harm','delayed_report','estimated_time')
               AND f.finding->>'value'='affirmed' AND f.finding#>'{answer,noul}'=f.finding->'score'
               THEN pub.topic
       END END AS lsr_label,
       round((f.finding->'score')::numeric * 100)::integer AS confidence_percent
FROM enrichment_publications pub
JOIN enrichment_results r USING(profile,model,pack_sha256)
JOIN products p ON p.id=r.product_id AND p.enrichment_generation=r.enrichment_generation
    AND p.content_sha256=r.content_sha256
CROSS JOIN LATERAL (SELECT r.result_json->pub.topic AS finding) f
WHERE r.state='complete' AND r.returned_model=r.model
    AND jsonb_typeof(f.finding->'value')='string'
    AND jsonb_typeof(f.finding->'answer')='object'
    AND jsonb_typeof(f.finding->'score')='number'
    AND f.finding->'score' BETWEEN '0.90'::jsonb AND '1'::jsonb;

