-- Non-VTEC products carry the envelope status. Segment rows carry the resolved status.
ALTER TABLE products ADD COLUMN transmission text NOT NULL DEFAULT 'unknown';
ALTER TABLE product_vtec ADD COLUMN transmission text NOT NULL DEFAULT 'unknown';
-- Canonical lower bounds are nullable: a strict upper limit guarantees no minimum.
ALTER TABLE product_wind_hail ADD COLUMN guaranteed_lower_bound double precision,
    ADD COLUMN threat text;
CREATE INDEX product_wind_hail_scope_idx ON product_wind_hail(product_id,segment_index);
