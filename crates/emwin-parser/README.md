# emwin-parser

Parser and enrichment library for EMWIN weather products, WMO/AFOS text bulletins, and related structured weather metadata.

## What This Crate Does

`emwin-parser` handles two related jobs:

1. Parse WMO/AFOS text headers and enrich them with catalog metadata.
2. Classify whole products and, when supported, decode them into structured bulletin families or parsed body features.

`vtec_segment_texts_at` pairs accepted plain-text VTEC segments with their source text for the [Jev worker](../../docs/jev-enrichment.md). The parser makes no model requests.

The crate is intentionally split between a small public API and an internal staged pipeline.

## Scope

The crate currently supports:

- WMO header parsing
- AFOS PIL parsing
- Header enrichment from the generated text-product catalog
- Generic body enrichment for products that carry:
  - event-oriented VTEC segments that correlate:
    - VTEC
    - UGC
    - HVTEC
    - `LAT...LON`
    - `TIME...MOT...LOC`
    - wind/hail tags
  - non-VTEC generic body fields such as UGC, `LAT...LON`, `TIME...MOT...LOC`, wind/hail tags, and `RER` `record_rainfall`
  - CAP XML body projection into those same existing body shapes when CAP parameters and areas carry matching data
- Structured specialized parsing for:
  - FD winds and temperatures aloft bulletins
  - PIREP bulletins
  - SIGMET bulletins, including explicit `CONVECTIVE SIGMET...NONE` reports
  - LSR bulletins
  - CWA bulletins
  - WWP bulletins
  - SAW bulletins
  - SEL bulletins
  - CF6 climate bulletins
  - DSM collectives, including a repeated header with the same WMO product code, office and AFOS identifier (if present)
  - HML bulletins with document and row diagnostics
  - Atlantic reconnaissance reports from `KNHC`, `KWBC`, or `KBIX` (`URNT10` and `URNT15`)
  - Alaska aviation guidance (`AAG`) and paired hourly temperature and moisture reports (`HRR`)
  - Regional weather roundups (`RWR`), city roundups in `OSO` and `HRR` reports, and marine observations (`MAROBS`) with fixed-width tables
  - SHEF observations in supported `.A`, `.AR`, `.B`, `.E` and `.ER` forms of `RR1` through `RR9`, `RRA`, `RRM` and `RRS`, plus headwater guidance (`FFH`) with `.B`, `.E` or `.ER` tables
  - FTP forecasts with SHEF `.E` or `.ER` statements
  - Regional precipitation summaries (`RRM`) with seven duration columns
  - Local observation tables in `CGR`, `OMR`, `OSO`, and `RRM` bulletins that match verified column and unit signatures, plus supported `TID` coastal observation prose bulletins
  - Tabular state forecasts (`SFT`)
  - TAF verification bulletins (`VFT`)
  - Buoy observations (`BOY`) and coastal water temperatures (`OSO`) in supported marine tables
  - MOS guidance bulletins for `MET`, `MAV`, `MEX`, `FRH`, `FTP`, `ECS`, `LAV`, `LEV`, `NBE`, `NBS`, and exact-AFOS `NBXUSA` (preserved as model `NBX`)
  - CLI daily climate bulletins
  - MCD/MPD bulletins
  - ERO bulletins
  - SPC outlook points bulletins
  - METAR collectives, including Canadian `SACN*` surface observation bulletins
  - TAF bulletins
  - GOES DCP telemetry bulletins
- Filename-based classification for supported non-text products
- WMO-only fallback handling for valid bulletins that do not carry AFOS lines, including explicit Canadian family routing for unsupported bulletin families
- Explicit unsupported-family routing for recognized out-of-scope WMO bulletin types such as international SIGMET/PIREP, Canadian text products, multipart TAFs, AIRMETs, and surface observation bulletins

The decoder omits invalid TAF change groups and reports `invalid_taf_group`. It does not treat a leading change group as initial conditions. For an invalid or conflicting SPC day range, the decoder omits the affected areas and reports `invalid_spc_day`. In CLI and DSM reports, a trace does not supply a numeric amount. Check the source for trace markers. WWP probabilities store the printed threshold, not the comparison operator.

CF6 trace precipitation and snow values are preserved semantically in the public artifact instead of being flattened to numeric zero.

## Architecture

### High-Level Flow

The public `enrich_product_at()` and `enrich_product()` entrypoints share one
staged pipeline (`NormalizedInput` -> `ParsedEnvelope` -> `classify` ->
`assemble_product_enrichment`). Missing reference clocks stay explicit as
`Option<DateTime<Utc>>` across all stages without falling back to the Unix epoch:

```text
raw bytes + filename
        |
        v
+------------------+
| Normalization    |
| - container kind |
| - text detection |
| - single buffer  |
+------------------+
        |
        v
+------------------+
| Envelope Build   |
| - condition text |
| - parse AFOS/WMO |
| - body range     |
+------------------+
        |
        v
+------------------+
| Classification   |
| - strategy order |
| - parsed         |
|   candidates     |
+------------------+
        |
        v
+------------------+
| Catalog Policy   |
| - routing        |
| - body behavior  |
| - extractors     |
| - QC rules       |
+------------------+
        |
        v
+------------------+
| Assembly         |
| - ProductEnrich. |
| - issues/output  |
+------------------+
```

### Internal Module Layout

```text
crates/emwin-parser/src
|
+-- header/
|   +-- parser.rs    # WMO/AFOS parsing and conditioning
|   +-- enrich.rs    # PIL/BBB metadata enrichment
|
+-- body/
|   +-- enrich.rs    # plan-driven generic body extraction and QC
|   +-- cap.rs       # CAP XML projection into generic body shapes
|   +-- ugc.rs
|   +-- vtec.rs
|   +-- hvtec.rs
|   +-- latlon.rs
|   +-- time_mot_loc.rs
|   +-- vtec_events.rs
|   +-- wind_hail.rs
|
+-- pipeline/
|   +-- normalize.rs # single-buffer input normalization
|   +-- envelope.rs  # parseable envelope construction
|   +-- classify/
|   |   +-- mod.rs     # ordered family specs and classifier entrypoints
|   |   +-- context.rs # shared AFOS/WMO classifier inputs
|   |   +-- common.rs  # shared family specs, malformed fallbacks, and body-request helpers
|   |   +-- text.rs    # AFOS specialized strategies and guards
|   |   +-- wmo.rs     # WMO-only strategies and unsupported routing
|   +-- candidate.rs # parsed intermediate candidates
|   +-- assemble/    # ProductEnrichment conversion and fallback assembly
|
+-- specialized/
|   +-- fd.rs
|   +-- pirep.rs
|   +-- sigmet.rs
|   +-- lsr.rs
|   +-- cwa.rs
|   +-- wwp.rs
|   +-- cf6.rs
|   +-- dsm.rs
|   +-- hml.rs
|   +-- mos.rs
|   +-- mcd.rs
|   +-- ero.rs
|   +-- spc_outlook.rs
|   +-- metar.rs
|   +-- taf.rs
|   +-- dcp.rs
+-- data/
    +-- generated_*  # compiled lookup tables
```

### Ownership Model

The internal parser path is optimized around a single normalized backing buffer per text payload.

```text
incoming bytes
    |
    v
[ normalized owned Vec<u8> ]
    |            |
    |            +--> text range
    |
    +--> conditioned text
             |
             +--> header refs
             +--> body range
             +--> strategy input
```

That design cuts the highest-value shared-path allocation costs without exposing borrowed lifetime-heavy types in the public API. Public result types such as `TextProductHeader`, `WmoHeader`, and `ProductEnrichment` remain owned and stable.

### Generic Body Enrichment

Header enrichment now exposes only semantic header data. The richer
text-product catalog drives both AFOS routing and generic body policy:

```text
AFOS header
   |
   +--> PIL
          |
          v
+-----------------------------+
| TextProductCatalogEntry     |
| - title                     |
| - wmo_prefix                |
| - routing                   |
| - body_behavior             |
| - extractors                |
+-----------------------------+
      |                 |
      |                 +--> BodyExtractionPlan?
      |
      +--> text strategy registry
                |
                +--> Generic candidate
                +--> FD candidate
                +--> PIREP candidate
                +--> SIGMET candidate
```

If `body_behavior` is `catalog`, the ordered extractor list becomes a
`BodyExtractionPlan` and feeds generic `ProductBody` parsing. VTEC-bearing
generic products now use the `vtec_events` extractor and emit a tagged
`ProductBody` variant with ordered source segments. Non-VTEC generic products
emit the `generic` body variant. If `body_behavior` is `never`, the candidate
remains bodyless.

For `CWF`, `NSH`, and `OFF` bulletins with no VTEC candidate, the parser extracts UGC sections into the `generic` body variant. When one of these bulletins contains a VTEC candidate, even a damaged code, the parser keeps the `vtec_events` path.

On this `generic` marine path, the parser sets optional `UgcSection.marine_synopsis` to `true` only for a verified marine synopsis section and omits it otherwise. A verified section has one standalone `XXZnnn-DDHHMM-` header and a case-insensitive synopsis heading (`.SYNOPSIS FOR ...`, `Synopsis for ...`, or `.SYNOPSIS...` followed by text on the same line) in the same section. That heading must appear directly after the UGC header, or after only an issue time and blank lines. Sections without that explicit heading, or with multiple or ambiguous UGC codes, do not change.

For a classified marine synopsis section, the parser keeps the code in `marine_zones` and does not invent a zone name or coordinates. `ExtractionQuality` keeps the code in `ugc_identifiers`, excludes it from `unknown_ugc_identifiers` only, and counts it in `synopsis_ugc_identifiers`. Serialized `ExtractionQuality` omits `synopsis_ugc_identifiers` when the count is zero. `FamilyExtractionMetrics` adds `synopsis_ugc_identifiers_total` and keeps `ugc_identifiers_total` inclusive. Because a classified synopsis code does not increment `unknown_ugc_identifiers`, it does not downgrade an otherwise clean bulletin from `parsed` to `partial`.

CAP products remain on generic routing. Their wrapper AFOS/WMO identity stays
authoritative, while the body pipeline detects CAP XML and projects supported
fields such as `VTEC`, UGC geocodes, polygons, event motion, and wind/hail
parameters into the existing generic body models.

VTEC segment QC now emits event-oriented issue codes such as
`vtec_segment_missing_required_polygon` and `vtec_segment_missing_ugc`. The
marine-only UGC exception still applies, but now at the segment level instead
of the whole-product level. When UGC recovery is blocked only because the
header timestamp could not be resolved, the parser emits
`missing_reference_time` and does not also misreport the segment as missing
UGC in the source text.

For operational VTEC segments (`status = O`), the `vtec_events` extractor attaches optional source evidence to matching `VtecCode` entries and omits absent fields:

- `emergency`: `true` for affirmative tornado (`TO.W`) and flash flood (`FF.W`) emergency declarations containing the matching `EMERGENCY FOR` phrase (including ellipsis headlines, direct declarations, `This is a ...`, and dated bullet forms). Cancellations, historical mentions, negations, and quoted prose are rejected. The parser records `false` only in a recognized complete text update with an explicit lower threat and no emergency, and never infers an emergency from a damage threat or treats an omitted CAP field as a downgrade.
- `damage_threat`: whole-line `TORNADO`, `FLASH FLOOD`, or `THUNDERSTORM` threat tags for `TO`, `FF`, and `SV` (`SIGNIFICANT`, `CONSIDERABLE`, `DESTRUCTIVE`, or `CATASTROPHIC`). Tags never spread across unrelated hazards, segments, or non-operational products.

For plain-text `TCV` products, `VtecEventBody` parses an optional `cyclone` object (`{ id, name }`) from the pre-segment header before UGC splitting. The header must contain one `<name> Local Watch/Warning Statement/Advisory Number <number>` line followed by a National Weather Service line ending with a cyclone ID (`AL`, `EP`, or `CP`, nonzero sequence `01`–`99`, and a 4-digit year, such as `AL092024`). Ambiguous headers and malformed IDs are ignored. CAP and other product routing remain unchanged.

For `RER` bulletins, the `generic` body variant includes an optional `record_rainfall` array of `{ amount_inches, location, previous_amount_inches, previous_year }` entries. The extractor matches only the verified two-sentence form (for example, `A RECORD RAINFALL OF 1.34 INCHES WAS SET AT CARIBOU ME TODAY. THIS BREAKS THE OLD RECORD OF 1.09 INCHES SET IN 1967.`). It does not infer dates or coordinates, runs independently of UGC extraction, and reports `invalid_record_rainfall` when a matching statement cannot be parsed.

## Product Routing Model

Classification is ordered and explicit.

### AFOS-backed text products

```text
Text AFOS envelope
    |
    +--> catalog metadata lookup
    |      |
    |      +--> routing = fd     -> FD strategy guard
    |      +--> routing = pirep  -> PIREP strategy guard
    |      +--> routing = sigmet -> SIGMET strategy guard
    |      +--> routing = lsr    -> LSR strategy guard
    |      +--> routing = cwa    -> CWA strategy guard
    |      +--> routing = wwp    -> WWP strategy guard
    |      +--> routing = cf6    -> CF6 strategy guard
    |      +--> routing = dsm    -> DSM strategy guard
    |      +--> routing = hml    -> HML strategy guard
    |      +--> routing = mos    -> MOS strategy guard
    |      +--> routing = generic
    |
    +--> generic text fallback
```

Current repo truth is encoded directly in the catalog and exact-AFOS override data:

- `FD*`, `PIR`, `SIG`, `LSR`, `CWA`, `WWP`, `CF6`, `DSM`, `HML`, `MET`, `MAV`, `MEX`, `FRH`, `FTP`, `ECS`, `LAV`, `LEV`, `NBE`, `NBS`, and `CLI` are catalog-authorized AFOS families; classification now requires the matching `routing` value before any specialized parser can run
- exact-AFOS overrides also route `PRCUS` to specialized PIREP parsing, `NBXUSA` to specialized MOS parsing while preserving native `NBX` model identity, and `SWOMCD`, `FFGMPD`, `RBG94E`, `RBG98E`, `RBG99E`, `PTSDY1`, `PTSDY2`, `PTSDY3`, `PTSD48`, `PFWFD1`, `PFWFD2`, and `PFWF38` to specialized parsers
- generic warning products such as `SVR`, `TOR`, and `FFW` route as `generic`
  and use `body_behavior = catalog`

The coexistence mechanism is active in the pipeline, but current specialized
AFOS families remain specialized-only because that is what the catalog says.

### WMO-only text bulletins

```text
WMO-only envelope
    |
    +--> FD
    +--> METAR
    +--> TAF
    +--> DCP
    +--> Atlantic reconnaissance from KNHC, KWBC, or KBIX (URNT10 and URNT15)
    +--> SIGMET
    +--> unsupported AIRMET
    +--> explicit Canadian family routing
    +--> unsupported surface observation
    +--> unsupported valid WMO fallback
```

The classifier produces parsed candidates, not just product kinds. Assembly then converts those candidates into the public `ProductEnrichment` shape without reparsing.

## Public API

The core entrypoints are:

- `parse_text_product(bytes) -> Result<TextProductHeader, ParserError>`
- `enrich_header(&TextProductHeader) -> TextProductEnrichment`
- `enrich_product_at(filename, bytes, reference_time) -> ProductEnrichment` for ingestion and replay. Supply the UTC source timestamp to resolve partial dates.
- `enrich_product(filename, bytes) -> ProductEnrichment` resolves partial dates only when the filename contains a timestamp. When no clock is available, it omits unresolvable timestamps instead of falling back to the Unix epoch.
- `ProductEnrichment::extraction_quality()` derives an `ExtractionOutcome` (`parsed`, `partial`, `unstructured`, `unsupported`, `malformed`, or `unknown`). It counts parse issues, source contradictions, missing required geometry, unknown UGC identifiers, marine synopsis UGC identifiers (`synopsis_ugc_identifiers`, omitted when zero), and unresolved stations.
- `ProductEnrichment::extraction_quality_with_source(bytes)` (used by live metrics and `bulletin_replay`) adds source-header checks for missing METAR/SPECI reports in `metar_collective`. It also excludes two clean `unstructured` cases from expected extraction without parsing them: `OFF` bulletins with a NAVTEX narrative and forecast periods, and `CGR` Coastal Weather Observations tables that explicitly declare `NO REPORTS` with no station data. Source-free `extraction_quality()` still counts both as expected; clean `unstructured` `AFD` and `PNS` products with a UGC-only policy and no UGC output or issues remain excluded in both methods.
- body parsers such as:
  - `parse_ugc_sections`
  - `parse_vtec_codes`
  - `parse_hvtec_codes`
  - `parse_latlon_polygons`
  - `parse_time_mot_loc_entries`
  - `parse_wind_hail_entries`

The parser validates the smallest unambiguous unit before constructing typed
output. It selects format variants by structure rather than issuing office and
rejects malformed `TIME...MOT...LOC` motion blocks and fused numeric fields
instead of guessing.

`ProductEnrichment.parsed` exposes `ProductArtifact` variants for:

- `cli`
- `fd`
- `metar`
- `taf`
- `dcp`
- `hurricane_recon`
- `pirep`
- `sigmet`
- `lsr`
- `cwa`
- `wwp`
- `saw`
- `sel`
- `cf6`
- `dsm`
- `hml`
- `mos`
- `mcd`
- `ero`
- `spc_outlook`
- `aag`
- `hrr`
- `rainfall`
- `local_observations`
- `sft`
- `vft`
- `rwr`
- `shef`

## Installation

```toml
[dependencies]
emwin-parser = { git = "https://github.com/bradsjm/emwin-rs", tag = "v0.3.0", package = "emwin-parser" }
```

For local development:

```toml
[dependencies]
emwin-parser = { path = "../emwin-rs/crates/emwin-parser" }
```

## Usage

### Parse a Text Product Header

```rust
use emwin_parser::{TextProductHeader, parse_text_product};

let raw_text = b"000 \nFXUS61 KBOX 022101\nAFDBOX\nAREA FORECAST DISCUSSION\n";
let header: TextProductHeader = parse_text_product(raw_text)?;

assert_eq!(header.ttaaii, "FXUS61");
assert_eq!(header.cccc, "KBOX");
assert_eq!(header.ddhhmm, "022101");
assert_eq!(header.afos, "AFDBOX");
# Ok::<(), emwin_parser::ParserError>(())
```

### Enrich a Header

```rust
use emwin_parser::{enrich_header, parse_text_product};

let header = parse_text_product(b"000 \nFTUS42 KFFC 022320\nTAFPDK\nBody\n")?;
let enriched = enrich_header(&header);

assert_eq!(enriched.pil_nnn, Some("TAF"));
assert_eq!(enriched.pil_description, Some("Terminal Aerodrome Forecast"));
# Ok::<(), emwin_parser::ParserError>(())
```

### Enrich a Whole Product

```rust
use emwin_parser::{ProductArtifact, ProductEnrichmentSource, enrich_product};

let enrichment = enrich_product(
    "SAGL31.TXT",
    b"000 \nSAGL31 BGGH 070200\nMETAR BGKK 070220Z AUTO VRB02KT 9999NDV OVC043/// M03/M08 Q0967=\n",
);

assert_eq!(enrichment.source, ProductEnrichmentSource::WmoBulletin);
assert_eq!(enrichment.family, Some("metar_collective"));
assert!(enrichment.parsed.as_ref().and_then(ProductArtifact::as_metar).is_some());
```

### Parse Generic Body Features

```rust
use emwin_parser::parse_vtec_codes;

let vtec = parse_vtec_codes("/O.NEW.KOAX.TO.W.0021.250601T2300Z-250602T0000Z/\n");
assert_eq!(vtec.len(), 1);
```

## Output Shape

`enrich_product()` still returns the canonical `ProductEnrichment` parse result used inside the
workspace, but external JSON callers should prefer the v2 projection helpers:

- `summarize_product_v2(&ProductEnrichment) -> ProductSummaryV2`
- `detail_product_v2(&ProductEnrichment) -> ProductDetailV2`

`ProductSummaryV2` is the smaller wire/index shape intended for streaming and model-facing use.
`ProductDetailV2` is the richer retrieval/archive shape intended for persisted metadata and
detail-oriented APIs.

Conceptually:

```text
ProductEnrichment (canonical internal parse result)
|
+-- summarize_product_v2 -> ProductSummaryV2
|
+-- detail_product_v2    -> ProductDetailV2
```

The v2 shapes intentionally collapse `header` and `wmo_header` into one discriminated header
object and replace the old parser-specific `parsed` wrapper with `artifact_kind` plus an optional
detail artifact payload.

## Text Conditioning Behavior

Header parsing and product enrichment share the same framing normalization:

- trims outer `\0` padding only and preserves embedded control bytes so they cannot fuse adjacent fields
- normalizes `\r\r\n`, `\r\n`, and `\r` line breaks to `\n` without folding blank lines
- strips a leading SOH (`\x01`) framing line and a trailing ETX (`\x03`) byte
- inserts a synthetic `000 ` LDM line when missing
- accepts 4-character `TTAAII` and normalizes it to 6 characters by appending `00`

Example cases:

```rust
use emwin_parser::parse_text_product;

let with_controls = b"\x01123\n000 \nFXUS61 KBOX 022101\nAFDBOX\nbody\x03";
let with_edge_nulls = b"\0000 \nFXUS61 KBOX 022101\nAFDBOX\nbody\0";
let missing_ldm = b"FXUS61 KBOX 022101\nAFDBOX\nbody\n";

assert_eq!(parse_text_product(with_controls)?.afos, "AFDBOX");
assert_eq!(parse_text_product(with_edge_nulls)?.afos, "AFDBOX");
assert_eq!(parse_text_product(missing_ldm)?.afos, "AFDBOX");
# Ok::<(), emwin_parser::ParserError>(())
```

## Metadata Catalogs

The crate ships generated lookup tables for:

- text-product catalog entries
- WMO office metadata
- UGC county, public zone, marine zone, and fire-zone metadata
- NWSLID metadata from sources including the National Water Prediction Service

Verified gauge identifiers include [`HRAG1`](https://api.water.noaa.gov/nwps/v1/gauges/HRAG1), `QUTG1`, `WORF1`, `OLPF1`, `ASTF1`, `COCF1`, [`GADS1`](https://api.water.noaa.gov/nwps/v1/gauges/GADS1), `MHDC3`, `HOPR1`, `BDGM3`, `WODR1`, `WSTR1`, `AHLV2`, `ALKV2`, `EDFM2`, `TRTN7`, `MTLP1`, `NSWM2`, `MFDN3` and [`SIGN4`](https://api.water.noaa.gov/nwps/v1/gauges/SIGN4).

Fire forecasts (`FWF`), fire-weather VTEC segments (`FW`), and explicit fire codes use separate NWS fire metadata. The parser keeps the transmitted identifier for searches. `scripts/generate_map_data.py` uses the April 16, 2026 NWS editions for the fire catalog and missing public and marine zones.

The decoder recognizes 19 retired public zones in California, Florida, Georgia, Indiana, North Carolina and Virginia. It uses the last published name only if the current catalog has no entry. It preserves the original identifier without adding coordinates or substituting a successor zone. The same rule applies to the retired marine zones `GMZ230` and `GMZ235` in [NWS notice 22-04](https://www.weather.gov/media/notification/pdf2/scn22-04_marine_zones_crp.pdf). Fire zones do not use this fallback. The decoder resolves the `CWZ000` Coastal Waters wildcard name without adding coordinates or changing its transmitted bucket. It places local `ECC` identifiers under `dispatch_areas` without county coordinates or state assignments. Named areas include San Bernardino (`ECC027`), the Sacramento, Los Angeles/Oxnard, and Hanford land management dispatch areas, and the Eureka and Medford areas: Fortuna (`ECC001`), West Yreka (`ECC002`), East Yreka (`ECC102`), Alturas (`ECC003`), and Howard Forest (`ECC006`). A hydrologic VTEC location of `00000` indicates no forecast point. The decoder preserves the code but does not count it as an unresolved station.

Relevant helpers include:

- `pil_description`
- `text_product_catalog_entry`
- `wmo_prefix_for_pil`
- `wmo_office_entry`
- `ugc_county_entry`
- `ugc_zone_entry`
- `nwslid_entry`

The generated PIL table also drives generic body extraction plans and header title lookup.

## Observation Fields

An explicit, timed METAR or SPECI header at the start of a line can start a new report without an `=` separator. Use `extraction_quality_with_source` with the original bytes to check for missing reports.

Alaska aviation guidance keeps dates, overlapping periods, weather and units as printed. For standard UTC ranges, `aag_temporal_conflict` flags a period that starts before issuance or more than 24 hours later. A year change alone does not trigger an issue.

Mixed aviation bulletins keep the observations in `reports`. The optional `embedded_forecasts` list contains TAF reports with separate validity periods. The METAR quality counters exclude these forecasts. In METAR and TAF wind groups, the decoder converts metric speeds in `MPS` or `KMH` to the nearest whole knot.

In WMO area forecasts (`FA`), the decoder extracts only appended TAF reports from the first `TAF` marker and keeps their printed issue and validity times.

Tabular state forecasts (`SFT`) keep station forecasts in printed column order, including the forecast day and date, weather, temperatures and precipitation probabilities. When the table specifies midnight-to-midnight precipitation in inches, `precip_inches` gives the amount for each day. `MM` means missing, not zero. In the first `Today` column, `/45` omits the overnight low and gives a high of 45. A precipitation entry of `/00` omits the overnight probability and gives a daytime probability of zero.

TAF verification bulletins (`VFT`) keep the bulletin and station identifiers, issue and validity times, and the final verification value as printed. The decoder does not assign a unit to that value.

Paired hourly reports keep Fahrenheit and Celsius readings, humidity over water and ice, and wind speed in miles per hour. Hourly city tables use the roundup artifact instead.

Marine observations can have a wave height without a period. A `WVE H/P(F/S)=` line supplies height and period only for the preceding station. In CAP messages, `Up to .75` sets an inclusive upper bound (`≤`) on hail size in inches. It cannot satisfy a minimum hail threshold.

The decoder retains local tide UGC identifiers without assigning county names or coordinates. `unknown_ugc_identifiers` counts unresolved UGC codes, including local tide identifiers, except classified marine synopsis identifiers.

Roundup sections keep city rows in `observations` and marine rows in `marine_observations`. Standard and wide city tables use miles per hour (`speed_mph` and `gust_mph`). Alaska tables include `station_id` and use knots (`speed_kt` and `gust_kt`). Marine wind fields use degrees and knots (`direction_degrees`, `speed_kt`, and `gust_kt`). A missing wind reading does not mean calm wind.

A six-hour summary belongs to the preceding city observation. The fields `six_hour_min_temp_f` and `six_hour_max_temp_f` use degrees Fahrenheit. In `six_hour_precipitation`, `kind: "trace"` differs from `kind: "measured"` with zero `inches`. Missing fields are omitted. Marine reports can specify a calm wind with a separate gust.

Roundup sections retain wildcard identifiers such as `ANZALL`. Wave and swell periods are in seconds. Swell directions are in degrees. Under an `HT/PER/DIR` (`(FT/S/D)`) heading, the decoder infers three-part swell order from consistent 3-character direction and 2-character period field widths in the table. When those widths are absent or inconsistent, it keeps `swell_height_ft`, leaves `swell_direction_degrees` and `swell_period_s` unset, and reports an `invalid_rwr_row` issue. Buoy tables with a separate wind-wave column decode two-part swell groups as height and period.

A final `CITY` heading without column labels triggers `truncated_rwr_product`. A short final station row triggers `truncated_rwr_row`. The decoder keeps only complete, unambiguous fields, does not accept truncated wind or sky fields at EOF that lack a field boundary, and omits a truncated row with no usable observations. Check the original row before you use its last value.

The `hurricane_recon` artifact decodes two Atlantic reconnaissance formats from `KNHC`, `KWBC`, or `KBIX`:

- `URNT15`: [High-density observations](https://www.nhc.noaa.gov/abouthdobs_2007.shtml) include the mission, sequence, sample times, positions, winds and quality flags. The decoder uses the aircraft pressure to distinguish surface pressure from height departure. It reports damaged rows and keeps valid samples.
- `URNT10`: RECCO section one includes the weekday and UTC time, position, pressure altitude, winds and temperatures. The decoder keeps optional groups and `RMK` text, including training notices, without interpreting them or inferring operational status. A missing coded dewpoint stays missing even if the remarks give a value.

The decoder reads `FTP` series that use SHEF `.E` or `.ER` statements. A dated creation control (`DC` with a year) supplies the year reference for month-day SHEF reports. The decoder reports a gap of more than 366 days from the bulletin or explicit report date. It reports malformed creation controls separately and keeps the observations. A timestamp based on the bulletin date can be inaccurate for an old retransmission. Check these dates before you treat a forecast as current.

Supported `RRM` precipitation tables use the `rainfall` artifact. They keep the seven duration columns separate. Both `M` and `MSG` indicate missing values. A trace differs from a missing value and a measured zero.

The decoder selects `CGR`, `OMR`, `OSO`, `RRM`, and `TID` local observation formats by verified headings, column layouts, and unit signatures, not office whitelists. Supported `OSO` layouts keep their printed columns and units: wind in miles per hour with soil temperatures by depth, wind in knots with Hawaii Standard Time, separate station pressure, altimeter setting, and mean sea-level pressure, or water level without a wind reading. In supported `RRM` hourly tables, a missing observation time does not mean the rainfall total is missing.

The decoder emits `local_observations` sections for two supported `OMR` marine observation table layouts:

- `kind: "marine_sites"`: Requires the fixed two-line header (`WIND DATA (KTS) WAVES WATER` and `SITE DATE/TIME DIR SPEED GUST (FT) TEMP(F) SITE NAME`). Each section keeps named groups, printed site and time tokens, wind in knots with calm reported separately, wave height in feet, water temperature in degrees Fahrenheit, and repeated rows.
- `kind: "buoy_reports"`: Requires the fixed three-line heading (`STATION/POSITION TIME TEMP WIND PRES WAVE`, `AIR SEA DIR/SP/G HT`, and `(UTC) (F) (DEG/KT/KT) (MB) (FT)`). The decoder emits each table as a separate section with `RwrMarineObservation` entries in `rows` in source order. `time_utc` keeps the printed `HHMM` token with no inferred date. Readings include air and sea temperatures in degrees Fahrenheit, wind direction from which the wind blows in degrees, wind speed and gust in knots, pressure in millibars, and wave height in feet. Missing readings are `null`.

The decoder also emits `local_observations` sections for supported `TID` coastal prose and `CGR` Coast Guard report tables:

- `kind: "selected_coastal"` (`TID`): Matches Coastal Observations bulletins containing `Here are some coastal observations.` and parses each `For ... at ...:` station block. It keeps the printed clock and weekday without date inference, temperatures with unspecified units, optional `water_body` (`bay`, `inlet`, or `ocean`), wind speed and gust in miles per hour, and wind direction in degrees. Missing values are `null`.
- `kind: "coast_guard_reports"` (`CGR`): Requires the fixed printed header `ID WXVSB /WIND /WAVE/AIR/PRESS REMARKS STATION NAME`. Each row keeps `station_name`, `station_id` (absent for `///`), `weather_visibility`, `wind_direction`, `wind_speed`, `wind_gust` (calm wind uses `wind_direction` `CALM` and `wind_speed` `0`), wave code text, air, pressure, and remarks. The decoder keeps `NO RPT` rows and does not infer units.

The family `empty_hydrologic_report` identifies any complete `RRM` water-level envelope that begins with a `:SHEF ENCODED ... WATER LEVEL DATA` heading, contains comment lines only, and ends with `$$`. The data source, interval, and vertical datum can vary. Its extraction outcome is `unstructured`, and it has no observation artifact.

SHEF `.E` series accept spaces or slashes between values. Adjacent continuation lines start with `.E1` and increase in order. After `.E9`, the number can continue with `.E10` or restart at `.E0`. Revised series can also repeat `.E1`. Missing or malformed values still occupy their time slots. English tidal heights (`HC`) use feet.

In SHEF reports, `format: "ar"` identifies a revised single-station observation. `format: "er"` identifies a revised series with the same time steps and continuation rules as `.E`. Headwater tables retain the published parameter codes for thresholds and forecast stages. Each observation keeps its source line in `raw`. The decoder does not merge revisions within or across bulletins.

SHEF units follow [Table 1 of the NWS SHEF manual](https://www.weather.gov/media/mdl/SHEF_CodeManual_5July2012.pdf). For example, an English river discharge (`QR`) of `0.926` is in thousands of cubic feet per second (`kcfs`). It equals 926 cubic feet per second. Older records incorrectly label this value as `cfs`.

The decoder identifies Pacific Tsunami Warning Center communications tests from the first nonblank line of `NTXX98 PHEB` bulletins. It requires `PTWC`, an explicit side (`COOP-SIDE`, `PRIMARY-SIDE`, or `REDUNDANT-SIDE`), `TEST FROM`, and a single alphanumeric origin token, not a site whitelist. These tests have no structured weather observations.

## Error Handling

Header parsing uses typed `ParserError` values:

- `EmptyInput`
- `MissingWmoLine`
- `InvalidWmoHeader`
- `MissingAfosLine`
- `MissingAfos`

Whole-product parsing reports issues through `ProductEnrichment.issues`.

That separation is deliberate:

- `parse_text_product()` is a strict parser API
- `enrich_product()` is a resilient enrichment API

## Fixtures

Archived exact bulletin fixtures live under `tests/fixtures/products/` and are
organized first by parser domain (`generic`, `specialized`, `wmo`) and then by
product family. AFOS-backed fixtures should be pulled from
`https://mesonet.agron.iastate.edu/api/1/nwstext/{product_id}` where possible.
Use `scripts/fetch_nwstext_fixture.py` to archive new AFOS-backed fixtures from
Mesonet instead of copying bulletin text by hand.
The broader formatting-variation corpus is imported from `akrherz/pyIEM`
`data/product_examples` with `scripts/import_pyiem_product_examples.py`.
`tests/fixtures/manifest.json` records each fixture's source, raw SHA-256, UTC
reference time, and delivered filename. `tests/fixtures/warnings.json` provides
an independent warning oracle, and `tests/fixtures/approved.jsonl.gz` stores the
frozen replay baseline checked by `scripts/bulletin_corpus.py`. Fixtures are
consumed only by integration tests under `tests/`; unit tests under `src/**`
use inline samples. See [`tests/README.md`](tests/README.md) for replay commands
and maintenance rules.

## Map references and limitations

Use `uv run --script scripts/generate_outlook_data.py` from the workspace root to rebuild the pinned IEM station and forecast domain data. See `data/IEM-LICENSE`. The separate `data/awc-20261227.json` snapshot adds US METAR stations from the [NOAA Aviation Weather Center](https://aviationweather.gov/data/cache/stations.cache.xml.gz). It stores latitude and longitude for domestic K-prefixed stations absent from the IEM table, without the K prefix.

The parser groups forecast paths by day, hazard and threshold. It connects open paths clockwise along the forecast domain. Rainfall outlooks retain the location tokens for each path in `location_tokens`. Each entry is a list of tokens for one paragraph.

Domestic convective SIGMETs use FAA navigation aids, not airport coordinates. `scripts/generate_sigmet_data.py` pins the [FAA navigation data](https://services6.arcgis.com/ssFJjBXIUyZDrSYZ/ArcGIS/rest/services/NAVAIDSystem/FeatureServer/0). [GEMPAK VOR references](https://raw.githubusercontent.com/Unidata/gempak/3407da92f35accf276393cf4f15a90dfe6979fca/gempak/tables/stns/vors.tbl) supplement missing identifiers, including the former Vero Beach code `VRB` and the Canadian reference `YSJ`. See [the GEMPAK license](data/GEMPAK-LICENSE). The parser estimates closed areas and line corridors from the published compass bearings, distances in nautical miles, and total line width. A negative report has no geometry. An unknown fix, an open area, or a line without a width leaves the section without a polygon. These estimates support inspection and spatial search, not navigation.

A two-point thunderstorm boundary can conflict with a longer open path. If one region contains the other, the decoder keeps only the smaller region. It marks this overlap with `partial_boundary` and reports `partial_spc_geometry`.

The parser reports unresolved thresholds in `ProductEnrichment.issues`. It omits their polygons instead of connecting points across a gap. Treat derived boundaries as estimates. Storm reports use the zone abbreviation in the bulletin. A delayed report across a clock change can lack enough information to resolve the original offset. SHEF time conversion supports Table 8 fixed-offset zones and single-letter seasonal zones since 1976 per the [NWS SHEF Code Manual](https://www.weather.gov/media/mdl/SHEF_CodeManual_5July2012.pdf) (sections 4.4.1 and 5.2.6). Omitted SHEF zones use UTC; Zulu times default to 12:00, and local times default to 24:00. During seasonal clock changes, explicit local times from 02:01 to 03:00 in spring are invalid, and repeated times from 01:01 to 02:00 in fall resolve to daylight time. Second, minute, and hour increments apply as elapsed time after UTC conversion; day increments apply in local time. For an unknown zone or an unresolvable time, the decoder omits `observed_at` and reports `unsupported_shef_time_zone` or `invalid_shef_time_element`. Each SHEF relative time uses the last explicit date and time, and `DM` controls can include a clock. The decoder accepts spaced `DH` controls in `.B` headers. In `.B` rows, it skips paired `:` comments. Prose or comments alone never create observations, so empty `.B` station rows produce issues; explicit missing markers are retained. As the only exception, the decoder omits a complete comment-only `.B` placeholder row containing `See note at bottom` without an observation or issue when a following `Service Note` confirms that the corresponding airport is temporarily unavailable. Other empty or malformed `.B` rows still produce issues. Unsupported revisions and continuations produce diagnostics.

## Current Limitations

- `ProductEnrichment` remains the canonical parser result and is richer than the default external
  summary JSON.
- Only selected specialized bulletin families are parsed structurally.
- Some valid WMO bulletin families are recognized but intentionally reported as unsupported.
- Internal performance work is focused on the shared normalization/header/classification path; not every specialized parser has been rewritten around borrowed parsing yet.
- Corpus replay prevents regressions on tracked formats and gives no assurance across unseen formats.

## Development

**Required** Follow instructions in [`agents`](AGENTS.md) when working on this crate.

## Related Crates

- [`emwin-protocol`](../emwin-protocol/README.md): ingest, transport, and receiver runtime
- [`emwin-cli`](../emwin-cli/README.md): CLI and server surfaces built on top of parser and protocol crates
