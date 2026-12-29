-- Existing rules have no activation history. Use their last known edit.
ALTER TABLE alerting.rules ADD COLUMN activated_at TIMESTAMPTZ;
UPDATE alerting.rules SET activated_at = updated_at;
ALTER TABLE alerting.rules ALTER COLUMN activated_at SET NOT NULL,
    ALTER COLUMN activated_at SET DEFAULT statement_timestamp();

-- A missing row means that no poll has been observed.
CREATE TABLE alerting.worker_status (
    singleton BOOLEAN PRIMARY KEY CHECK (singleton),
    last_poll_at TIMESTAMPTZ NOT NULL
);
