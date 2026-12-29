# emwin-api

HTTP/SSE/OpenAPI adapter crate for EMWIN live ingest.

## What it owns

- Axum HTTP routes and SSE streams
- OpenAPI generation and Swagger UI
- HTTP auth, CORS, and response shaping
- Retained-file downloads backed by `emwin-live`
- Optional [Jev findings](../../docs/jev-enrichment.md) on product details, LSR features and incident product timelines. The LSR layer accepts one `lsr_label` value.
- Archive read endpoints backed by the service surface exposed through `emwin-live`

## What it does not own

- Live ingest orchestration
- Persistence runtime wiring
- Archive filter/query contracts and service DTO definitions
- CLI parsing or output formatting

`emwin-cli server` starts `emwin-live::LiveRuntime`, then serves it through `emwin-api`.

Use year-qualified [incident links](../../docs/server-mode.md#incident-identity-and-upgrades). The [situation endpoints](../../docs/server-mode.md#situation-queries) serve map layers, hotspots and summaries from PostGIS. Refresh the incident list after an SSE warning or reconnect.

## Validation

From workspace root:

```bash
cargo test -p emwin-api
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
```
