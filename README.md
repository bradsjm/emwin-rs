# emwin-rs

Rust monorepo for EMWIN protocol decoding, live ingest orchestration, HTTP API serving, and CLI tooling.

## Interactive weather map

Use [Stormscope](web/README.md) to view active incidents, inspect weather products, and follow live updates. Run the local demo without a feed, or connect the interface to an EMWIN server with archive persistence.

## Install

The CLI release targets x86-64 Linux with glibc. Builds use GitHub's `ubuntu-latest` runner, so newer releases can require a newer glibc version. The shell installer checks your glibc version before download.

Install the latest CLI release:

```bash
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/bradsjm/emwin-rs/releases/latest/download/emwin-cli-installer.sh | sh
```

Run via Docker (no local Rust toolchain required):

```bash
docker run --rm ghcr.io/bradsjm/emwin-rs/emwin-cli:latest --help
```

Development compose stack (temporary Postgres + local storage + `emwin-cli server`):

```bash
cp .env.compose.example .env.compose
docker compose up --build
```

- Compose starts PostGIS and the HTTP server. It does not start MinIO or the alert worker.
- Postgres and the default archive (`file:///data`) use temporary filesystems. Stopping the containers discards their data.
- Set `EMWIN_USERNAME` in `.env.compose`. For Weather Wire, also set `EMWIN_RECEIVER=wxwire` and `EMWIN_PASSWORD`.
- Use `http://127.0.0.1:8080` for HTTP and port 5432 for Postgres by default.

## Crates

- `emwin-protocol`: protocol decoding, ingest runtimes, and relay primitives
- `emwin-enrich`: optional [TypeSafe Jev worker](docs/jev-enrichment.md) for storm report impacts and changes in warning text
- `emwin-service`: shared service contracts and DTOs for live/archive adapters
- `emwin-live`: headless live ingest runtime for QBT and Weather Wire
- `emwin-api`: HTTP/SSE/OpenAPI adapter over `emwin-live`
- `emwin-cli`: CLI entrypoint for archive queries, live server startup, and relay mode
- `emwin-db`: persistence runtime and Postgres-backed archive service implementation
- `emwin-parser`: strict text product enrichment and parsing ([crate guide](crates/emwin-parser/README.md), [corpus and test guide](crates/emwin-parser/tests/README.md))

## Use `emwin-protocol` in your app

Add the crate from this monorepo:

```toml
[dependencies]
emwin-protocol = { git = "https://github.com/bradsjm/emwin-rs", tag = "v0.3.1", package = "emwin-protocol" }
```

Use the unified ingest API from the crate root:

```rust
use emwin_protocol::ingest::{IngestConfig, IngestReceiver};
use emwin_protocol::qbt_receiver::{QbtDecodeConfig, QbtReceiverConfig, default_qbt_upstream_servers};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut receiver = IngestReceiver::build(IngestConfig::Qbt(QbtReceiverConfig {
        email: "you@example.com".to_string(),
        servers: default_qbt_upstream_servers(),
        server_list_path: None,          // automatic server-list mode only
        follow_server_list_updates: true,
        reconnect_delay_secs: 5,        // delay after one full failed pass
        connection_timeout_secs: 5,
        watchdog_timeout_secs: 49,
        max_exceptions: 10,
        decode: QbtDecodeConfig::default(),
    }))?;
    receiver.start()?;
    receiver.stop().await?;
    Ok(())
}
```

For active development against local changes, use a path dependency instead:

```toml
[dependencies]
emwin-protocol = { path = "../emwin-rs/crates/emwin-protocol", default-features = false, features = ["qbt"] }
```

`emwin-protocol` protocol feature flags:

```toml
[dependencies]
emwin-protocol = { path = "../emwin-rs/crates/emwin-protocol", default-features = false, features = ["qbt"] }
```

Receiver implementations are opt-in. `emwin-protocol` now defaults to no transport features, so downstream crates must explicitly enable `qbt` and/or `wxwire`.

## Quick start

Archive query mode:

```bash
cargo run -p emwin-cli -- query --database-url postgres://localhost/emwin incidents --office KOAX --event-year 2025
cargo run -p emwin-cli -- query --database-url postgres://localhost/emwin incident KOAX FF W 2001 2025
cargo run -p emwin-cli -- query --database-url postgres://localhost/emwin incident-products KOAX FF W 2001 2025 --limit 50
cargo run -p emwin-cli -- query --database-url postgres://localhost/emwin products --office OAX --family nws_text_product --min-lat 41 --max-lat 42 --min-lon -97 --max-lon -95 --limit 25
cargo run -p emwin-cli -- query --database-url postgres://localhost/emwin product 42
cargo run -p emwin-cli -- query --database-url postgres://localhost/emwin features --kind polygon --family nws_text_product --limit 25
cargo run -p emwin-cli -- query --database-url postgres://localhost/emwin features-geojson --kind search_point --limit 100
cargo run -p emwin-cli -- query --database-url postgres://localhost/emwin aggregate-facets office --family nws_text_product --limit 20
cargo run -p emwin-cli -- query --database-url postgres://localhost/emwin aggregate-timeseries product_count --start 2025-03-05T12:00:00Z --end 2025-03-05T15:00:00Z --bucket hour
cargo run -p emwin-cli -- query --database-url postgres://localhost/emwin aggregate-cells product_count --precision 5 --min-lat 41 --max-lat 42 --min-lon -97 --max-lon -95 --limit 100
cargo run -p emwin-cli -- query --database-url postgres://localhost/emwin issues --product-id 42 --kind text_product_parse
cargo run -p emwin-cli -- query --database-url postgres://localhost/emwin issue 7
cargo run -p emwin-cli -- query --database-url postgres://localhost/emwin product-raw 42 --output ./product.bin
```

Live server mode:

```bash
cargo run -p emwin-cli -- server --username you@example.com --bind 127.0.0.1:8080
cargo run -p emwin-cli -- server --username you@example.com --output-dir file:///tmp/emwin
cargo run -p emwin-cli -- server --username you@example.com --output-dir file:///tmp/emwin --post-process-archives false
cargo run -p emwin-cli -- server --username you@example.com --output-dir file:///tmp/emwin --persist-database-url postgres://localhost/emwin
cargo run -p emwin-cli -- server --username you@example.com --output-dir file:///tmp/emwin --persist-database-url postgres://localhost/emwin --max-db-connections 16
cargo run -p emwin-cli -- server --username you@example.com --output-dir s3://my-bucket/emwin --persist-database-url postgres://localhost/emwin
cargo run -p emwin-cli -- server --receiver wxwire --username you@example.com --password 'secret'
```

`emwin-cli server` composes `emwin-live` and `emwin-api`.

Optional file persistence:

- `server --output-dir <OBJECT_STORE_ROOT_URI>` writes each completed assembled file and a sibling `.JSON` metadata sidecar under canonical archival paths such as `qbt/2026/03/16/BOX/nws_text_product/20260316T021530Z-4f2c9d91-AFDBOX.TXT`.
- Local filesystem persistence must use `file://` URIs such as `file:///tmp/emwin`; plain paths are rejected.
- When `--persist-database-url` is also set, blob writes still succeed even if the Postgres metadata upsert fails.
- When Postgres is unavailable at startup or during runtime, the server stays up, retries metadata persistence in the background with backoff, and resumes writing after connectivity returns.
- When filesystem writes fail transiently, including `ENOSPC`, or the configured object store returns transient service/network failures, the background persistence worker retries with throttled warning logs while live ingest and connected clients remain online.
- ZIP/ZIS archive entry directories are not preserved in persisted blob paths; the original delivered filename remains available in metadata and `/v1/files` responses.
- `server` defaults to `--post-process-archives true`, which extracts the first entry from completed `.ZIP` and `.ZIS` products before parsing and downstream delivery.
- Corrupt `.ZIP` and `.ZIS` payloads are logged as `Corrupt Zip File Received` and dropped when archive post-processing is enabled.
- `server` serves retained payloads over HTTP from the in-memory retention cache while optionally persisting payloads and metadata asynchronously in the background.

CLI logging format:

- Diagnostics/logging use canonical `tracing-subscriber` formatting and `RUST_LOG` filtering.
- Process startup logs include the `emwin-cli` crate version and selected subcommand.
- Command payloads remain on `stdout`; diagnostics/logging remain on `stderr`.
- This `stdout`/`stderr` split applies to all modes, including `relay`.

Live server mode (SSE + JSON endpoints):

```bash
cargo run -p emwin-cli -- server --username you@example.com --bind 127.0.0.1:8080
cargo run -p emwin-cli -- server --receiver wxwire --username you@example.com --password 'secret' --bind 127.0.0.1:8080
cargo run -p emwin-cli -- server --post-process-archives false --username you@example.com --bind 127.0.0.1:8080
```

Useful server flags:

- `--stats-interval-secs 30` (set `0` to disable periodic stats logging)
- `--quiet` (suppress non-error logs)
- `--max-clients 100` (cap concurrent SSE clients)
- `--file-retention-secs 300` (in-memory completed-file TTL)
- `--max-retained-files 1000` (in-memory completed-file capacity)
- `--max-db-connections 10` (Postgres pool size for archive reads and persistence writes)
- `--openapi-auth-token "secret-token"` (require `Authorization: Bearer <token>` on `/v1/*`)
- `--alerting-apprise-api-url "http://127.0.0.1:8000"` (used by `POST /v1/alerting/contact-points/{id}/test` for Apprise targets)
- `--cors-origin "*"` or `--cors-origin "https://your-ui.example"` (cross-origin browser clients can send `Authorization` when bearer auth is enabled)

Server endpoints:

- `GET /` - Swagger UI for the server API
- `GET /openapi.json` - generated OpenAPI document
- `GET /v1/incidents` - live incident projection backed by persisted Postgres metadata
- `GET /v1/incidents/{office}/{phenomena}/{significance}/{etn}/{event_year}` - incident detail with related product links
- `GET /v1/incidents/{office}/{phenomena}/{significance}/{etn}/{event_year}/products` - archived products linked to one incident
- `GET /v1/products` - archived product list/search with cursor pagination
- `GET /v1/products/{product_id}` - persisted archived product detail
- `GET /v1/products/{product_id}/raw` - persisted archived payload bytes
- `GET /v1/features` - archived spatial feature list with cursor pagination
- `GET /v1/features/geojson` - bounded GeoJSON `FeatureCollection` over archived features
- `GET /v1/aggregates/facets` - archive facet buckets with completeness metadata
- `GET /v1/aggregates/timeseries` - archive time buckets with completeness metadata
- `GET /v1/aggregates/cells` - archive geohash cell buckets with completeness metadata, counting distinct products per intersected cell across persisted spatial features
- `GET /v1/issues` - archived issue list
- `GET /v1/issues/{issue_id}` - archived issue detail
- `GET /v1/streams/products?event=product_available&lat=41.42&lon=-96.17&distance_miles=5` - SSE product stream with parsed metadata and spatial filters
- `GET /v1/streams/incidents?action=created,updated&office=KOAX&phenomena=FF&significance=W&etn=2001&status=active` - SSE stream of persisted incident projection changes with incident-native filters
- `GET|POST /v1/alerting/contact-points`, `GET|PATCH|DELETE /v1/alerting/contact-points/{id}`, `POST /v1/alerting/contact-points/{id}/test` - contact-point CRUD and test delivery
- `GET|POST /v1/alerting/rules`, `GET|PATCH|DELETE /v1/alerting/rules/{id}`, `POST /v1/alerting/rules/simulate`, `POST /v1/alerting/rules/{id}/simulate`, `GET /v1/alerting/rules/{id}/events` - rule CRUD, simulation, and audit
- `GET /v1/alerting/deliveries`, `GET|POST /v1/alerting/silences`, `DELETE /v1/alerting/silences/{id}` - delivery audit and silence management
- `GET /v1/files` - retained completed-file payloads using the same shape as `product_available` events, including parsed `product` metadata and `download_url`
- `GET /v1/files/{*filename}` - retained file download (URL-encoded path segment)
- `GET /v1/health` - server health summary
- `GET /v1/metrics` - JSON telemetry snapshot

Authentication notes:

- When `--openapi-auth-token` or `EMWIN_OPENAPI_AUTH_TOKEN` is set, all `/v1/*` requests must include `Authorization: Bearer <token>`.
- `/openapi.json` advertises bearer auth only when `--openapi-auth-token` is configured.
- `GET /`, `GET /openapi.json`, and Swagger UI asset routes remain public so the browser docs continue to load.

Archive/incident notes:

- Use the UTC event year after the ETN in incident links and CLI lookups. Replace old links and cursors. See [incident upgrades](docs/server-mode.md#incident-identity-and-upgrades).
- Read the [cutover instructions](docs/server-mode.md#incident-identity-and-upgrades) before startup. Use a fresh archive database and a separate payload location.
- Use [situation queries](docs/server-mode.md#situation-queries) for warning and bulletin layers, hotspots and regional summaries. Check the geometry source before displaying a boundary.
- Archive writes can fail or expire in the queue. See [archive shutdown and recovery](docs/server-mode.md#archive-shutdown-and-recovery) before you resubmit a product.

- `/v1/incidents`, `/v1/products/*`, and `/v1/issues/*` require `--persist-database-url`; they return `503` when Postgres-backed archive metadata is not configured.
- `/v1/alerting/*` also requires `--persist-database-url`; the control plane is backed by the same Postgres deployment.
- `/v1/incidents` exposes the mutable incident projection from the `incidents` table; `/v1/products/*` exposes persisted product records and raw payload retrieval.
- `/v1/products`, `/v1/features`, and `/v1/aggregates/*` share the archive filter grammar, including `artifact_kind`.
- Incident alert simulations only use retained `alerting.source_events`; requests earlier than the first retained incident source event are rejected instead of fabricating history.
- `POST /v1/alerting/contact-points/{id}/test` can send Apprise tests only when `--alerting-apprise-api-url` or `EMWIN_APPRISE_API_URL` is configured on the server process.
- Archive resource endpoints accept flat query parameters such as `office=MKX`, `lat=41.42`, and `source_timestamp_after=1775586000`; nested forms such as `filters.office=...` and `filters[office]=...` are rejected with `400`.
- `/v1/streams/incidents` also requires `--persist-database-url`; it emits `incident_change` SSE frames only after incident projection writes or cleanup updates succeed in Postgres.
- `/v1/streams/products` and `/v1/streams/incidents` are incremental streams, not durable replay logs.
- Open the stream before fetching the initial snapshot. Buffer events during the fetch and reconcile them with the snapshot.
- Streams send new events only. The server ignores `Last-Event-ID` because IDs reset on restart. Refresh the snapshot after reconnecting or receiving a lag warning.
- `/v1/health` returns `status: "degraded"` and includes an `archive` status object when archive persistence is configured but archive access is failing.

`/v1/streams/incidents` filter parameters:

- `action` - comma-delimited incident mutation types: `created`, `updated`
- `office`, `phenomena`, `significance`, `status` - incident identity and lifecycle filters using canonical values such as `KOAX`, `FF`, `W`, and `active`
- `etn` - comma-delimited event tracking number filter such as `2001,2002`

`/v1/streams/products` filter parameters:

- `event` - comma-delimited event names such as `product_available`
- `filename` - wildcard filename match such as `*.TXT` or `A_*`
- `source`, `pil`, `family`, `container`, `wmo_prefix`, `office`, `office_city`, `office_state`, `bbb_kind` - product metadata filters (`source` uses parsed enrichment sources such as `text_header` or `wmo_taf_bulletin`; `office` matches the normalized 3-letter office code; `container` reflects parsed container values such as `raw` or `zip`)
- `cccc`, `ttaaii`, `afos`, `bbb` - header filters (`cccc`, `ttaaii`, and `bbb` match both AFOS-backed headers and WMO-only bulletin headers when present)
- `has_issues`, `issue_kind`, `issue_code` - parse/QC issue filters
- `has_vtec`, `has_ugc`, `has_hvtec`, `has_latlon`, `has_time_mot_loc`, `has_wind_hail` - parsed body presence filters using `true`/`false` or `1`/`0`
- `state`, `county`, `zone`, `fire_zone`, `marine_zone` - UGC geographic filters using canonical codes such as `NE`, `IAC001`, `CAZ041`, `COF214`, `AMZ250`
- `vtec_phenomena`, `vtec_significance`, `vtec_action`, `vtec_office`, `etn`, `transmission` - VTEC and transmission status filters using canonical codes such as `TO`, `W`, `NEW`, `KDMX`, `123`, and `operational`
- `hvtec_nwslid`, `hvtec_severity`, `hvtec_cause`, `hvtec_record` - HVTEC filters using values such as `MSRM1`, `major`, `excessive_rainfall`, and `no_record`
- `wind_hail_kind`, `min_wind_mph`, `min_hail_inches` - severe-tag filters using kinds such as `max_wind_gust`, `hail_threat`, `legacy_hail`
- `lat`, `lon`, `distance_miles` - parsed location filters; `lat`/`lon` are required together, `distance_miles` defaults to `5.0`, products match if the point falls inside any parsed `LAT...LON` polygon or within range of any parsed `TIME...MOT...LOC`, `UGC`, or `HVTEC` point
- `min_lat`, `max_lat`, `min_lon`, `max_lon` - parsed bounding-box filters; all four values are required together, and products match when any parsed polygon, motion path, or parsed point intersects the box
- `min_size`, `max_size` - completed file size bounds in bytes
- Invalid archive boolean filters now return `400` instead of being ignored.
- Invalid archive size ranges where `min_size > max_size` now return `400`.
- `/v1/features`, `/v1/features/geojson`, and `/v1/aggregates/cells` apply spatial filters to each returned geometry or counted feature contribution, not just to product admission.
- `/v1/aggregates/cells` counts each product once per geohash cell; polygons and paths may contribute to multiple cells, while representative points contribute to their containing cell.

Examples:

- `GET /v1/streams/products?event=product_available&pil=TAF,AFD`
- `GET /v1/streams/products?event=product_available&family=nws_text_product&container=raw`
- `GET /v1/streams/products?event=product_available&source=wmo_taf_bulletin&cccc=KWBC`
- `GET /v1/streams/products?event=product_available&office=FFC&office_state=GA`
- `GET /v1/streams/products?event=product_available&has_issues=true&issue_code=invalid_wmo_header`
- `GET /v1/streams/products?event=product_available&cccc=KBOX&ttaaii=FXUS61`
- `GET /v1/streams/products?event=product_available&county=IAC001&vtec_phenomena=TO&vtec_significance=W`
- `GET /v1/streams/products?event=product_available&has_hvtec=true&hvtec_cause=excessive_rainfall`
- `GET /v1/streams/products?event=product_available&has_wind_hail=true&min_wind_mph=50&min_hail_inches=1.00`
- `GET /v1/streams/products?event=product_available&state=NE&vtec_office=KOAX&vtec_action=NEW`
- `GET /v1/streams/products?event=product_available&lat=41.42&lon=-96.17`
- `GET /v1/streams/products?event=product_available&lat=41.42&lon=-96.17&distance_miles=15`
- `GET /v1/streams/products?event=product_available&min_lat=41.0&max_lat=42.0&min_lon=-97.0&max_lon=-95.0`

Optional live-mode endpoint/persistence overrides:

- `--server host:port` (repeatable or comma-delimited)
- `--server-list-path ./servers.json`

For QBT live mode:

- omitting `--server` starts from the built-in EMWIN list and allows automatic server-list updates
- providing `--server` pins the runtime to that list and disables automatic server-list load/save/update behavior
- `--server` and `--server-list-path` cannot be combined

Environment and `.env` support:

- `.env` from the current working directory is loaded before CLI parsing.
- CLI args override process env; process env overrides `.env`.
- Useful variables include `EMWIN_RECEIVER`, `EMWIN_USERNAME`, `EMWIN_PASSWORD`, `EMWIN_SERVER`, `EMWIN_SERVER_LIST_PATH`, `EMWIN_OUTPUT_DIR`, `EMWIN_PERSIST_DATABASE_URL`, `EMWIN_OPENAPI_AUTH_TOKEN`, `EMWIN_APPRISE_API_URL`, `EMWIN_ALERT_SOURCE_BATCH_SIZE`, `EMWIN_ALERT_DELIVERY_BATCH_SIZE`, `EMWIN_ALERT_IDLE_POLL_SECS`, `EMWIN_ALERT_SOURCE_CLAIM_LEASE_SECS`, `EMWIN_ALERT_DELIVERY_CLAIM_LEASE_SECS`, `EMWIN_ALERT_HTTP_TIMEOUT_SECS`, `EMWIN_ALERT_MAX_DELIVERY_ATTEMPTS`, `EMWIN_MAX_EVENTS`, `EMWIN_IDLE_TIMEOUT_SECS`, `EMWIN_BIND`, `EMWIN_CORS_ORIGIN`, `EMWIN_MAX_CLIENTS`, `EMWIN_STATS_INTERVAL_SECS`, `EMWIN_FILE_RETENTION_SECS`, `EMWIN_MAX_RETAINED_FILES`, `EMWIN_QUIET`, and `EMWIN_POST_PROCESS_ARCHIVES`.

Alert worker mode:

```bash
cargo run -p emwin-cli -- alert-worker --database-url postgres://localhost/emwin
cargo run -p emwin-cli -- alert-worker --database-url postgres://localhost/emwin --apprise-api-url http://127.0.0.1:8000
cargo run -p emwin-cli -- alert-worker --database-url postgres://localhost/emwin --source-claim-lease-secs 300 --delivery-claim-lease-secs 300 --http-timeout-secs 30
```
- `EMWIN_MAX_DB_CONNECTIONS` overrides the default Postgres pool size used by `server` when archive persistence is enabled.
- `query` uses `EMWIN_DATABASE_URL` for direct archive reads from Postgres-backed metadata.
- When `EMWIN_OUTPUT_DIR` uses an object-store URL such as `s3://bucket/prefix` or `https://example.com/path`, `emwin-db` builds the backend through `object_store` using environment variables for that scheme. S3-compatible targets use `AWS_ENDPOINT_URL`, `AWS_REGION` or `AWS_DEFAULT_REGION`, and standard AWS credential variables. Create the bucket or container before you start the server.
- Filters are CLI-only and are not loaded from environment variables.

Relay mode (raw TCP passthrough + metrics):

```bash
cargo run -p emwin-cli -- relay --username you@example.com
```

Useful relay flags:

- `--bind 0.0.0.0:2211` (downstream client listener)
- `--max-clients 100` (connection cap; over-capacity clients receive server-list frame then disconnect)
- `--auth-timeout-secs 720` (downstream re-authentication window)
- `--client-buffer-bytes 65536` (per-client backpressure budget)
- `--metrics-bind 127.0.0.1:9090` (metrics listener)

Relay endpoints:

- `GET /health` - relay health summary
- `GET /metrics` - relay telemetry snapshot (connections, auth, buffering, and quality state)
