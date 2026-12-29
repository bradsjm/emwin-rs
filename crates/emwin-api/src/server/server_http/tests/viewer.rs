//! Opt-in replay through the same completed-file boundary as live ingest.
use super::build_state;
use crate::server::build_router;
use emwin_db::{
    BlobRole, MetadataSink, PersistedRequest, PostgresConfig, PostgresMetadataSink, StoredBlob,
    build_completed_file_metadata,
};
use emwin_service::SourceKind;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{net::SocketAddr, path::PathBuf, process::Command};

#[derive(Deserialize)]
struct Delivery {
    key: String,
    filename: String,
    timestamp: u64,
    text: String,
    sha256: String,
}

#[tokio::test]
#[ignore = "Run bun web/audit/run.js with Docker Compose and Chromium"]
async fn viewer_history() {
    let db = std::env::var("VIEWER_DB").unwrap();
    let dir = PathBuf::from(std::env::var_os("VIEWER_DIR").unwrap());
    let deliveries: Vec<Delivery> =
        serde_json::from_slice(&std::fs::read(dir.join("inputs.json")).unwrap()).unwrap();
    let url = format!("postgres://postgres:viewer_test@{db}/viewer_test");
    let sink = PostgresMetadataSink::connect(PostgresConfig::new(url))
        .await
        .unwrap();
    let pool = sink.pool();
    let empty: bool = sqlx::query_scalar("SELECT NOT EXISTS (SELECT FROM products)")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(empty, "The replay requires a fresh archive.");
    let mut ids = json!({});
    for (index, d) in deliveries.iter().enumerate() {
        let bytes = d.text.as_bytes();
        let metadata =
            build_completed_file_metadata(&d.filename, d.timestamp, SourceKind::Unknown, bytes);
        assert_eq!(metadata.content_sha256, d.sha256);
        let expected = serde_json::to_value(metadata.product_detail()).unwrap();
        let path = dir.join(format!("{index}.txt"));
        std::fs::write(&path, bytes).unwrap();
        sink.persist(PersistedRequest {
            request_key: d.key.clone(),
            metadata,
            blobs: vec![StoredBlob {
                role: BlobRole::Payload,
                location: url::Url::from_file_path(path).unwrap().to_string(),
                size_bytes: bytes.len(),
                content_type: Some("text/plain".into()),
            }],
        })
        .await
        .unwrap();
        // Compare JSONB in Postgres to avoid rounding decoded decimals a second time.
        let (id, stored): (i64, bool) = sqlx::query_as(
            "SELECT id,product_json=$3::jsonb FROM products WHERE filename=$1 AND source_timestamp_utc=$2",
        )
        .bind(&d.filename)
        .bind(d.timestamp as i64)
        .bind(expected)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(stored, "{}", d.key);
        ids[&d.key] = json!(id);
    }
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM products")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count as usize, deliveries.len());

    let point: bool = sqlx::query_scalar(
        "SELECT ST_Equals(point_geom, ST_SetSRID(ST_Point(-86.47,34.18),4326))
         FROM product_search_points WHERE source_kind='lsr' AND report_state='AL'
         AND observed_at='2026-03-09 23:50Z'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(point, "Brooksville report");
    let footprint: bool = sqlx::query_scalar(
        "SELECT ST_Equals(polygon_geom, ST_GeomFromText(
        'POLYGON((-95.78 41,-95.85 41.05,-95.68 41.51,-95.41 41.50,-95.78 41))',4326))
        FROM product_polygons WHERE product_id=$1",
    )
    .bind(ids["202404262159-KOAX-WFUS53-TOROAX-RRA"].as_i64().unwrap())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(footprint, "original Omaha polygon");

    let history: Value = sqlx::query_scalar(
        "SELECT jsonb_object_agg(event,areas) FROM (
        SELECT concat_ws('/',office,phenomena,significance,etn,event_year) AS event,
          jsonb_agg(jsonb_build_array(ugc_code,action,source_timestamp_utc)) AS areas
        FROM incident_area_history GROUP BY 1) h",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    std::fs::write(
        dir.join("stored.json"),
        json!({"ids":ids,"history":history}).to_string(),
    )
    .unwrap();
    let runtime = emwin_live::test_support::runtime().archive(sink).build();
    let router = build_router(build_state(20, runtime, None), None).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap();
    });
    let result = tokio::task::spawn_blocking(move || {
        Command::new("bun")
            .current_dir("../../web")
            .arg("audit/check.js")
            .env("EMWIN_API", format!("http://{addr}"))
            .status()
    })
    .await
    .unwrap()
    .unwrap();
    server.abort();
    let _ = server.await;
    assert!(result.success());
}
