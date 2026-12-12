//! Assemble completed files from incoming QBT segments.

use crate::qbt_receiver::error::QbtReceiverError;
use crate::qbt_receiver::protocol::model::QbtSegment;
use bytes::Bytes;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Default maximum number of files being assembled concurrently.
const DEFAULT_MAX_INFLIGHT_FILES: usize = 256;

/// Default TTL for inflight file entries (in seconds).
const DEFAULT_INFLIGHT_TTL_SECS: u64 = 90;

/// Completed file emitted by the assembler.
#[derive(Debug, Clone)]
pub struct QbtCompletedFile {
    /// The filename of the completed file.
    pub filename: String,
    /// The complete file data.
    pub data: Bytes,
    /// Protocol timestamp from the /FD frame header (UTC).
    pub timestamp_utc: SystemTime,
}

/// Trait for assemblers that consume segments and emit completed files.
pub trait QbtSegmentAssembler {
    /// Pushes one segment into the assembler.
    fn push(&mut self, segment: QbtSegment) -> Result<Option<QbtCompletedFile>, QbtReceiverError>;

    /// Clears all in-progress and completed files.
    fn clear(&mut self);
}

/// File assembler that tracks in-flight products until all blocks arrive.
#[derive(Debug)]
pub struct QbtFileAssembler {
    /// Inflight files being assembled, keyed by file_key().
    by_key: HashMap<String, InflightFile>,
    /// Recently completed file keys (for duplicate suppression).
    completed_recent: VecDeque<String>,
    /// Set of completed file keys for fast lookup.
    completed_index: HashSet<String>,
    /// Maximum number of completed files to remember.
    duplicate_cache_size: usize,
    /// Maximum number of concurrent inflight files.
    max_inflight_files: usize,
    /// TTL for inflight file entries.
    inflight_ttl: Duration,
}

/// Inflight file being assembled from segments.
#[derive(Debug)]
struct InflightFile {
    /// Total number of blocks expected.
    total_blocks: u32,
    /// Received blocks keyed by block number.
    parts: BTreeMap<u32, QbtSegment>,
    /// Last time a segment was received for this file.
    last_seen: Instant,
}

/// Uses the ingest limit of 100 recently completed files.
impl Default for QbtFileAssembler {
    /// Applies the same inflight limits as the explicit constructor.
    fn default() -> Self {
        Self::new(100)
    }
}

impl QbtFileAssembler {
    /// Creates an assembler with default inflight limits and duplicate suppression.
    pub fn new(duplicate_cache_size: usize) -> Self {
        Self::with_limits(
            duplicate_cache_size,
            DEFAULT_MAX_INFLIGHT_FILES,
            Duration::from_secs(DEFAULT_INFLIGHT_TTL_SECS),
        )
    }

    /// Creates an assembler with explicit duplicate, capacity, and TTL limits.
    pub fn with_limits(
        duplicate_cache_size: usize,
        max_inflight_files: usize,
        inflight_ttl: Duration,
    ) -> Self {
        Self {
            by_key: HashMap::new(),
            completed_recent: VecDeque::new(),
            completed_index: HashSet::new(),
            duplicate_cache_size: duplicate_cache_size.max(1),
            max_inflight_files: max_inflight_files.max(1),
            inflight_ttl: inflight_ttl.max(Duration::from_millis(1)),
        }
    }

    /// Generates the duplicate-suppression key for a segment.
    fn file_key(segment: &QbtSegment) -> String {
        let ts = segment
            .timestamp_utc
            .duration_since(UNIX_EPOCH)
            .map(|d| format!("{}.{:09}", d.as_secs(), d.subsec_nanos()))
            .unwrap_or_else(|_| "0.000000000".to_string());
        format!("{}_{}", segment.filename.to_lowercase(), ts)
    }

    /// Remembers a completed file key for duplicate suppression.
    fn remember_completed(&mut self, key: String) {
        if self.completed_index.contains(&key) {
            return;
        }
        self.completed_recent.push_back(key.clone());
        self.completed_index.insert(key);
        while self.completed_recent.len() > self.duplicate_cache_size {
            if let Some(old) = self.completed_recent.pop_front() {
                self.completed_index.remove(&old);
            }
        }
    }

    /// Evicts inflight entries that have exceeded the TTL.
    fn evict_stale_inflight(&mut self, now: Instant) {
        let ttl = self.inflight_ttl;
        self.by_key
            .retain(|_, inflight| now.duration_since(inflight.last_seen) <= ttl);
    }

    /// Evicts the oldest inflight entries to make room for new ones.
    fn evict_overflow_inflight(&mut self, min_capacity: usize) {
        while self.by_key.len() >= min_capacity {
            let Some(oldest_key) = self
                .by_key
                .iter()
                .min_by_key(|(_, inflight)| inflight.last_seen)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            self.by_key.remove(&oldest_key);
        }
    }
}

impl QbtSegmentAssembler for QbtFileAssembler {
    /// Accepts blocks only if they agree with the first accepted block count.
    fn push(&mut self, segment: QbtSegment) -> Result<Option<QbtCompletedFile>, QbtReceiverError> {
        if segment.filename.eq_ignore_ascii_case("FILLFILE.TXT") {
            return Ok(None);
        }
        if segment.total_blocks == 0
            || segment.block_number == 0
            || segment.block_number > segment.total_blocks
        {
            return Ok(None);
        }

        let key = Self::file_key(&segment);
        if self.completed_index.contains(&key) {
            return Ok(None);
        }

        let now = Instant::now();
        self.evict_stale_inflight(now);
        // Reject a conflicting total before refreshing the file's last-seen time.
        if let Some(inflight) = self.by_key.get(&key) {
            if inflight.total_blocks != segment.total_blocks {
                return Ok(None);
            }
        } else if segment.total_blocks == 1 {
            self.remember_completed(key);
            return Ok(Some(QbtCompletedFile {
                filename: segment.filename,
                data: segment.content,
                timestamp_utc: segment.timestamp_utc,
            }));
        } else {
            self.evict_overflow_inflight(self.max_inflight_files);
        }

        let total_blocks = segment.total_blocks;

        let entry = self
            .by_key
            .entry(key.clone())
            .or_insert_with(|| InflightFile {
                total_blocks,
                parts: BTreeMap::new(),
                last_seen: now,
            });
        entry.last_seen = now;
        entry.parts.insert(segment.block_number, segment);

        if entry.parts.len() as u32 != total_blocks {
            return Ok(None);
        }

        let (filename, timestamp_utc) = match entry.parts.values().next() {
            Some(first) => (first.filename.clone(), first.timestamp_utc),
            None => return Ok(None),
        };

        let mut buffer = Vec::new();
        for part in entry.parts.values() {
            buffer.extend_from_slice(&part.content);
        }

        self.by_key.remove(&key);
        self.remember_completed(key);
        Ok(Some(QbtCompletedFile {
            filename,
            data: Bytes::from(buffer),
            timestamp_utc,
        }))
    }

    fn clear(&mut self) {
        self.by_key.clear();
        self.completed_recent.clear();
        self.completed_index.clear();
    }
}

// Consistent blocks must survive conflicting totals and unrelated singletons.
// Ordered reconstruction alone misses both premature completion and capacity eviction.
// An explicit cache size also hides a default that forgets every completed file.
#[cfg(test)]
mod tests {
    use super::{QbtFileAssembler, QbtSegmentAssembler};
    use crate::qbt_receiver::protocol::model::{QbtProtocolVersion, QbtSegment};
    use bytes::Bytes;
    use std::time::{Duration, SystemTime};

    fn seg(file: &str, block: u32, total: u32, content: &'static [u8]) -> QbtSegment {
        QbtSegment {
            filename: file.to_string(),
            block_number: block,
            total_blocks: total,
            content: Bytes::from_static(content),
            checksum: 0,
            length: content.len(),
            version: QbtProtocolVersion::V1,
            timestamp_utc: SystemTime::UNIX_EPOCH,
            source: None,
        }
    }

    #[test]
    fn reconstructs_when_all_blocks_arrive() {
        let mut asm = QbtFileAssembler::new(100);
        assert!(
            asm.push(seg("a.txt", 1, 2, b"ABC"))
                .expect("push should succeed")
                .is_none()
        );
        let file = asm
            .push(seg("a.txt", 2, 2, b"DEF"))
            .expect("push should succeed")
            .expect("file should complete");
        assert_eq!(file.filename, "a.txt");
        assert_eq!(file.data, Bytes::from_static(b"ABCDEF"));
    }

    #[test]
    fn conflicting_totals_do_not_complete_or_replace_the_original_file() {
        let mut asm = QbtFileAssembler::new(10);
        for block in [
            seg("a.txt", 3, 3, b"C"),
            seg("a.txt", 1, 2, b"wrong"),
            seg("a.txt", 1, 1, b"wrong"),
            seg("a.txt", 1, 3, b"A"),
        ] {
            assert!(asm.push(block).expect("push block").is_none());
        }
        let file = asm
            .push(seg("a.txt", 2, 3, b"B"))
            .expect("push block")
            .expect("complete original");
        assert_eq!(file.data, &b"ABC"[..]);
    }

    #[test]
    fn singleton_does_not_evict_an_incomplete_file() {
        let mut asm = QbtFileAssembler::with_limits(10, 1, Duration::from_secs(60));
        assert!(
            asm.push(seg("a.txt", 1, 2, b"A"))
                .expect("push block")
                .is_none()
        );
        for (block, expected) in [
            (seg("b.txt", 1, 1, b"X"), &b"X"[..]),
            (seg("a.txt", 2, 2, b"B"), &b"AB"[..]),
        ] {
            assert_eq!(
                asm.push(block).expect("push block").expect("complete").data,
                expected
            );
        }
    }

    #[test]
    fn default_suppresses_duplicate_completed_files() {
        let mut asm = QbtFileAssembler::default();
        assert_eq!(
            asm.push(seg("dup.txt", 1, 1, b"X"))
                .expect("push")
                .expect("complete")
                .data,
            &b"X"[..]
        );
        let dup = asm
            .push(seg("dup.txt", 1, 1, b"X"))
            .expect("push should succeed");
        assert!(dup.is_none());
    }

    #[test]
    fn skips_fillfile() {
        let mut asm = QbtFileAssembler::new(10);
        let out = asm
            .push(seg("FILLFILE.TXT", 1, 1, b"ignored"))
            .expect("push should succeed");
        assert!(out.is_none());
    }

    #[test]
    fn inflight_entries_expire_by_ttl() {
        let mut asm = QbtFileAssembler::with_limits(10, 10, Duration::from_millis(1));
        assert!(
            asm.push(seg("ttl.txt", 1, 2, b"A"))
                .expect("push should succeed")
                .is_none()
        );

        std::thread::sleep(Duration::from_millis(5));
        let out = asm
            .push(seg("ttl.txt", 2, 2, b"B"))
            .expect("push should succeed");
        assert!(
            out.is_none(),
            "expired inflight should not complete old file"
        );
    }

    #[test]
    fn inflight_entries_are_bounded() {
        let mut asm = QbtFileAssembler::with_limits(10, 1, Duration::from_secs(60));
        assert!(
            asm.push(seg("a.txt", 1, 2, b"A"))
                .expect("push should succeed")
                .is_none()
        );
        assert!(
            asm.push(seg("b.txt", 1, 2, b"B"))
                .expect("push should succeed")
                .is_none()
        );

        let out = asm
            .push(seg("a.txt", 2, 2, b"C"))
            .expect("push should succeed");
        assert!(
            out.is_none(),
            "older inflight should be evicted by max_inflight"
        );
    }
}
