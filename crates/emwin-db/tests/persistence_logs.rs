//! A retry and a terminal failure must each identify the affected backend.
//! Runtime counters cannot detect omitted diagnostic fields. Keep this subscriber
//! in its own process: parallel workers can register the same tracing callsites
//! before a thread-local subscriber takes effect and mask the first failure.

use emwin_db::{
    BlobEntry, BlobRole, BlobWriter, MetadataSink, PersistError, PersistRequest, PersistResult,
    PersistedRequest, PersistenceConfig, PersistenceRuntime, StoredBlob,
};
use std::io::Write;
use std::pin::Pin;
use std::time::Duration;
use tokio::sync::mpsc;
use tracing_subscriber::fmt::MakeWriter;

type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Debug, Default)]
struct ObjectStoreFailingWriter;

impl BlobWriter for ObjectStoreFailingWriter {
    fn write<'a>(&'a self, _entry: &'a BlobEntry) -> BoxFuture<'a, PersistResult<StoredBlob>> {
        Box::pin(async {
            Err(PersistError::object_store(
                "put_object",
                true,
                "service unavailable",
            ))
        })
    }

    fn delete<'a>(&'a self, _blob: &'a StoredBlob) -> BoxFuture<'a, PersistResult<()>> {
        Box::pin(async { Ok(()) })
    }

    fn backend_name(&self) -> &'static str {
        "object_store"
    }

    fn target_description(&self) -> String {
        "s3://example-bucket/archive".to_string()
    }
}

#[derive(Debug, Default)]
struct DatabaseFailingSink;

impl MetadataSink<()> for DatabaseFailingSink {
    fn persist<'a>(&'a self, _request: PersistedRequest<()>) -> BoxFuture<'a, PersistResult<()>> {
        Box::pin(async { Err(PersistError::InvalidRequest("sink failed".to_string())) })
    }

    fn backend_name(&self) -> &'static str {
        "database"
    }

    fn target_description(&self) -> Option<String> {
        Some("127.0.0.1/emwin".to_string())
    }
}

#[derive(Clone)]
struct LogWriter(mpsc::Sender<String>);

impl Write for LogWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0
            .try_send(String::from_utf8(buf.to_vec()).expect("UTF-8 log"))
            .expect("capture log");
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for LogWriter {
    type Writer = Self;

    fn make_writer(&'a self) -> Self {
        self.clone()
    }
}

#[tokio::test(flavor = "current_thread")]
async fn retry_and_failure_logs_identify_the_backend() {
    let (tx, mut logs) = mpsc::channel(8);
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .without_time()
        .with_writer(LogWriter(tx))
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    async fn request_log(logs: &mut mpsc::Receiver<String>, key: &str) -> String {
        tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                let line = logs.recv().await.expect("worker log");
                if line.contains(key) {
                    return line;
                }
            }
        })
        .await
        .expect("worker must identify the request")
    }

    let config = PersistenceConfig::new(2)
        .with_retry_delays(Duration::ZERO, Duration::ZERO)
        .with_retry_max_attempts(2);
    let runtime = PersistenceRuntime::spawn(config, ObjectStoreFailingWriter, DatabaseFailingSink);
    let producer = runtime.producer();
    // Check the terminal failure before a cancelled object retry can affect the count.
    let enqueue = |key: &str, blobs| {
        assert!(
            producer
                .enqueue(PersistRequest {
                    request_key: key.into(),
                    metadata: (),
                    blobs,
                })
                .accepted
        );
    };
    enqueue("broken-db", vec![]);
    let failure = request_log(&mut logs, "broken-db").await;
    assert_eq!(runtime.stats_snapshot().failed_total, 1);

    enqueue(
        "broken-object-store",
        vec![BlobEntry::new(BlobRole::Payload, "payload", vec![1], None)],
    );
    let retry = request_log(&mut logs, "broken-object-store").await;
    runtime.shutdown().await.expect("shutdown worker");
    assert!(failure.contains("error="));
    assert!(failure.contains(r#"stage="metadata_persist""#), "{failure}");
    assert!(failure.contains(r#"backend="database""#), "{failure}");
    assert!(failure.contains("target=127.0.0.1/emwin"));
    assert!(retry.contains("retry_attempt=1"));
    assert!(retry.contains(r#"stage="blob_write""#), "{retry}");
    assert!(retry.contains(r#"backend="object_store""#), "{retry}");
    assert!(retry.contains("target=s3://example-bucket/archive"));
}
