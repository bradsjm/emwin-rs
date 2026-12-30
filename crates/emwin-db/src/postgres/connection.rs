use super::{PersistError, PersistResult, PostgresConfig};
use sqlx::PgPool;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use std::str::FromStr;
#[cfg(test)]
use std::sync::atomic::{AtomicUsize, Ordering};
use tracing::info;

#[cfg(test)]
static CONNECT_POOL_CALLS: AtomicUsize = AtomicUsize::new(0);

/// Open a pool without assuming permission to initialize or upgrade the archive.
pub(super) async fn open_pool(config: &PostgresConfig) -> PersistResult<PgPool> {
    #[cfg(test)]
    CONNECT_POOL_CALLS.fetch_add(1, Ordering::Relaxed);

    if config.database_url.trim().is_empty() {
        return Err(PersistError::InvalidConfig(
            "postgres database url must not be empty".to_string(),
        ));
    }
    if config.application_name.trim().is_empty() {
        return Err(PersistError::InvalidConfig(
            "postgres application name must not be empty".to_string(),
        ));
    }

    let options = connect_options(config)?;
    let connect_target = describe_connect_target(&options);
    info!(
        target = %connect_target,
        connect_timeout_secs = config.connect_timeout.as_secs_f64(),
        application_name = %config.application_name,
        "connecting to postgres"
    );
    // Apply the same connection limits to operators and normal archive users.
    let pool = PgPoolOptions::new()
        .max_connections(config.max_connections.max(1))
        .acquire_timeout(config.connect_timeout)
        .connect_with(options)
        .await?;

    Ok(pool)
}

/// Bootstrap the schema only for the normal metadata sink.
pub(super) async fn connect_pool(config: &PostgresConfig) -> PersistResult<PgPool> {
    // Operator commands never call this path.
    let pool = open_pool(config).await?;
    // Reject previous archives before SQLx touches migration metadata.
    let previous: bool = sqlx::query_scalar(
        "SELECT (to_regclass('products') IS NOT NULL OR to_regclass('alerting.source_events') IS NOT NULL)
            AND NOT EXISTS (SELECT FROM pg_attribute WHERE attrelid=to_regclass('incident_area_history')
                AND attname='cyclone_id' AND NOT attisdropped)",
    ).fetch_one(&pool).await?;
    if previous {
        return Err(PersistError::InvalidConfig("Archive database uses a pre-0016 schema. Weather continuity requires a fresh PostgreSQL/PostGIS database and a separate payload path; keep the previous archive untouched.".into()));
    }
    super::MIGRATOR.run(&pool).await?;
    sqlx::query_scalar::<_, String>("SELECT postgis_version()")
        .fetch_one(&pool)
        .await?;

    Ok(pool)
}

pub(super) fn connect_options(config: &PostgresConfig) -> PersistResult<PgConnectOptions> {
    Ok(
        PgConnectOptions::from_str(&config.database_url)?
            .application_name(&config.application_name),
    )
}

pub(super) fn connection_target(config: &PostgresConfig) -> PersistResult<String> {
    Ok(describe_connect_target(&connect_options(config)?))
}

pub(super) fn describe_connect_target(options: &PgConnectOptions) -> String {
    match options.get_socket() {
        Some(socket) => match options.get_database() {
            Some(database) if !database.is_empty() => {
                format!("unix:{} / {}", socket.display(), database)
            }
            _ => format!("unix:{}", socket.display()),
        },
        None => match options.get_database() {
            Some(database) if !database.is_empty() => {
                format!(
                    "{}:{} / {}",
                    options.get_host(),
                    options.get_port(),
                    database
                )
            }
            _ => format!("{}:{}", options.get_host(), options.get_port()),
        },
    }
}

#[cfg(test)]
pub(super) fn reset_connect_pool_calls() {
    CONNECT_POOL_CALLS.store(0, Ordering::Relaxed);
}

#[cfg(test)]
pub(super) fn connect_pool_call_count() -> usize {
    CONNECT_POOL_CALLS.load(Ordering::Relaxed)
}
