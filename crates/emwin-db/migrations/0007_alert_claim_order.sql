-- Let each claim stop at its limit without sorting the entire pending queue.
CREATE INDEX alerting_source_events_claim_order_idx
    ON alerting.source_events (COALESCE(claimed_at, created_at), id)
    WHERE processed_at IS NULL;

-- Match both branches of the delivery predicate, including expired claims.
CREATE INDEX alerting_delivery_attempts_claim_order_idx
    ON alerting.delivery_attempts (COALESCE(claimed_at, next_retry_at, created_at), id)
    WHERE status IN ('pending', 'retry_pending') OR status = 'in_progress';
