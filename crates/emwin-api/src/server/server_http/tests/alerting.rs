//! Exercise the HTTP conversion and stored history together, including tied timestamps.
use crate::server::build_router;
use axum::body::{Body, to_bytes};
use axum::http::Request;
use serde_json::{Value, json};
use tower::ServiceExt;

async fn request(
    app: &axum::Router,
    method: &str,
    path: &str,
    input: &Value,
    status: u16,
) -> Value {
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(format!("/v1/alerting/{path}"))
                .header("content-type", "application/json")
                .body(Body::from(input.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let code = res.status();
    let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
    assert_eq!(code, status, "{}", String::from_utf8_lossy(&bytes));
    serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into()))
}

#[tokio::test]
async fn status_requires_authorization_and_postgres() {
    let public = build_router(super::test_state(10), None).unwrap();
    request(&public, "GET", "status", &Value::Null, 503).await;
    let secure = build_router(super::test_state_with_auth(10, "test"), None).unwrap();
    request(&secure, "GET", "status", &Value::Null, 401).await;
}

#[tokio::test]
async fn validate_writes_and_page_historical_simulations() {
    let Ok(url) = std::env::var("EMWIN_PG_TEST_DATABASE_URL") else {
        return;
    };
    let sink = emwin_db::PostgresMetadataSink::connect(emwin_db::PostgresConfig::new(url))
        .await
        .unwrap();
    let app = build_router(
        super::build_state(
            10,
            emwin_live::test_support::runtime()
                .archive(sink.clone())
                .build(),
            None,
        ),
        None,
    )
    .unwrap();
    let status = request(&app, "GET", "status", &Value::Null, 200).await;
    assert_eq!(status.as_object().unwrap().len(), 10);
    for key in [
        "last_poll_at",
        "pending_sources",
        "oldest_pending_source_at",
        "pending",
        "in_progress",
        "retry_pending",
        "oldest_pending_delivery_at",
        "delivered_24h",
        "failed_24h",
        "suppressed_24h",
    ] {
        assert!(status.get(key).is_some());
    }
    let mut rule = json!({"name":"api-test-pages","enabled":false,"criteria":{"source_kind":"incident_change","office":"KOAX","etn":"9012"},"template":{"title":"{{ rule_name }}","body":"ok"},"targets":[],"trigger_policy":{"cooldown_secs":0}});
    let contact = request(
        &app,
        "POST",
        "contact-points",
        &json!({
            "name": "api-test-pages", "enabled": false,
            "config": {"kind": "webhook", "url": "http://localhost/"}
        }),
        200,
    )
    .await;
    let contact_id = contact["id"].as_i64().unwrap();
    rule["targets"] = json!([{"contact_point_id":contact_id, "position":0}]);
    let saved = request(&app, "POST", "rules", &rule, 200).await;
    assert_eq!(saved["targets"], rule["targets"]);
    rule["targets"] = json!([]);
    assert_eq!(saved["trigger_policy"]["max_age_secs"], 900);
    let id = saved["id"].as_i64().unwrap();
    let path = format!("rules/{id}");
    for (method, url) in [("POST", "rules"), ("PATCH", path.as_str())] {
        for field in ["title", "body"] {
            let mut bad = rule.clone();
            bad["template"][field] = json!("private {{");
            let error = request(&app, method, url, &bad, 400).await;
            assert!(error.to_string().contains(field) && !error.to_string().contains("private"));
        }
        rule["trigger_policy"]["max_age_secs"] = json!(0);
        request(&app, method, url, &rule, 400).await;
    }
    assert_eq!(request(&app, "GET", &path, &Value::Null, 200).await, saved);
    rule["trigger_policy"]["max_age_secs"] = json!(42);
    assert_eq!(
        request(&app, "PATCH", &path, &rule, 200).await["trigger_policy"]["max_age_secs"],
        42
    );
    let time = "2011-08-01T12:00:00Z";
    let ids:Vec<i64>=sqlx::query_scalar("INSERT INTO alerting.source_events(source_kind,source_id,payload_json,source_timestamp,processed_at) SELECT 'incident_change',$1,$2,$3::text::timestamptz,now() FROM generate_series(1,257) RETURNING id")
      .bind(&path).bind(json!(super::incident_change_with_etn(9012))).bind(time).fetch_all(&sink.pool()).await.unwrap();
    for route in ["rules/simulate".to_string(), format!("{path}/simulate")] {
        let mut window =
            json!({"criteria":rule["criteria"],"start":time,"end":time,"sample_limit":2});
        let result = request(&app, "POST", &route, &window, 200).await;
        assert_eq!(result["total_matches"], 257);
        assert_eq!(
            result["samples"][0]["source_event_id"],
            *ids.iter().max().unwrap()
        );
        window["sample_limit"] = json!(0);
        let count = request(&app, "POST", &route, &window, 200).await;
        assert_eq!(count, json!({"total_matches":257,"samples":[]}));
        window["sample_limit"] = json!(101);
        request(&app, "POST", &route, &window, 400).await;
        window["sample_limit"] = json!(1);
        window["end"] = json!("2010-01-01T00:00:00Z");
        request(&app, "POST", &route, &window, 400).await;
    }
    sink.delete_alert_rule(id).await.unwrap();
    sink.delete_alert_contact_point(contact_id).await.unwrap();
    sqlx::query("DELETE FROM alerting.source_events WHERE id=ANY($1)")
        .bind(ids)
        .execute(&sink.pool())
        .await
        .unwrap();
}
