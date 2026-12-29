//! Protect queue ordering, retry limits and ownership of persisted blobs.
//! Retry cleanup can delete an earlier ingest's payload and sidecar. Recording
//! writers alone cannot detect overwrites or lost ownership through Box.
//! A cancelled delete could finish after a subsequent worker reuses a fresh object.

use super::queue::{QueueState, SharedQueue};
use super::{
    BlobEntry, BlobWriter, EnqueueResult, MetadataSink, NoopMetadataSink, PersistRequest,
    PersistedRequest, PersistenceConfig, PersistenceProducer, PersistenceRuntime, PersistenceStats,
};
use crate::BlobRole;
use crate::error::{PersistError, PersistResult};
use crate::writer::{BoxFuture, ObjectStoreBlobWriter};
use std::collections::VecDeque;
use std::io::ErrorKind;
use std::sync::{Arc, Mutex};
use tempfile::tempdir;
use tokio::sync::Semaphore;
use tokio::sync::oneshot;
use tokio::time::Duration;
use url::Url;

#[derive(Debug, Default)]
struct RecordingWriter {
    deletes: Arc<Mutex<Vec<String>>>,
    writes: Arc<Mutex<Vec<String>>>,
}

impl BlobWriter for RecordingWriter {
    fn write<'a>(
        &'a self,
        entry: &'a BlobEntry,
    ) -> BoxFuture<'a, PersistResult<crate::writer::StoredBlob>> {
        let writes = Arc::clone(&self.writes);
        Box::pin(async move {
            writes
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(entry.relative_path.clone());
            Ok(crate::writer::StoredBlob {
                role: entry.role,
                location: entry.relative_path.clone(),
                size_bytes: entry.bytes.len(),
                content_type: entry.content_type.clone(),
            })
        })
    }

    fn delete<'a>(
        &'a self,
        blob: &'a crate::writer::StoredBlob,
    ) -> BoxFuture<'a, PersistResult<()>> {
        let deletes = Arc::clone(&self.deletes);
        Box::pin(async move {
            deletes
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(blob.location.clone());
            Ok(())
        })
    }
}

#[derive(Debug, Default)]
struct RecordingSink {
    persisted: Arc<Mutex<Vec<String>>>,
}

impl MetadataSink<String> for RecordingSink {
    fn persist<'a>(
        &'a self,
        request: PersistedRequest<String>,
    ) -> BoxFuture<'a, PersistResult<()>> {
        let persisted = Arc::clone(&self.persisted);
        Box::pin(async move {
            persisted
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(request.request_key);
            Ok(())
        })
    }
}

#[derive(Debug, Default)]
struct FailingWriter;

impl BlobWriter for FailingWriter {
    fn write<'a>(
        &'a self,
        _entry: &'a BlobEntry,
    ) -> BoxFuture<'a, PersistResult<crate::writer::StoredBlob>> {
        Box::pin(async { Err(PersistError::Io(std::io::Error::other("boom"))) })
    }

    fn delete<'a>(
        &'a self,
        _blob: &'a crate::writer::StoredBlob,
    ) -> BoxFuture<'a, PersistResult<()>> {
        Box::pin(async { Ok(()) })
    }
}

#[derive(Debug, Default)]
struct FailingSink;

impl MetadataSink<String> for FailingSink {
    fn persist<'a>(
        &'a self,
        _request: PersistedRequest<String>,
    ) -> BoxFuture<'a, PersistResult<()>> {
        Box::pin(async { Err(PersistError::InvalidRequest("sink failed".to_string())) })
    }
}

#[derive(Debug)]
struct TransientWriter {
    attempts: Arc<Mutex<u32>>,
    notify_success: Arc<Mutex<Option<oneshot::Sender<()>>>>,
}

impl TransientWriter {
    fn new(notify_success: oneshot::Sender<()>) -> Self {
        Self {
            attempts: Arc::new(Mutex::new(0)),
            notify_success: Arc::new(Mutex::new(Some(notify_success))),
        }
    }
}

impl BlobWriter for TransientWriter {
    fn write<'a>(
        &'a self,
        entry: &'a BlobEntry,
    ) -> BoxFuture<'a, PersistResult<crate::writer::StoredBlob>> {
        let attempts = Arc::clone(&self.attempts);
        let notify_success = Arc::clone(&self.notify_success);
        Box::pin(async move {
            let mut count = attempts
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *count += 1;
            if *count == 1 {
                return Err(PersistError::Io(std::io::Error::from(
                    ErrorKind::StorageFull,
                )));
            }
            drop(count);

            if let Some(sender) = notify_success
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .take()
            {
                let _ = sender.send(());
            }

            Ok(crate::writer::StoredBlob {
                role: entry.role,
                location: entry.relative_path.clone(),
                size_bytes: entry.bytes.len(),
                content_type: entry.content_type.clone(),
            })
        })
    }

    fn delete<'a>(
        &'a self,
        _blob: &'a crate::writer::StoredBlob,
    ) -> BoxFuture<'a, PersistResult<()>> {
        Box::pin(async { Ok(()) })
    }
}

#[derive(Debug)]
struct FlakySink {
    attempts: Arc<Mutex<u32>>,
    persisted: Arc<Mutex<Vec<String>>>,
    notify_success: Arc<Mutex<Option<oneshot::Sender<()>>>>,
}

impl FlakySink {
    fn new(notify_success: oneshot::Sender<()>) -> Self {
        Self {
            attempts: Arc::new(Mutex::new(0)),
            persisted: Arc::new(Mutex::new(Vec::new())),
            notify_success: Arc::new(Mutex::new(Some(notify_success))),
        }
    }
}

impl MetadataSink<String> for FlakySink {
    fn persist<'a>(
        &'a self,
        request: PersistedRequest<String>,
    ) -> BoxFuture<'a, PersistResult<()>> {
        let attempts = Arc::clone(&self.attempts);
        let persisted = Arc::clone(&self.persisted);
        let notify_success = Arc::clone(&self.notify_success);
        Box::pin(async move {
            let mut count = attempts
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *count += 1;
            if *count == 1 {
                return Err(PersistError::Sqlx(sqlx::Error::PoolTimedOut));
            }
            drop(count);

            persisted
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(request.request_key);
            if let Some(sender) = notify_success
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .take()
            {
                let _ = sender.send(());
            }
            Ok(())
        })
    }
}

#[derive(Debug)]
struct BlockingWriter {
    writes: Arc<Mutex<Vec<String>>>,
    deletes: Arc<Mutex<Vec<String>>>,
    started: Arc<Mutex<Option<oneshot::Sender<()>>>>,
    release: Arc<Mutex<Option<oneshot::Receiver<()>>>>,
}

impl BlockingWriter {
    fn new(started: oneshot::Sender<()>, release: oneshot::Receiver<()>) -> Self {
        Self {
            writes: Arc::new(Mutex::new(Vec::new())),
            deletes: Arc::new(Mutex::new(Vec::new())),
            started: Arc::new(Mutex::new(Some(started))),
            release: Arc::new(Mutex::new(Some(release))),
        }
    }
}

impl BlobWriter for BlockingWriter {
    fn write<'a>(
        &'a self,
        entry: &'a BlobEntry,
    ) -> BoxFuture<'a, PersistResult<crate::writer::StoredBlob>> {
        let writes = Arc::clone(&self.writes);
        let started = Arc::clone(&self.started);
        let release = Arc::clone(&self.release);
        Box::pin(async move {
            writes
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(entry.relative_path.clone());

            if let Some(sender) = started
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .take()
            {
                let _ = sender.send(());
            }

            let receiver = release
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .take();
            if let Some(receiver) = receiver {
                let _ = receiver.await;
            }

            Ok(crate::writer::StoredBlob {
                role: entry.role,
                location: entry.relative_path.clone(),
                size_bytes: entry.bytes.len(),
                content_type: entry.content_type.clone(),
            })
        })
    }

    fn delete<'a>(
        &'a self,
        blob: &'a crate::writer::StoredBlob,
    ) -> BoxFuture<'a, PersistResult<()>> {
        let deletes = Arc::clone(&self.deletes);
        Box::pin(async move {
            deletes
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(blob.location.clone());
            Ok(())
        })
    }
}

#[derive(Debug, Default)]
struct PartialRetryableWriter {
    deletes: Arc<Mutex<Vec<String>>>,
}

impl BlobWriter for PartialRetryableWriter {
    fn write<'a>(
        &'a self,
        entry: &'a BlobEntry,
    ) -> BoxFuture<'a, PersistResult<crate::writer::StoredBlob>> {
        Box::pin(async move {
            if entry.role == BlobRole::MetadataSidecar {
                return Err(PersistError::object_store(
                    "put_object",
                    true,
                    "sidecar unavailable",
                ));
            }

            Ok(crate::writer::StoredBlob {
                role: entry.role,
                location: entry.relative_path.clone(),
                size_bytes: entry.bytes.len(),
                content_type: entry.content_type.clone(),
            })
        })
    }

    fn delete<'a>(
        &'a self,
        blob: &'a crate::writer::StoredBlob,
    ) -> BoxFuture<'a, PersistResult<()>> {
        let deletes = Arc::clone(&self.deletes);
        Box::pin(async move {
            deletes
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(blob.location.clone());
            Ok(())
        })
    }
}

#[derive(Debug, Default)]
struct RetryableFailingSink;

impl MetadataSink<String> for RetryableFailingSink {
    fn persist<'a>(
        &'a self,
        _request: PersistedRequest<String>,
    ) -> BoxFuture<'a, PersistResult<()>> {
        Box::pin(async { Err(PersistError::Sqlx(sqlx::Error::PoolTimedOut)) })
    }

    fn backend_name(&self) -> &'static str {
        "database"
    }

    fn target_description(&self) -> Option<String> {
        Some("127.0.0.1/emwin".to_string())
    }
}

struct DrainDeadlineSink {
    blocked_started: Arc<Mutex<Option<oneshot::Sender<()>>>>,
    blocked_release: Arc<Mutex<Option<oneshot::Receiver<()>>>>,
    persisted: Arc<Mutex<Vec<String>>>,
}

impl DrainDeadlineSink {
    fn new(blocked_started: oneshot::Sender<()>, blocked_release: oneshot::Receiver<()>) -> Self {
        Self {
            blocked_started: Arc::new(Mutex::new(Some(blocked_started))),
            blocked_release: Arc::new(Mutex::new(Some(blocked_release))),
            persisted: Arc::new(Mutex::new(Vec::new())),
        }
    }
}

impl MetadataSink<String> for DrainDeadlineSink {
    fn persist<'a>(
        &'a self,
        request: PersistedRequest<String>,
    ) -> BoxFuture<'a, PersistResult<()>> {
        let blocked_started = Arc::clone(&self.blocked_started);
        let blocked_release = Arc::clone(&self.blocked_release);
        let persisted = Arc::clone(&self.persisted);
        Box::pin(async move {
            if request.request_key == "stale" {
                return Err(PersistError::Sqlx(sqlx::Error::PoolTimedOut));
            }
            if let Some(sender) = blocked_started
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .take()
            {
                let _ = sender.send(());
            }
            let receiver = blocked_release
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .take();
            if let Some(receiver) = receiver {
                let _ = receiver.await;
            }
            persisted
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(request.request_key);
            Ok(())
        })
    }
}

fn request(name: &str) -> PersistRequest<String> {
    PersistRequest {
        request_key: name.to_string(),
        metadata: name.to_string(),
        blobs: vec![BlobEntry::new(
            BlobRole::Payload,
            name,
            name.as_bytes().to_vec(),
            Some("text/plain"),
        )],
    }
}

async fn wait_for_stats<M, F>(runtime: &PersistenceRuntime<M>, predicate: F)
where
    M: Clone + Send + 'static,
    F: Fn(&PersistenceStats) -> bool,
{
    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            let stats = runtime.stats_snapshot();
            if predicate(&stats) {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("runtime should reach expected stats");
}

async fn wait_until_closed<M>(producer: &PersistenceProducer<M>) {
    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            let closed = producer
                .shared
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .closed;
            if closed {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("shutdown should seal producer admission");
}

#[test]
fn stats_snapshot_reports_live_queue_state() {
    let producer = PersistenceProducer {
        shared: Arc::new(SharedQueue {
            state: Mutex::new(QueueState {
                pending: VecDeque::from([request("queued")]),
                closed: false,
                stats: PersistenceStats {
                    queue_len: 0,
                    queue_capacity: 0,
                    enqueued_total: 4,
                    evicted_total: 1,
                    persisted_total: 2,
                    failed_total: 1,
                    retry_exhausted_total: 0,
                    stale_dropped_total: 0,
                    ..Default::default()
                },
            }),
            available: Semaphore::new(0),
            capacity: 8,
        }),
    };

    assert_eq!(
        producer.stats_snapshot(),
        PersistenceStats {
            queue_len: 1,
            queue_capacity: 8,
            enqueued_total: 4,
            evicted_total: 1,
            persisted_total: 2,
            failed_total: 1,
            retry_exhausted_total: 0,
            stale_dropped_total: 0,
            ..Default::default()
        }
    );
}

#[tokio::test]
async fn queue_evicts_oldest_request_when_full() {
    let writer = RecordingWriter::default();
    let writes = Arc::clone(&writer.writes);
    let sink = RecordingSink::default();
    let persisted = Arc::clone(&sink.persisted);
    let runtime = PersistenceRuntime::spawn(PersistenceConfig::new(2), writer, sink);
    let producer = runtime.producer();

    assert_eq!(
        producer.enqueue(request("one")),
        EnqueueResult {
            accepted: true,
            evicted_oldest_key: None,
            queue_len: 1,
        }
    );
    assert_eq!(
        producer.enqueue(request("two")),
        EnqueueResult {
            accepted: true,
            evicted_oldest_key: None,
            queue_len: 2,
        }
    );
    let result = producer.enqueue(request("three"));
    assert_eq!(result.evicted_oldest_key.as_deref(), Some("one"));

    wait_for_stats(&runtime, |stats| stats.persisted_total == 2).await;

    let stats = runtime.shutdown().await.expect("shutdown should succeed");
    assert_eq!(stats.queue_len, 0);
    assert_eq!(stats.queue_capacity, 2);
    assert_eq!(stats.evicted_total, 1);
    assert_eq!(stats.persisted_total, 2);
    assert_eq!(
        writes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_slice(),
        &["two", "three"]
    );
    assert_eq!(
        persisted
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_slice(),
        &["two", "three"]
    );
}

#[tokio::test]
async fn lost_commit_is_unconfirmed_and_not_retried() {
    struct Lost;
    impl MetadataSink<String> for Lost {
        fn persist<'a>(&'a self, _: PersistedRequest<String>) -> BoxFuture<'a, PersistResult<()>> {
            Box::pin(async {
                Err(PersistError::from_commit(sqlx::Error::Io(
                    std::io::ErrorKind::BrokenPipe.into(),
                )))
            })
        }
    }
    let runtime =
        PersistenceRuntime::spawn(PersistenceConfig::new(1), RecordingWriter::default(), Lost);
    assert!(runtime.producer().enqueue(request("unknown")).accepted);
    let stats = runtime.shutdown().await.unwrap();
    assert_eq!(
        (
            stats.failed_total,
            stats.unconfirmed_commit_total,
            stats.retry_exhausted_total
        ),
        (1, 1, 0)
    );
    assert!(stats.last_persisted_at.is_none());
}

#[tokio::test]
async fn writer_failure_does_not_persist_metadata() {
    let sink = RecordingSink::default();
    let persisted = Arc::clone(&sink.persisted);
    let runtime = PersistenceRuntime::spawn(PersistenceConfig::new(4), FailingWriter, sink);
    let producer = runtime.producer();

    let result = producer.enqueue(request("broken"));
    assert!(result.accepted);

    wait_for_stats(&runtime, |stats| stats.failed_total == 1).await;

    let stats = runtime.shutdown().await.expect("shutdown should succeed");
    assert_eq!(stats.queue_len, 0);
    assert_eq!(stats.failed_total, 1);
    assert!(
        persisted
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .is_empty()
    );
}

#[tokio::test]
async fn sink_failure_keeps_written_blobs() {
    let writer = RecordingWriter::default();
    let deletes = Arc::clone(&writer.deletes);
    let runtime = PersistenceRuntime::spawn(PersistenceConfig::new(4), writer, FailingSink);
    let producer = runtime.producer();

    let result = producer.enqueue(request("broken"));
    assert!(result.accepted);

    wait_for_stats(&runtime, |stats| stats.failed_total == 1).await;

    let stats = runtime.shutdown().await.expect("shutdown should succeed");
    assert_eq!(stats.queue_len, 0);
    assert_eq!(stats.failed_total, 1);
    assert!(
        deletes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .is_empty()
    );
}

#[tokio::test]
async fn filesystem_writer_keeps_blobs_when_sink_fails() {
    let temp = tempdir().expect("tempdir should succeed");
    let runtime = PersistenceRuntime::spawn(
        PersistenceConfig::new(4),
        ObjectStoreBlobWriter::new(
            Url::from_directory_path(temp.path()).expect("directory url should build"),
        )
        .expect("writer should build"),
        FailingSink,
    );
    let producer = runtime.producer();

    let result = producer.enqueue(PersistRequest {
        request_key: "product".to_string(),
        metadata: "product".to_string(),
        blobs: vec![
            BlobEntry::new(
                BlobRole::Payload,
                "nested/product.txt",
                b"payload".to_vec(),
                Some("text/plain"),
            ),
            BlobEntry::new(
                BlobRole::MetadataSidecar,
                "nested/product.JSON",
                br#"{"ok":true}"#.to_vec(),
                Some("application/json"),
            ),
        ],
    });
    assert!(result.accepted);

    wait_for_stats(&runtime, |stats| stats.failed_total == 1).await;

    let stats = runtime.shutdown().await.expect("shutdown should succeed");
    assert_eq!(stats.queue_len, 0);
    assert_eq!(stats.failed_total, 1);
    assert_eq!(
        std::fs::read_to_string(temp.path().join("nested/product.txt"))
            .expect("payload should exist"),
        "payload"
    );
    assert_eq!(
        std::fs::read_to_string(temp.path().join("nested/product.JSON"))
            .expect("metadata should exist"),
        "{\"ok\":true}"
    );
}

#[tokio::test]
async fn filesystem_writer_persists_blobs() {
    let temp = tempdir().expect("tempdir should succeed");
    let runtime = PersistenceRuntime::spawn(
        PersistenceConfig::new(4),
        ObjectStoreBlobWriter::new(
            Url::from_directory_path(temp.path()).expect("directory url should build"),
        )
        .expect("writer should build"),
        NoopMetadataSink,
    );
    let producer = runtime.producer();

    let result = producer.enqueue(PersistRequest {
        request_key: "product".to_string(),
        metadata: (),
        blobs: vec![
            BlobEntry::new(
                BlobRole::Payload,
                "nested/product.txt",
                b"payload".to_vec(),
                Some("text/plain"),
            ),
            BlobEntry::new(
                BlobRole::MetadataSidecar,
                "nested/product.JSON",
                br#"{"ok":true}"#.to_vec(),
                Some("application/json"),
            ),
        ],
    });
    assert!(result.accepted);

    wait_for_stats(&runtime, |stats| stats.persisted_total == 1).await;

    let stats = runtime.shutdown().await.expect("shutdown should succeed");
    assert_eq!(stats.queue_len, 0);
    assert_eq!(stats.persisted_total, 1);
    assert_eq!(
        std::fs::read_to_string(temp.path().join("nested/product.txt"))
            .expect("payload should exist"),
        "payload"
    );
    assert_eq!(
        std::fs::read_to_string(temp.path().join("nested/product.JSON"))
            .expect("metadata should exist"),
        "{\"ok\":true}"
    );
}

#[tokio::test]
async fn retryable_writer_failure_recovers_without_dropping_request() {
    let (success_tx, success_rx) = oneshot::channel();
    let writer = TransientWriter::new(success_tx);
    let attempts = Arc::clone(&writer.attempts);
    let sink = RecordingSink::default();
    let persisted = Arc::clone(&sink.persisted);
    let config = PersistenceConfig::new(4)
        .with_retry_delays(Duration::from_millis(5), Duration::from_millis(5))
        .with_failure_log_cooldown(Duration::from_millis(1));
    let runtime = PersistenceRuntime::spawn(config, writer, sink);
    let producer = runtime.producer();

    assert!(producer.enqueue(request("retry-writer")).accepted);
    success_rx.await.expect("writer should recover");

    let stats = runtime.shutdown().await.expect("shutdown should succeed");
    assert_eq!(stats.failed_total, 0);
    assert_eq!(stats.persisted_total, 1);
    assert_eq!(
        *attempts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()),
        2
    );
    assert_eq!(
        persisted
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_slice(),
        &["retry-writer"]
    );
}

#[tokio::test]
async fn retryable_sink_failure_reuses_written_blobs_until_recovered() {
    let writer = RecordingWriter::default();
    let writes = Arc::clone(&writer.writes);
    let (success_tx, success_rx) = oneshot::channel();
    let sink = FlakySink::new(success_tx);
    let persisted = Arc::clone(&sink.persisted);
    let attempts = Arc::clone(&sink.attempts);
    let config = PersistenceConfig::new(4)
        .with_retry_delays(Duration::from_millis(5), Duration::from_millis(5))
        .with_failure_log_cooldown(Duration::from_millis(1));
    let runtime = PersistenceRuntime::spawn(config, writer, sink);
    let producer = runtime.producer();

    assert!(producer.enqueue(request("retry-sink")).accepted);
    success_rx.await.expect("sink should recover");

    let stats = runtime.shutdown().await.expect("shutdown should succeed");
    assert_eq!(stats.failed_total, 0);
    assert_eq!(stats.persisted_total, 1);
    assert_eq!(
        *attempts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()),
        2
    );
    assert_eq!(
        writes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_slice(),
        &["retry-sink"]
    );
    assert_eq!(
        persisted
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_slice(),
        &["retry-sink"]
    );
}

#[tokio::test]
async fn retryable_sink_exhaustion_drops_stale_request_and_cleans_blobs() {
    let writer = RecordingWriter::default();
    let deletes = Arc::clone(&writer.deletes);
    let config = PersistenceConfig::new(4)
        .with_retry_delays(Duration::from_millis(1), Duration::from_millis(1))
        .with_retry_max_attempts(2)
        .with_failure_log_cooldown(Duration::from_millis(1));
    let runtime = PersistenceRuntime::spawn(config, writer, RetryableFailingSink);
    let producer = runtime.producer();

    assert!(producer.enqueue(request("retry-exhausted")).accepted);
    wait_for_stats(&runtime, |stats| stats.stale_dropped_total == 1).await;

    let stats = runtime.shutdown().await.expect("shutdown should succeed");
    assert_eq!(stats.failed_total, 0);
    assert_eq!(stats.retry_exhausted_total, 1);
    assert_eq!(stats.stale_dropped_total, 1);
    assert_eq!(
        deletes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_slice(),
        &["retry-exhausted"]
    );
}

#[tokio::test]
async fn boxed_writer_preserves_archived_blobs_on_retry_exhaustion_and_conflict() {
    struct Sink(tokio::sync::mpsc::UnboundedSender<PersistedRequest<String>>);

    impl MetadataSink<String> for Sink {
        fn persist<'a>(
            &'a self,
            request: PersistedRequest<String>,
        ) -> BoxFuture<'a, PersistResult<()>> {
            Box::pin(async move {
                let retry = request.request_key == "repeat";
                self.0.send(request).expect("record metadata attempt");
                if retry {
                    return Err(PersistError::Sqlx(sqlx::Error::PoolTimedOut));
                }
                Ok(())
            })
        }
    }

    let temp = tempdir().expect("create archive");
    let root = Url::from_directory_path(temp.path()).expect("build directory URL");
    let writer: Box<dyn BlobWriter> =
        Box::new(ObjectStoreBlobWriter::new(root).expect("build writer"));
    let config = PersistenceConfig::new(4)
        .with_retry_delays(Duration::ZERO, Duration::ZERO)
        .with_retry_max_attempts(2);
    let (tx, mut attempts) = tokio::sync::mpsc::unbounded_channel();
    let runtime = PersistenceRuntime::spawn(config, writer, Sink(tx));
    let producer = runtime.producer();
    let mut original = request("product");
    original.blobs.push(BlobEntry::new(
        BlobRole::MetadataSidecar,
        "product.JSON",
        b"{}".to_vec(),
        Some("application/json"),
    ));
    let mut repeat = original.clone();
    repeat.request_key = "repeat".to_string();
    repeat.blobs.extend(request("fresh").blobs);
    let mut conflict = original.clone();
    conflict.request_key = "conflict".to_string();
    conflict.blobs[1].bytes = b"[]".to_vec();
    for job in [original, conflict, repeat, request("done")] {
        assert!(producer.enqueue(job).accepted);
    }

    // The last request reaches the sink only after both earlier failures finish.
    for key in ["product", "repeat", "repeat", "done"] {
        let attempt = tokio::time::timeout(Duration::from_secs(1), attempts.recv())
            .await
            .expect("worker reached the sink")
            .expect("receive attempt");
        assert_eq!(attempt.request_key, key);
        if key == "repeat" {
            assert_eq!(attempt.blobs.len(), 3);
            assert!(attempt.blobs[2].location.ends_with("/fresh"));
        }
    }
    let stats = runtime.shutdown().await.expect("stop worker");
    assert_eq!(
        std::fs::read(temp.path().join("product")).expect("read payload"),
        b"product"
    );
    assert_eq!(
        std::fs::read(temp.path().join("product.JSON")).expect("read sidecar"),
        b"{}"
    );
    // Even a newly created archive object can be reused before a cancelled delete finishes.
    assert_eq!(
        std::fs::read(temp.path().join("fresh")).expect("read fresh object"),
        b"fresh"
    );
    assert_eq!(stats.retry_exhausted_total, 1);
    assert_eq!(stats.failed_total, 1);
}

#[tokio::test]
async fn retryable_blob_exhaustion_cleans_partial_writes() {
    let writer = PartialRetryableWriter::default();
    let deletes = Arc::clone(&writer.deletes);
    let config = PersistenceConfig::new(4)
        .with_retry_delays(Duration::from_millis(1), Duration::from_millis(1))
        .with_retry_max_attempts(2)
        .with_failure_log_cooldown(Duration::from_millis(1));
    let runtime = PersistenceRuntime::spawn(config, writer, NoopMetadataSink);
    let producer = runtime.producer();

    assert!(
        producer
            .enqueue(PersistRequest {
                request_key: "partial-retry-exhausted".to_string(),
                metadata: "partial-retry-exhausted".to_string(),
                blobs: vec![
                    BlobEntry::new(
                        BlobRole::Payload,
                        "partial-payload",
                        b"payload".to_vec(),
                        Some("text/plain"),
                    ),
                    BlobEntry::new(
                        BlobRole::MetadataSidecar,
                        "partial-sidecar",
                        br#"{"ok":true}"#.to_vec(),
                        Some("application/json"),
                    ),
                ],
            })
            .accepted
    );
    wait_for_stats(&runtime, |stats| stats.stale_dropped_total == 1).await;

    let stats = runtime.shutdown().await.expect("shutdown should succeed");
    assert_eq!(stats.failed_total, 0);
    assert_eq!(stats.retry_exhausted_total, 1);
    assert_eq!(stats.stale_dropped_total, 1);
    assert_eq!(
        deletes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_slice(),
        &["partial-payload"]
    );
}

#[tokio::test]
async fn shutdown_drains_queued_requests_in_fifo_order_and_seals_admission() {
    let (started_tx, started_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    let writer = BlockingWriter::new(started_tx, release_rx);
    let writes = Arc::clone(&writer.writes);
    let sink = RecordingSink::default();
    let persisted = Arc::clone(&sink.persisted);
    let runtime = PersistenceRuntime::spawn(PersistenceConfig::new(4), writer, sink);
    let producer = runtime.producer();

    assert!(producer.enqueue(request("one")).accepted);
    started_rx.await.expect("first write should start");
    assert!(producer.enqueue(request("two")).accepted);
    assert!(producer.enqueue(request("three")).accepted);

    let shutdown_task = tokio::spawn(async move { runtime.shutdown().await });
    wait_until_closed(&producer).await;
    assert_eq!(
        producer.enqueue(request("late")),
        EnqueueResult {
            accepted: false,
            evicted_oldest_key: None,
            queue_len: 2,
        }
    );
    let _ = release_tx.send(());

    let stats = shutdown_task
        .await
        .expect("shutdown task should join")
        .expect("shutdown should succeed");
    assert_eq!(stats.queue_len, 0);
    assert_eq!(stats.persisted_total, 3);
    assert_eq!(stats.failed_total, 0);
    assert_eq!(stats.rejected_total, 1);
    assert_eq!(stats.evicted_total, 0);
    assert_eq!(
        writes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_slice(),
        &["one", "two", "three"]
    );
    assert_eq!(
        persisted
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_slice(),
        &["one", "two", "three"]
    );
}

#[tokio::test(start_paused = true)]
async fn shutdown_retries_during_drain_before_exiting() {
    let (success_tx, _) = oneshot::channel();
    let writer = TransientWriter::new(success_tx);
    let attempts = Arc::clone(&writer.attempts);
    let sink = RecordingSink::default();
    let persisted = Arc::clone(&sink.persisted);
    let config = PersistenceConfig::new(4)
        .with_retry_delays(Duration::from_secs(1), Duration::from_secs(1))
        .with_retry_max_attempts(3)
        .with_failure_log_cooldown(Duration::from_millis(1));
    let runtime = PersistenceRuntime::spawn(config, writer, sink);
    let producer = runtime.producer();
    assert!(producer.enqueue(request("retry-during-drain")).accepted);

    let stats = runtime
        .shutdown()
        .await
        .expect("drain should retry and persist accepted work");
    assert_eq!(stats.persisted_total, 1);
    assert_eq!(stats.failed_total, 0);
    assert_eq!(stats.stale_dropped_total, 0);
    assert_eq!(
        *attempts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()),
        2
    );
    assert_eq!(
        persisted
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_slice(),
        &["retry-during-drain"]
    );
}

#[tokio::test(start_paused = true)]
async fn shutdown_timeout_counts_pending_and_uncertain_requests_separately() {
    let (started_tx, started_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    let writer = BlockingWriter::new(started_tx, release_rx);
    let deletes = Arc::clone(&writer.deletes);
    let sink = RecordingSink::default();
    let persisted = Arc::clone(&sink.persisted);
    let runtime = PersistenceRuntime::spawn(PersistenceConfig::new(4), writer, sink);
    let producer = runtime.producer();

    assert!(producer.enqueue(request("one")).accepted);
    started_rx.await.expect("first write should start");
    assert!(producer.enqueue(request("two")).accepted);
    assert!(producer.enqueue(request("three")).accepted);

    let result = runtime
        .shutdown_with_timeout(Duration::from_secs(1))
        .await
        .expect_err("blocked write must hit the shutdown deadline");
    match &result {
        PersistError::ShutdownTimeout { pending, in_flight } => {
            assert_eq!(*pending, 2);
            assert_eq!(*in_flight, 1);
        }
        other => panic!("unexpected shutdown error: {other}"),
    }
    assert!(!result.is_retryable());
    assert_eq!(result.failure_class(), "shutdown_timeout");
    // The aborted worker drops the blocked write future instead of leaving a detached task.
    assert!(release_tx.is_closed());
    assert!(
        deletes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .is_empty()
    );
    assert!(
        persisted
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .is_empty()
    );
    assert_eq!(producer.stats_snapshot().queue_len, 0);
}

#[tokio::test(start_paused = true)]
async fn shutdown_timeout_excludes_evicted_and_stale_requests_from_uncertain_count() {
    let (blocked_tx, blocked_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    let writer = RecordingWriter::default();
    let writes = Arc::clone(&writer.writes);
    let deletes = Arc::clone(&writer.deletes);
    let sink = DrainDeadlineSink::new(blocked_tx, release_rx);
    let persisted = Arc::clone(&sink.persisted);
    let config = PersistenceConfig::new(1)
        .with_retry_delays(Duration::ZERO, Duration::ZERO)
        .with_retry_max_attempts(1)
        .with_failure_log_cooldown(Duration::from_millis(1));
    let runtime = PersistenceRuntime::spawn(config, writer, sink);
    let producer = runtime.producer();

    assert!(producer.enqueue(request("stale")).accepted);
    wait_for_stats(&runtime, |stats| stats.stale_dropped_total == 1).await;
    assert!(producer.enqueue(request("blocked")).accepted);
    blocked_rx
        .await
        .expect("blocked metadata write should start");
    assert!(producer.enqueue(request("pending")).accepted);
    let evicted = producer.enqueue(request("evict-me"));
    assert_eq!(evicted.evicted_oldest_key.as_deref(), Some("pending"));
    assert!(evicted.accepted);

    let result = runtime
        .shutdown_with_timeout(Duration::from_secs(1))
        .await
        .expect_err("blocked metadata write must hit the shutdown deadline");
    match &result {
        PersistError::ShutdownTimeout { pending, in_flight } => {
            assert_eq!(*pending, 1);
            assert_eq!(*in_flight, 1);
        }
        other => panic!("unexpected shutdown error: {other}"),
    }
    let stats = producer.stats_snapshot();
    assert_eq!(stats.evicted_total, 1);
    assert_eq!(stats.retry_exhausted_total, 1);
    assert_eq!(stats.stale_dropped_total, 1);
    // Only retry-exhausted cleanup deletes blobs; uncertain writes keep their objects.
    assert_eq!(
        deletes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_slice(),
        &["stale"]
    );
    assert_eq!(
        writes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_slice(),
        &["stale", "blocked"]
    );
    assert!(release_tx.is_closed());
    assert!(
        persisted
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .is_empty()
    );
}
