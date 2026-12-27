-- A report is an observation, not a bulletin. Keep its source ordinal and UTC
-- instant independent of ingest time. Non-report points belong to their segment.
ALTER TABLE product_search_points
    ADD COLUMN segment_index integer,
    ADD COLUMN observed_at timestamptz,
    ADD COLUMN report_state text;
CREATE INDEX lsr_window ON product_search_points(observed_at, product_id)
    WHERE source_kind='lsr';
CREATE UNIQUE INDEX lsr_ordinal ON product_search_points(product_id,source_index)
    WHERE source_kind='lsr';

-- Equal geometries can describe different risks, days and thresholds.
ALTER TABLE product_polygons ADD COLUMN forecast jsonb;
CREATE INDEX forecast_product ON product_polygons(product_id) WHERE forecast IS NOT NULL;
