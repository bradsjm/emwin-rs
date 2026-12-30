# emwin-db

Persistence and archive query crate for EMWIN.

## What it owns

- Async persistence runtime and queueing
- Object-store blob persistence and archive readers, including local filesystem via `file://` URIs
- Postgres metadata persistence and archive service implementation
- Incident projection persistence and notification plumbing
- Mapping persistence records onto `emwin-service` contracts

## Internal layout

`src/postgres/` is organized by responsibility:

- `mod.rs`: config, pool lifecycle, and module wiring
- `connection.rs`: pool creation and target description
- `prepare.rs`: metadata-to-row normalization before persistence
- `sink.rs`: metadata sink transaction orchestration
- `write/`: write-side product, child-row, and incident projection persistence
- `query/`: archive reads, incident reads, SQL fragments, validation, and filter construction
- `query/archive/`: product, feature, aggregate, and issue archive queries
- `query/validation.rs`: cursor parsing, CSV normalization, and spatial input validation
- `query/spatial.rs`: PostGIS predicate assembly for bbox and point-distance filters
- `archive.rs`: retained payload reads and incident cleanup helpers
- `service.rs`: `emwin-service` trait implementations and error mapping

The public crate surface stays narrow. These modules are internal implementation details.

## Operations

Migration `0017` adds [Jev results and publication controls](../../docs/jev-enrichment.md) to an archive on `0016`. Migration `0018` lets a report show multiple road labels under the existing `road_condition` publication control. Existing rows without a verified content digest remain ineligible.

Use a fresh PostgreSQL/PostGIS database and a separate payload path for migration `0016`. Startup detects populated EMWIN archives without the `0016` schema and refuses to start before SQLx runs migrations. Reconnecting to an archive on `0016` or later succeeds. Read the [cutover instructions](../../docs/server-mode.md#incident-identity-and-upgrades) before connecting. The embedded NWS boundary edition is 2026-04-16. Run `uv run --script scripts/generate_map_data.py` from the workspace root to rebuild the display boundaries from the pinned public archives. The worker drains its queue on shutdown, but writes can still be lost. See [archive recovery](../../docs/server-mode.md#archive-shutdown-and-recovery).

Use `emwin-cli` [`enrich status` and `enrich review`](../../docs/jev-enrichment.md#inspect-a-trial) to inspect an existing archive without running migrations. `enrich publish` and `enrich withdraw` change only the selected topic publication.

## Validation

From workspace root:

```bash
cargo test -p emwin-db
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
```
