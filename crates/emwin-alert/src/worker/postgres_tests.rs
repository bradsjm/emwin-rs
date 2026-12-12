//! Exercise real worker polls against the dedicated PostgreSQL test queue.
//! A stale batch can send twice, a broken source can block the queue, and a bad
//! response excerpt can prevent finalization. Database-only tests check tokens
//! but cannot observe HTTP requests, worker progress or response handling.
//! A valid rule must fire even when an earlier rule fails on the same event.

use super::{
    AlertWorkerConfig, AlertWorkerStats, build_client, process_delivery_attempts, run_once,
};
use emwin_db::{PostgresConfig, PostgresMetadataSink};
use emwin_service::{
    AlertContactPointConfig, AlertContactPointInput, AlertDeliveryStatus, AlertMatchCriteria,
    AlertRuleInput, AlertRuleTarget, AlertTemplate, AlertTriggerPolicy, IncidentFilterInput,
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
    .bind(json!({"action":"updated", "trigger":"persist", "incident":{
        "office":office,"phenomena":"FF","significance":"W","etn":1,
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

async fn cleanup(sink: &PostgresMetadataSink) {
    for sql in [
        "DELETE FROM alerting.rules WHERE name LIKE 'worker-test-%'",
        "DELETE FROM alerting.contact_points WHERE name LIKE 'worker-test-%'",
        "DELETE FROM alerting.source_events WHERE source_id LIKE 'worker-test-%'",
    ] {
        sqlx::query(sql)
            .execute(&sink.pool())
            .await
            .expect("remove worker fixtures");
    }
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
    sink.create_alert_rule(invalid)
        .await
        .expect("store malformed template");
    let valid = sink
        .create_alert_rule(rule("KDMX,KOAX"))
        .await
        .expect("valid rule");
    let bad = source(&sink, "KOAX", false).await;
    let good = source(&sink, "KDMX", false).await;
    let config = AlertWorkerConfig::default();
    let client = build_client(config.http_timeout).expect("client");
    let result = run_once(&sink, &config, &client, &AlertWorkerStats::default()).await;
    let events = sink
        .list_alert_rule_events(valid.id)
        .await
        .expect("firings");
    let deliveries = sink.list_alert_deliveries().await.expect("deliveries");
    let processed: Vec<(i64, bool)> = sqlx::query_as(
        "SELECT id, processed_at IS NOT NULL FROM alerting.source_events
         WHERE id IN ($1, $2) ORDER BY id",
    )
    .bind(bad)
    .bind(good)
    .fetch_all(&sink.pool())
    .await
    .expect("source results");
    cleanup(&sink).await;
    result.expect("poll isolates source errors");
    assert_eq!(processed, [(bad, false), (good, true)]);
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
