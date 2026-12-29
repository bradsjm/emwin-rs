//! Exercise real worker polls against the dedicated PostgreSQL test queue.
//! A stale batch can send twice, a broken source can block the queue, and a bad
//! response excerpt can prevent finalization. Database-only tests check tokens
//! but cannot observe HTTP requests, worker progress or response handling.
//! A valid rule must fire even when an earlier rule fails on the same event.
//! Single-claim tests miss starvation when peers reclaim expired rows, and
//! delivery keys alone cannot preserve suppressions after a partial retry.
//! A truncated response is not a stalled response: the latter can lose a known
//! HTTP status at the lease deadline. A filter can fail before a silence check;
//! only a poll after the silence ends can expose a replay of the skipped rule.
//! Backoff unit tests cannot detect a worker clock that schedules a retry before
//! its database delay expires. That can exhaust both attempts in one poll.

use super::{
    AlertWorkerConfig, AlertWorkerStats, build_client, process_delivery_attempts,
    process_source_events, run_once,
};
use emwin_db::{
    BlobRole, MetadataSink, PersistedRequest, PostgresConfig, PostgresMetadataSink, StoredBlob,
    build_completed_file_metadata,
};
use emwin_service::{
    AlertContactPointConfig, AlertContactPointInput, AlertDeliveryStatus, AlertMatchCriteria,
    AlertRuleInput, AlertRuleTarget, AlertSilenceInput, AlertTemplate, AlertTriggerPolicy,
    FileFilterInput, IncidentFilterInput, SourceKind,
};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, ResponseTemplate};

static QUEUE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn connect() -> Option<(
    PostgresMetadataSink,
    sqlx::Transaction<'static, sqlx::Postgres>,
)> {
    let url = std::env::var("EMWIN_PG_TEST_DATABASE_URL").ok()?;
    let sink = PostgresMetadataSink::connect(PostgresConfig::new(url))
        .await
        .expect("test queue");
    // Clear abandoned fixtures before locking preexisting work.
    cleanup(&sink).await;
    // SKIP LOCKED keeps these polls off unrelated rows in a shared test database.
    let mut guard = sink.pool().begin().await.expect("isolation transaction");
    for sql in [
        "SELECT id FROM alerting.source_events WHERE processed_at IS NULL FOR UPDATE SKIP LOCKED",
        "SELECT id FROM alerting.delivery_attempts WHERE status IN ('pending','retry_pending','in_progress') FOR UPDATE SKIP LOCKED",
    ] {
        sqlx::query(sql)
            .execute(&mut *guard)
            .await
            .expect("lock preexisting work");
    }
    Some((sink, guard))
}

async fn source(sink: &PostgresMetadataSink, office: &str, processed: bool) -> i64 {
    let time = "2025-03-05T12:00:00Z";
    sqlx::query_scalar(
        "INSERT INTO alerting.source_events
          (source_kind, source_id, payload_json, source_timestamp, processed_at)
         VALUES ('incident_change', $1, $2, now(), CASE WHEN $3 THEN now() END) RETURNING id",
    )
    .bind(format!("worker-test-{office}"))
    .bind(json!({"action":"updated", "trigger":"persist","change_facts_v1":{"reasons":["validity_changed"],"previous":[],"current":[]}, "incident":{
        "office":office,"phenomena":"FF","significance":"W","etn":1,"event_year":2025,
        "current_status":"active","latest_vtec_action":"CON","issued_at":time,
        "last_updated_at":time,"first_product_id":1,"latest_product_id":2,
        "latest_product_timestamp_utc":time
    }}))
    .bind(processed)
    .fetch_one(&sink.pool())
    .await
    .expect("insert source")
}

fn rule(office: &str) -> AlertRuleInput {
    AlertRuleInput {
        name: format!("worker-test-{office}"),
        enabled: true,
        criteria: AlertMatchCriteria::IncidentChange(Box::new(IncidentFilterInput {
            office: Some(office.into()),
            ..Default::default()
        })),
        trigger_policy: AlertTriggerPolicy {
            max_age_secs: 900,
            cooldown_secs: 0,
            severity: None,
        },
        template: AlertTemplate {
            title: "title".into(),
            body: "body".into(),
        },
        targets: vec![],
    }
}

fn product_rule(name: &str, criteria: FileFilterInput) -> AlertRuleInput {
    AlertRuleInput {
        name: name.into(),
        enabled: true,
        criteria: AlertMatchCriteria::ProductAvailable(Box::new(criteria)),
        trigger_policy: AlertTriggerPolicy {
            max_age_secs: 900,
            cooldown_secs: 0,
            severity: None,
        },
        template: AlertTemplate {
            title: "product alert".into(),
            body: "product body".into(),
        },
        targets: vec![],
    }
}

/// Persist one product version with an intentionally absent payload blob.
async fn persist_product_source(
    sink: &PostgresMetadataSink,
    filename: &str,
    timestamp: u64,
    data: &[u8],
) -> (i64, i64) {
    let metadata = build_completed_file_metadata(filename, timestamp, SourceKind::Qbt, data);
    sink.persist(PersistedRequest {
        request_key: filename.to_string(),
        metadata,
        blobs: vec![StoredBlob {
            role: BlobRole::Payload,
            location: format!("file:///nonexistent/{filename}"),
            size_bytes: data.len(),
            content_type: None,
        }],
    })
    .await
    .expect("persist product source");
    let product_id: i64 = sqlx::query_scalar(
        "SELECT id FROM products WHERE filename = $1 AND source_timestamp_utc = $2",
    )
    .bind(filename)
    .bind(i64::try_from(timestamp).expect("timestamp fits"))
    .fetch_one(&sink.pool())
    .await
    .expect("product row");
    let source_event_id: i64 = sqlx::query_scalar(
        "SELECT id FROM alerting.source_events
         WHERE source_kind = 'product_available' AND source_id = $1
         ORDER BY id DESC LIMIT 1",
    )
    .bind(product_id.to_string())
    .fetch_one(&sink.pool())
    .await
    .expect("product source event");
    (product_id, source_event_id)
}

#[tokio::test]
async fn delayed_product_evaluation_uses_event_facts_after_overwrite_and_absent_blob() {
    let _queue = QUEUE.lock().await;
    let Some((sink, _guard)) = connect().await else {
        return;
    };
    let filename = "WORKER-TEST-FACTS.BIN";
    let timestamp = 1_704_070_800u64;
    let first = b"longer original product data";
    let corrected = b"short corrected product";
    let (product_id, first_event) = persist_product_source(&sink, filename, timestamp, first).await;
    let (replay_product, replay_event) =
        persist_product_source(&sink, filename, timestamp, first).await;
    let (corrected_product, corrected_event) =
        persist_product_source(&sink, filename, timestamp, corrected).await;
    let (_, another_correction) =
        persist_product_source(&sink, filename, timestamp, b"other corrected product").await;
    assert_eq!(
        (replay_product, corrected_product),
        (product_id, product_id)
    );

    let delayed = sink
        .create_alert_rule(product_rule(
            "worker-test-facts-delayed",
            FileFilterInput {
                min_size: Some(first.len()),
                ..Default::default()
            },
        ))
        .await
        .expect("delayed rule");
    let every = sink
        .create_alert_rule(product_rule(
            "worker-test-facts-replay",
            FileFilterInput {
                filename: Some(filename.into()),
                ..Default::default()
            },
        ))
        .await
        .expect("replay rule");
    mark_product_fresh(&sink, filename).await;
    let facts_rows: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM alerting.source_events
         WHERE source_kind = 'product_available' AND source_id = $1
           AND payload_json ? 'filter_facts_v1'",
    )
    .bind(product_id.to_string())
    .fetch_one(&sink.pool())
    .await
    .expect("snapshot rows");
    let stats = AlertWorkerStats::default();
    process_source_events(&sink, &AlertWorkerConfig::default(), &stats)
        .await
        .expect("worker poll");
    let current_size: i64 = sqlx::query_scalar("SELECT size_bytes FROM products WHERE id = $1")
        .bind(product_id)
        .fetch_one(&sink.pool())
        .await
        .expect("overwritten product");
    let delayed_events = sink
        .list_alert_rule_events(delayed.id)
        .await
        .expect("delayed firings");
    let every_events = sink
        .list_alert_rule_events(every.id)
        .await
        .expect("replay firings");
    cleanup(&sink).await;
    assert_eq!(facts_rows, 4);
    assert_eq!(
        current_size,
        i64::try_from(corrected.len()).expect("corrected size")
    );
    assert_eq!(stats.snapshot().source_events_processed_total, 4);
    assert_eq!(delayed_events.len(), 1);
    assert_eq!(delayed_events[0].source_event_id, first_event);
    let mut replayed_sources = every_events
        .iter()
        .map(|event| event.source_event_id)
        .collect::<Vec<_>>();
    replayed_sources.sort_unstable();
    assert_eq!(
        replayed_sources,
        [first_event, corrected_event, another_correction]
    );
    assert!(!replayed_sources.contains(&replay_event));
}

#[tokio::test]
async fn malformed_product_facts_fail_closed_for_worker_and_simulation() {
    let _queue = QUEUE.lock().await;
    let Some((sink, _guard)) = connect().await else {
        return;
    };
    let filename = "WORKER-TEST-MALFORMED.BIN";
    let rule = sink
        .create_alert_rule(product_rule(
            "worker-test-malformed",
            FileFilterInput {
                filename: Some(filename.into()),
                ..Default::default()
            },
        ))
        .await
        .expect("malformed rule");
    let timestamp: chrono::DateTime<chrono::Utc> = sqlx::query_scalar("SELECT now()")
        .fetch_one(&sink.pool())
        .await
        .unwrap();
    let source_event_id: i64 = sqlx::query_scalar(
        "INSERT INTO alerting.source_events (source_kind, source_id, payload_json, source_timestamp)
         VALUES ('product_available', 'worker-test-malformed', $1, $2) RETURNING id",
    )
    .bind(json!({
        "filename": filename,
        "product": {"pil": "SVR"},
        "filter_facts_v1": {"filename": 7}
    }))
    .bind(timestamp)
    .fetch_one(&sink.pool())
    .await
    .expect("insert malformed source");
    let stats = AlertWorkerStats::default();
    process_source_events(&sink, &AlertWorkerConfig::default(), &stats)
        .await
        .expect("worker survives malformed facts");
    let processed: bool = sqlx::query_scalar(
        "SELECT processed_at IS NOT NULL FROM alerting.source_events WHERE id = $1",
    )
    .bind(source_event_id)
    .fetch_one(&sink.pool())
    .await
    .expect("source state");
    let simulation = sink
        .simulate_alerts(&emwin_service::AlertSimulationRequest {
            criteria: AlertMatchCriteria::ProductAvailable(Box::new(FileFilterInput {
                filename: Some(filename.into()),
                ..Default::default()
            })),
            start: timestamp - chrono::Duration::minutes(1),
            end: timestamp + chrono::Duration::minutes(1),
            sample_limit: 10,
        })
        .await;
    let events = sink
        .list_alert_rule_events(rule.id)
        .await
        .expect("malformed firings");
    cleanup(&sink).await;
    assert!(!processed);
    assert_eq!(stats.snapshot().source_events_processed_total, 0);
    assert!(events.is_empty());
    let error = simulation.expect_err("simulation must fail closed");
    assert!(matches!(error, emwin_db::PersistError::InvalidRequest(_)));
    assert!(error.to_string().contains("filter_facts_v1"));
    assert!(error.to_string().contains("fresh archive"));
}

async fn enqueue(sink: &PostgresMetadataSink, office: &str, url: String) -> i64 {
    let contact = sink
        .create_alert_contact_point(AlertContactPointInput {
            name: format!("worker-test-{office}"),
            enabled: true,
            config: AlertContactPointConfig::Webhook {
                url,
                authorization_header: None,
                signing_secret: None,
                timeout_secs: None,
            },
        })
        .await
        .expect("webhook");
    let mut input = rule(office);
    input.targets.push(AlertRuleTarget {
        contact_point_id: contact.id,
        position: 0,
    });
    let saved = sink.create_alert_rule(input).await.expect("save rule");
    let id = source(sink, office, true).await;
    sink.insert_alert_event_with_attempts(&saved, id, &saved.name, "title", "body", json!({}))
        .await
        .expect("enqueue")
        .expect("new event")
        .id
}

// Retain the historical product keys and payloads for these live evaluation tests.
async fn mark_product_fresh(sink: &PostgresMetadataSink, filename: &str) {
    sqlx::query("UPDATE alerting.source_events SET source_timestamp=statement_timestamp(),created_at=statement_timestamp()
     WHERE source_kind='product_available' AND payload_json->>'filename'=$1")
     .bind(filename).execute(&sink.pool()).await.unwrap();
}

async fn cleanup(sink: &PostgresMetadataSink) {
    for sql in [
        "DELETE FROM alerting.rules WHERE name LIKE 'worker-test-%'",
        "DELETE FROM alerting.contact_points WHERE name LIKE 'worker-test-%'",
        "DELETE FROM alerting.source_events WHERE source_id LIKE 'worker-test-%' OR (source_id LIKE 'KEWX/FF/W/38/2025:%' AND payload_json->'incident'->>'latest_product_id' IN (SELECT id::text FROM products WHERE filename LIKE 'WORKER-TEST-KEWX-%.TXT'))",
        "DELETE FROM incidents WHERE latest_product_id IN (SELECT id FROM products WHERE filename LIKE 'WORKER-TEST-KEWX-%.TXT')",
        "WITH removed AS (DELETE FROM products WHERE filename LIKE 'WORKER-TEST-KEWX-%.TXT' RETURNING id)
         DELETE FROM alerting.source_events WHERE source_kind='product_available' AND source_id IN (SELECT id::text FROM removed)",

        "DELETE FROM alerting.silences WHERE reason = 'worker-test-silence'",
        "WITH removed AS (
            DELETE FROM products WHERE filename = 'WORKER-TEST-SILENCE.BIN' AND source_timestamp_utc = 1704070800 RETURNING id
         ) DELETE FROM alerting.source_events WHERE source_kind = 'product_available' AND source_id IN (SELECT id::text FROM removed)",
        "WITH removed AS (
            DELETE FROM products WHERE filename = 'WORKER-TEST-FACTS.BIN' AND source_timestamp_utc = 1704070800 RETURNING id
         ) DELETE FROM alerting.source_events WHERE source_kind = 'product_available' AND source_id IN (SELECT id::text FROM removed)",
    ] {
        sqlx::query(sql)
            .execute(&sink.pool())
            .await
            .expect("remove worker fixtures");
    }
}

#[tokio::test]
async fn stalled_body_does_not_turn_a_received_status_into_a_retry() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("webhook");
    let url = format!("http://{}", listener.local_addr().expect("address"));
    let client = reqwest::Client::new();
    for code in [200, 400] {
        let send_headers = async {
            let mut socket = listener.accept().await.expect("request").0;
            socket
                .read_exact(&mut [0; 1])
                .await
                .expect("request started");
            let reply = format!("HTTP/1.1 {code} Test\r\nContent-Length: 10\r\n\r\n");
            socket.write_all(reply.as_bytes()).await.expect("headers");
            socket
        };
        // Hold the socket open and supply an exhausted excerpt deadline.
        let (response, _socket) = tokio::join!(client.post(&url).send(), send_headers);
        let outcome = super::classify_delivery_response(
            response.expect("response"),
            tokio::time::Instant::now(),
        )
        .await;
        match outcome {
            Ok(sent) => assert_eq!(
                (code, sent.response_code, sent.response_excerpt),
                (200, Some(200), None)
            ),
            Err(super::DeliveryFailure::Terminal {
                response_code,
                response_excerpt,
            }) => assert_eq!(
                (code, response_code, response_excerpt),
                (400, Some(400), None)
            ),
            Err(super::DeliveryFailure::Retryable { .. }) => panic!("unexpected retry for {code}"),
        }
    }
}

#[tokio::test]
async fn concurrent_workers_claim_waiting_rows_before_repeating_expired_work() {
    let _queue = QUEUE.lock().await;
    let Some((sink, _guard)) = connect().await else {
        return;
    };
    let mut sources = Vec::new();
    let mut deliveries = Vec::new();
    for office in ["KOAX", "KBOX", "KDMX"] {
        sources.push(source(&sink, office, false).await);
        deliveries.push(enqueue(&sink, office, "http://localhost/".into()).await);
    }
    sqlx::query(
        "UPDATE alerting.source_events SET created_at = now() - interval '20 minutes',
         claimed_at = CASE WHEN id = $1 THEN now() - interval '10 minutes' END
         WHERE id = ANY($2)",
    )
    .bind(sources[0])
    .bind(&sources)
    .execute(&sink.pool())
    .await
    .expect("expire first source");
    sqlx::query(
        "UPDATE alerting.delivery_attempts SET created_at = now() - interval '20 minutes',
         status = CASE WHEN alert_event_id = $1 THEN 'in_progress' ELSE 'pending' END,
         claimed_at = CASE WHEN alert_event_id = $1 THEN now() - interval '10 minutes' END
         WHERE alert_event_id = ANY($2)",
    )
    .bind(deliveries[0])
    .bind(&deliveries)
    .execute(&sink.pool())
    .await
    .expect("expire first delivery");
    let lease = chrono::Duration::minutes(5);
    let (a, b) = tokio::join!(
        sink.claim_pending_alert_source_events(1, lease),
        sink.claim_pending_alert_source_events(1, lease)
    );
    let (c, d) = tokio::join!(
        sink.claim_due_delivery_attempts(1, lease),
        sink.claim_due_delivery_attempts(1, lease)
    );
    cleanup(&sink).await;
    let mut claimed_sources = [
        a.expect("claim source")[0].id,
        b.expect("peer source")[0].id,
    ];
    let mut claimed_deliveries = [
        c.expect("claim delivery")[0].alert_event_id,
        d.expect("peer delivery")[0].alert_event_id,
    ];
    claimed_sources.sort_unstable();
    claimed_deliveries.sort_unstable();
    assert_eq!(claimed_sources, sources[1..]);
    assert_eq!(claimed_deliveries, deliveries[1..]);
}

#[tokio::test]
async fn slow_send_does_not_reserve_or_resend_the_next_workers_delivery() {
    let _queue = QUEUE.lock().await;
    let Some((sink, _guard)) = connect().await else {
        return;
    };
    let first = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("first webhook");
    let second = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&second)
        .await;
    let first_id = enqueue(
        &sink,
        "KOAX",
        format!("http://{}", first.local_addr().expect("address")),
    )
    .await;
    let second_id = enqueue(&sink, "KDMX", second.uri()).await;
    let config = AlertWorkerConfig {
        delivery_batch_size: 2,
        ..Default::default()
    };
    let client = build_client(config.http_timeout).expect("client");
    let stats = AlertWorkerStats::default();
    let worker = process_delivery_attempts(&sink, &config, &client, &stats);
    tokio::pin!(worker);
    let mut socket = tokio::select! {
        result = &mut worker => panic!("worker stopped before first request: {result:?}"),
        accepted = first.accept() => accepted.expect("first request").0,
    };
    // The first worker cannot resume until the second has sent and finalized.
    sqlx::query(
        "UPDATE alerting.delivery_attempts SET claimed_at = now() - interval '10 minutes'
                 WHERE alert_event_id = $1 AND status = 'in_progress'",
    )
    .bind(second_id)
    .execute(&sink.pool())
    .await
    .expect("expire any waiting claim");
    let peer = AlertWorkerStats::default();
    let peer_result = process_delivery_attempts(&sink, &config, &client, &peer).await;
    let respond = async {
        socket.read_exact(&mut [0; 1]).await.expect("POST started");
        // The server closes after a sufficient prefix, before the promised end.
        let reply = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: 999999\r\nConnection: close\r\n\r\n\0{}",
            "🌩".repeat(300)
        );
        socket.write_all(reply.as_bytes()).await.expect("reply");
        socket.shutdown().await.expect("close reply");
    };
    let (result, ()) = tokio::join!(worker, respond);
    let deliveries = sink.list_alert_deliveries().await.expect("results");
    cleanup(&sink).await;
    peer_result.expect("peer dispatch");
    result.expect("first dispatch");
    assert_eq!(second.received_requests().await.expect("requests").len(), 1);
    assert_eq!(peer.snapshot().delivery_success_total, 1);
    assert_eq!(stats.snapshot().delivery_attempts_claimed_total, 1);
    for id in [first_id, second_id] {
        let row = deliveries
            .iter()
            .find(|a| a.alert_event_id == id)
            .expect("delivery");
        assert_eq!(
            (row.status, row.attempt_no),
            (AlertDeliveryStatus::Delivered, 1)
        );
        if id == first_id {
            assert_eq!(row.response_code, Some(200));
            assert_eq!(row.response_excerpt, Some(format!("�{}", "🌩".repeat(255))));
        }
    }
}

#[tokio::test]
async fn status_keeps_pending_work_separate_from_recent_outcomes() {
    let _queue = QUEUE.lock().await;
    let Some((sink, _guard)) = connect().await else {
        return;
    };
    let pool = sink.pool();
    // The disposable database may retain the singleton from an earlier test run.
    sqlx::query("DELETE FROM alerting.worker_status")
        .execute(&pool)
        .await
        .unwrap();
    let base = sink.alert_status().await.unwrap();
    assert_eq!(base.last_poll_at, None);
    assert_eq!(base.pending_sources, 0);
    assert_eq!(
        (base.pending, base.in_progress, base.retry_pending),
        (0, 0, 0)
    );
    assert_eq!(base.oldest_pending_source_at, None);
    assert_eq!(base.oldest_pending_delivery_at, None);
    let (stop, rx) = tokio::sync::watch::channel(false);
    let worker = tokio::spawn(super::run_worker(
        sink.clone(),
        AlertWorkerConfig {
            idle_poll_interval: std::time::Duration::from_secs(60),
            ..Default::default()
        },
        rx,
    ));
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while sink.alert_status().await.unwrap().last_poll_at.is_none() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("first poll before sleep");
    stop.send(true).unwrap();
    worker.await.unwrap().unwrap();
    let later: chrono::DateTime<chrono::Utc> = sqlx::query_scalar(
        "UPDATE alerting.worker_status SET last_poll_at = now() + interval '1 day' RETURNING last_poll_at"
    ).fetch_one(&pool).await.unwrap();
    sink.record_alert_poll().await.unwrap();
    assert_eq!(sink.alert_status().await.unwrap().last_poll_at, Some(later));
    sqlx::query("DELETE FROM alerting.worker_status")
        .execute(&pool)
        .await
        .unwrap();

    let source_id = source(&sink, "KSRC", false).await;
    let oldest_source: chrono::DateTime<chrono::Utc> = sqlx::query_scalar(
        "UPDATE alerting.source_events SET created_at = now() - interval '3 days' WHERE id = $1 RETURNING created_at"
    ).bind(source_id).fetch_one(&pool).await.unwrap();
    let mut oldest_delivery = None;
    for (i, status) in [
        "pending",
        "retry_pending",
        "in_progress",
        "failed",
        "delivered",
        "suppressed",
        "delivered",
    ]
    .iter()
    .enumerate()
    {
        let id = enqueue(&sink, &format!("K{i:03}"), "http://localhost/".into()).await;
        let created = sqlx::query_scalar(
            "UPDATE alerting.delivery_attempts SET status=$1,
             created_at=now()-CASE WHEN $1='retry_pending' THEN interval '2 days' ELSE interval '0' END,
             updated_at=now()-CASE WHEN $2 THEN interval '25 hours' ELSE interval '0' END
             WHERE alert_event_id=$3 RETURNING created_at"
        ).bind(status).bind(i==6).bind(id).fetch_one(&pool).await.unwrap();
        if *status == "retry_pending" {
            oldest_delivery = Some(created);
        }
    }
    let result = sink.alert_status().await.unwrap();
    assert_eq!(result.oldest_pending_source_at, Some(oldest_source));
    assert_eq!(result.oldest_pending_delivery_at, oldest_delivery);
    assert_eq!(result.pending_sources, base.pending_sources + 1);
    assert_eq!(result.pending, base.pending + 1);
    assert_eq!(result.retry_pending, base.retry_pending + 1);
    assert_eq!(result.in_progress, base.in_progress + 1);
    assert_eq!(result.delivered_24h, base.delivered_24h + 1);
    assert_eq!(result.suppressed_24h, base.suppressed_24h + 1);
    assert_eq!(result.failed_24h, base.failed_24h + 1);
    cleanup(&sink).await;
}

#[tokio::test]
async fn activation_expiry_and_reclaimed_dispatch() {
    let _queue = QUEUE.lock().await;
    let Some((sink, _guard)) = connect().await else {
        return;
    };
    let server = MockServer::start().await;
    let event_id = enqueue(&sink, "KNEW", server.uri()).await;
    let event = sink.get_alert_event(event_id).await.unwrap().unwrap();
    let id = event.rule_id;
    let mut input = rule("KNEW");
    let original = sink.get_alert_rule(id).await.unwrap().unwrap();
    let at = original.activated_at;
    assert!(
        original
            .trigger_policy
            .is_current(at, at, at + chrono::Duration::seconds(899))
    );
    assert!(
        !original
            .trigger_policy
            .is_current(at, at, at + chrono::Duration::seconds(900))
    );
    input.trigger_policy.max_age_secs = 1200;
    let edited = sink
        .update_alert_rule(id, input.clone())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(at, edited.activated_at);
    assert!(
        edited
            .trigger_policy
            .is_current(at, at, at + chrono::Duration::seconds(900))
    );
    input.enabled = false;
    sink.update_alert_rule(id, input.clone()).await.unwrap();
    input.enabled = true;
    let active = sink.update_alert_rule(id, input).await.unwrap().unwrap();
    assert!(active.activated_at > at);
    let lease = chrono::Duration::minutes(1);
    let first = sink
        .claim_due_delivery_attempts(1, lease)
        .await
        .unwrap()
        .pop()
        .unwrap();
    let token = first.claimed_at.unwrap();
    assert!(
        !sink
            .prepare_alert_delivery(first.id, token, chrono::Duration::zero())
            .await
            .unwrap()
    );
    let second = sink
        .claim_due_delivery_attempts(1, chrono::Duration::zero())
        .await
        .unwrap()
        .pop()
        .unwrap();
    assert!(
        !sink
            .prepare_alert_delivery(first.id, token, lease)
            .await
            .unwrap()
    );
    assert!(
        !sink
            .prepare_alert_delivery(second.id, second.claimed_at.unwrap(), lease)
            .await
            .unwrap()
    );
    let row = sink
        .list_alert_deliveries()
        .await
        .unwrap()
        .into_iter()
        .find(|a| a.id == first.id)
        .unwrap();
    assert_eq!(row.status, AlertDeliveryStatus::Suppressed);
    assert_eq!(row.response_excerpt.as_deref(), Some("before_activation"));
    assert_eq!(row.attempt_no, 0);
    assert!(server.received_requests().await.unwrap().is_empty());
    cleanup(&sink).await;
}

async fn blocked_by(tx: &mut sqlx::Transaction<'_, sqlx::Postgres>) {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let blocked: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT FROM pg_locks WHERE NOT granted AND pg_backend_pid()=ANY(pg_blocking_pids(pid)))"
            ).fetch_one(&mut **tx).await.unwrap();
            if blocked { break; }
            tokio::task::yield_now().await;
        }
    }).await.expect("row lock wait")
}

#[tokio::test]
async fn delivery_wait_uses_the_latest_age_limit() {
    let _queue = QUEUE.lock().await;
    let Some((sink, _guard)) = connect().await else {
        return;
    };
    let server = MockServer::start().await;
    let id = enqueue(&sink, "KOMA", server.uri()).await;
    let event = sink.get_alert_event(id).await.unwrap().unwrap();
    sqlx::query("UPDATE alerting.rules SET activated_at=now()-interval '1 hour' WHERE id=$1")
        .bind(event.rule_id)
        .execute(&sink.pool())
        .await
        .unwrap();
    sqlx::query("UPDATE alerting.source_events SET source_timestamp=now()-interval '16 minutes' WHERE id=$1")
        .bind(event.source_event_id).execute(&sink.pool()).await.unwrap();
    let lease = chrono::Duration::minutes(1);
    let attempt = sink
        .claim_due_delivery_attempts(1, lease)
        .await
        .unwrap()
        .pop()
        .unwrap();
    let mut tx = sink.pool().begin().await.unwrap();
    sqlx::query("SELECT id FROM alerting.delivery_attempts WHERE id=$1 FOR UPDATE")
        .bind(attempt.id)
        .execute(&mut *tx)
        .await
        .unwrap();
    let prepare = sink.prepare_alert_delivery(attempt.id, attempt.claimed_at.unwrap(), lease);
    tokio::pin!(prepare);
    tokio::select! {
        _ = &mut prepare => panic!("delivery did not wait"),
        _ = blocked_by(&mut tx) => (),
    }
    let mut input = rule("KOMA");
    input.trigger_policy.max_age_secs = 1200;
    sink.update_alert_rule(event.rule_id, input).await.unwrap();
    tx.commit().await.unwrap();
    assert!(prepare.await.unwrap());
    cleanup(&sink).await;
}

#[tokio::test]
async fn editor_wait_and_cached_expiration_respect_current_policy() {
    let _queue = QUEUE.lock().await;
    let Some((sink, _guard)) = connect().await else {
        return;
    };
    let mut input = rule("KOMA");
    input.enabled = false;
    let saved = sink.create_alert_rule(input.clone()).await.unwrap();
    let mut tx = sink.pool().begin().await.unwrap();
    sqlx::query("SELECT id FROM alerting.rules WHERE id=$1 FOR UPDATE")
        .bind(saved.id)
        .execute(&mut *tx)
        .await
        .unwrap();
    input.enabled = true;
    let enable = sink.update_alert_rule(saved.id, input.clone());
    tokio::pin!(enable);
    tokio::select! {
        _ = &mut enable => panic!("update did not wait"),
        _ = blocked_by(&mut tx) => (),
    }
    let during = source(&sink, "KOMA", false).await;
    tx.commit().await.unwrap();
    let active = enable.await.unwrap().unwrap();
    let admitted: chrono::DateTime<chrono::Utc> =
        sqlx::query_scalar("SELECT created_at FROM alerting.source_events WHERE id=$1")
            .bind(during)
            .fetch_one(&sink.pool())
            .await
            .unwrap();
    assert!(active.activated_at > admitted);
    // An expired source can become eligible between the cached read and completion.
    sqlx::query("UPDATE alerting.rules SET activated_at=now()-interval '1 hour' WHERE id=$1")
        .bind(saved.id)
        .execute(&sink.pool())
        .await
        .unwrap();
    sqlx::query("UPDATE alerting.source_events SET source_timestamp=now()-interval '16 minutes' WHERE id=$1")
        .bind(during).execute(&sink.pool()).await.unwrap();
    let mut cache = Some(vec![sink.get_alert_rule(saved.id).await.unwrap().unwrap()]);
    let event = sink
        .claim_pending_alert_source_events(1, chrono::Duration::minutes(1))
        .await
        .unwrap()
        .pop()
        .unwrap();
    input.trigger_policy.max_age_secs = 1200;
    sink.update_alert_rule(saved.id, input).await.unwrap();
    let stats = AlertWorkerStats::default();
    let env = super::Environment::new();
    assert!(
        super::process_source_event(&sink, &event, &[], &mut cache, &env, &stats)
            .await
            .is_err()
    );
    let unfinished: bool = sqlx::query_scalar(
        "SELECT processed_at IS NULL AND cardinality(completed_rule_ids)=0 FROM alerting.source_events WHERE id=$1"
    ).bind(during).fetch_one(&sink.pool()).await.unwrap();
    assert!(unfinished);
    super::process_source_event(&sink, &event, &[], &mut None, &env, &stats)
        .await
        .unwrap();
    assert_eq!(
        sink.list_alert_rule_events(saved.id).await.unwrap().len(),
        1
    );
    cleanup(&sink).await;
}

#[tokio::test]
async fn locked_rule_changes_do_not_fire_cached_matches() {
    let _queue = QUEUE.lock().await;
    let Some((sink, _guard)) = connect().await else {
        return;
    };
    let saved = sink.create_alert_rule(rule("KOMA")).await.unwrap();
    let id = source(&sink, "KOMA", false).await;
    let claimed = sink
        .claim_pending_alert_source_events(1, chrono::Duration::minutes(1))
        .await
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!(claimed.id, id);
    for disabled in [false, true] {
        let mut tx = sink.pool().begin().await.unwrap();
        sqlx::query(
            "UPDATE alerting.rules SET enabled=NOT $2,updated_at=clock_timestamp() WHERE id=$1",
        )
        .bind(saved.id)
        .bind(disabled)
        .execute(&mut *tx)
        .await
        .unwrap();
        let fire = sink
            .fire_claimed_alert_rule(&saved, &claimed, "test-lock", || panic!("must not render"));
        tokio::pin!(fire);
        tokio::select! {
            res=&mut fire=>panic!("did not wait: {:?}",res.is_ok()),
            _ = blocked_by(&mut tx) => ()
        }
        tx.commit().await.unwrap();
        if disabled {
            assert!(fire.await.unwrap().unwrap().event.is_none())
        } else {
            assert!(matches!(
                fire.await,
                Err(emwin_db::PersistError::InvalidRequest(_))
            ))
        }
    }
    cleanup(&sink).await;
}

#[tokio::test]
async fn retry_delay_begins_at_database_finalization() {
    let _queue = QUEUE.lock().await;
    let Some((sink, _guard)) = connect().await else {
        return;
    };
    for status in [425, 503] {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(status))
            .mount(&server)
            .await;
        let id = enqueue(&sink, "KDMX", server.uri()).await;
        let config = AlertWorkerConfig {
            delivery_batch_size: 2,
            max_delivery_attempts: 2,
            ..Default::default()
        };
        let client = build_client(config.http_timeout).expect("client");
        process_delivery_attempts(&sink, &config, &client, &AlertWorkerStats::default())
            .await
            .expect("retryable response");
        let deliveries = sink.list_alert_deliveries().await.expect("results");
        sqlx::query(
            "UPDATE alerting.delivery_attempts SET next_retry_at=now() WHERE alert_event_id=$1",
        )
        .bind(id)
        .execute(&sink.pool())
        .await
        .unwrap();
        sqlx::query("UPDATE alerting.rules SET activated_at=now()-interval '1 hour' WHERE name='worker-test-KDMX'").execute(&sink.pool()).await.unwrap();
        sqlx::query("UPDATE alerting.source_events SET source_timestamp=now()-interval '16 minutes' WHERE source_id='worker-test-KDMX'").execute(&sink.pool()).await.unwrap();
        process_delivery_attempts(&sink, &config, &client, &AlertWorkerStats::default())
            .await
            .unwrap();
        let suppressed = sink
            .list_alert_deliveries()
            .await
            .unwrap()
            .into_iter()
            .find(|a| a.alert_event_id == id)
            .unwrap();
        assert_eq!(suppressed.status, AlertDeliveryStatus::Suppressed);
        assert_eq!(suppressed.response_excerpt.as_deref(), Some("expired"));
        assert_eq!(suppressed.attempt_no, 1);
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
        cleanup(&sink).await;
        let row = deliveries
            .iter()
            .find(|a| a.alert_event_id == id)
            .expect("retry");
        assert_eq!(
            (row.status, row.attempt_no),
            (AlertDeliveryStatus::RetryPending, 1)
        );
        assert_eq!(
            row.next_retry_at.expect("retry time") - row.updated_at,
            chrono::Duration::seconds(5)
        );
    }
}

#[tokio::test]
async fn repaired_filter_does_not_replay_an_expired_silence() {
    let _queue = QUEUE.lock().await;
    let Some((sink, _guard)) = connect().await else {
        return;
    };
    // Use a local, unstructured payload that cannot create incident changes.
    let filename = "WORKER-TEST-SILENCE.BIN";
    let data = include_bytes!("../../README.md");
    sink.persist(PersistedRequest {
        request_key: filename.into(),
        metadata: build_completed_file_metadata(filename, 1_704_070_800, SourceKind::Qbt, data),
        blobs: vec![StoredBlob {
            role: BlobRole::Payload,
            location: format!("file://{}/README.md", env!("CARGO_MANIFEST_DIR")),
            size_bytes: data.len(),
            content_type: None,
        }],
    })
    .await
    .expect("persist product source");
    let mut healthy = rule("healthy");
    healthy.criteria = AlertMatchCriteria::ProductAvailable(Box::default());
    let mut broken = rule("broken");
    broken.criteria = AlertMatchCriteria::ProductAvailable(Box::new(FileFilterInput {
        distance_miles: Some(1.0),
        ..Default::default()
    }));
    let invalid = sink
        .create_alert_rule(broken.clone())
        .await
        .expect("missing coordinates");
    let valid = sink
        .create_alert_rule(healthy.clone())
        .await
        .expect("matching filter");
    mark_product_fresh(&sink, filename).await;
    // A worker with a fast or slow local clock must still honor the database window.
    let now: chrono::DateTime<chrono::Utc> = sqlx::query_scalar("SELECT now()")
        .fetch_one(&sink.pool())
        .await
        .expect("database time");
    let silence = sink
        .create_alert_silence(AlertSilenceInput {
            criteria: healthy.criteria.clone(),
            starts_at: now - chrono::Duration::hours(1),
            ends_at: now + chrono::Duration::hours(1),
            reason: "worker-test-silence".into(),
        })
        .await
        .expect("silence");
    let config = AlertWorkerConfig::default();
    let stats = AlertWorkerStats::default();
    process_source_events(&sink, &config, &stats)
        .await
        .expect("first poll");
    sqlx::query(
        "UPDATE alerting.silences SET ends_at = now() - interval '10 minutes' WHERE id = $1",
    )
    .bind(silence.id)
    .execute(&sink.pool())
    .await
    .expect("expire silence");
    let progress: Vec<i64> = sqlx::query_scalar(
        "UPDATE alerting.source_events SET claimed_at = now() - interval '10 minutes'
         WHERE source_kind = 'product_available' AND source_id IN (
            SELECT id::text FROM products WHERE filename = $1 AND source_timestamp_utc = 1704070800
         ) RETURNING completed_rule_ids",
    )
    .bind(filename)
    .fetch_one(&sink.pool())
    .await
    .expect("expire lease");
    broken.criteria = healthy.criteria;
    sink.update_alert_rule(invalid.id, broken)
        .await
        .expect("repair filter");
    process_source_events(&sink, &config, &stats)
        .await
        .expect("recovery poll");
    let repaired = sink
        .list_alert_rule_events(invalid.id)
        .await
        .expect("recovered");
    let silenced = sink
        .list_alert_rule_events(valid.id)
        .await
        .expect("silenced");
    cleanup(&sink).await;
    assert!(progress.contains(&valid.id));
    assert!(!progress.contains(&invalid.id));
    assert_eq!(stats.snapshot().source_events_processed_total, 1);
    assert_eq!(repaired.len(), 1);
    assert!(silenced.is_empty());
}

#[tokio::test]
async fn only_material_flood_updates_fire_and_emergency_breaks_cooldown_once() {
    let _queue = QUEUE.lock().await;
    let Some((sink, _guard)) = connect().await else {
        return;
    };
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;
    let mut input = rule("KEWX");
    let target = sink
        .create_alert_contact_point(AlertContactPointInput {
            name: "worker-test-KEWX".into(),
            enabled: true,
            config: AlertContactPointConfig::Webhook {
                url: server.uri(),
                authorization_header: None,
                signing_secret: None,
                timeout_secs: None,
            },
        })
        .await
        .unwrap();
    input.targets.push(AlertRuleTarget {
        contact_point_id: target.id,
        position: 0,
    });
    input.trigger_policy.cooldown_secs = 3600;
    input.template.title = "{{ source_event.change_facts_v1.reasons }}".into();
    input.template.body =
        "{{ source_event.change_facts_v1.first_observation | default('update') }}".into();
    let saved = sink.create_alert_rule(input).await.unwrap();
    let config = AlertWorkerConfig::default();
    let client = build_client(config.http_timeout).unwrap();
    let stats = AlertWorkerStats::default();
    for (t, action, until, emergency, expected) in [
        ("0614", "NEW", "0915", false, 1),
        ("0646", "CON", "0915", false, 1),
        ("0819", "CON", "0915", false, 1),
        ("0835", "EXT", "1200", false, 2),
        ("0903", "CON", "1200", true, 3),
        ("0904", "CON", "1200", true, 3),
        ("0905", "CON", "1200", true, 3),
        ("0906", "CON", "1200", false, 3),
        ("0907", "CON", "1200", true, 3),
    ] {
        if t == "0907" {
            // A renewed emergency would bypass cooldown, but not this explicit silence.
            let now: chrono::DateTime<chrono::Utc> = sqlx::query_scalar("SELECT now()")
                .fetch_one(&sink.pool())
                .await
                .unwrap();
            sink.create_alert_silence(AlertSilenceInput {
                criteria: saved.criteria.clone(),
                starts_at: now - chrono::Duration::minutes(1),
                ends_at: now + chrono::Duration::minutes(1),
                reason: "worker-test-silence".into(),
            })
            .await
            .unwrap();
        }
        let hazard = if t == "0904" {
            // Missing evidence does not withdraw the first emergency or rearm cooldown bypass.
            ""
        } else if emergency {
            "...FLASH FLOOD EMERGENCY FOR HUNT...\nFLASH FLOOD DAMAGE THREAT...CATASTROPHIC"
        } else {
            "FLASH FLOOD DAMAGE THREAT...CONSIDERABLE"
        };
        let raw = format!(
            "000\nWGUS54 KEWX 04{t}\nFFWEWX\n\nFlash Flood Warning\nNational Weather Service Austin/San Antonio TX\n\nTXC265-041200-\n/O.{action}.KEWX.FF.W.0038.000000T0000Z-250704T{until}Z/\n\n{hazard}\n$$\n"
        );
        let timestamp = chrono::NaiveDateTime::parse_from_str(&format!("20250704{t}"), "%Y%m%d%H%M")
            .unwrap()
            .and_utc()
            .timestamp() as u64;
        persist_product_source(
            &sink,
            &format!("WORKER-TEST-KEWX-{t}.TXT"),
            timestamp,
            raw.as_bytes(),
        )
        .await;
        let (a, b) = tokio::join!(
            run_once(&sink, &config, &client, &stats),
            run_once(&sink, &config, &client, &stats)
        );
        a.unwrap();
        b.unwrap();
        run_once(&sink, &config, &client, &stats).await.unwrap();
        assert_eq!(
            server.received_requests().await.unwrap().len(),
            expected,
            "{t}"
        );
    }
    let requests = server.received_requests().await.unwrap();
    let first: serde_json::Value = requests[0].body_json().unwrap();
    assert_eq!(first["body"], "new_issuance");
    assert_eq!(
        first["payload"]["change_facts_v1"]["first_observation"],
        "new_issuance"
    );
    let last: serde_json::Value = requests[2].body_json().unwrap();
    assert_eq!(last["body"], "update");
    assert!(
        last["payload"]["change_facts_v1"]
            .get("first_observation")
            .is_none()
    );
    assert!(
        last["title"]
            .as_str()
            .unwrap()
            .contains("emergency_entered")
    );
    assert!(last["title"].as_str().unwrap().contains("threat_increased"));
    let end = chrono::Utc::now() + chrono::Duration::minutes(1);
    let simulation = sink
        .simulate_alerts(&emwin_service::AlertSimulationRequest {
            criteria: saved.criteria,
            start: end - chrono::Duration::hours(1),
            end,
            sample_limit: 5,
        })
        .await
        .unwrap();
    assert_eq!(stats.snapshot().alert_matches_silenced_total, 1);
    assert_eq!(simulation.total_matches, 5);
    cleanup(&sink).await;
}

#[tokio::test]
async fn broken_template_leaves_only_its_source_pending_and_due_work_progresses() {
    let _queue = QUEUE.lock().await;
    let Some((sink, _guard)) = connect().await else {
        return;
    };
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(400).set_body_string("bad\0request"))
        .mount(&server)
        .await;
    let due = enqueue(&sink, "KBOX", server.uri()).await;
    let mut invalid = rule("KOAX");
    invalid.template.title = "{{".into();
    let broken = sink
        .create_alert_rule(invalid)
        .await
        .expect("store malformed template");
    let mut healthy = rule("KDMX,KOAX");
    healthy.trigger_policy.cooldown_secs = 60;
    let valid = sink.create_alert_rule(healthy).await.expect("valid rule");
    let bad = source(&sink, "KOAX", false).await;
    let good = source(&sink, "KDMX", false).await;
    let update = source(&sink, "KOAX", false).await;
    // Process one row per poll to control which update starts the cooldown.
    let config = AlertWorkerConfig {
        source_batch_size: 1,
        ..Default::default()
    };
    let client = build_client(config.http_timeout).expect("client");
    let stats = AlertWorkerStats::default();
    for _ in 0..3 {
        run_once(&sink, &config, &client, &stats)
            .await
            .expect("poll isolates source errors");
    }
    assert_eq!(stats.snapshot().source_events_processed_total, 1);
    sqlx::query(
        "UPDATE alerting.events SET created_at = now() - interval '2 minutes' WHERE rule_id = $1",
    )
    .bind(valid.id)
    .execute(&sink.pool())
    .await
    .expect("expire cooldown");
    sqlx::query("UPDATE alerting.source_events SET claimed_at = now() - interval '10 minutes' WHERE id IN ($1,$2)")
        .bind(bad).bind(update).execute(&sink.pool()).await.expect("expire claims");
    sink.update_alert_rule(broken.id, rule("KOAX"))
        .await
        .expect("repair rule");
    for _ in 0..2 {
        process_source_events(&sink, &config, &stats)
            .await
            .expect("retry unfinished work");
    }
    let repaired = sink
        .list_alert_rule_events(broken.id)
        .await
        .expect("recovered firings");
    let events = sink
        .list_alert_rule_events(valid.id)
        .await
        .expect("firings");
    let deliveries = sink.list_alert_deliveries().await.expect("deliveries");
    let processed: Vec<(i64, bool)> = sqlx::query_as(
        "SELECT id, processed_at IS NOT NULL AND cardinality(completed_rule_ids) = 0 FROM alerting.source_events
         WHERE id IN ($1, $2, $3) ORDER BY id",
    )
    .bind(bad)
    .bind(good)
    .bind(update)
    .fetch_all(&sink.pool())
    .await
    .expect("source results");
    cleanup(&sink).await;
    assert_eq!(processed, [(bad, true), (good, true), (update, true)]);
    assert_eq!(stats.snapshot().alert_matches_cooldown_suppressed_total, 1);
    assert_eq!(
        repaired
            .iter()
            .map(|e| e.source_event_id)
            .collect::<Vec<_>>(),
        [update, bad]
    );
    let mut sources: Vec<_> = events.iter().map(|event| event.source_event_id).collect();
    sources.sort_unstable();
    assert_eq!(sources, [bad, good]);
    let row = deliveries
        .iter()
        .find(|a| a.alert_event_id == due)
        .expect("due delivery");
    assert_eq!(
        (row.status, row.attempt_no, row.response_code),
        (AlertDeliveryStatus::Failed, 1, Some(400))
    );
    assert_eq!(row.response_excerpt.as_deref(), Some("bad�request"));
}
