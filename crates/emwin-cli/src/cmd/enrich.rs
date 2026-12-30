//! Inspect archived Jev results and control visibility without running the classifier.
use super::write_json;
use crate::error::{CliError, CliResult};
use clap::{Args, Subcommand};
use emwin_db::{EnrichmentOps, EnrichmentRevision, PersistError, PostgresConfig};
use serde_json::json;

/// Connect to an existing archive, not a worker or a server.
#[derive(Debug, Args)]
pub(crate) struct EnrichOptions {
    /// PostgreSQL URL for an existing archive on migration 0018 or later.
    #[arg(long, env = "EMWIN_PERSIST_DATABASE_URL", hide_env_values = true)]
    database_url: String,
    /// Operation on stored results.
    #[command(subcommand)]
    action: Action,
}

/// Each action has its own required flags.
#[derive(Debug, Subcommand)]
enum Action {
    /// Count current subjects and decisions by revision and list published topics.
    Status,
    /// Inspect a page of decisions, source evidence and warning changes before publication.
    Review {
        /// The exact candidate revision.
        #[command(flatten)]
        target: Target,
        /// Maximum subjects per page, from 1 to 100.
        #[arg(long, default_value_t = 20, value_parser=clap::value_parser!(u32).range(1..=100))]
        limit: u32,
        /// Resume with next_cursor from the previous review page.
        #[arg(long)]
        cursor: Option<String>,
    },
    /// Publish this topic for all current and future results of the exact revision.
    Publish {
        /// The exact validated revision.
        #[command(flatten)]
        target: Target,
        /// Confirm that this revision passed the validation requirements.
        #[arg(long, required = true)]
        validated: bool,
    },
    /// Hide only the matching published revision without deleting results or stopping the worker.
    Withdraw {
        /// Reject the request if this revision no longer matches.
        #[command(flatten)]
        target: Target,
    },
}

/// Require a full, explicit identity instead of selecting the newest results.
#[derive(Debug, Args)]
struct Target {
    /// Profile ID from enrich status, such as ff-w-v1.
    #[arg(long)]
    profile: String,
    /// Publication topic ID. Use road_condition for all four road labels.
    #[arg(long)]
    topic: String,
    /// Exact model version from enrich status.
    #[arg(long)]
    model: String,
    /// Full 64-character lowercase SHA-256 pack digest from enrich status.
    #[arg(long)]
    pack_sha256: String,
}

/// Only expose controlled validation messages, never driver errors containing connection details.
fn archive_error(error: PersistError) -> CliError {
    match error {
        PersistError::InvalidRequest(reason) | PersistError::InvalidConfig(reason) => {
            CliError::Runtime(reason)
        }
        other => CliError::Runtime(format!(
            "Archive operation failed ({}). Check database access and run enrich status before retrying.",
            other.failure_class()
        )),
    }
}

impl Target {
    /// Validate the exact revision before opening a connection for a targeted command.
    async fn open(self, config: &PostgresConfig) -> CliResult<(EnrichmentOps, EnrichmentRevision)> {
        // All three operations enforce the same profile and publication rules.
        let revision =
            EnrichmentRevision::new(self.profile, self.topic, self.model, self.pack_sha256)
                .map_err(archive_error)?;
        // Do not initialize the archive, authenticate to TypeSafe or claim work.
        let ops = EnrichmentOps::connect(config)
            .await
            .map_err(archive_error)?;
        Ok((ops, revision))
    }
}

/// Execute a single operator command and write JSON only after success.
pub(crate) async fn run(options: EnrichOptions) -> CliResult<()> {
    // Identify operator sessions separately from workers.
    let mut config = PostgresConfig::new(options.database_url);
    config.application_name = "emwin-enrich".into();
    // Only status can run without a named topic revision.
    let response = match options.action {
        Action::Status => {
            // A status check does not select source text.
            let ops = EnrichmentOps::connect(&config)
                .await
                .map_err(archive_error)?;
            json!({"items":ops.status().await.map_err(archive_error)?})
        }
        Action::Review {
            target,
            limit,
            cursor,
        } => {
            // Page by original subject identity even when several share a product.
            let (ops, revision) = target.open(&config).await?;
            // Return only the selected subjects and their comparison evidence.
            let page = ops
                .review(&revision, limit, cursor.as_deref())
                .await
                .map_err(archive_error)?;
            json!({"revision":revision,"items":page.items,"next_cursor":page.next_cursor})
        }
        Action::Publish { target, .. } => {
            // Clap requires explicit validation acknowledgment for this action.
            let (ops, revision) = target.open(&config).await?;
            ops.publish(&revision).await.map_err(archive_error)?;
            json!({"revision":revision,"published":true})
        }
        Action::Withdraw { target } => {
            // Refuse to remove another operator's replacement.
            let (ops, revision) = target.open(&config).await?;
            ops.withdraw(&revision).await.map_err(archive_error)?;
            json!({"revision":revision,"published":false})
        }
    };
    write_json(&mut std::io::stdout().lock(), &response)
}
