# emwin-cli Server Mode API

Version: 3.0
Last Updated: 2026-04-17
Status: Human-readable summary for `emwin-cli server`

## Overview

`emwin-cli server` exposes a versioned HTTP and SSE API under a flat `/v1/*` namespace.

Contract rules:

- `GET /` serves Swagger UI.
- `GET /openapi.json` serves the generated OpenAPI document.
- There are no `/v1/live/*` or `/v1/archive/*` route prefixes.
- No unversioned compatibility routes are provided.
- When `--openapi-auth-token` or `EMWIN_OPENAPI_AUTH_TOKEN` is set, all `/v1/*` routes require `Authorization: Bearer <token>`.
- `GET /`, `GET /openapi.json`, and Swagger UI asset routes remain public when auth is enabled.

## Endpoints

### Documentation

- `GET /`
- `GET /openapi.json`

### Archive and Incident Resources

- `GET /v1/situation/layers/{layer}`
- `GET /v1/situation/hotspots`
- `GET /v1/situation/summary`
- `GET /v1/incidents`
- `GET /v1/incidents/{office}/{phenomena}/{significance}/{etn}/{event_year}`
- `GET /v1/incidents/{office}/{phenomena}/{significance}/{etn}/{event_year}/products`
- `GET /v1/products`
- `GET /v1/products/{product_id}`
- `GET /v1/products/{product_id}/raw`
- `GET /v1/features`
- `GET /v1/features/geojson`
- `GET /v1/issues`
- `GET /v1/issues/{issue_id}`

### Archive Aggregates

- `GET /v1/aggregates/facets`
- `GET /v1/aggregates/timeseries`
- `GET /v1/aggregates/cells`

### Streams

- `GET /v1/streams/products`
- `GET /v1/streams/incidents`

### Alerting

- `GET|POST /v1/alerting/contact-points`
- `GET|PATCH|DELETE /v1/alerting/contact-points/{id}`
- `POST /v1/alerting/contact-points/{id}/test`
- `GET|POST /v1/alerting/rules`
- `POST /v1/alerting/rules/simulate`
- `GET|PATCH|DELETE /v1/alerting/rules/{id}`
- `POST /v1/alerting/rules/{id}/simulate`
- `GET /v1/alerting/rules/{id}/events`
- `GET /v1/alerting/deliveries`
- `GET|POST /v1/alerting/silences`
- `DELETE /v1/alerting/silences/{id}`

### Operational

- `GET /v1/files`
- `GET /v1/files/{*filename}`
- `GET /v1/health`
- `GET /v1/metrics`

## Persistence-Backed Availability

- `/v1/situation/*`, `/v1/incidents`, `/v1/incidents/{...}`, `/v1/incidents/{...}/products`, `/v1/products`, `/v1/products/{product_id}`, `/v1/products/{product_id}/raw`, `/v1/issues`, `/v1/issues/{issue_id}`, `/v1/features`, `/v1/features/geojson`, `/v1/aggregates/*`, and `/v1/streams/incidents` require `--persist-database-url`.
- `/v1/alerting/*` also requires `--persist-database-url`; the alerting control plane is backed by the same Postgres deployment.
- `POST /v1/alerting/contact-points/{id}/test` can send Apprise tests only when `--alerting-apprise-api-url` or `EMWIN_APPRISE_API_URL` is configured.
- Archive-backed routes return `503` when Postgres-backed archive metadata is not configured.
- `/v1/files/*` serves only the in-memory retained payload cache.
- Persisted S3 or filesystem blobs remain archive storage and are not proxied through `/v1/files/*`.
- `/v1/health` returns `status: "degraded"` and includes archive health details when archive persistence is configured but archive access is failing.

## Incident identity and upgrades

Use the event year after the event tracking number (ETN). For example, request `/v1/incidents/KOAX/FF/W/2001/2025`. Append `/products` for its timeline. Use `event_year=2025` to filter the list. Valid years are 1 through 9999. Discard old cursors and links.

Only operational VTEC records (status `O`) contribute to incidents. A `NEW` record uses the UTC year of issue. For other actions, a matching start time takes precedence. Otherwise, a continuing event can keep its year across January 1 if its validity includes the issue time. If neither rule applies, the server uses the start year or, without a start, the issue year.

Stop writers and workers and back up the database before migration 0008. It rebuilds incidents from retained products and updates existing alert snapshots without creating historical alerts. It cannot restore overwritten product versions. To undo the migration, restore the backup. Do not merge reused ETNs.

## Archive shutdown and recovery

The archive queue is in memory. A live product or a successful download does not prove that the database committed the product. A full queue evicts the oldest waiting request. By default, the worker drops a request after three failed retryable attempts at either the blob or metadata stage. No durable spool restores missing work after a crash.

Ctrl-C and Unix SIGTERM start shutdown. After product processing stops, the server rejects new archive requests and drains accepted writes in order. The worker has 10 seconds, or 1 second after a prior processing failure. This deadline applies only to persistence. Compose allows 20 seconds for the server to stop.

If the worker times out, check the logs for pending requests and writes in progress. A pending request did not start. An interrupted write can leave an object without metadata or a committed transaction without confirmation. Check the archive by filename and source timestamp and verify the stored payload before you resubmit missing products from a retained source. Do not delete an object because a write timed out. An exact replay does not emit another incident change, but product notifications can recur.

## Situation queries

These read-only routes require archive metadata and use the same bearer token as other `/v1` routes. Use RFC 3339 timestamps. The default cutoff is now. An activity window excludes its start and includes its end. Supply all four coordinates for a bounding box: `min_lat`, `max_lat`, `min_lon` and `max_lon`. Each minimum must be less than its maximum.

- `GET /v1/situation/layers/{layer}` returns a GeoJSON feature collection with `layer` and `generated_at`. Use `active_at` for `warnings` or `watches`. Use `start` and `end` for `lsr` and `mcd` (default 6 hours) or `ero` and `spc_outlook` (default 24 hours). The box is optional. The default `limit` is 1000 (1 to 2000).
- `GET /v1/situation/hotspots` requires a box. It returns full GeoJSON cell polygons for activity inside the box. The default geohash `precision` is 4 (2 to 6). The default `limit` is 50 (1 to 200). Cells rank by active incidents, updated incidents, warning products, local storm report bulletins and severe products, then by cell code.
- `GET /v1/situation/summary` returns JSON counts and rankings. Filter by `office`, `state` or a box. The default `top_n` is 5 (1 to 10). The office and state lists count distinct incidents with activity in the window. Without a box, records need no geometry.

Hotspots and summaries accept `end` and a positive `window_minutes` (default 60). A new incident has its first product in the window. An update is any later product, including a cancellation. An incident can count in both groups. Each metric counts each incident or product once per region or cell. A severe product reports wind of at least 70 mph or hail of at least 2 inches.

Situation queries select the last operational product for each incident at the cutoff before they check status and validity. Maps use only its matching segment polygons. Other layers use stored report points or outlook and discussion polygons. If an older record lacks geometry, reprocess its original product to populate the map. Empty results return 200. Invalid selectors return 400. Missing archive configuration returns 503.

## Resource and Query Notes

- `/v1/incidents` exposes the mutable incident projection from the `incidents` table.
- `/v1/incidents/{office}/{phenomena}/{significance}/{etn}/{event_year}/products` returns the archived product timeline for one incident.
- `/v1/products` lists archived products with cursor pagination and the shared archive filter grammar.
- `/v1/products/{product_id}` returns persisted product detail, including `product_json`.
- `/v1/products/{product_id}/raw` returns persisted archived payload bytes.
- `/v1/features` lists archived spatial features with cursor pagination.
- `/v1/features/geojson` emits a bounded GeoJSON `FeatureCollection` over archived spatial features.
- `/v1/aggregates/facets` returns uncursored facet buckets.
- `/v1/aggregates/timeseries` returns uncursored time buckets.
- `/v1/aggregates/cells` returns uncursored geohash cell buckets for `product_count`.
- `/v1/issues` lists archived issue rows.
- `/v1/issues/{issue_id}` fetches one archived issue row.
- Archive resource endpoints accept flat query parameters such as `office=MKX`, `lat=41.42`, and `source_timestamp_after=1775586000`.
- `filename` treats only `*` as a wildcard. Use `office=OAX` for products and `office=KOAX` for incidents.
- `distance_miles` must be finite and greater than zero. Wind and hail thresholds can match different observations in the same product.
- Nested query forms such as `filters.office=...` and `filters[office]=...` are rejected with `400`.
- Archive boolean filters accept `true`, `false`, `1`, or `0`; other non-empty values return `400`.
- Archive size ranges where `min_size > max_size` return `400`.
- `/v1/features`, `/v1/features/geojson`, and `/v1/aggregates/cells` apply spatial filters to each returned geometry or counted feature contribution, not just to product admission.
- `/v1/aggregates/cells` requires a complete bbox (`min_lat`, `max_lat`, `min_lon`, `max_lon`) and caps precision at `6`.

## SSE Streams

### `GET /v1/streams/products`

This is the completed-product SSE stream.

Behavior:

- `id` is a monotonically increasing event id from the live runtime event stream.
- `event` is `product_available` for completed products.
- `data` is a JSON object containing completed file metadata, parsed product summary, and `download_url`.
- Open the stream before fetching the initial snapshot. Buffer events during the fetch and reconcile them with the snapshot.
- The server ignores `Last-Event-ID` because IDs reset on restart. Refresh the snapshot after a reconnect, a lag warning, or a gap in delivery.

Selected query parameters:

- `event`
- `filename`
- `source`, `pil`, `family`, `container`, `wmo_prefix`
- `office`, `office_city`, `office_state`
- `cccc`, `ttaaii`, `afos`, `bbb`, `bbb_kind`
- `has_issues`, `issue_kind`, `issue_code`
- `has_vtec`, `has_ugc`, `has_hvtec`, `has_latlon`, `has_time_mot_loc`, `has_wind_hail`
- `state`, `county`, `zone`, `fire_zone`, `marine_zone`
- `vtec_phenomena`, `vtec_significance`, `vtec_action`, `vtec_office`, `etn`
- `hvtec_nwslid`, `hvtec_severity`, `hvtec_cause`, `hvtec_record`
- `wind_hail_kind`, `min_wind_mph`, `min_hail_inches`
- `lat`, `lon`, `distance_miles`
- `min_lat`, `max_lat`, `min_lon`, `max_lon`
- `min_size`, `max_size`

Examples:

- `GET /v1/streams/products?event=product_available&lat=41.42&lon=-96.17&distance_miles=15`
- `GET /v1/streams/products?event=product_available&min_lat=41.0&max_lat=42.0&min_lon=-97.0&max_lon=-95.0`
- `GET /v1/streams/products?event=product_available&has_wind_hail=true&min_wind_mph=50&min_hail_inches=1.00`

### `GET /v1/streams/incidents`

This is the persisted incident projection SSE stream.

Behavior:

- Changes use `event: incident_change`. A loss sends an unnumbered `warning` regardless of filters. Its fields are `message`, `peer`, `source` and `dropped`. For `upstream`, the count measures missed source changes. For `client`, it measures missed queue messages. A missed warning counts as one message. Refresh the snapshot in either case.
- `data` is a JSON object with `action`, `trigger`, and `incident`.
- Incident actions are `created` and `updated`.
- Open the stream before fetching the initial snapshot. Buffer events during the fetch and reconcile them with the snapshot.
- The server ignores `Last-Event-ID` because IDs reset on restart. Refresh the snapshot from `/v1/incidents` after a reconnect or lag warning.

Supported query parameters:

- `action`
- `office`
- `phenomena`
- `significance`
- `status`
- `etn`

Example:

- `GET /v1/streams/incidents?action=created,updated&office=KOAX&phenomena=FF&significance=W&etn=2001&status=active`

## Alerting Notes

- Contact-point routes manage delivery targets.
- Rule routes manage alert rules and support ad hoc and persisted rule simulation.
- Rules, simulations and silences reject criteria that do not apply to the selected source. For example, use `office` for an incident, not the product field `vtec_office`. If you include `etn` in criteria or stream filters, specify at least one event number.
- `GET /v1/alerting/rules/{id}/events` returns alert rule event audit rows.
- `GET /v1/alerting/deliveries` returns delivery audit rows.
- Silence routes manage alert suppression windows.
- Incident alert simulations use retained `alerting.source_events`; requests earlier than the first retained incident source event are rejected instead of fabricating history.

## Response Notes

- Completed-file payloads include `download_url` values under `/v1/files/...`.
- Incident payloads include `detail_url`, `products_url`, and product links under `/v1/products/...`.
- Archive product payloads include `detail_url` and `raw_url`.
- Archive issue payloads include `detail_url` and `product_url`.
- `/v1/metrics` returns a flat telemetry object; when persistence is enabled it also includes `persistence_*` queue fields.
- Aggregate responses include completeness metadata: `partial`, `approximate`, and `reason`.

## Start Server Mode

```bash
cargo run -p emwin-cli -- server --username you@example.com --bind 127.0.0.1:8080
```

Common options:

- `--bind <ADDR:PORT>`
- `--max-clients <N>`
- `--stats-interval-secs <N>`
- `--file-retention-secs <N>`
- `--max-retained-files <N>`
- `--persist-database-url <URL>`
- `--max-db-connections <N>`
- `--openapi-auth-token <TOKEN>`
- `--alerting-apprise-api-url <URL>`
- `--cors-origin "*"|"https://..."`

## Source of Truth

The generated OpenAPI document at `/openapi.json` is the machine-readable contract.
This document is the human-readable summary. If they disagree, fix the code and regenerate the OpenAPI surface rather than adding parallel route documentation.
