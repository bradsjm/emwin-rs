# `tests/` Organization

This directory holds integration tests for `emwin-parser`.

The corpus prevents regressions across real automated and hand-authored weather
bulletins. Passing the corpus does not guarantee coverage across unseen formats.

## Test File Roles

- `body_smoke.rs`
  - Small end-to-end sanity checks for generic body enrichment behavior.
- `corpus_*.rs`
  - Family-scoped or domain-scoped corpus suites over tracked real bulletin fixtures.
- `*_parity.rs`
  - Focused parser parity/regression coverage for narrow contracts and previously broken behavior.

Use corpus suites for real-fixture routing, assembly, and output-shape coverage.
Use parity/regression files only when a narrow parser contract is clearer with a
small targeted sample.

## Fixture Layout and Artifacts

Store unmodified raw source bytes under `fixtures/products/` (preserve framing,
line endings, whitespace, and embedded controls), grouped by parser domain and
product family:

- `fixtures/products/generic/<product_family>/`
- `fixtures/products/specialized/<product_family>/`
- `fixtures/products/wmo/<product_family>/`

Do not create catch-all buckets such as `misc`, `samples`, `tmp`, `sidecars`, or `other`.

Tracked corpus metadata and verification files under `fixtures/`:

- `fixtures/manifest.json`: exact inventory of `fixtures/products/`. Each entry
  records `filename` (delivered filename), UTC `reference_time`, `source`, and
  raw `sha256` (plus `anchor` when derived).
- `fixtures/warnings.json`: independent oracle for warning assertions (VTEC,
  UGC, and polygon/motion counts), authored separately from parser output.
- `fixtures/approved.jsonl.gz`: frozen replay baseline used to detect semantic
  changes. Never treat a snapshot refresh as an oracle.

## Fixture Sources and Replay Scope

- CI runs offline tracked replay against repository fixtures (`fixtures/products/`,
  `fixtures/manifest.json`, and `fixtures/approved.jsonl.gz`) and Rust test suites.
- Local private retained packs live in `.bulletin-archive/` (untracked).
  `corpus/2026-12-29.json` tracks pack, manifest, and baseline SHA-256 digests
  and provenance.
- AFOS-backed fixtures may come from Iowa Mesonet (`scripts/fetch_nwstext_fixture.py`).
- pyIEM variation fixtures come from `akrherz/pyIEM` `data/product_examples`
  via `scripts/import_pyiem_product_examples.py <pyiem_checkout>` (`--dry-run` first).
- Integration tests must remain reproducible from the repository alone.

Use a separate durable backup for `.bulletin-archive/`. Git stores the pack digests, not these files. Preserve the inputs, manifest, and before-and-after snapshots. For tracked promotions, copy the original payload to its family directory and add its `source`, `filename`, `sha256`, and `reference_time` to `fixtures/manifest.json`. Add an independent assertion and review the semantic differences. Then commit the reviewed candidate as `fixtures/approved.jsonl.gz` with the input and test.

## Corpus Replay Commands

Run from the repository root with Python `>=3.12`:

```bash
cargo build --locked -p emwin-parser --example bulletin_replay

# Seal raw captures (NOAA text ZIP or live archive tree) into a ZIP pack
python3 scripts/bulletin_corpus.py seal <source> <output.zip> --origin <origin>

# Generate a new candidate baseline (never overwrites an existing file)
python3 scripts/bulletin_corpus.py candidate <candidate.jsonl.gz> [--pack <pack.zip>]

# Replay and fail on any unapproved semantic difference
python3 scripts/bulletin_corpus.py check crates/emwin-parser/tests/fixtures/approved.jsonl.gz
python3 scripts/bulletin_corpus.py check <baseline.jsonl.gz> --pack <pack.zip>

# Verify local packs and before-and-after snapshots against the tracked index
python3 scripts/bulletin_corpus.py verify corpus/2026-12-29.json
```

## Naming Rules

- Preserve the upstream filename when it is already stable and meaningful.
- When importing from a numbered or collision-prone pyIEM subdirectory, prefix the filename with the source directory name.
- Do not rename fixtures to encode bug history.

## Strict Parser Contracts

- Accept only the smallest unambiguous unit before constructing typed output;
  reject malformed input instead of guessing.
- Classify outcomes explicitly: `parsed`, `partial`, `unstructured`,
  `unsupported`, `malformed`, or `unknown`.
- Select format variants by document structure, not issuing office.
- Respect fixed and variable table column positions and printed times.
- Never fall back to the Unix epoch when the reference clock is missing.
- Strip only outer framing (`\0` edge padding, leading SOH line, trailing ETX)
  and preserve embedded control bytes so they cannot fuse adjacent fields.
- Reject malformed `TIME...MOT...LOC` motion blocks and fused numeric fields.
- Do not accept truncated wind or sky fields at EOF that lack a field boundary.

## Maintenance Rules

- Keep unit tests under `src/**` inline and consume `tests/fixtures/**` only
  from integration tests under `tests/**`.
- Keep every fixture directory covered by a corpus suite that enumerates all
  files in that directory.
- Write explicit, independent expected assertions with case ID and reason;
  isolate malformed or sparse inputs instead of weakening the whole suite.
- Retain raw malformed fixtures and assert their expected issues or degraded
  shape explicitly.
- Test sibling record isolation and structural variant selection.
- Never refresh `approved.jsonl.gz` by snapshot alone. Review every changed
  semantic path first.
- Promote representative failures or new variants to tracked `fixtures/products/`
  and `fixtures/manifest.json`, add suite assertions, and promote a new
  `candidate` baseline only after approval.
- Keep case IDs stable and retain original fixtures; do not rename fixtures to
  encode bug history.
- Split large suites by parser family or body model, not by date.

## Scheduled and Release Checks

On a recurring schedule and before each release, run the validation commands below. On a machine with the retained packs, run `verify <index>`. Replay every retained pack with `check <baseline.jsonl.gz> --pack <pack.zip>`. If required inputs are missing, stop. CI cannot access local packs.

Seal a fresh NOAA or live capture from a different time window as a holdout pack. Create a `candidate` snapshot from the previous reviewed binary with `--pack <pack.zip>` and `--binary <path>`. Replay the proposed binary against that snapshot with `check` and the same pack. Keep the original pack and snapshots. Check changes against raw evidence, format specifications, and independent reference decoders. Record the reason for each difference.

Block a release on unexplained changes, cross-record associations, crashes, or guessed values. Test malformed boundaries, controls, and truncation. Compare throughput, latency, and allocations on the same input. Promote new variants and negative cases before approval.

## Validation

Run from the repository root:

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test -p emwin-parser
cargo test --workspace
cargo build --locked -p emwin-parser --example bulletin_replay
python3 scripts/bulletin_corpus.py check crates/emwin-parser/tests/fixtures/approved.jsonl.gz
```
