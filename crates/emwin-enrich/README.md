# emwin-enrich

This crate classifies individual Local Storm Reports and accepted warning segments with TypeSafe Jev. The standalone CLI worker reads the PostgreSQL archive. It never runs inside the parser, ingest service or alert worker.

See the [operator guide](../../docs/jev-enrichment.md) for data disclosure, bounded trials, evidence checks, publication and withdrawal.

Run `cargo test -p emwin-enrich` from the workspace root. Tests use a local HTTP stub. Set `EMWIN_PG_TEST_DATABASE_URL` to an isolated PostGIS database to include the worker persistence test. The tests do not measure live model accuracy.
