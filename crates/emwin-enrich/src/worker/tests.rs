use super::*;
use crate::client::tests::server;
use crate::lsr::tests::dows;
use emwin_db::build_completed_file_metadata;
use emwin_service::SourceKind;
use wiremock::{Mock, ResponseTemplate, matchers::method};

#[path = "../../../emwin-db/tests/common/mod.rs"]
mod common;

#[tokio::test]
async fn bounded_run_then_resume_checks_auth_only() {
    let Some(sink) = common::connect_test_sink().await else {
        return;
    };
    let s = server().await;
    let file = "LSR-LSRCRP.txt";
    let bytes = include_bytes!(
        "../../../emwin-parser/tests/fixtures/products/specialized/lsr/LSR-LSRCRP.txt"
    );
    let since = Utc::now();
    let id = common::persist_metadata(
        &sink,
        build_completed_file_metadata(file, 1740000000, SourceKind::Qbt, bytes),
    )
    .await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(dows()))
        .expect(1)
        .mount(&s)
        .await;
    for _ in 0..2 {
        run_worker(
            sink.clone(),
            JevClient::local(&s).await,
            Family::Lsr,
            since,
            Some(1),
            watch::channel(false).1,
        )
        .await
        .unwrap();
    }
    assert_eq!(s.received_requests().await.unwrap().len(), 3);
    let actual: String =
        sqlx::query_scalar("SELECT state FROM enrichment_results WHERE product_id=$1")
            .bind(id)
            .fetch_one(&sink.pool())
            .await
            .unwrap();
    assert_eq!(actual, "complete");
    common::cleanup_rows(&sink, &[file], &[]).await;
}

#[test]
fn retry_policy_stops_global_and_exhausted_work() {
    for status in [401, 402, 403, 404] {
        assert!(matches!(
            disposition(
                &EnrichmentError::Http(reqwest::StatusCode::from_u16(status).unwrap(), None),
                1
            ),
            (EnrichmentFailure::Retry("provider_access", 0), true)
        ));
    }
    for (attempt, delay) in [(1, 5), (2, 30), (3, 120)] {
        assert!(
            matches!(disposition(&EnrichmentError::Timeout,attempt),(EnrichmentFailure::Retry(_,n),false) if n==delay)
        );
    }
    assert!(matches!(
        disposition(&EnrichmentError::Timeout, 4),
        (EnrichmentFailure::Failed(_), false)
    ));
    assert!(matches!(
        disposition(
            &EnrichmentError::Http(reqwest::StatusCode::TOO_MANY_REQUESTS, Some(600)),
            1
        ),
        (EnrichmentFailure::Retry(_, 600), false)
    ));
    assert!(matches!(
        disposition(&EnrichmentError::ModelMismatch, 1),
        (EnrichmentFailure::Retry(_, 0), true)
    ));
}
