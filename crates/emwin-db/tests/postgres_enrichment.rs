//! Shadow classifications must never affect the ownership or lifetime of source records.
mod common;
use chrono::Utc;
use common::{cleanup_rows, connect_test_sink, persist_metadata, sample_case};
use emwin_db::{EnrichmentFailure, EnrichmentResult};
use serde_json::json;
use std::collections::BTreeMap;

fn result(results: serde_json::Value) -> EnrichmentResult {
    EnrichmentResult {
        input_sha256: "input".into(),
        returned_model: "test-model".into(),
        input_tokens: 10,
        output_tokens: 3,
        results,
    }
}

#[tokio::test]
async fn generation_and_attempt_fence_every_outcome() {
    let Some(sink) = connect_test_sink().await else {
        return;
    };
    let case = sample_case();
    let mut m = case.metadata;
    let filename = m.filename.clone();
    cleanup_rows(&sink, &[&filename], &[case.incident_key]).await;
    let since = Utc::now();
    let id = persist_metadata(&sink, m.clone()).await;
    let packs = BTreeMap::from([("ff-w-v1".to_owned(), "pack".to_owned())]);
    let claim = || sink.claim_enrichment(since, "test-model", &packs);
    let (a, b) = tokio::join!(claim(), claim());
    let mut both = [a.unwrap(), b.unwrap()].into_iter().flatten();
    let first = both.next().expect("exactly one eligible subject");
    assert!(both.next().is_none());
    assert_eq!(first.product_id, id);
    assert_eq!(first.subject[0][1], "FF");
    let expire = || {
        sqlx::query("UPDATE enrichment_results SET lease_until=now() WHERE product_id=$1 AND state='running'").bind(id)
    };
    expire().execute(&sink.pool()).await.unwrap();
    assert!(
        !sink
            .finish_enrichment(&first, result(json!({})))
            .await
            .unwrap()
    );
    let second = claim().await.unwrap().unwrap();
    assert_eq!(second.attempt, 2);
    assert!(
        !sink
            .fail_enrichment(&first, EnrichmentFailure::Skip("old"))
            .await
            .unwrap()
    );
    assert!(
        sink.finish_enrichment(&second, result(json!({})))
            .await
            .unwrap()
    );
    assert_eq!(persist_metadata(&sink, m.clone()).await, id);
    assert!(claim().await.unwrap().is_none());
    m.content_sha256 = "changed".into();
    assert_eq!(persist_metadata(&sink, m.clone()).await, id);
    let replaced = claim().await.unwrap().unwrap();
    assert_eq!(replaced.attempt, 1);
    sqlx::query("UPDATE products SET product_json='{}' WHERE id=$1")
        .bind(id)
        .execute(&sink.pool())
        .await
        .unwrap();
    persist_metadata(&sink, m.clone()).await;
    assert!(
        !sink
            .finish_enrichment(&replaced, result(json!({})))
            .await
            .unwrap()
    );
    for attempt in 1..=4 {
        let c = claim().await.unwrap().unwrap();
        assert_eq!(c.attempt, attempt);
        if attempt == 1 {
            assert!(
                sink.fail_enrichment(&c, EnrichmentFailure::Retry("timeout", 0))
                    .await
                    .unwrap()
            );
        } else {
            expire().execute(&sink.pool()).await.unwrap();
        }
    }
    assert!(claim().await.unwrap().is_none());
    assert_eq!(sqlx::query_scalar::<_,String>("SELECT state FROM enrichment_results WHERE product_id=$1 ORDER BY enrichment_generation DESC LIMIT 1").bind(id).fetch_one(&sink.pool()).await.unwrap(),"failed");
    m.product.body = None;
    persist_metadata(&sink, m).await;
    assert!(claim().await.unwrap().is_none());
    cleanup_rows(&sink, &[&filename], &[case.incident_key]).await;
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM enrichment_results WHERE product_id=$1")
            .bind(id)
            .fetch_one(&sink.pool())
            .await
            .unwrap(),
        0
    );
}
