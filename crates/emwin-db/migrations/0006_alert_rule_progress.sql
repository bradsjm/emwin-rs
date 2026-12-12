-- Preserve finished rule decisions until the source is fully processed.
ALTER TABLE alerting.source_events
    ADD COLUMN completed_rule_ids BIGINT[] NOT NULL DEFAULT '{}';
