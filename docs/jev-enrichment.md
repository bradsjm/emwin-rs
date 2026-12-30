# Storm report impacts and warning changes

Jev classifies what a bulletin says. A score describes classification confidence, not the probability of a hazard. The worker does not change official warning actions, parsing, alert rules, delivery or live events.

## Start with unpublished results

1. Upgrade the server and archive readers together. The first connection applies pending migrations through `0018_jev_road_labels.sql` on a fresh archive or one on `0016` or `0017`. For earlier schemas, follow the [archive cutover](server-mode.md#incident-identity-and-upgrades).
2. Set `EMWIN_PERSIST_DATABASE_URL` for the intended archive. The worker also accepts `--database-url`. For warnings, give it read access to the retained payload locations.
3. [Check the archive](#inspect-a-trial) with `enrich status`. On a new deployment, no revision should list a published topic.
4. Get authorization to send the selected archive data to [TypeSafe](https://docs.typesafe.ai/api/system-one). Classification requests can incur charges. Report remarks can contain personal information.
5. Set `TYPESAFE_API_KEY` in the worker environment. The CLI also reads a local `.env`. Do not put the key in a command, browser bundle or source control.
6. Set `SINCE` to the earliest authorized **ingestion** time in RFC 3339 format, for example `2026-12-29T12:00:00Z`. The lower bound is inclusive. It is not the observation or issue time.

Run the two trials separately from the repository root:

```sh
cargo run -p emwin-cli -- enrich-worker --family lsr --since "$SINCE" --limit 10
cargo run -p emwin-cli -- enrich-worker --family warning --since "$SINCE" --limit 10
```

The worker checks authentication once per run. The model list can contain only aliases. Each classification must return `jev-1.16.0`. The worker rejects any other version. Neither the server nor the alert worker starts this process.

**The limit counts claims, not requests or dollars.** A bounded run stops at the limit or when no claim is due. Ten first attempts use at most ten LSR requests or eighty warning requests. A crash or retry can repeat a request. Without a limit, the worker checks for new work every two seconds when idle. Stop it with Ctrl+C. Resume with the same family and time.

The worker reads committed products with a stored content digest. Older rows without this digest remain ineligible. Do not replay archive writes to fill these gaps. A correction that changes the digest or parsed JSON starts a new generation. Readers immediately ignore results for older generations. Identical deliveries reuse completed work for the same model and question pack.

## What leaves the archive

| Profile | Evidence and context | Requests per attempt |
| --- | --- | --- |
| `lsr-v1` | One joined remark, event type, reporting source and magnitude qualifier when available. No sibling observations. | Zero for empty remarks. Otherwise one request with 13 questions. |
| `ff-w-v1` | One accepted flash flood warning segment, office, hazard, issue time and action. | One assessment, up to one paragraph search and up to six passage checks. |
| `to-w-v1`, `sv-w-v1` | The same fields for tornado or severe thunderstorm warnings and follow-up statements. | One assessment, up to one paragraph search and up to three passage checks. |

Requests also include shared interpretation rules, examples and question definitions. The worker checks warning payload bytes against the stored SHA-256 digest. It verifies segment identity against archived VTEC codes. It skips ambiguous, unsupported or mismatched segments and segments over 128 paragraphs or 16 KiB. It does not truncate text.

Each LSR question requires a yes score of at least 0.90 for a positive finding. Scores at or below 0.10 mean no. Intermediate scores produce no label. The worker asks independently about closures, obstructions, water and hazardous surfaces. A report of debris and floodwater on a road can support both obstruction and water. Each label has its own score.

A fully blocked road counts as obstructed. Only an explicit closure or statement that the road is impassable counts as closed. A road name alone does not establish an obstruction. The archive retains the separate `road_impact` answer for evaluation. It does not add or suppress individual labels. The API does not expose `road_impact` as an LSR label.

The LSR worker asks separately about contact with electrical equipment, physical damage and service interruptions. A tree resting on a power line affects the line but does not prove damage. A broken line does not prove an outage. The additional `power_equipment_affected` result is for evaluation only. The API does not expose it as an LSR label.

The v7 revision changes only the flash flood forecast questions and how the worker interprets their answers. The profile stays `ff-w-v1`, but its `pack_sha256` changes. Existing publication rows do not release v7 results. If you reuse an earlier `--since` time, the worker can reclassify earlier products and incur new charges.

The worker numbers the original paragraphs before it removes `FLASH FLOOD...` and `FLASH FLOOD DAMAGE THREAT...` tag lines from flash flood classification requests. The original bulletin retains these official tags. The worker cannot cite them as narrative evidence. If no narrative text remains after tag removal, the worker skips the segment.

The warning worker checks each topic in three stages:

1. Jev assesses the whole segment. Only `none` at confidence 0.90 or higher establishes `not_mentioned`. For `flooding`, two negative direct answers resolve to `none`.
2. For assertions and explicit endings at or above 0.90, Jev selects one supporting paragraph per topic. Several paragraphs can support the same finding. The selection score ranks passages but does not measure confidence in the finding.
3. Jev checks each selected paragraph without the earlier answers or surrounding text. Topics that cite the same paragraph share one request. The paragraph must support the same assertion or ending at confidence 0.90 or higher.

The v7 flash flood assessment asks nine questions in one request. Two answers determine the `flooding` observation: current flooding and an explicit end. Each answer must reach 0.90 confidence. The worker uses the lower score for the observation. The two forecast answers cannot change the `flooding` result or its score.

If the segment confirms current flooding and does not report an end, the result is `affirmed`. If it reports an end without current flooding, the result is `explicitly_ended`. A forecast cannot override either finding. Conflicting or uncertain answers about current flooding and its end produce `unknown`.

When both direct answers are negative at 0.90 confidence or higher, the result is `not_mentioned`. This result means the segment confirms neither current flooding nor its end, even if it includes a forecast. It does not mean that flooding ended. The timeline can compare observations even when the forecast is uncertain.

The archive keeps the four raw answers for `flooding` and records the forecast separately as `outlook`. The worker checks whether the forecaster says flooding may already have started and whether the forecaster predicts future flooding. Each required `Yes` or `No` answer must reach 0.90 confidence.

| May already have started | Future flooding predicted | `outlook` |
| --- | --- | --- |
| Yes | Any answer | `conditional` |
| No | Yes | `anticipated` |
| No | No | `none` |
| No | Unclear or below 0.90 | `unknown` |
| Unclear or below 0.90 | Any answer | `unknown` |

"Ongoing or expected to begin" is `conditional`. "Expected to begin shortly" alone is `anticipated`. A rain forecast or a routine list of locations alone gives `none`. The API does not expose `outlook`, and an `unknown` `outlook` does not break timeline continuity.

For example, a first confirmation after a conditional forecast appears as `introduced`. If a forecast replaces a confirmed observation, `omitted` refers to the missing confirmation.

The display uses the lower of the segment and passage scores. A missing citation, disagreement or uncertain interpretation produces `unknown`, not an omission. Missing and unknown results break comparison continuity. For flash floods, the worker distinguishes rainfall, predicted hazards and observed water. Floodwater still on roads supports an affirmed `flooding` finding even after the rain stops. A `flooded_crossings` finding requires direct evidence of flooding at that site. Immediate instructions to climb to safety count as `higher_ground`, including directions for people who encounter floodwater.

## Inspect a trial

Use the `enrich` commands with an existing archive on migration `0018` or later. They do not apply migrations, contact TypeSafe or start a worker. They require no TypeSafe key. Set `EMWIN_PERSIST_DATABASE_URL` or put `--database-url` between `enrich` and the subcommand (`status`, `review`, `publish` or `withdraw`).

```sh
cargo run -p emwin-cli -- enrich status
```

Each item identifies one profile, exact model and full `pack_sha256`. State counts cover reports or segments with a current result row, not all eligible archive products. The `outcomes` counts group reviewable decisions by question and value, excluding evaluation-only fields such as `outlook`, `road_impact` and `power_equipment_affected`. A single report can have four road decisions. The status output still lists a published revision when zero current subjects remain.

For read-only access, grant `SELECT` on `_sqlx_migrations`, `products`, `enrichment_results`, `enrichment_publications` and `incident_area_history`. Review output can contain personal information from report remarks. Share review output only with authorized reviewers.

Choose a profile, model and `pack_sha256` from one status item. Choose its [publication topic](#validate-each-topic-before-publication). This shell example uses the flash flood observation topic. Set `PACK` to the 64 lowercase hexadecimal digits from the selected revision.

```sh
set -- --profile ff-w-v1 --topic flooding --model jev-1.16.0 --pack-sha256 "${PACK:?Set PACK from enrich status}"
cargo run -p emwin-cli -- enrich review "$@" --limit 20
```

Review returns up to 20 completed subjects by default. Set `--limit` from 1 to 100. If `next_cursor` is not null, repeat the command with `--cursor` and that value. Keep the same revision. Each page reads one database snapshot ordered by product ID and source index. Restart from the first page if source data changes between pages.

- For a report, compare `findings` with the indexed `remark`. A binary score measures support for yes. Use `road_condition` to inspect all four independent labels or the single choice from an older pack.
- For a warning, compare each finding with its selected passage when available. The `warning_evolution` preview uses earlier bulletins in source order, including predecessors outside the page. An omission cites the earlier bulletin. Review output excludes the v7 forecast answers.
- Negative and uncertain decisions remain visible for validation. A score is not proof that the model chose the correct answer. Record reference labels before opening the review.

Check worker diagnostics on stderr for claims, requests, retries, completions, abstentions, failures and token counts. Record elapsed time and compare usage and retry rates by family.

Each subject has a 180-second lease and a 150-second processing limit. Each HTTP request has a 10-second timeout. A lost lease or changed source prevents a worker from saving stale results.

- Timeouts, temporary payload failures and HTTP 408, 429 or 5xx responses use delays of 5, 30 and 120 seconds. A longer valid `Retry-After` takes precedence. The fourth transient failure ends retries.
- Check credentials, account access, quota and model availability if the worker stops on a provider access or version error. Correct the configuration before restarting. Database errors stop the worker. Unfinished leases expire.
- Inspect `failure_code` in `enrichment_results` for skipped text and permanent failures. A malformed response cannot publish a partial result. The worker stores provider answers, selected passages, usage and request digests, not credentials or complete requests.

## Validate each topic before publication

Use the repository fixtures only for development. Have reviewers label unseen bulletins before they see predictions. Keep all reports from a bulletin and all updates from an incident together. Separate development and evaluation data by storm and issuing office.

For each profile and topic, compare predictions with at least 30 positive and 30 negative cases from at least three offices. Report true positives, false positives, misses, abstentions, precision, recall and passage accuracy. Count abstentions on positive cases as misses. For warnings, also compare selected paragraphs and transitions by office and event.

Require at least 95% precision and 80% recall. Every displayed validation finding must cite the correct evidence. Regression tests must show no cross-area attribution, false explicit endings or conditional advice presented as evacuation orders. Keep a topic unpublished if evidence is sparse or any check fails. Adjust questions or thresholds only on development data. Evaluate a new pack hash on a fresh holdout.

Publish validated LSR topics first, then evaluate each warning profile independently:

| Profile | Topic IDs |
| --- | --- |
| `lsr-v1` | `tree_damage`, `building_damage`, `power_equipment_damage`, `power_outage`, `human_harm`, `delayed_report`, `estimated_time`, `road_condition` |
| `ff-w-v1` | `flooding`, `flooded_crossings`, `rescues`, `higher_ground`, `camper_guidance`, `evacuation_order` |
| `to-w-v1`, `sv-w-v1` | `reported_damage`, `rescues`, `shelter_now` |

Use one `road_condition` publication for all four road labels. Older packs still return at most one road label. Validate each v4 label separately before publishing the group: `road_closed`, `road_obstructed`, `road_water` and `road_hazardous_surface`.

### Flash flood forecast trial (v8)

The worker keeps the v7 flash flood pack. Two v8 trials tested whether routine lists of locations caused uncertain forecasts. Neither resolved any of the 11 cases with a location list and no independent forecast. The worker still records an uncertain forecast as `unknown`.

Two AI reviewers independently labeled each of 66 public warning segments before classification. They used separate sessions of the same model and agreed on 64 forecast labels. Both trials reused the original Jev answers and the 0.90 threshold.

- The annotation trial marked the lists as geographic context and added 43 requests. On the 64 agreed labels, the results stayed at 38 correct forecasts, 26 abstentions and no incorrect forecasts.
- The removal trial excluded the lists from the forecast check and added 17 requests. It resolved one abstention correctly and one incorrectly. The Boise warning said "Flash flooding is expected to be occurring." Jev classified this as future flooding (`anticipated`) instead of possible current flooding (`conditional`).
- On 11 additional segments from different offices, both v7 and the removal trial produced eight correct forecasts and three abstentions.

These targeted samples do not establish accuracy on live traffic. The forecast remains separate from confirmed observations and does not control the incident timeline.

### Flash flood forecast trial (v9)

The worker keeps v7. For each uncertain forecast, v9 asked five questions per paragraph in one extra request per segment. The questions covered possible current flooding, future flooding, observations, location lists and forecast withdrawals. Each question included the target paragraph and used the whole segment as context.

The trial covered 150 public segments from 55 incidents and 55 offices. Two AI reviewers assessed each segment in separate sessions of the same model before Jev ran. They agreed on the forecast and supporting paragraphs for 145 segments. The trial excluded the other five from scoring.

Both v7 and v9 used the same initial answers and the 0.90 threshold. Each gave 77 correct forecasts, 67 abstentions and one incorrect forecast on the 145 agreed cases. The 72 extra requests (67 scored and five excluded) used 677,796 input tokens. They resolved no scored abstentions, including the 28 agreed cases with a routine list of locations and no forecast.

Jev found a supporting paragraph in all 16 missed forecasts of future flooding. To classify a forecast as `anticipated`, v9 also required every paragraph to rule out possible current flooding at 0.90 confidence. All 16 segments had at least one uncertain answer to that question.

An offline check used the original segment answer to rule out possible current flooding instead. It recovered no agreed forecasts and misclassified routine runoff advice as a forecast. Neither v9 nor the offline check changed observation evidence or timeline entries. These targeted results do not establish accuracy on live traffic.

## Publish or withdraw a topic

In the same shell, reuse the four target arguments from the review. In addition to read access, the database role needs `INSERT` and `DELETE` on `enrichment_publications`. The CLI requires `--validated` to confirm that you checked the [validation requirements](#validate-each-topic-before-publication). It does not calculate accuracy or certify the revision.

```sh
cargo run -p emwin-cli -- enrich publish "$@" --validated
cargo run -p emwin-cli -- enrich status
```

Publication applies to existing and future matching results. It requires current, complete results for the selected topic. A second publication for that profile and topic fails, even for the same revision. To switch revisions, withdraw the old one first. The topic stays hidden until you publish the new revision.

Check these read paths:

- `GET /v1/products/{product_id}` returns `product.lsr_enrichment`. Match each `source_index` to the original remark in `product.product_json.artifact.data.reports`.
- `GET /v1/situation/layers/lsr?lsr_label=tree_damage` filters before the layer limit. Specify one positive label. Use a road label instead of `road_condition`. Stormscope filters only the visible report list, not the map.
- `GET /v1/incidents/{office}/{phenomena}/{significance}/{etn}/{event_year}/products` returns `items[].warning_evolution` when comparisons exist. The API omits empty lists.

The timeline compares warning text in source order within one incident and area. Coverage does not imply that every location experienced the impact. `first_seen` means the first comparable bulletin, not new onset. `introduced` follows absence or withdrawal. `repeated` can follow an omission. `omitted` cites the previous passage and does not establish resolution. Only express cessation or withdrawal supports `explicitly_ended`. A missing predecessor can set `history_incomplete`. The cutoff applies to bulletin time, not classification time. Corrections can change historical comparisons.

To withdraw the published revision, use the same four arguments:

```sh
cargo run -p emwin-cli -- enrich withdraw "$@"
```

Withdrawal fails if a different revision is now active or no publication exists. You can withdraw a matching revision even after the last source disappears. If a command fails, check `enrich status` before retrying.

Verify that the next read omits those findings. Withdrawal does not stop charges. Stop the worker separately. Keep source products, stored results and the additive schema. Do not downgrade migrations or replay alert events.
