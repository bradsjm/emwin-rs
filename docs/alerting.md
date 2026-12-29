# Alerting System Design

## Implementation Status

Backend V1 is now implemented in the workspace:

- `crates/emwin-alert` provides the worker runtime, templating, webhook delivery, Apprise delivery, and retry handling
- `crates/emwin-db` owns the `alerting` schema, durable source events, rule/contact-point/silence storage, simulation, and delivery-attempt state
- `crates/emwin-api` exposes `/v1/alerting/*` CRUD, simulation, audit, status, and contact-point test endpoints
- `crates/emwin-cli` exposes `alert-worker` and server-side `--alerting-apprise-api-url`

Current V1 limits:

- rule phases are `fire` only
- incident simulation is live-forward only from retained `alerting.source_events`
- contact-point test sends for Apprise require the server process to know the Apprise API base URL
- MCP and an alert administration UI remain out of scope (Stormscope reads only `GET /v1/alerting/status`)

## Purpose

This document defines the alerting subsystem for `emwin-rs`.

The goal is to let operators define weather-driven alert rules that trigger notifications to external endpoints when incoming EMWIN-derived product or incident data matches configured criteria.

This proposal assumes:

- at-least-once delivery is acceptable
- delivery fanout must not interfere with ingest or API serving
- alerting configuration must be durable and auditable
- initial notification breadth should come from Apprise, not custom per-service adapters

## Summary of Decisions

- Alerting runs as a separate worker process or container in production.
- Postgres is the system of record for alerting state.
- `emwin-api` owns CRUD, simulation, and audit-read APIs.
- If AI-assisted configuration is added, MCP should be an AI-facing control-plane surface over the same alerting domain logic, not a separate rule engine.
- A new alert worker owns rule evaluation, queue claiming, rendering, delivery, and retries.
- `reqwest` plus `reqwest-middleware` is the outbound HTTP stack; queued deliveries disable automatic HTTP retries and redirects, while `reqwest-retry` applies only to contact-point test sends.
- Apprise is the default delivery gateway for chat, push, and email-style integrations.
- First-party webhook delivery remains native to `emwin-rs` so the payload contract stays under our control.
- Delivery semantics are at-least-once with stable per-event delivery keys.
- The existing typed EMWIN/VTEC/UGC filter grammar remains the base rule model.
- "Basic" and "Advanced" modes are two editors over one canonical stored rule shape.

## Why This Should Be Separate

Alerting should not run in-process with the live ingest runtime or HTTP server in deployed environments.

Reasons:

- delivery latency and retry storms must not degrade ingest or API responsiveness
- alert evaluation and delivery have different scaling characteristics than ingest
- alerting requires durable queues and audit records; the current live SSE streams are not durable replay logs
- contact-point secrets and delivery credentials benefit from a narrower operational blast radius
- Apprise is already an external runtime dependency, so the architecture is naturally multi-process

## Existing Capabilities This Design Reuses

The current repository already provides most of the normalized source data required for alerting:

- completed product events with rich parsed metadata
- incident change events
- durable archive-backed product and incident read models
- a shared typed filter grammar over product, body, geography, and severity fields

Relevant current surfaces:

- `product_available` event stream
- `incident_change` event stream
- archive products
- archive incidents
- archive features
- shared archive and live filter parsing

This means the valuable work is not parsing weather products again.
The valuable work is:

- durable event handoff
- rule modeling
- dedupe
- silence handling
- delivery
- auditability

## Non-Goals for V1

- exactly-once delivery
- distributed rate limiting across multiple worker replicas
- a generic cross-domain rules platform
- SMS or pager vendor-specific native adapters
- using SSE as the internal event transport for alerting
- keeping alert runtime state only in memory

## High-Level Architecture

### Components

#### `emwin-live`

Responsibilities:

- continue ingesting and normalizing weather products
- continue writing retained-file and archive metadata
- produce durable alert source events as part of the persistence path

#### `emwin-api`

Responsibilities:

- manage alert rules
- manage contact points
- manage silences
- provide rule simulation endpoints
- provide alert event and delivery audit APIs

#### MCP control plane

Responsibilities:

- expose AI-facing alerting configuration tools over HTTP
- translate user intent into proposed rule or contact-point changes
- require validation and simulation before persistence
- call the same alerting domain services used by the REST API
- enforce confirmation and redaction rules for mutating operations

#### `alert-worker`

Responsibilities:

- poll durable source events
- evaluate enabled rules
- apply silence and dedupe logic
- persist logical alert events
- enqueue and execute delivery attempts
- retry transient failures
- record final outcomes

#### `Apprise`

Responsibilities:

- provide notification fanout to broad third-party endpoint types
- accept simple rendered notification payloads from the alert worker

#### Postgres

Responsibilities:

- durable source-event handoff
- rule state
- contact-point state
- silence state
- logical alert events
- delivery attempts

### Process Topology

#### Migration 0016 cutover

Migration `0016` requires a fresh PostgreSQL/PostGIS database and a separate payload path. Do not point this version at a populated older database or import old alert queues. Follow the [fresh archive cutover procedure](server-mode.md#incident-identity-and-upgrades). If startup fails, keep new alert workers stopped and roll back to the previous binaries with the untouched previous archive.

Recommended production topology:

- `emwin-cli server`
- optional separate MCP HTTP service or isolated MCP router
- `emwin-cli alert-worker`
- `caronc/apprise`
- Postgres

Drain and stop the old workers before upgrading. The first new database connection runs the SQLx migrations automatically. Do not apply the SQL files manually. Migration `0006` records rule progress on pending sources. It cannot recover earlier suppressions. Migration `0007` indexes both queues. Writes to each queue wait while PostgreSQL builds its index. Start the new workers after migration.

Older binaries reject migrations they do not include. To roll back other changes, deploy a build that retains both migrations and the worker code that reads and records rule progress. Removing the column loses pending decisions and can repeat alerts.

Multiple workers can share the queues. Each queue orders eligible rows by the last claim time or, for unclaimed rows, the retry or creation time. A failed row moves behind work that was waiting when the worker claimed it.
Workers use the PostgreSQL clock to check silences, schedule retries and expire leases for source events and delivery attempts. Use the same source lease on all workers so they agree on when to reclaim a row.
Each worker claims one delivery at a time, up to `delivery_batch_size` per poll. An `in_progress` attempt becomes claimable again when its lease expires. Configure the same delivery lease on all workers.
The worker rechecks claim ownership, lease expiry, rule enabled state, `activated_at`, and `max_age_secs` before each send, and uses the claim token to finalize the attempt. Queued sends do not perform automatic HTTP retries or follow redirects. Set the delivery lease longer than the expected dispatch time, including any webhook `timeout_secs` override.

If MCP is added, it should not run inside the alert worker.
It belongs on the control plane, not the delivery plane.

## Data Flow

### 1. Source Event Persistence

When a completed product or incident change is durably accepted into the system, a normalized alert source event is written to Postgres.

Initial source kinds:

- `product_available`
- `incident_change`

The alert worker consumes these rows.

### 2. Rule Evaluation

The worker loads enabled rules for each claimed source kind. It skips rule IDs already completed on this source, even if the rules have changed. It also skips rules that fail the timing check at claim time, using `source_time = LEAST(source_timestamp, created_at)` against PostgreSQL time: `source_time >= activated_at` and `now - source_time < max_age_secs` (`max_age_secs` defaults to `900` seconds and must be positive). `activated_at` defaults to `statement_timestamp()` on rule creation and resets only when a rule changes from disabled to enabled. Skipped rules are marked completed without creating an event, consuming cooldown, or attempting delivery. If no rules remain, the worker completes the source without reading product data or silences.

For claimed matches, the worker locks the rule row in the write transaction even when `cooldown_secs` is `0`, then rechecks enabled state, `activated_at`, trigger policy, and `updated_at` using database time. If the rule is disabled or ineligible, it records progress only. If `updated_at` changed since the rule was loaded, it rolls back and defers evaluation until lease recovery. A firing, its delivery attempts, and its completion record commit together. If a rule fails, the worker continues with other rules, sources, and due deliveries. After the lease expires, a worker retries only unfinished rules. A worker that loses its claim cannot record further decisions. Finalization clears the completed rule IDs.

### 3. Silence and Dedupe

If the event matches a silence, no delivery work is created.

Incident source events freeze `change_facts_v1` at persistence time. Material reasons cover creation, coverage added or removed, validity changes, terminal transitions, emergency entry or explicit exit, and per-area damage-threat changes (`SIGNIFICANT < CONSIDERABLE < DESTRUCTIVE < CATASTROPHIC`). Routine `CON` updates, repeated codes, wording or motion changes, and scheduled `EXP` bulletins alone do not create material reasons; cleanup records the expiry reason once after the finite end passes.

Worker evaluation, simulation, and silences share one incident matcher that requires known nonempty material reasons. Simulation counts historical material matches independently of `max_age_secs` and cooldown.

During `insert_alert_match`, a newly declared emergency or a newly elevated threat (including a first observation of `CONSIDERABLE` or higher) skips ordinary `cooldown_secs` after claim ownership, locked rule version, activation, and `max_age_secs` checks succeed. It never bypasses an active silence, disabled rule, expired source, lease check, or delivery deduplication. The protected firing is recorded normally and starts the next cooldown window.

Incident templates and webhook payloads read `change_facts_v1` from the frozen source event. The worker does not reload mutable incident tables during rule evaluation.

An incident `created` event means the archive observed the incident for the first time, not necessarily a new issuance. Creation stays a material reason even when the first bulletin is `EXP`, and material filtering does not change. On `created` events, optional `change_facts_v1.first_observation` classifies the first observed VTEC action when known:

- `new_issuance`: `NEW`
- `existing_discovered`: `CON`
- `existing_updated`: `EXT`, `EXA`, or `EXB` (including combinations with `CON`)
- `expiration_announced`: `EXP` (announces scheduled expiration; it does not prove the incident elapsed)
- `cancelled`: `CAN`
- `upgraded`: `UPG`
- `mixed`: conflicting known actions

The field is absent on `updated` events, older events, and missing or unsupported actions. Read `source_event.change_facts_v1.first_observation` in MiniJinja templates and `payload.change_facts_v1.first_observation` in webhook payloads.

Example MiniJinja title that avoids labeling every `created` event as new:

```jinja2
{%- set obs = source_event.change_facts_v1.first_observation -%}
{%- if source_event.action == "created" -%}
  {%- if obs == "new_issuance" -%}New
  {%- elif obs == "existing_discovered" -%}Continued
  {%- elif obs == "existing_updated" -%}Updated
  {%- elif obs == "expiration_announced" -%}Expiration announced
  {%- elif obs == "cancelled" -%}Cancelled
  {%- elif obs == "upgraded" -%}Upgraded
  {%- else -%}Observed{%- endif -%}
{%- else -%}Updated{%- endif %} {{ source_event.incident.office }} {{ source_event.incident.phenomena }}.{{ source_event.incident.significance }} #{{ source_event.incident.etn }}
```

`cooldown_secs` applies to the same rule and source identity. Zero disables cooldown. Rule writes reject values that put the start of the window outside the supported timestamp range. For a positive cooldown, the worker locks the rule in a `READ COMMITTED` transaction. A separate query uses the PostgreSQL clock to check for a recent firing before the worker renders the template.

### 4. Logical Alert Event Creation

Each surviving match becomes one logical alert event with:

- a stable rule id
- source event linkage
- a dedupe key
- rendered payload snapshot
- severity and labels

Product rules, silences and simulations read the filter facts saved with each source event. They do not reopen the latest product or its blob. Missing or invalid facts prevent evaluation. Follow the [fresh archive procedure](server-mode.md#incident-identity-and-upgrades).

A product delivery key includes the rule, product ID and SHA-256 digest of the original bytes. An identical retransmission of the same product shares a key. Different Weather Wire message IDs create separate products and can trigger separate deliveries, even when the bytes match. A correction with different bytes can trigger a new delivery, subject to cooldown and silence rules. Use `transmission=operational` for rules that require positive operational status.

Incident snapshots include `event_year`. The source ID is `office/phenomena/significance/etn/event_year:action`. An exact product replay does not create a second incident change.

Incident alert delivery keys include the durable source event id so repeated updates for the same incident/action are not discarded by the delivery-key uniqueness constraint after cooldown expires.

### 5. Delivery Attempt Creation

For each target contact point attached to the rule, the system creates a delivery-attempt record.

### 6. Delivery Execution

The worker claims pending delivery attempts and rechecks ownership, lease expiry, rule enabled state, `activated_at`, and `max_age_secs` before sending. If the rule is disabled or the source is no longer eligible, the worker sets `status = 'suppressed'`, clears `claimed_at` and `next_retry_at`, preserves `attempt_no`, and records `rule_disabled`, `before_activation`, or `expired` in `response_excerpt`.

Eligible attempts send through:

- Apprise for generalized notification targets
- direct webhook delivery for first-party webhook targets

Queued sends disable automatic HTTP retries and redirects. Configure direct endpoint URLs that do not rely on HTTP redirects.

### 7. Retry and Finalization

Transient failures retry only on the database retry schedule (`max_delivery_attempts` and `backoff_seconds`), removing up to three hidden HTTP retries per dispatch. Each queued retry repeats the eligibility check before sending.

The worker stores the HTTP status and up to 256 response characters for audit. It reads at most 1,024 bytes into the excerpt buffer and replaces NUL characters with `�`. After the headers arrive, the worker waits at most half the remaining lease for the excerpt. If the body stalls, the worker uses the received status and omits the excerpt. Logs exclude the response content.

## Delivery Semantics

The system is explicitly at-least-once.

This means:

- duplicate notifications can occur on timeout or retry boundaries
- every logical alert event must have a stable delivery key
- outbound requests should include that delivery key in headers and payloads where possible

Recommended delivery-key shape:

- `rule_id`
- logical event phase
- source identity

Examples:

- `rule_id + product_id + content_sha256`
- `rule_id + incident identity + incident action`
- `rule_id + phase + incident identity`

The delivery key should be stored in:

- `alert_events`
- `alert_delivery_attempts`
- outbound webhook headers
- outbound webhook or Apprise body metadata when possible

## Runtime and Failure Model

### Reliability Rules

- alerting must not depend on in-memory broadcasts
- rule evaluation must be restart-safe
- worker progress must be resumable after crash or deploy
- retries must be bounded
- queue claiming must prevent duplicate concurrent execution of the same delivery attempt

### Failure Isolation

Expected failures:

- Apprise unavailable
- downstream webhook timeout
- malformed target configuration
- Postgres transient failure
- worker crash during retry window

The design should isolate these failures to the alerting subsystem.

`emwin-live` and `emwin-api` should remain functional even if delivery is degraded.

## Persistence Model

The exact schema can evolve, but V1 needs these tables. They should be in a separate alerting schema.

### `alert_contact_points`

Purpose:

- durable storage for configured destinations

Suggested fields:

- `id`
- `name`
- `kind`
- `enabled`
- `config_json`
- `created_at`
- `updated_at`

Notes:

- `config_json` stores contact-point-specific settings
- secret-bearing fields must be redacted on read

### `alert_rules`

Purpose:

- durable storage for rule definitions

Suggested fields:

- `id`
- `name`
- `source_kind`
- `enabled`
- `criteria_json`
- `trigger_policy_json`
- `template_json`
- `created_at`
- `updated_at`
- `activated_at`

### `alerting.worker_status`

Purpose:

- singleton row recording the latest worker poll time

Fields:

- `singleton` (primary key, always `TRUE`)
- `last_poll_at` (updated on first poll and at most once every 30 seconds per worker using `GREATEST`)

### `alert_rule_targets`

Purpose:

- link rules to one or more contact points

Suggested fields:

- `rule_id`
- `contact_point_id`
- `position`
- optional per-target overrides

### `alert_silences`

Purpose:

- temporary suppression of notifications

Suggested fields:

- `id`
- `match_json`
- `starts_at`
- `ends_at`
- `reason`
- `created_at`

### `alert_source_events`

Purpose:

- durable handoff from ingest/persistence into alert evaluation

Suggested fields:

- `id`
- `source_kind`
- `source_id`
- `payload_json`
- `source_timestamp`
- `created_at`
- `claimed_at`
- `completed_rule_ids`
- `processed_at`

### `alert_events`

Purpose:

- logical alert firings after evaluation, silence checks, and dedupe

Suggested fields:

- `id`
- `rule_id`
- `source_event_id`
- `event_phase`
- `dedupe_key`
- `severity`
- `labels_json`
- `title`
- `body`
- `payload_json`
- `created_at`

### `alert_delivery_attempts`

Purpose:

- durable per-target delivery tracking

Suggested fields:

- `id`
- `alert_event_id`
- `contact_point_id`
- `attempt_no`
- `status`
- `next_retry_at`
- `response_code`
- `response_excerpt`
- `delivered_at`
- `created_at`
- `updated_at`

## Rule Model

## Canonical Rule Shape

There should be one stored rule format.

It should contain:

- rule identity and metadata
- source kind
- criteria expression
- trigger policy
- template definition
- target bindings

### Source Kinds

Initial source kinds:

- `product_available`
- `incident_change`

Later source kinds could include:

- archive aggregate threshold events
- periodic digest sources

### Criteria

V1 criteria should reuse the existing typed field model already present in the codebase.

For products, this includes:

- filename
- source
- family
- artifact kind
- office
- header fields
- issue fields
- VTEC fields
- UGC geography
- HVTEC fields
- wind and hail thresholds
- point-radius and bounding-box filters
- payload size bounds

For incidents, this includes:

- office
- phenomena
- significance
- ETN
- current status
- action
- active window predicates

### Basic Mode

Basic mode should present the existing filterable weather concepts directly:

- "alert on tornado warnings"
- "alert on flash flood warnings in these counties"
- "alert on hail size >= 2.0 inches"
- "alert on incident updates from office OAX"

### Advanced Mode

Advanced mode should add compositional logic over the same typed field model:

- `all`
- `any`
- `not`
- grouped conditions
- temporal windows and thresholds where justified

V1 does not require a generic JSONLogic engine.
The typed model is simpler, more auditable, and more consistent with the existing repository.

## Trigger Policy

Each rule needs explicit trigger-policy settings.

Suggested policy fields:

- `cooldown`
- `repeat_interval`
- optional `max_repeat_count`
- optional `all_clear_duration`
- optional rule-specific severity

For V1, keep phases simple:

- `fire`

Later phases can add:

- `all_clear`
- scheduled digests
- escalation paths

## Contact Point Model

V1 should support two kinds of contact points.

### `apprise`

Use for:

- Slack
- Teams
- Discord
- Telegram
- ntfy
- Gotify
- email-style destinations
- other Apprise-supported targets

The worker sends rendered title/body and per-event metadata to Apprise.

`emwin-rs` remains the source of truth for:

- contact-point records
- rule bindings
- secrets
- audit history

Apprise should not become the primary configuration database.

### `webhook`

Use for:

- stable first-party machine-readable delivery
- customer integrations that need a documented contract
- signed payload verification

Webhook delivery should be native to `emwin-rs`.

## Delivery Implementation

### HTTP Stack

Use `reqwest` and `reqwest-middleware`.

- Queued alert deliveries disable automatic HTTP retries and redirects so every retry runs through the PostgreSQL retry schedule and repeats eligibility checks. Direct endpoint URLs are required.
- Contact-point test sends (`POST /v1/alerting/contact-points/{id}/test`) use a separate client with `reqwest-retry` enabled.

### Retry Classification

Retry only on transient failures:

- network failures
- connect and timeout failures
- `408`
- `429`
- `5xx`

Do not retry most `4xx`.

The worker should respect `Retry-After` when provided.

Retry counts must remain low.

### Streaming-Body Constraint

`reqwest-retry` requires cloneable requests and explicitly fails on streaming bodies.

That is acceptable for this subsystem because V1 notification payloads should be small in-memory JSON or text payloads.

Do not design V1 delivery around streaming request bodies.

## Webhook Contract

Webhook delivery should include:

- stable `delivery_key`
- event metadata
- rule metadata
- source metadata
- rendered message fields
- normalized weather payload snapshot

Suggested headers:

- `X-Emwin-Alert-Id`
- `X-Emwin-Delivery-Key`
- `X-Emwin-Contact-Point-Id`
- `X-Emwin-Signature`

Signature algorithm:

- HMAC SHA-256

The signature input should be deterministic and documented.

## API Surface

The alerting API belongs under `/v1/alerting`.

### Status

- `GET /v1/alerting/status`

### Contact Points

- `GET /v1/alerting/contact-points`
- `POST /v1/alerting/contact-points`
- `GET /v1/alerting/contact-points/{id}`
- `PATCH /v1/alerting/contact-points/{id}`
- `DELETE /v1/alerting/contact-points/{id}`
- `POST /v1/alerting/contact-points/{id}/test`

### Rules

- `GET /v1/alerting/rules`
- `POST /v1/alerting/rules`
- `POST /v1/alerting/rules/simulate`
- `GET /v1/alerting/rules/{id}`
- `PATCH /v1/alerting/rules/{id}`
- `DELETE /v1/alerting/rules/{id}`
- `POST /v1/alerting/rules/{id}/simulate`

### Audit Reads

- `GET /v1/alerting/rules/{id}/events`
- `GET /v1/alerting/deliveries`

### Silences

- `GET /v1/alerting/silences`
- `POST /v1/alerting/silences`
- `DELETE /v1/alerting/silences/{id}`

Operational notes:

- `/v1/alerting/*` is available only when the server is running with Postgres-backed archive persistence (`503` otherwise)
- `POST` and `PATCH` rule requests validate `template.title` and `template.body` syntax before writing rules or targets, and reject `trigger_policy.max_age_secs` equal to `0` (default `900`)
- simulation routes reject reversed windows (`start > end`) and `sample_limit > 100` (`0` returns counts only) and do not apply live alert expiration
- `GET /v1/alerting/status` returns aggregate worker poll time, queue counts, oldest pending timestamps, and 24-hour delivery counts without loading individual events, targets, URLs, messages, or response excerpts
- `POST /v1/alerting/contact-points/{id}/test` uses direct webhook delivery or Apprise delivery from the API process
- Apprise test sends require `--alerting-apprise-api-url` or `EMWIN_APPRISE_API_URL` on `emwin-cli server`
- persisted simulation rejects incident windows earlier than the first retained `incident_change` source event

## MCP Control Plane

Exposing alerting configuration through MCP does not change the alert runtime architecture.
It changes the control-plane contract.

The MCP surface should be treated as an AI-facing interface for the same alerting subsystem, not as a second independent configuration path.

### Design Rules

- MCP must use the same canonical rule model as the REST API and UI
- MCP must call the same validation, simulation, and persistence logic as the REST API
- MCP must not bypass confirmation checks, secret redaction, or audit logging
- MCP must be outcome-oriented rather than a thin wrapper over raw CRUD endpoints
- MCP should stay in the alerting bounded context only

### Required Domain Capabilities

Adding MCP makes these capabilities mandatory rather than optional:

- draft a rule from structured intent
- validate a rule before saving it
- simulate a rule against archive data before saving it
- explain why a rule matched, failed validation, or was considered too broad
- redact secret-bearing fields from all read paths

### Recommended MCP Workflow

The expected AI-assisted flow is:

1. draft a candidate rule or contact-point configuration
2. validate the candidate
3. simulate the candidate over a requested time window
4. present the result and explanation to the user
5. persist only after explicit confirmation

The system should not allow a vague natural-language request to go directly to persistent rule creation without validation and simulation.

### Recommended MCP Tools

Keep the MCP server small and outcome-oriented.

Recommended tools:

- `list_rules`
- `get_rule`
- `draft_rule`
- `validate_rule`
- `simulate_rule`
- `create_rule`
- `update_rule`
- `list_contact_points`
- `create_contact_point`
- `test_contact_point`
- `create_silence`
- `delete_rule` with explicit `confirm: true`
- `delete_silence` with explicit `confirm: true`

Do not expose database-shaped tools or internal queue-management tools.

### Schema Conventions

MCP inputs should be flatter and stricter than the internal storage model.

Requirements:

- prefer flat fields and enums over deeply nested free-form objects
- constrain untrusted strings by length and pattern where practical
- make destructive operations require an explicit `confirm: true`
- return concise typed summaries instead of raw internal records
- paginate list-style results

### Safety Model

MCP increases the risk of accidental bad configurations, so the control plane needs explicit safeguards.

Required safeguards:

- never return secrets, tokens, or webhook signing material
- separate read-only and mutating MCP capabilities
- record scrubbed audit logs for each MCP tool invocation
- return specific validation errors instead of generic failures
- reject ambiguous or unsupported criteria rather than guessing

### Transport and Placement

This repository does not currently contain an MCP server implementation.

If MCP is added, the recommended placement is:

- a separate HTTP MCP service backed by shared alerting domain logic, or
- a clearly isolated MCP router in the API process backed by the same domain logic

In either case:

- the MCP surface belongs on the control plane
- the alert worker remains unchanged
- rule evaluation and delivery stay outside the MCP server

The important boundary is not the process count by itself.
The important boundary is that MCP must not become a parallel implementation of alerting rules, validation, or delivery.

## Simulation

Rule simulation is required.

Without it, operators will create noisy or broken rules blindly.

Simulation should:

- run a proposed rule against archive data over a chosen time window
- report total match count
- report sample matches
- estimate expected notification volume

The simulation result should make obvious when a rule is too broad.

## Frontend Scope

Stormscope's read-only **Operations** panel uses `GET /v1/alerting/status`. It does not manage alerts.

Proposed administration screens:

- rule list
- rule builder
- contact point list and editor
- test-send dialog
- deliveries audit view
- silences view
- simulation preview

Basic and advanced rule builders must edit the same saved rule object.

## Security

### Secrets

Use secret-wrapping types for:

- webhook signing secrets
- Apprise tokens or embedded credentials
- future API keys

Do not echo secrets back through API reads.

### Logging

Never log:

- raw credentials
- raw signed payload secrets
- complete response bodies from downstream services unless explicitly redacted
- full MCP tool arguments when they contain secrets or high-noise user text

### Auth

Alerting APIs should reuse the existing bearer-auth model already present on `/v1/*`.

If MCP is added, it should use a distinct auth scope or credential set from general read-only API clients.

## Operational Model

### Scaling

Start with one worker process.

Horizontal scaling can be added by:

- durable row claiming
- bounded worker concurrency
- idempotent event creation rules

### Backpressure

The worker must use bounded concurrency for outbound sends.

Queue growth should be visible through metrics and audit queries.

### Health

`GET /v1/alerting/status` surfaces aggregate runtime status from PostgreSQL:

- `last_poll_at` (`null` until a worker poll is observed; a timestamp proves a poll started, not that delivery succeeded)
- `pending_sources` and `oldest_pending_source_at`
- `pending`, `in_progress`, `retry_pending`, and `oldest_pending_delivery_at`
- `delivered_24h`, `failed_24h`, and `suppressed_24h`

## Recommended Crate and Library Choices

### Recommended

- `reqwest`
- `reqwest-middleware`
- `reqwest-retry`
- `secrecy`
- `minijinja`
- `wiremock`
- `hmac`
- `sha2`
- `jsonschema`

### Deferred

- generic rules-engine crates
- cron schedulers
- vendor-specific notification SDKs

## Phased Rollout

### Phase 1

- add schema
- add alert-worker skeleton
- persist source events
- implement webhook contact points only

### Phase 2

- add Apprise contact points
- add retry and audit surfaces
- add simulation endpoint

### Phase 3

- build UI
- add richer dedupe and silence tooling
- add MCP control-plane surface backed by shared alerting domain logic

### Phase 4

- add all-clear phases
- add digesting or escalation if still justified

## Open Questions

- whether product-derived alert source events should be written directly from the live runtime or from the durable archive persistence boundary
- whether incident-change source events should be derived from the same persistence transaction that updates the incident projection
- whether V1 should include point-radius saved scopes as a first-class reusable object or leave all geometry inline in rules
- whether MCP should be deployed as a separate HTTP service from `emwin-api` or as an isolated router within the same process

## Recommendation

Proceed with:

- a separate `alert-worker` process or container
- Postgres-backed durable source-event and delivery state
- `reqwest` plus `reqwest-middleware` and `reqwest-retry`
- Apprise for broad notification support
- native signed webhooks for the stable machine-readable contract

This is the smallest design that is operationally serious.
