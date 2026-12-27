-- Use the same immutable SAW detail that the product API returns. The bulletin
-- describes the outline as approximate; it cannot override active county coverage.
CREATE INDEX saw_by_time ON products(source_timestamp_utc DESC) WHERE artifact_kind='saw';

CREATE VIEW watch_notices AS
SELECT p.id, p.source_timestamp_utc, (data->>'watch_number')::integer AS number,
       (data->>'replaces_watch_number')::integer AS replaces,
       CASE data->>'watch_type' WHEN 'tornado' THEN 'TO' WHEN 'severe_thunderstorm' THEN 'SV' END AS phenomena,
       (data->>'valid_from')::timestamptz AS valid_from, (data->>'valid_to')::timestamptz AS valid_to,
       data->>'action' AS action, data->'polygon' AS outline
FROM products p CROSS JOIN LATERAL (SELECT p.product_json#>'{artifact,data}' AS data) parsed
WHERE artifact_kind='saw' AND data->>'is_test'='false';
