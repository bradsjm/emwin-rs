# Stormscope

Stormscope is a read-only weather map for the EMWIN API. The map uses six archive layers: warnings, watches, local storm reports, mesoscale discussions, severe weather outlooks and excessive rainfall outlooks.

## Run the interface

Install Bun (tested with 1.4.2). From the repository root, run:

```sh
cd web
bun install --frozen-lockfile
bun start
```

Open http://127.0.0.1:5173/. Without an upstream server, the preview opens **Demo**. This demo uses fictional data and a fixed clock. Its geographic searches and counts approximate the real queries. Do not use it for weather decisions.

To use your [EMWIN server](../docs/server-mode.md), enable archive metadata persistence. Configure payload storage for raw downloads. Stop the preview and run this command from `web/`:

```sh
EMWIN_API=http://127.0.0.1:8080 bun start
```

Use an origin without a path. The local server forwards only `GET` requests for situation, archive, stream, and operational status endpoints (`/v1/health`, `/v1/metrics`, `/v1/alerting/status`) without credentials. It does not expose alert administration or individual delivery records. For a protected API, use a trusted gateway that authenticates operators and supplies the upstream bearer token. Do not put tokens in the URL or browser bundle.

For static hosting, run `bun run build`. Serve the contents of `web/dist/` together. Route `/v1/` to the same origin through the gateway. Disable response buffering for `/v1/streams/`. Revalidate the static files on deployment. The static site defaults to the live API. Open **Layers** and select **Switch to live API** or **Switch to demo**. The switch preserves the view and filters. Product IDs belong to one archive, so the switch closes the inspector. An API error never starts the demo.

## Explore the map

- Pan with the arrow keys or drag the map. Use the zoom controls or enter a city or latitude and longitude. Cities come from a limited local index.
- Select a feature or an activity row. Select **Hotspots** to rank cells, then open a cell to see intersecting features. The ribbon covers the viewport. Layer and feature filters only change the map and its activity list.
- Select **Window** for the UTC cutoff and forecast lead time. The report window ends at the cutoff. A forecast must be available at the cutoff and valid at the selected lead time. Select **Pause live** to hold the cutoff in live mode. This does not copy the archive. Later corrections can change the result of a repeat query.
- In live mode, the header checks `/v1/health` on load, on reconnect, and every 30 seconds. It shows **Live** only when both event streams are open, health reports `status: "ok"` and `freshness.state: "receiving"` within the last 60 seconds, and the current map snapshot succeeded. Paused and demo sessions do not poll monitoring endpoints.
- Select the header status button to open **Operations** without losing the map view or filters. It shows stream state, feed stage ages, archive status, processing and persistence losses since startup, extraction coverage, and aggregate alert worker status. Under **Extraction coverage**, totals and per-family views separate **Partial** products (kept extracted output) from **Malformed** products (failed extraction). They also show **Products with diagnostics** alongside individual counts for **Source date/time contradictions** and **Other parser diagnostics**, because one product can have multiple diagnostics. Failed requests and missing diagnostic counts display as unavailable, never zero.
- The two event streams trigger batched snapshot requests. Reconnection and lag warnings also trigger a refresh. The client refreshes at least once a minute while live. A stream does not replay missed events.
- Select **Incidents** to search by office, hazard, significance, event number, year or status. A paused search shows incidents active at the cutoff. Step through bulletins to check which areas changed. A cancellation can apply to only part of an incident.
- Warnings with explicit emergency declarations or damage threats display those labels next to the hazard in the activity list, incident header, timeline, and product inspector without borrowing tags from other incidents.
- Selecting an earlier bulletin step displays only that bulletin's matching segment `TIME...MOT...LOC` time, position, and speed in printed units, and hides the active feature's latest map motion overlay until you leave that step. Missing, pending, or failed step data never falls back to current motion.
- Visible warnings sharing a verified cyclone ID group under the storm name and ID in the activity list while keeping each warning selectable. The incident panel shows the combined named-storm timeline (up to 500 entries) and lists motion-matched `TO.W`/`SV.W` suggestions separately under **Possibly related warnings** (up to 10 entries) with timing and separation evidence. Demo mode does not request context endpoints.
- Choosing a city or coordinates in the map search marks that point and compares active warning coverage between the start of the rolling window and the displayed cutoff (up to 24 hours; 200 total entries), independently of viewport, map filters, and layer caps. Incomplete geometry appears under **Unknown coverage** and never implies safety. The point stays in browser memory only (not saved in the page URL, storage or alert rules), though `lat` and `lon` are sent as `/v1/situation/point` query parameters and can appear in proxy or server access logs.
- In **Reports**, filter visible reports by [Jev classification](../docs/jev-enrichment.md) when published findings exist. This selection does not filter the map. Open a report to compare its labels with the original remark. In **Timeline**, select a bulletin to see the passages behind each change. An omitted statement does not mean that a hazard ended.
- Select **Products** to search the archive. The free-text **Product family** field offers labeled suggestions for `rwr_bulletin`, `metar_collective`, `shef_bulletin`, and `hurricane_recon_bulletin`. Open a bulletin to inspect its header, parsed fields, source geometry, JSON, original payload, and issues. The **Issues** tab separates source date/time contradictions from other parser diagnostics. **Summary** shows station observations with units, wind gusts, METAR observation tokens, and SHEF parameter, time, units, and value kind (`measured`, `trace`, or `missing`). **Geometry** plots individual `hurricane_recon` HDOB observation points with time and quality flags without joining them into a track; unresolved observations remain readable in **Summary** without a marker. The raw preview shows up to 200,000 bytes. The download contains the complete stored payload.

A map can omit incidents without usable geometry. Zoom in if a layer reaches 1,000 features. A representative point is not an area boundary. A source bulletin can show areas that are no longer active. The map does not extrapolate storm motion. See [geometry sources and validity](../docs/server-mode.md#situation-queries) for interpretation.

## Check the interface

Run `bun run build && bun test` from `web/`. Set `CHROMIUM` to the Chromium executable if it is not at `/usr/bin/chromium`. The tests use local HTTP and event streams. They do not require a database or live feed.

### Historical audit

The `Release` and `Publish Docker Image` workflows require the historical audit. Both run it on the selected commit before they create a release tag or publish images. If the audit fails, correct the problem and run the workflow again.

To run the audit locally, install Docker Compose, Rust, Chromium, and the `web/` dependencies. The audit uses the same `CHROMIUM` path as `bun test`. From the repository root, run:

```sh
bun web/audit/run.js
```

By default, the script connects to local Docker. Inside an OrbStack Linux VM, run `VIEWER_ORB=1 bun web/audit/run.js`.

The audit builds Stormscope, starts a disposable PostGIS container, and replays historical bulletins through the same completed-file metadata boundary as live ingest. It checks the real `emwin-api` server and Stormscope in Chromium, including visible station measurements in **Summary**, mapped reconnaissance points in **Geometry**, and selected painted map locations. It does not test network receivers or transport. Output reports selected fact checks and per-field counts, not a field accuracy percentage.

The audit includes 54 archived NWS bulletins from three historical sequences: the 2021 Mayfield, Kentucky tornado, Hurricane Helene in 2024, and the 2025 Kerr County, Texas flash flood emergency. It replays these sequences offline to check scheduled expirations, emergency and damage-threat tags, historical bulletin motion, named-storm groups, possible links, and point coverage. These sequences test archive and interface behavior. They do not establish physical storm tracks.

- `web/audit/events.json` defines selected incident timelines, area actions, action times, and dates from IEM `vtec_event.py` (`.report` and `.svs` in source issue time, plus `.ugcs` codes, statuses and UTC update times). It is not an exhaustive list of all related events.
- `web/audit/facts.json` defines expected field values read independently from raw bulletins. During authoring, we checked wind and temperature values at `KSPS` and `KALO` with `metar` 2.0.2. The audit does not require it.
- `web/audit/sources.json.gz` stores public bulletin texts, dates, URLs, and SHA-256 digests for offline replay.

To add audit records:

1. Reference a key from `crates/emwin-parser/tests/fixtures/manifest.json`, or add a public bulletin record (text, UTC time, URL, and SHA-256 digest) to `web/audit/sources.json.gz`.
2. Add expected dot-separated field paths to `web/audit/facts.json`, or add an incident (`products` and `areas`) to `web/audit/events.json`.
3. Run `bun web/audit/run.js` from the repository root.

## Base map

The build uses public domain US Census and Natural Earth geography from us-atlas and world-atlas. `reference.json` contains selected cities, roads, lakes and rivers from [Natural Earth Vector](https://github.com/nvkelso/natural-earth-vector/tree/ca96624a56bd078437bca8184e78163e5039ad19). The simplified base map provides regional context, not street or property boundaries. No tile or geocoding service receives the viewport. The build includes software and font licenses in `licenses.txt`.
