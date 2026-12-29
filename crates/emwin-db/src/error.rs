use thiserror::Error;

use std::io::ErrorKind;

/// Result type used by persistence runtime operations.
pub type PersistResult<T> = std::result::Result<T, PersistError>;

/// Errors produced by the async persistence runtime and blob writers.
#[derive(Debug, Error)]
pub enum PersistError {
    /// File or socket I/O failed.
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// A background task failed to join.
    #[error(transparent)]
    Join(#[from] tokio::task::JoinError),
    /// JSON serialization or parsing failed.
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    /// SQLx query or connection operation failed.
    #[error(transparent)]
    Sqlx(#[from] sqlx::Error),
    /// Database migration application failed.
    #[error(transparent)]
    Migration(#[from] sqlx::migrate::MigrateError),
    /// An object-store backend operation failed.
    #[error("object store {operation} failed: {message}")]
    ObjectStore {
        /// Backend operation name.
        operation: &'static str,
        /// Whether the failure is retryable.
        retryable: bool,
        /// Human-readable backend error message.
        message: String,
    },
    /// The persistence runtime has already been closed.
    #[error("persistence runtime is closed")]
    Closed,
    /// Shutdown cancelled the worker while accepted requests remained pending or in flight.
    #[error(
        "persistence shutdown timed out with {pending} pending and {in_flight} uncertain in-flight requests"
    )]
    ShutdownTimeout {
        /// Requests still queued when the worker stopped.
        pending: usize,
        /// Accepted requests whose persistence outcome is unknown.
        in_flight: u64,
    },
    /// The caller supplied an invalid configuration.
    #[error("invalid persistence config: {0}")]
    InvalidConfig(String),
    /// The caller supplied an invalid request.
    #[error("invalid persistence request: {0}")]
    InvalidRequest(String),
}

/// Identifies a lost COMMIT acknowledgement while preserving the transport cause.
#[derive(Debug, Error)]
#[error("PostgreSQL commit unconfirmed; retaining files without retry: {0}")]
struct UnconfirmedCommit(#[source] sqlx::Error);

impl PersistError {
    /// Keep transport failures visible to the pool, but never replay an uncertain commit.
    pub(crate) fn from_commit(error: sqlx::Error) -> Self {
        // A server rejection already carries its own non-retryable database error.
        let failure = Self::Sqlx(error);
        if failure.should_reset_postgres_pool()
            && let Self::Sqlx(source) = failure
        {
            return Self::Sqlx(sqlx::Error::Io(std::io::Error::other(UnconfirmedCommit(
                source,
            ))));
        }
        failure
    }

    /// Builds an object-store failure with retry classification.
    pub fn object_store(
        operation: &'static str,
        retryable: bool,
        message: impl Into<String>,
    ) -> Self {
        Self::ObjectStore {
            operation,
            retryable,
            message: message.into(),
        }
    }

    /// Identify transport errors after a commit without a confirmed response.
    pub(crate) fn is_unconfirmed_commit(&self) -> bool {
        matches!(self,Self::Sqlx(sqlx::Error::Io(err)) if err.get_ref().is_some_and(|e|e.is::<UnconfirmedCommit>()))
    }

    /// Returns true when the operation should be retried after a backoff delay.
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::Io(err) => matches!(
                err.kind(),
                ErrorKind::ConnectionRefused
                    | ErrorKind::ConnectionReset
                    | ErrorKind::ConnectionAborted
                    | ErrorKind::NotConnected
                    | ErrorKind::BrokenPipe
                    | ErrorKind::TimedOut
                    | ErrorKind::Interrupted
                    | ErrorKind::WriteZero
                    | ErrorKind::UnexpectedEof
                    | ErrorKind::StorageFull
            ),
            Self::Sqlx(_) => !self.is_unconfirmed_commit() && self.should_reset_postgres_pool(),
            Self::ObjectStore { retryable, .. } => *retryable,
            Self::Join(_)
            | Self::Json(_)
            | Self::Migration(_)
            | Self::Closed
            | Self::ShutdownTimeout { .. }
            | Self::InvalidConfig(_)
            | Self::InvalidRequest(_) => false,
        }
    }

    /// Returns true when a Postgres pool should be discarded before the next attempt.
    pub fn should_reset_postgres_pool(&self) -> bool {
        matches!(
            self,
            Self::Sqlx(
                sqlx::Error::Io(_)
                    | sqlx::Error::Tls(_)
                    | sqlx::Error::PoolTimedOut
                    | sqlx::Error::PoolClosed
                    | sqlx::Error::WorkerCrashed
            )
        )
    }

    /// Returns a stable failure class for log throttling.
    pub fn failure_class(&self) -> &'static str {
        match self {
            Self::Io(err) if err.kind() == ErrorKind::StorageFull => "storage_full",
            Self::Io(_) => "filesystem_unavailable",
            Self::Sqlx(_) => "database_unavailable",
            Self::ObjectStore { .. } => "object_store_unavailable",
            Self::Join(_) => "runtime_join_failure",
            Self::Json(_) => "json_failure",
            Self::Migration(_) => "database_migration_failure",
            Self::Closed => "runtime_closed",
            Self::ShutdownTimeout { .. } => "shutdown_timeout",
            Self::InvalidConfig(_) => "invalid_config",
            Self::InvalidRequest(_) => "invalid_request",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::PersistError;

    // Losing a COMMIT reply must reconnect without replaying or deleting durable data.
    // The same transport failure during a transaction is still safe to retry.
    #[test]
    fn lost_commit_response_resets_the_connection_without_retry() {
        for kind in [
            std::io::ErrorKind::UnexpectedEof,
            std::io::ErrorKind::ConnectionReset,
        ] {
            let transport = || sqlx::Error::Io(kind.into());
            assert!(PersistError::from(transport()).is_retryable());
            let commit = PersistError::from_commit(transport());
            assert!(commit.should_reset_postgres_pool());
            assert!(!commit.is_retryable());
        }
    }

    #[test]
    fn object_store_retryability_can_be_retryable() {
        let err = PersistError::object_store("put_object", true, "network timeout");
        assert!(err.is_retryable());
        assert_eq!(err.failure_class(), "object_store_unavailable");
    }

    #[test]
    fn object_store_retryability_can_be_non_retryable() {
        let err = PersistError::object_store("put_object", false, "permission denied");
        assert!(!err.is_retryable());
    }
}
