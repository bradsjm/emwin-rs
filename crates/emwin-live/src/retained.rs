#[cfg(any(test, feature = "test-support"))]
use crate::file_pipeline::build_completed_file_metadata;
use bytes::Bytes;
#[cfg(any(test, feature = "test-support"))]
use emwin_protocol::ingest::ProductOrigin;
use emwin_service::{CompletedFileMetadata, RetainedFile};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::{Duration, SystemTime};

#[derive(Debug, Clone)]
struct StoredRetainedFile {
    generation: u64,
    file: RetainedFile,
}

/// Bounded in-memory store for completed files.
#[derive(Debug)]
pub(crate) struct RetainedFiles {
    by_name: HashMap<String, StoredRetainedFile>,
    /// Tracks insertion order for capacity eviction and newest-first listings.
    order: BTreeMap<u64, String>,
    /// Indexes completion times independently because products can finish out of order.
    by_completion: BTreeSet<(SystemTime, u64)>,
    next_generation: u64,
    max_entries: usize,
    ttl: Duration,
}

impl RetainedFiles {
    /// Creates an empty store with independent capacity and age limits.
    pub(crate) fn new(max_entries: usize, ttl: Duration) -> Self {
        Self {
            by_name: HashMap::new(),
            order: BTreeMap::new(),
            by_completion: BTreeSet::new(),
            next_generation: 1,
            max_entries: max_entries.max(1),
            ttl: ttl.max(Duration::from_secs(1)),
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn insert(
        &mut self,
        filename: String,
        data: Bytes,
        timestamp_utc: u64,
        origin: ProductOrigin,
        completed_at: SystemTime,
    ) -> CompletedFileMetadata {
        let metadata = build_completed_file_metadata(&filename, timestamp_utc, origin, &data);
        self.insert_processed(filename, data, metadata, completed_at)
    }

    /// Replaces the previous generation without leaving stale index entries.
    pub(crate) fn insert_processed(
        &mut self,
        filename: String,
        data: Bytes,
        metadata: CompletedFileMetadata,
        completed_at: SystemTime,
    ) -> CompletedFileMetadata {
        // Discard an already expired completion before it can evict a fresh file.
        let now = SystemTime::now();
        self.evict_expired(now);
        if now.duration_since(completed_at).unwrap_or_default() > self.ttl {
            return metadata;
        }
        // Remove both indexes before the name points to its replacement.
        if let Some(previous) = self.by_name.get(&filename) {
            self.remove(previous.generation);
        }

        let generation = self.next_generation;
        self.next_generation = self.next_generation.saturating_add(1);

        self.order.insert(generation, filename.clone());
        self.by_completion.insert((completed_at, generation));
        self.by_name.insert(
            filename,
            StoredRetainedFile {
                generation,
                file: RetainedFile {
                    data,
                    completed_at,
                    metadata: metadata.clone(),
                },
            },
        );

        // Each insert can exceed capacity by at most one live generation.
        if self.by_name.len() > self.max_entries
            && let Some((&oldest, _)) = self.order.first_key_value()
        {
            self.remove(oldest);
        }

        metadata
    }

    /// Lists retained products in reverse insertion order.
    pub(crate) fn list(&mut self) -> Vec<CompletedFileMetadata> {
        self.evict_expired(SystemTime::now());
        self.order
            .values()
            .rev()
            .map(|name| self.by_name[name].file.metadata.clone())
            .collect()
    }

    /// Looks up one name without scanning other retained files.
    pub(crate) fn get(&mut self, filename: &str) -> Option<RetainedFile> {
        self.evict_expired(SystemTime::now());
        self.by_name.get(filename).map(|stored| stored.file.clone())
    }

    /// Counts only files within the retention window.
    pub(crate) fn len(&mut self) -> usize {
        self.evict_expired(SystemTime::now());
        self.by_name.len()
    }

    /// Stops as soon as the oldest completion is still fresh.
    fn evict_expired(&mut self, now: SystemTime) {
        while let Some(&(completed_at, generation)) = self.by_completion.first()
            && now.duration_since(completed_at).unwrap_or_default() > self.ttl
        {
            self.remove(generation);
        }
    }

    /// Removes one generation from all indexes together.
    fn remove(&mut self, generation: u64) {
        if let Some(name) = self.order.remove(&generation)
            && let Some(stored) = self.by_name.remove(&name)
        {
            self.by_completion
                .remove(&(stored.file.completed_at, generation));
        }
    }
}

// Expired late arrivals must not displace fresh files. In-order TTL tests miss that case.
#[cfg(test)]
mod tests {
    use super::RetainedFiles;
    use bytes::Bytes;
    use emwin_protocol::ingest::ProductOrigin;
    use std::time::{Duration, SystemTime};

    #[test]
    fn retained_files_evict_by_capacity_and_ttl() {
        let mut files = RetainedFiles::new(2, Duration::from_secs(1));
        let now = SystemTime::now();

        files.insert(
            "one.txt".to_string(),
            Bytes::from_static(b"one"),
            1,
            ProductOrigin::Qbt,
            now,
        );
        files.insert(
            "two.txt".to_string(),
            Bytes::from_static(b"two"),
            2,
            ProductOrigin::Qbt,
            now,
        );
        files.insert(
            "three.txt".to_string(),
            Bytes::from_static(b"three"),
            3,
            ProductOrigin::Qbt,
            now,
        );

        let listed = files.list();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].filename, "three.txt");
        assert_eq!(listed[1].filename, "two.txt");

        let mut ttl_files = RetainedFiles::new(2, Duration::from_secs(1));
        ttl_files.insert(
            "expired.txt".to_string(),
            Bytes::from_static(b"expired"),
            4,
            ProductOrigin::Qbt,
            now - Duration::from_secs(2),
        );
        ttl_files.insert(
            "fresh.txt".to_string(),
            Bytes::from_static(b"fresh"),
            5,
            ProductOrigin::Qbt,
            now,
        );
        let listed = ttl_files.list();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].filename, "fresh.txt");
    }

    #[test]
    fn expired_late_arrival_does_not_displace_a_fresh_file() {
        let mut files = RetainedFiles::new(2, Duration::from_secs(60));
        let now = SystemTime::now();
        for (name, age) in [("one.bin", 0), ("two.bin", 30), ("late.bin", 90)] {
            files.insert(
                name.into(),
                Bytes::from_static(b"data"),
                1,
                ProductOrigin::Qbt,
                now - Duration::from_secs(age),
            );
        }
        assert!(files.get("late.bin").is_none());
        assert_eq!(files.len(), 2);
        assert_eq!(
            files
                .list()
                .into_iter()
                .map(|m| m.filename)
                .collect::<Vec<_>>(),
            ["two.bin", "one.bin"]
        );
        files.evict_expired(now + Duration::from_secs(31));
        assert!(files.get("two.bin").is_none());
        assert_eq!(files.get("one.bin").expect("fresh file").data, &b"data"[..]);
    }

    #[test]
    fn retained_files_replaces_duplicate_without_duplicate_listing() {
        let mut files = RetainedFiles::new(4, Duration::from_secs(60));
        let now = SystemTime::now();

        files.insert(
            "same.txt".to_string(),
            Bytes::from_static(b"old"),
            1,
            ProductOrigin::Qbt,
            now,
        );
        files.insert(
            "same.txt".to_string(),
            Bytes::from_static(b"new"),
            2,
            ProductOrigin::Qbt,
            now,
        );

        let listed = files.list();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].filename, "same.txt");
        assert_eq!(
            files.get("same.txt").expect("file should exist").data,
            Bytes::from_static(b"new")
        );
    }
}
