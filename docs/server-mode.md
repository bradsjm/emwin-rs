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
- `GET /v1/situation/point`
- `GET /v1/incidents/{office}/{phenomena}/{significance}/{etn}/{event_year}/context`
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

- `GET /v1/alerting/status`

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
- `/v1/health` returns HTTP `200` with `status: "ok"` only when `freshness.state` is `"receiving"` and `archive.healthy` is `true`. Otherwise it returns `status: "degraded"` with `freshness` and `archive` details.

### Health and feed freshness

`GET /v1/health` reports live ingest progress in `freshness` without querying PostgreSQL.

- `freshness` contains `state`, `received_ago_secs`, `processed_ago_secs`, `persisted_ago_secs`, and `persistence_enabled`.
- Stage ages are whole seconds or `null` when no success has occurred on the current connection.
- Required stages are receipt, processing, and persistence when `persistence_enabled` is `true`. Reconnecting resets progress until a new receipt and required downstream successes complete.
- The server uses the greatest age across required stages. For a required stage without progress, it measures elapsed time since connection and keeps that age `null` in JSON.
- `freshness.state` uses the first matching condition:
  - `disconnected`: no active upstream connection.
  - `stale`: greatest required stage age is at least 300 seconds.
  - `delayed`: greatest required stage age is at least 90 seconds.
  - `waiting`: connected, with at least one required stage still `null`.
  - `receiving`: connected, with all required stages below 90 seconds.

The 90-second and 300-second thresholds distinguish a quiet interval from a prolonged stall. They do not measure individual warning validity. An archive read does not clear a feed stall.

## Incident identity and upgrades

Use the event year after the event tracking number (ETN). For example, request `/v1/incidents/KOAX/FF/W/2001/2025`. Append `/products` for its timeline. Use `event_year=2025` to filter the list. Valid years are 1 through 9999. Discard old cursors and links.

Only operational VTEC records (status `O`) contribute to incidents. A `NEW` record uses the UTC year of issue. For other actions, a matching start time takes precedence. Otherwise, a continuing event can keep its year across January 1 if its validity includes the issue time. If neither rule applies, the server uses the start year or, without a start, the issue year.

Scheduled `EXP` bulletins keep the `EXP` action and use the VTEC end time, not the UGC purge time. An incident stays active through its inclusive VTEC end time and projects as `expired` in current reads once that finite end passes. `CAN` and `UPG` end scope immediately. A missing or past `EXP` end is terminal, and `EXP` never reopens a cancelled, upgraded, or expired scope.

**Migration 0016 requires a fresh archive and a separate payload path.** Do not point this version at a populated older database. Startup detects existing EMWIN tables without the new schema and refuses to start before SQLx runs migrations. Reconnecting to a database already on migration 0016 succeeds.

1. Stop all previous writers and alert workers. Leave the previous database, payload storage, and configuration untouched for rollback.
2. Create an empty PostgreSQL database with PostGIS and a separate payload path. Point the server, query CLI, and alert worker to the new database. Do not import old alert queues.
3. Start the server. Verify `/v1/health` and check a known product. A fresh archive has no historical coverage until it receives source products.
4. Recreate alert rules, contact points, and silences. Simulate rules before enabling deliveries.
5. If startup or migration fails, keep new alert workers stopped. To roll back, stop the new processes and start the previous binaries with the untouched previous database and payload path.

### Weather Wire archive upgrade

**Migration 0014 changes the product key.** Older writers cannot write to the migrated database. After new messages arrive, the old key can reject valid products.

For archives at migration 0009 or later:

1. Stop all writers and alert workers before you start the new version.
2. Back up the database and payloads together.
3. Start the new server. Verify `/v1/health` and check a known product before you restart the alert workers.
4. To roll back, stop the new processes and restore the backup to a separate database and payload location. Keep the migrated archive for reconciliation.

The archive keeps existing product IDs. It cannot recover overwritten revisions.

## Archive shutdown and recovery

The archive queue is in memory. A live product or a successful download does not prove that the database committed the product. A full queue evicts the oldest waiting request. By default, the worker drops a request after three failed retryable attempts at either the blob or metadata stage. No durable spool restores missing work after a crash.

Ctrl-C and Unix SIGTERM start shutdown. After product processing stops, the server rejects new archive requests and drains accepted writes in order. The worker has 10 seconds, or 1 second after a prior processing failure. This deadline applies only to persistence. Compose allows 20 seconds for the server to stop.

If the worker times out, check the logs for pending requests and writes in progress. A pending request did not start. An interrupted write can leave an object without metadata or a committed transaction without confirmation. Check the archive by filename and source timestamp. For Weather Wire, also check the message ID if present. Distinct IDs identify different products even within the same second. QBT products and Weather Wire messages without a message ID use only the filename and source timestamp. Verify the stored payload before you resubmit missing products from a retained source. Do not delete an object because a write timed out. An exact replay does not emit another incident change. Within one archive, the same rule and product revision share a delivery key.

### Loss accounting

`GET /v1/metrics` counts queue outcomes since server startup, not unique missing products. It does not query PostgreSQL. A crash can leave unobserved losses, and no automatic recovery exists.

- Track processing losses separately: `processing_evicted_total`, `processing_rejected_total`, and `processing_failed_total`.
- When persistence is enabled, track persistence losses separately: `persistence_evicted_total`, `persistence_rejected_total`, `persistence_retry_exhausted_total`, `persistence_unconfirmed_commit_total`, and other failures (`persistence_failed_total` minus `persistence_unconfirmed_commit_total`).
- Do not add `persistence_stale_dropped_total` to `persistence_retry_exhausted_total`; both count the same retry-exhaustion outcome.
- Keep receiver `event_queue_drop_total` and SSE client stream warnings separate from product processing and persistence losses.
- On shutdown timeout, inspect the server logs to distinguish pending requests that did not start from uncertain in-flight writes.

## Situation queries

### Incident context and point coverage

Incident summaries, `area_changes`, and `properties.weather` include optional `emergency` (`bool`), `damage_threat` (`SIGNIFICANT`, `CONSIDERABLE`, `DESTRUCTIVE`, or `CATASTROPHIC`), and `cyclone` (`{ id, name }`). Summaries and `properties.weather` report the strongest active threat and any active emergency across non-cancelled, non-elapsed scopes, and include `cyclone` only when evidence through the cutoff agrees.

- `GET /v1/incidents/{office}/{phenomena}/{significance}/{etn}/{event_year}/context` accepts an optional RFC 3339 UTC `at` cutoff (default now) and returns `cyclone`, `timeline`, `possible_links`, and `truncated`.
  - `timeline` returns up to the newest 500 chronological entries (`product_id`, `source_timestamp_utc`, `incident`, `status` and `action`). When a consistent cyclone ID exists through `at`, `timeline` includes matching operational `HU`, `TR`, and `SS` watches and warnings across offices while keeping each warning's status independent.
  - `possible_links` returns up to 10 one-hop motion matches to distinct `TO.W` or `SV.W` warnings (target incident key, source motion times, and separation distance) that have intersecting polygons, positive speeds, observations 1–30 minutes apart, direction difference at most 30 degrees, speed difference at most 20 knots, and projected separation at most 15 km. Matches are suggestions only and never merge incidents, carry severity, or trigger alerts.
  - Returns `400` for an invalid key or `at`, `404` when no incident exists by `at`, and `503` when archive persistence is not configured.
- `GET /v1/situation/point` compares active warning coverage at two instants for finite `lat` (`-90` to `90`) and `lon` (`-180` to `180`). Optional RFC 3339 UTC `at` defaults to now; optional `since` defaults to 1 hour before `at`. The interval `at - since` must be positive and at most 24 hours.
  - Returns `since`, `at`, `entered`, `remaining`, `left`, `unknown`, and `truncated`. Each list contains full incident keys (`office`, `phenomena`, `significance`, `etn`, `event_year`), capped at 200 entries in total after full comparison.
  - Evaluates both instants inside one read-only repeatable-read transaction using `ST_Covers` on clipped map geometry (boundary points included). Does not track interim crossings between `since` and `at`. When a known shape covers the point, that establishes coverage. Otherwise, incomplete geometry at either instant places the incident in `unknown`. A warning leaving the point does not prove safety.
  - `lat` and `lon` are URL query parameters and can appear in HTTP proxy or server access logs. The server does not store queried points or use them for alerts.
  - Returns `400` for invalid coordinates or interval, and `503` when archive persistence is not configured.

### Situation layers

These read-only routes require archive metadata and use the same bearer token as other `/v1` routes. Use RFC 3339 timestamps. The default cutoff is now. An activity window excludes its start and includes its end. Supply all four coordinates for a bounding box: `min_lat`, `max_lat`, `min_lon` and `max_lon`. Each minimum must be less than its maximum.

- `GET /v1/situation/layers/{layer}` returns a GeoJSON feature collection with `layer` and `generated_at`. Use `active_at` for `warnings` or `watches`. Use `start` and `end` for `lsr` and `mcd` (default 6 hours) or `ero` and `spc_outlook` (default 24 hours). The box is optional. The default `limit` is 1000 (1 to 2000).
- `GET /v1/situation/hotspots` requires a box. It returns full GeoJSON cell polygons for activity inside the box. The default geohash `precision` is 4 (2 to 6). The default `limit` is 50 (1 to 200). Cells rank by active incidents, updated incidents, warning products, individual storm reports and severe products, then by cell code.
- `GET /v1/situation/summary` returns JSON counts and rankings. Filter by `office`, `state` or a box. The default `top_n` is 5 (1 to 10). The office and state lists count distinct incidents with activity in the window. Without a box, records need no geometry.

Hotspots and summaries accept `end` and a positive `window_minutes` (default 60). A new incident has its first product in the window. An update is any later product, including a cancellation. An incident can count in both groups. Each metric counts each incident, report or severe product once per region or cell. A severe product reports wind of at least 70 mph or hail of at least 2 inches.

For warnings and watches, the latest operational action for each area determines its status at the cutoff. A cancellation in one county does not cancel adjacent counties. Use `area_changes` on the incident product timeline to inspect each transition. An event without an area code does not acquire an inferred county.

All layer features include `properties.weather`. Read `geometry_sources` before styling the map:

- `product` means the bulletin supplied the outline. `repaired_product` identifies a repaired shape. `clipped_product` excludes areas that no longer belong to that segment.
- `administrative` uses simplified NWS county, forecast, fire or marine boundaries. Use `areas[].boundary_edition` to label the edition. The same edition applies to historical queries. This is not a historical boundary archive.
- `approximate_watch` is a national watch outline, not exact county coverage. `watch_product_id` links the matching watch notice.
- `report` means an observation point. The report window uses `observed_at`, not the bulletin timestamp. Reports with unresolved times remain in product detail.
- `station_boundary` identifies a rainfall outlook derived from station offsets. `forecast_boundary` identifies an SPC contour closed along the forecast domain. Treat both as approximations.

For warnings and watches, motion and measurement entries identify their product and segment. An active CAP segment can use a missing measurement from an equivalent text segment. The incident, source timestamp, action, validity times and original geographic codes must match. CAP measurements take precedence by kind. The measurement identifies its source product and segment even when the source product differs from the selected product. The server does not extrapolate a storm position.

For discussions and outlooks, `end` limits which issuances the server knows about. The default interval selects overlapping validity periods. To select one forecast instant instead, replace `start` with `valid_at`. The validity interval includes `valid_from` and excludes `valid_to`. For example:

```text
GET /v1/situation/layers/spc_outlook?end=2026-03-07T13:00:00Z&valid_at=2026-03-07T15:00:00Z
```

Use the forecast day, category and threshold from each outlook feature. A threshold can contain several polygons. Draw lower risk levels first because higher risk levels can overlap them. A newer outlook for the same day and validity end replaces the earlier one, even if the new outlook has no polygons. An empty layer can mean no activity, missing input or unresolved geography. Check product details and extraction metrics before treating it as an all-clear. Empty results return 200. Invalid selectors return 400. Missing archive configuration returns 503.

### Extraction metrics

`GET /v1/metrics` includes `extraction_totals` and `extraction_families`. These counters describe products processed since startup, not archived rows. Compare `parsed` and `partial` with `expected_extraction_total`. For products with a configured extractor, `expected_extraction_total` excludes three clean `unstructured` cases: `AFD` and `PNS` products with a UGC-only policy and no UGC output or issues; `OFF` bulletins with a NAVTEX narrative and forecast periods; and `CGR` Coastal Weather Observations tables that explicitly declare `NO REPORTS` with no station data. These products remain `unstructured`, not `parsed`. For all other products, a configured extractor counts toward `expected_extraction_total` without guaranteeing extracted data or accuracy. Keep `unstructured`, `unsupported`, `malformed`, and `unknown` distinct. Compute coverage ratios for `missing_required_geometry_total / required_geometry_total`, `unknown_ugc_identifiers_total / ugc_identifiers_total`, and `metar_missing_reports_total / metar_source_reports_total` only when the denominator is positive; a zero denominator is not applicable. Track `unresolved_stations_total` as a count. Code recognition does not establish area boundary coverage, and these counters do not measure coordinate accuracy.

`synopsis_ugc_identifiers_total` counts unnamed marine synopsis UGC codes classified on the `generic` path for `CWF`, `NSH`, and `OFF` bulletins with no VTEC candidate. Classification requires one standalone `XXZnnn-DDHHMM-` header and a case-insensitive synopsis heading (`.SYNOPSIS FOR ...`, `Synopsis for ...`, or `.SYNOPSIS...` followed by text on the same line) in the same section. That heading must appear directly after the UGC header, or after only an issue time and blank lines. Sections without that explicit heading, or with multiple or ambiguous UGC codes, do not change. The metrics keep classified synopsis identifiers in `ugc_identifiers_total` and exclude them from `unknown_ugc_identifiers_total` only, with no invented zone name or coordinates. Because these codes do not increment `unknown_ugc_identifiers_total`, they do not downgrade an otherwise clean marine forecast from `parsed` to `partial`.

For `metar_collective`, compare `metar_source_reports_total` with `metar_matched_reports_total`. Their difference is `metar_missing_reports_total`. The source count covers explicit, timed METAR and SPECI headers, including repeated reports. Each match requires the report type, station and observation time. These counts do not check individual measurements, station-only lines or bulletins classified outside this family.

The server logs cumulative decoder counts at each statistics interval unless quiet mode is on or the interval is zero. Compare the changes in `issues_total` and `products_with_issues_total` between two readings from the same process. One bulletin can have many issues.

`source_contradictions_total` counts conflicting aviation guidance dates (`aag_temporal_conflict`) and SHEF creation dates (`shef_creation_date_mismatch`). `parse_issues_total` counts all other diagnostics, including incomplete input. The two counters add up to `issues_total`. They count diagnostics, not failed bulletins. A partial extraction can also reflect missing metadata or missing METAR reports without a parser issue. Use `extraction_families` in `GET /v1/metrics` to identify affected formats.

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
- `distance_miles` must be finite and greater than zero. Wind and hail thresholds can match different observations in the same segment. The selected measurement kind must meet its minimum. A report of less than or up to 0.75 inches never establishes a minimum of 0.75 inches.
- Product filters require one segment or report to satisfy the geographic, event and measurement criteria. For example, `county=PAC013&vtec_action=CON` excludes a bulletin that cancels PAC013 and continues elsewhere. An unsegmented product forms one group.
- Use `transmission=operational` to require explicit operational status. Other values are `test`, `exercise`, `experimental`, `system`, `draft` and `unknown`. An explicit nonoperational CAP status takes precedence over embedded operational VTEC. The `test` filter also matches `TST` products and recognized WMO communications tests without an AFOS identifier. Omit the filter to include all statuses. Products without status evidence may have useful data but do not match `operational`.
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
- `vtec_phenomena`, `vtec_significance`, `vtec_action`, `vtec_office`, `etn`, `transmission`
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
- `data` is a JSON object with `action`, `trigger`, `incident`, and `change_facts_v1` (typed material-change reasons, affected area codes, and optional `first_observation`). Routine non-material updates remain in the incident timeline and stream.
- Incident actions are `created` and `updated`. `created` means the archive observed the incident for the first time, not necessarily a new issuance.
- On `created` events, `change_facts_v1.first_observation` classifies the first observed VTEC action when known: `new_issuance` (`NEW`), `existing_discovered` (`CON`), `existing_updated` (`EXT`, `EXA`, `EXB`, including combinations with `CON`), `expiration_announced` (`EXP`; announces scheduled expiration and does not prove the incident elapsed), `cancelled` (`CAN`), `upgraded` (`UPG`), or `mixed` (conflicting known actions). The field is absent on `updated` events, older events, and missing or unsupported actions.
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
- Rule routes manage alert rules and support ad hoc and persisted rule simulation. Create and update validate `template.title` and `template.body` syntax before saving rules or targets, and reject `trigger_policy.max_age_secs` equal to `0` (default `900`). Rules include `activated_at`.
- Rules, simulations, and silences reject criteria that do not apply to the selected source. For example, use `office` for an incident, not the product field `vtec_office`. If you include `etn` in criteria or stream filters, specify at least one event number.
- Simulations reject reversed windows (`start > end`) and `sample_limit > 100`. Use `sample_limit: 0` for count-only requests. Simulations do not apply live alert expiration or create delivery work.
- `GET /v1/alerting/rules/{id}/events` returns alert rule event audit rows.
- `GET /v1/alerting/deliveries` returns delivery audit rows.
- `GET /v1/alerting/status` returns read-only aggregate worker poll time, queue counts, oldest pending timestamps, and 24-hour delivery totals. It returns `503` without PostgreSQL and omits rules, targets, URLs, messages, and response excerpts.
- Silence routes manage alert suppression windows.
- Incident rules match only known nonempty material-change reasons from `change_facts_v1` (creation, coverage added or removed, validity changes, terminal transitions, emergency entry or explicit exit, or per-area damage-threat changes). Newly declared emergencies and newly elevated threats bypass ordinary rule cooldown while still enforcing silences, disabled rules, `max_age_secs`, leases, and delivery deduplication.
- Incident alert simulations use retained `alerting.source_events`; requests earlier than the first retained incident source event are rejected instead of fabricating history.

## Response Notes

- Completed-file payloads include `download_url` values under `/v1/files/...`.
- Incident payloads include `detail_url`, `products_url`, and product links under `/v1/products/...`.
- Archive product payloads include `detail_url` and `raw_url`.
- Archive issue payloads include `detail_url` and `product_url`.
- `/v1/metrics` returns a flat telemetry object without querying PostgreSQL. When persistence is enabled, it includes `persistence_*` queue and loss fields.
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
