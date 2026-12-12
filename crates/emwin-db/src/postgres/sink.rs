use super::PostgresMetadataSink;
use super::{prepare, write};
use crate::error::{PersistError, PersistResult};
use crate::metadata::CompletedFileMetadata;
use crate::runtime::{MetadataSink, PersistedRequest};
use crate::writer::BoxFuture;

impl MetadataSink<CompletedFileMetadata> for PostgresMetadataSink {
    /// Publishes the durable snapshots only after the transaction commits.
    fn persist<'a>(
        &'a self,
        request: PersistedRequest<CompletedFileMetadata>,
    ) -> BoxFuture<'a, PersistResult<()>> {
        Box::pin(async move {
            let prepared = prepare::PreparedProduct::prepare(&request.metadata, &request.blobs)?;
            let pool = self.ensure_pool().await?;
            // Keep every fallible write and read inside this transaction.
            let result: PersistResult<()> = async {
                // Don't let cleanup publish a later version before this commit is acknowledged.
                let _publication = if prepared.incident_updates.is_empty() {
                    None
                } else {
                    Some(self.incident_publication.lock().await)
                };
                let mut tx = pool.begin().await?;
                let product_id = write::upsert_product(&mut tx, &prepared).await?;
                // Only changed projections generate events.
                let changes = write::replace_children(&mut tx, product_id, &prepared).await?;
                write::insert_product_source_event(&mut tx, product_id, &request.metadata).await?;
                write::insert_incident_source_events(&mut tx, &changes).await?;
                // After COMMIT is sent, a lost response no longer implies rollback.
                tx.commit().await.map_err(PersistError::from_commit)?;
                self.publish_incident_changes(changes);
                Ok(())
            }
            .await;
            if let Err(err) = &result {
                self.handle_runtime_error(err).await;
            }
            result
        })
    }

    fn backend_name(&self) -> &'static str {
        "database"
    }

    fn target_description(&self) -> Option<String> {
        Some(self.describe_target())
    }
}
