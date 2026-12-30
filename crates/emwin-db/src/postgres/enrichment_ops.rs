//! Operator access to existing classifications. No migrations, worker claims or provider calls.
use super::{
    IncidentKey, PaginatedResponse, PersistError, PersistResult, PgPool, PostgresConfig,
    connection, query,
};
use chrono::{DateTime, Utc};
use emwin_service::WarningEvolution;
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;

/// Require the same complete, current source and decisions for review and publication.
const SUBJECTS: &str = include_str!("enrichment_subjects.sql");

/// Match the public topic IDs, not the worker's private questions or individual road labels.
fn supported(profile: &str, topic: &str) -> bool {
    match profile {
        "lsr-v1" => matches!(
            topic,
            "tree_damage"
                | "building_damage"
                | "power_equipment_damage"
                | "power_outage"
                | "human_harm"
                | "delayed_report"
                | "estimated_time"
                | "road_condition"
        ),
        "ff-w-v1" => matches!(
            topic,
            "flooding"
                | "flooded_crossings"
                | "rescues"
                | "higher_ground"
                | "camper_guidance"
                | "evacuation_order"
        ),
        "to-w-v1" | "sv-w-v1" => matches!(topic, "reported_damage" | "rescues" | "shelter_now"),
        _ => false,
    }
}

/// One explicit, reviewed topic revision. Neither prefixes nor automatic latest selections are valid.
#[derive(Debug, Serialize)]
pub struct EnrichmentRevision {
    /// Worker profile.
    pub(super) profile: String,
    /// Public topic, including the grouped road control.
    pub(super) topic: String,
    /// Exact provider model as recorded in the archive.
    pub(super) model: String,
    /// Full lowercase question pack digest.
    pub(super) pack_sha256: String,
}

impl EnrichmentRevision {
    /// Reject private questions and incomplete identifiers before connecting to the archive.
    pub fn new(
        profile: String,
        topic: String,
        model: String,
        pack_sha256: String,
    ) -> PersistResult<Self> {
        if !supported(&profile, &topic) {
            return Err(PersistError::InvalidRequest(
                "Unsupported profile or topic. For lsr-v1, use road_condition for all four road labels."
                    .into(),
            ));
        }
        if model.is_empty()
            || model.contains(char::is_whitespace)
            || matches!(model.as_str(), "jev-latest" | "jev-preview")
        {
            return Err(PersistError::InvalidRequest(
                "Invalid model version. Use the exact model version from enrich status, not an alias.".into(),
            ));
        }
        if pack_sha256.len() != 64
            || !pack_sha256
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(PersistError::InvalidRequest(
                "Invalid pack_sha256 digest. Use all 64 lowercase hexadecimal digits from enrich status.".into(),
            ));
        }
        Ok(Self {
            profile,
            topic,
            model,
            pack_sha256,
        })
    }
}

/// Current subjects by state, plus decisions by question and the independent publication list.
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct EnrichmentCoverage {
    /// Worker profile.
    pub profile: String,
    /// Requested model.
    pub model: String,
    /// Exact question pack revision.
    pub pack_sha256: String,
    /// Claimed subjects.
    pub running: i64,
    /// Subjects awaiting retry.
    pub retry: i64,
    /// Subjects without eligible evidence.
    pub skipped: i64,
    /// Terminal failures.
    pub failed: i64,
    /// Completed subjects, not the number of questions or labels.
    pub complete: i64,
    /// Counts per reviewable question and normalized answer.
    #[sqlx(json)]
    pub outcomes: BTreeMap<String, BTreeMap<String, i64>>,
    /// Published topics, including those with no surviving sources.
    pub published_topics: Vec<String>,
}

/// Selected evidence for one source, without raw provider answers or private forecast fields.
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct EnrichmentReview {
    /// Stable archive product identity.
    pub product_id: i64,
    /// Original report or accepted segment index.
    pub source_index: i32,
    /// Payload revision used for classification.
    pub content_sha256: String,
    /// Original product name.
    pub filename: String,
    /// WMO issuing office when available.
    pub office: Option<String>,
    /// Source time in UTC seconds.
    pub source_timestamp_utc: i64,
    /// Classification completion time.
    pub completed_at: DateTime<Utc>,
    /// Joined remark from this report only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remark: Option<String>,
    /// Normalized decisions, unrounded scores and any selected passage.
    pub findings: Value,
    /// Official identity for this warning segment.
    #[sqlx(skip)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub incident: Option<IncidentKey>,
    /// Changes that the selected revision would show for this segment.
    #[sqlx(skip)]
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warning_evolution: Vec<WarningEvolution>,
}

/// Separate operator connection with no schema bootstrap or background work.
pub struct EnrichmentOps {
    /// Reuse archive transport and timeout settings.
    pool: PgPool,
}

impl EnrichmentOps {
    /// Require an existing archive upgraded through the grouped road publication migration.
    pub async fn connect(config: &PostgresConfig) -> PersistResult<Self> {
        // A read-only review account must not need schema creation privileges.
        let pool = connection::open_pool(config).await?;
        // SQLx creates its metadata table only during normal archive initialization.
        let initialized: bool =
            sqlx::query_scalar("SELECT to_regclass('_sqlx_migrations') IS NOT NULL")
                .fetch_one(&pool)
                .await?;
        if !initialized
            || !sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS (SELECT FROM _sqlx_migrations WHERE version=18 AND success)",
            )
            .fetch_one(&pool)
            .await?
        {
            return Err(PersistError::InvalidConfig(
                "The archive needs migration 0018. Upgrade the archive before using enrich.".into(),
            ));
        }
        Ok(Self { pool })
    }

    /// Count current work and publications in one statement snapshot.
    pub async fn status(&self) -> PersistResult<Vec<EnrichmentCoverage>> {
        // Do not report shadow questions as candidates for publication.
        let mut revisions =
            sqlx::query_as::<_, EnrichmentCoverage>(include_str!("enrichment_status.sql"))
                .fetch_all(&self.pool)
                .await?;
        for row in &mut revisions {
            row.outcomes.retain(|key, _| {
                supported(&row.profile, key)
                    || row.profile == "lsr-v1"
                        && matches!(
                            key.as_str(),
                            "road_closed"
                                | "road_obstructed"
                                | "road_water"
                                | "road_hazardous_surface"
                        )
            });
        }
        Ok(revisions)
    }

    /// Read a page and its predecessor evidence from the same snapshot.
    pub async fn review(
        &self,
        revision: &EnrichmentRevision,
        limit: u32,
        cursor: Option<&str>,
    ) -> PersistResult<PaginatedResponse<EnrichmentReview>> {
        if !(1..=100).contains(&limit) {
            return Err(PersistError::InvalidRequest(
                "Review limit must be between 1 and 100.".into(),
            ));
        }
        // Product IDs and source indexes identify a unique subject within this revision.
        let (product, index) =
            query::decode_optional_cursor::<(i64, i32)>(cursor)?.unwrap_or((0, 0));
        // History and current results must agree even if another session corrects a product.
        let mut tx = self.pool.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .execute(&mut *tx)
            .await?;
        // Use an exclusive cursor and one lookahead to avoid skipping sibling reports.
        let mut items = sqlx::query_as::<_, EnrichmentReview>(&format!(
            "{SUBJECTS} AND (r.product_id,r.source_index)>($5,$6)
             ORDER BY r.product_id,r.source_index LIMIT $7"
        ))
        .bind(&revision.profile)
        .bind(&revision.model)
        .bind(&revision.pack_sha256)
        .bind(&revision.topic)
        .bind(product)
        .bind(index)
        .bind(i64::from(limit) + 1)
        .fetch_all(&mut *tx)
        .await?;
        // The cursor belongs to the last returned subject, not the lookahead row.
        let next_cursor = if items.len() > limit as usize {
            items.pop();
            items
                .last()
                .map(|last| query::encode_cursor(&(last.product_id, last.source_index)))
                .transpose()?
        } else {
            None
        };
        if revision.profile != "lsr-v1" && !items.is_empty() {
            query::preview_narratives(&mut tx, revision, &mut items).await?;
        }
        tx.commit().await?;
        Ok(PaginatedResponse { items, next_cursor })
    }

    /// Publish a manually validated revision only if current results exist and the slot is empty.
    pub async fn publish(&self, revision: &EnrichmentRevision) -> PersistResult<()> {
        // A single insert prevents concurrent publishers from replacing one another.
        let inserted = sqlx::query(&format!(
            "INSERT INTO enrichment_publications (profile,topic,model,pack_sha256)
             SELECT $1,$4,$2,$3 WHERE EXISTS ({SUBJECTS})
             ON CONFLICT (profile,topic) DO NOTHING"
        ))
        .bind(&revision.profile)
        .bind(&revision.model)
        .bind(&revision.pack_sha256)
        .bind(&revision.topic)
        .execute(&self.pool)
        .await?;
        if inserted.rows_affected() == 0 {
            return Err(PersistError::InvalidRequest("No current complete results exist for this revision and topic, or this topic is already published. Run enrich status and withdraw any existing publication before publishing.".into()));
        }
        Ok(())
    }

    /// Withdraw only the named publication, even after the last current source disappears.
    pub async fn withdraw(&self, revision: &EnrichmentRevision) -> PersistResult<()> {
        // Reject a stale rollback instead of deleting another operator's replacement.
        let deleted = sqlx::query(
            "DELETE FROM enrichment_publications
            WHERE profile=$1 AND model=$2 AND pack_sha256=$3 AND topic=$4",
        )
        .bind(&revision.profile)
        .bind(&revision.model)
        .bind(&revision.pack_sha256)
        .bind(&revision.topic)
        .execute(&self.pool)
        .await?;
        if deleted.rows_affected() == 0 {
            return Err(PersistError::InvalidRequest(
                "That revision is not published. Run enrich status to check published revisions."
                    .into(),
            ));
        }
        Ok(())
    }
}
