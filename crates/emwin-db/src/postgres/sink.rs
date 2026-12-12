use super::PostgresMetadataSink;
use super::{prepare, write};
use crate::error::{PersistError, PersistResult};
use crate::metadata::CompletedFileMetadata;
use crate::runtime::{MetadataSink, PersistedRequest};
use crate::writer::BoxFuture;
use emwin_service::IncidentChange;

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
            let result: PersistResult<Vec<IncidentChange>> = async {
                let mut tx = pool.begin().await?;
                let product_id = write::upsert_product(&mut tx, &prepared).await?;
                // Keep only keys changed by this product.
                let pending = write::replace_children(&mut tx, product_id, &prepared).await?;
                write::insert_product_source_event(&mut tx, product_id, &request.metadata).await?;
                // Reuse the recorded snapshots so no read can fail after commit.
                let changes = write::insert_persisted_incident_events(&mut tx, &pending).await?;
                // After COMMIT is sent, a lost response no longer implies rollback.
                tx.commit().await.map_err(PersistError::from_commit)?;
                Ok(changes)
            }
            .await;

            match result {
                Ok(incident_changes) => {
                    self.publish_incident_changes(incident_changes);
                    Ok(())
                }
                Err(err) => {
                    self.handle_runtime_error(&err).await;
                    Err(err)
                }
            }
        })
    }

    fn backend_name(&self) -> &'static str {
        "database"
    }

    fn target_description(&self) -> Option<String> {
        Some(self.describe_target())
    }
}
