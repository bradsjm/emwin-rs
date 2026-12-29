# AGENTS.md

Agent guide for `crates/emwin-parser`.

## Scope

- Crate: `emwin-parser` (library crate).
- Role: text-product parsing, header enrichment, body extraction, product classification, and structured bulletin projection.
- Owns the staged parser pipeline and generated catalog-driven routing used by higher-level crates.

## Before You Change Code

- Read root `AGENTS.md` first.
- Keep parser behavior stable unless the task explicitly changes it.
- Keep the staged pipeline intact: normalize -> envelope -> classify -> optional body plan -> assemble.
- Keep adapter concerns out of this crate. HTTP belongs in `emwin-api`, runtime orchestration belongs in `emwin-live`, and persistence/query behavior belongs in `emwin-db`.
- Do not edit generated catalog Rust by hand. Update the source data and generator, then regenerate.

## Build, Lint, and Test Commands

Run from repo root.

```bash
cargo test -p emwin-parser
cargo build --locked -p emwin-parser --example bulletin_replay
python3 scripts/bulletin_corpus.py check crates/emwin-parser/tests/fixtures/approved.jsonl.gz
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
```

Run `scripts/bulletin_corpus.py` from the repository root with Python `>=3.12`.

## Architecture Boundaries

- Keep input normalization in `src/pipeline/normalize.rs`.
- Keep envelope construction and parse-error preservation in `src/pipeline/envelope.rs`.
- Keep parser selection and candidate creation in `src/pipeline/*` and classifier helpers.
- Keep generic body extraction and QC in `src/body/*`.
- Keep specialized bulletin-family parsers under `src/specialized/*`.
- Keep generated catalog and lookup data under `src/data/*`; regenerate instead of hand-editing generated files.
- Keep public exports curated in `src/lib.rs`.

## Parser-Specific Rules

- Do not reintroduce flag-matrix routing, compatibility aliases, or ad hoc parser dispatch.
- Do not move parsing responsibility into assembly. `assemble` consumes parsed candidates; it does not decide how to parse.
- Do not bypass catalog-driven AFOS routing with scattered `if afos.starts_with(...)` rules as the primary source of truth.
- Do not let recognized supported families silently fall back to generic text when structured parsing fails; preserve the recognized family and surface issues.
- Treat extractor order and catalog body behavior as semantic, not incidental.
- Validate the smallest unambiguous unit before constructing typed output; reject malformed input instead of guessing.
- Select format variants by structure, not issuing office. Respect table column positions and printed times.
- Keep missing clocks explicit (`Option<DateTime<Utc>>`); never fall back to the Unix epoch.
- Strip only outer framing (`\0` edge padding, leading SOH line, trailing ETX) and preserve embedded controls so they cannot fuse fields.
- Isolate sibling records, reject malformed motion and fused numeric tokens, and do not accept truncated wind or sky fields at EOF lacking a field boundary.

## Testing Expectations

- Read `tests/README.md` before adding fixtures or changing corpus baselines.
- Keep unit tests near the implementation and fixture-backed corpus tests under `tests/`.
- Use `tests/fixtures/warnings.json` as an independent oracle and `tests/fixtures/approved.jsonl.gz` as a frozen replay baseline. Never refresh a baseline by snapshot alone; review every changed semantic path and promote representative cases to tracked fixtures, manifest, and suites before approving a new `candidate`.
- Add regression tests when changing routing, extractor plans, malformed-family handling, or structured projections.
- Update `README.md` when adding or removing supported families or changing parser architecture.
