//! Bounded product processing between receiver ingest and live publication.
//!
//! Receiver tasks enqueue completed products here without doing archive decompression, metadata
//! projection, JSON sidecar generation, CRC calculation, or retained-cache updates on the ingest
//! event loop. When the bounded queue is full, the oldest queued product is evicted so newer live
//! data remains fresh.

use crate::archive_postprocess::post_process_archive;
use crate::error::{LiveError, LiveResult};
use crate::events::publish;
use crate::file_pipeline::{build_completed_file_metadata, build_persist_request};
use crate::persistence::FilePersistenceProducer;
use crate::shared::lock_unpoisoned;
use crate::types::{AppState, LiveEventKind};
use bytes::Bytes;
use emwin_db::PersistRequest;
use emwin_protocol::ingest::ProductOrigin;
use emwin_service::{CompletedFileMetadata, ProcessingStats};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;
use tokio::sync::{Semaphore, watch};
use tokio::task::JoinHandle;

#[derive(Debug)]
pub(crate) struct ProductProcessorRuntime {
    producer: ProductProcessorProducer,
    task: JoinHandle<LiveResult<()>>,
}

#[derive(Debug, Clone)]
pub(crate) struct ProductProcessorProducer {
    shared: Arc<SharedProductQueue>,
}

#[derive(Debug)]
struct SharedProductQueue {
    state: Mutex<ProductQueueState>,
    available: Semaphore,
    capacity: usize,
    enqueued_total: AtomicU64,
    evicted_total: AtomicU64,
    completed_total: AtomicU64,
    failed_total: AtomicU64,
}

#[derive(Debug)]
struct ProductQueueState {
    pending: VecDeque<ProductWorkItem>,
    /// Last successful completion, never an admission.
    last_processed_at: Option<std::time::Instant>,
    /// Admissions refused during shutdown.
    rejected_total: u64,
    closed: bool,
}

/// A cheap shared payload and its original source identity.
#[derive(Debug, Clone)]
pub(crate) struct ProductWorkItem {
    filename: String,
    data: Bytes,
    source_timestamp_utc: SystemTime,
    origin: ProductOrigin,
}

#[derive(Debug)]
struct ProcessedProduct {
    filename: String,
    data: Bytes,
    metadata: CompletedFileMetadata,
    persist_request: Option<PersistRequest<CompletedFileMetadata>>,
}

#[derive(Debug)]
pub(crate) struct ProductEnqueueResult {
    pub(crate) accepted: bool,
    /// Original request discarded on overflow or rejection.
    pub(crate) discarded: Option<ProductWorkItem>,
}

impl ProductProcessorRuntime {
    pub(crate) fn spawn(
        producer: ProductProcessorProducer,
        state: Arc<AppState>,
        post_process_archives: bool,
        persistence: Option<FilePersistenceProducer>,
        shutdown_rx: watch::Receiver<bool>,
    ) -> Self {
        let task_producer = producer.clone();
        let task = tokio::spawn(async move {
            run_product_processor(
                task_producer,
                state,
                post_process_archives,
                persistence,
                shutdown_rx,
            )
            .await
        });
        Self { producer, task }
    }

    pub(crate) async fn shutdown(self) -> LiveResult<()> {
        self.producer.close();
        self.task.await.map_err(|err| {
            LiveError::runtime(format!("product processor task join failed: {err}"))
        })??;
        Ok(())
    }
}

impl ProductProcessorProducer {
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            shared: Arc::new(SharedProductQueue {
                state: Mutex::new(ProductQueueState {
                    pending: VecDeque::with_capacity(capacity.max(1)),
                    rejected_total: 0,
                    closed: false,
                    last_processed_at: None,
                }),
                available: Semaphore::new(0),
                capacity: capacity.max(1),
                enqueued_total: AtomicU64::new(0),
                evicted_total: AtomicU64::new(0),
                completed_total: AtomicU64::new(0),
                failed_total: AtomicU64::new(0),
            }),
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn stopped_for_tests(capacity: usize) -> Self {
        let producer = Self::new(capacity);
        producer.close();
        producer
    }

    pub(crate) fn enqueue(&self, item: ProductWorkItem) -> ProductEnqueueResult {
        let mut guard = lock_unpoisoned(&self.shared.state);
        if guard.closed {
            guard.rejected_total = guard.rejected_total.saturating_add(1);
            return ProductEnqueueResult {
                accepted: false,
                discarded: Some(item),
            };
        }

        // Return the discarded identity without copying queued payloads.
        let discarded = if guard.pending.len() == self.shared.capacity {
            self.shared.evicted_total.fetch_add(1, Ordering::Relaxed);
            guard.pending.pop_front()
        } else {
            self.shared.available.add_permits(1);
            None
        };

        self.shared.enqueued_total.fetch_add(1, Ordering::Relaxed);
        guard.pending.push_back(item);

        ProductEnqueueResult {
            accepted: true,
            discarded,
        }
    }

    pub(crate) fn stats_snapshot(&self) -> ProcessingStats {
        let guard = lock_unpoisoned(&self.shared.state);
        ProcessingStats {
            rejected_total: guard.rejected_total,
            queue_len: guard.pending.len(),
            queue_capacity: self.shared.capacity,
            enqueued_total: self.shared.enqueued_total.load(Ordering::Relaxed),
            evicted_total: self.shared.evicted_total.load(Ordering::Relaxed),
            completed_total: self.shared.completed_total.load(Ordering::Relaxed),
            failed_total: self.shared.failed_total.load(Ordering::Relaxed),
        }
    }

    fn close(&self) {
        let mut guard = lock_unpoisoned(&self.shared.state);
        if guard.closed {
            return;
        }
        guard.closed = true;
        self.shared.available.add_permits(1);
    }

    fn pop(&self) -> Option<ProductWorkItem> {
        lock_unpoisoned(&self.shared.state).pending.pop_front()
    }

    fn is_closed(&self) -> bool {
        let guard = lock_unpoisoned(&self.shared.state);
        guard.closed && guard.pending.is_empty()
    }

    /// Read progress without exposing monotonic time over the wire.
    pub(crate) fn last_processed_at(&self) -> Option<std::time::Instant> {
        lock_unpoisoned(&self.shared.state).last_processed_at
    }

    /// Record successful processing.
    fn note_completed(&self) {
        lock_unpoisoned(&self.shared.state).last_processed_at = Some(std::time::Instant::now());
        self.shared.completed_total.fetch_add(1, Ordering::Relaxed);
    }

    fn note_failed(&self) {
        self.shared.failed_total.fetch_add(1, Ordering::Relaxed);
    }
}

impl ProductWorkItem {
    /// Report source identity without recording bulletin contents.
    pub(crate) fn log_discard(&self, error: impl std::fmt::Display) {
        // Only Weather Wire supplies a message identifier.
        let message_id = match &self.origin {
            ProductOrigin::WxWire { message_id, .. } => Some(message_id.as_str()),
            _ => None,
        };
        tracing::warn!(filename=%self.filename,source_timestamp_utc=?self.source_timestamp_utc,message_id,error=%error,"product processing discarded product");
    }

    pub(crate) fn new(
        filename: String,
        data: Bytes,
        source_timestamp_utc: SystemTime,
        origin: ProductOrigin,
    ) -> Self {
        Self {
            filename,
            data,
            source_timestamp_utc,
            origin,
        }
    }
}

async fn run_product_processor(
    producer: ProductProcessorProducer,
    state: Arc<AppState>,
    post_process_archives: bool,
    persistence: Option<FilePersistenceProducer>,
    mut shutdown_rx: watch::Receiver<bool>,
) -> LiveResult<()> {
    loop {
        tokio::select! {
            _ = shutdown_rx.changed() => {
                producer.close();
            }
            permit = producer.shared.available.acquire() => {
                match permit {
                    Ok(permit) => permit.forget(),
                    Err(_) => break,
                }
            }
        }

        let Some(item) = producer.pop() else {
            if producer.is_closed() {
                break;
            }
            continue;
        };

        // Retain the original identity until the blocking job finishes.
        match process_product(item.clone(), post_process_archives, persistence.is_some()).await {
            Ok(processed) => {
                let completed_at = SystemTime::now();
                // Record derived quality before metadata moves into the retained cache.
                let quality = processed
                    .metadata
                    .product
                    .extraction_quality_with_source(&processed.data);
                {
                    let mut metrics = lock_unpoisoned(&state.extraction_metrics);
                    metrics.record(&quality);
                }
                let retained_meta = {
                    let mut guard = lock_unpoisoned(&state.retained_files);
                    guard.insert_processed(
                        processed.filename.clone(),
                        processed.data.clone(),
                        processed.metadata,
                        completed_at,
                    )
                };
                if let (Some(persistence), Some(request)) =
                    (&persistence, processed.persist_request)
                {
                    // Retain the key in case the producer is closed.
                    let request_key = request.request_key.clone();
                    let result = persistence.enqueue(request);
                    if let Some(evicted_oldest_key) = result.evicted_oldest_key {
                        tracing::warn!(
                            request_key = %evicted_oldest_key,
                            queue_len = result.queue_len,
                            "persistence queue evicted oldest request"
                        );
                    }
                    if !result.accepted {
                        tracing::warn!(%request_key, "persistence queue closed; discarded request");
                    }
                }
                publish(
                    &state,
                    LiveEventKind::ProductAvailable(Box::new(retained_meta)),
                );
                if !state.quiet {
                    tracing::info!(
                        "file complete name={} bytes={}",
                        processed.filename,
                        processed.data.len()
                    );
                }
                producer.note_completed();
            }
            Err(err) => {
                producer.note_failed();
                item.log_discard(err);
            }
        }
    }

    Ok(())
}

async fn process_product(
    item: ProductWorkItem,
    post_process_archives: bool,
    build_persistence_request: bool,
) -> LiveResult<ProcessedProduct> {
    tokio::task::spawn_blocking(move || {
        let delivered = post_process_archive(post_process_archives, &item.filename, &item.data)
            .map_err(|err| LiveError::runtime(err.to_string()))?;
        let timestamp_utc = item
            .source_timestamp_utc
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|duration| duration.as_secs())
            .unwrap_or(0);
        let metadata = build_completed_file_metadata(
            &delivered.filename,
            timestamp_utc,
            item.origin,
            &delivered.data,
        );
        let persist_request = if build_persistence_request {
            Some(build_persist_request(
                &delivered.filename,
                &delivered.data,
                metadata.clone(),
            )?)
        } else {
            None
        };

        Ok(ProcessedProduct {
            filename: delivered.filename,
            data: delivered.data,
            metadata,
            persist_request,
        })
    })
    .await
    .map_err(|err| LiveError::runtime(format!("product processing task failed: {err}")))?
}

#[cfg(test)]
mod tests {
    use super::{ProductProcessorProducer, ProductProcessorRuntime, ProductWorkItem};
    use crate::types::AppState;
    use bytes::Bytes;
    use emwin_protocol::ingest::ProductOrigin;
    use std::sync::Arc;
    use std::time::SystemTime;
    use tokio::sync::watch;

    #[test]
    fn product_queue_evicts_oldest_when_full() {
        let producer = ProductProcessorProducer::new(1);
        assert!(producer.enqueue(item("one")).accepted);
        let result = producer.enqueue(item("three"));

        assert_eq!(
            result.discarded.as_ref().map(|i| i.filename.as_str()),
            Some("one")
        );
        let stats = producer.stats_snapshot();
        assert_eq!(stats.queue_len, 1);
        assert_eq!(stats.enqueued_total, 2);
        assert_eq!(stats.evicted_total, 1);
        producer.close();
        let late = producer.enqueue(item("late"));
        assert!(!late.accepted);
        assert_eq!(late.discarded.unwrap().filename, "late");
        assert_eq!(producer.stats_snapshot().rejected_total, 1);
    }

    #[tokio::test]
    async fn corrupt_archive_is_counted_once() {
        let producer = ProductProcessorProducer::new(1);
        let state = AppState::new(None, producer.clone(), None, true, 16, 60);
        let (_tx, rx) = watch::channel(false);
        let runtime = ProductProcessorRuntime::spawn(producer.clone(), state, true, None, rx);
        assert!(producer.enqueue(text_item("broken.zip")).accepted);
        runtime.shutdown().await.unwrap();
        assert_eq!(producer.stats_snapshot().failed_total, 1);
    }

    #[tokio::test]
    async fn shutdown_drains_queued_products() {
        let producer = ProductProcessorProducer::new(4);
        let state = AppState::new(None, producer.clone(), None, true, 16, 60);
        let (_shutdown_tx, shutdown_rx) = watch::channel(false);
        let runtime = ProductProcessorRuntime::spawn(
            producer.clone(),
            Arc::clone(&state),
            false,
            None,
            shutdown_rx,
        );

        assert!(producer.enqueue(text_item("one.txt")).accepted);
        assert!(producer.enqueue(text_item("two.txt")).accepted);

        runtime.shutdown().await.expect("shutdown should succeed");

        let stats = producer.stats_snapshot();
        assert_eq!(stats.queue_len, 0);
        assert_eq!(stats.completed_total, 2);
        let retained = state
            .retained_files
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .list();
        assert_eq!(retained.len(), 2);
    }

    #[tokio::test]
    async fn shutdown_records_extraction_metrics_for_processed_products() {
        let producer = ProductProcessorProducer::new(4);
        let state = AppState::new(None, producer.clone(), None, true, 16, 60);
        let (_shutdown_tx, shutdown_rx) = watch::channel(false);
        let runtime = ProductProcessorRuntime::spawn(
            producer.clone(),
            Arc::clone(&state),
            false,
            None,
            shutdown_rx,
        );

        assert!(
            producer
                .enqueue(ProductWorkItem::new(
                    "SAGL31.TXT".to_string(),
                    Bytes::from_static(
                        b"000 \nSAGL31 BGGH 070200\nMETAR BGKK 070220Z AUTO VRB02KT 9999NDV OVC043/// M03/M08 Q0967=\n"
                    ),
                    SystemTime::UNIX_EPOCH,
                    ProductOrigin::Qbt,
                ))
                .accepted
        );
        assert!(
            producer
                .enqueue(ProductWorkItem::new(
                    "FLWCAE-1.txt".to_string(),
                    Bytes::from_static(include_bytes!(
                        "../../emwin-parser/tests/fixtures/products/generic/flood_warning/FLWCAE-1.txt"
                    )),
                    SystemTime::UNIX_EPOCH,
                    ProductOrigin::Qbt,
                ))
                .accepted
        );

        runtime.shutdown().await.expect("shutdown should succeed");

        let metrics = state
            .extraction_metrics
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        assert_eq!(metrics.totals.parsed, 1);
        assert_eq!(metrics.totals.partial, 1);
        assert_eq!(metrics.totals.expected_extraction_total, 2);
        assert_eq!(metrics.totals.required_geometry_total, 0);
        assert_eq!(metrics.totals.missing_required_geometry_total, 0);
        assert_eq!(metrics.families["metar_collective"].parsed, 1);
        assert_eq!(metrics.totals.metar_source_reports_total, 1);
        assert_eq!(
            metrics.families["metar_collective"].metar_matched_reports_total,
            1
        );
        assert_eq!(metrics.totals.metar_missing_reports_total, 0);
        assert_eq!(metrics.families["nws_text_product"].partial, 1);
    }

    fn item(filename: &str) -> ProductWorkItem {
        ProductWorkItem::new(
            filename.to_string(),
            Bytes::from_static(b"payload"),
            SystemTime::UNIX_EPOCH,
            ProductOrigin::Qbt,
        )
    }

    fn text_item(filename: &str) -> ProductWorkItem {
        ProductWorkItem::new(
            filename.to_string(),
            Bytes::from_static(b"000 \nFTUS42 KFFC 022320\nTAFPDK\nBody\n"),
            SystemTime::UNIX_EPOCH,
            ProductOrigin::Qbt,
        )
    }
}
