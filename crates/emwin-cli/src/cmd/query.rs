//! Archive query command implementations.

use crate::cmd::query_output::{
    ArchiveIssueResponse, ArchiveIssuesResponse, ArchiveProductResponse, CellAggregateResponse,
    FacetAggregateResponse, FeatureCollectionResponse, FeaturesResponse, IncidentProductsResponse,
    IncidentResponse, IncidentsResponse, ProductsResponse, TimeseriesAggregateResponse, write_json,
    write_raw_bytes,
};
use crate::error::{CliError, CliResult};
use chrono::{DateTime, Utc};
use clap::{ArgGroup, Args, Subcommand};
use emwin_db::{PostgresConfig, PostgresMetadataSink};
use emwin_service::{
    ArchiveFilterInput, ArchivedIssueListQuery, CellAggregateQuery, FacetAggregateQuery,
    FeatureListQuery, IncidentKey, IncidentListQuery, IncidentProductsQuery, ProductListQuery,
    TimeseriesAggregateQuery, build_cell_aggregate_query, build_facet_aggregate_query,
    build_feature_list_query, build_timeseries_aggregate_query,
};
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::PathBuf;

/// Query archived incident and product data directly from Postgres-backed persistence.
#[derive(Debug, Args)]
pub(crate) struct QueryOptions {
    /// Postgres database URL for archived metadata queries.
    #[arg(long, env = "EMWIN_DATABASE_URL", hide_env_values = true)]
    pub(crate) database_url: String,
    #[command(subcommand)]
    pub(crate) command: QueryCommand,
}

/// Query commands for archived data.
#[derive(Debug, Subcommand)]
pub(crate) enum QueryCommand {
    /// List live incident projection rows from persisted archive metadata.
    Incidents(IncidentsArgs),
    /// Fetch one incident by office, phenomena, significance, ETN, and event year.
    Incident(IncidentArgs),
    /// List archived products linked to one incident.
    IncidentProducts(IncidentIdentityArgs),
    /// List archived product summaries.
    Products(ProductsArgs),
    /// Fetch one archived product detail record.
    Product(ProductArgs),
    /// List archived issue rows.
    Issues(IssuesArgs),
    /// Fetch one archived issue row.
    Issue(IssueArgs),
    /// Read raw archived payload bytes.
    ProductRaw(ProductRawArgs),
    /// List archived spatial features.
    Features(FeaturesArgs),
    /// Emit a GeoJSON FeatureCollection view of archived spatial features.
    FeaturesGeojson(FeaturesGeoJsonArgs),
    /// Aggregate archived products into facet buckets.
    AggregateFacets(FacetAggregateArgs),
    /// Aggregate archived products into time buckets.
    AggregateTimeseries(TimeseriesAggregateArgs),
    /// Aggregate archived products into geohash cells.
    AggregateCells(CellAggregateArgs),
}

impl QueryCommand {
    fn prepare(self) -> CliResult<PreparedQueryCommand> {
        match self {
            Self::Incidents(args) => Ok(PreparedQueryCommand::Incidents(args)),
            Self::Incident(args) => Ok(PreparedQueryCommand::Incident(args.identity)),
            Self::IncidentProducts(args) => Ok(PreparedQueryCommand::IncidentProducts(args)),
            Self::Products(args) => Ok(PreparedQueryCommand::Products(
                args.filters
                    .into_product_list_query(100, Some(args.limit), args.cursor)?,
            )),
            Self::Product(args) => Ok(PreparedQueryCommand::Product(args.product_id)),
            Self::Issues(args) => Ok(PreparedQueryCommand::Issues(args)),
            Self::Issue(args) => Ok(PreparedQueryCommand::Issue(args.issue_id)),
            Self::ProductRaw(args) => Ok(PreparedQueryCommand::ProductRaw(args)),
            Self::Features(args) => Ok(PreparedQueryCommand::Features(build_feature_list_query(
                args.filters.into(),
                args.kind,
                100,
                Some(args.limit),
                args.cursor,
            )?)),
            Self::FeaturesGeojson(args) => Ok(PreparedQueryCommand::FeaturesGeojson(
                build_feature_list_query(
                    args.filters.into(),
                    args.kind,
                    100,
                    Some(args.limit),
                    None,
                )?,
            )),
            Self::AggregateFacets(args) => Ok(PreparedQueryCommand::AggregateFacets(
                build_facet_aggregate_query(
                    args.filters.into(),
                    &args.dimension,
                    Some(args.limit),
                )?,
            )),
            Self::AggregateTimeseries(args) => Ok(PreparedQueryCommand::AggregateTimeseries(
                build_timeseries_aggregate_query(
                    args.filters.into(),
                    &args.measure,
                    args.start,
                    args.end,
                    &args.bucket,
                )?,
            )),
            Self::AggregateCells(args) => Ok(PreparedQueryCommand::AggregateCells(
                build_cell_aggregate_query(
                    args.filters.into(),
                    &args.measure,
                    args.precision,
                    Some(args.limit),
                )?,
            )),
        }
    }
}

enum PreparedQueryCommand {
    Incidents(IncidentsArgs),
    Incident(IncidentLocatorArgs),
    IncidentProducts(IncidentIdentityArgs),
    Products(ProductListQuery),
    Product(i64),
    Issues(IssuesArgs),
    Issue(i64),
    ProductRaw(ProductRawArgs),
    Features(FeatureListQuery),
    FeaturesGeojson(FeatureListQuery),
    AggregateFacets(FacetAggregateQuery),
    AggregateTimeseries(TimeseriesAggregateQuery),
    AggregateCells(CellAggregateQuery),
}

#[derive(Debug, Args)]
pub(crate) struct IncidentsArgs {
    /// VTEC office identifier, for example KOAX.
    #[arg(long)]
    office: Option<String>,
    #[arg(long)]
    phenomena: Option<String>,
    #[arg(long)]
    significance: Option<String>,
    #[arg(long)]
    etn: Option<i64>,
    /// UTC event year filter derived from the source issue time.
    #[arg(long, value_parser = clap::value_parser!(i32).range(1..=9999))]
    event_year: Option<i32>,
    #[arg(long)]
    status: Option<String>,
    #[arg(long, value_parser = parse_rfc3339_utc)]
    updated_after: Option<DateTime<Utc>>,
    #[arg(long, value_parser = parse_rfc3339_utc)]
    updated_before: Option<DateTime<Utc>>,
    #[arg(long, value_parser = parse_rfc3339_utc)]
    active_at: Option<DateTime<Utc>>,
    #[arg(long, default_value_t = 100)]
    limit: usize,
    #[arg(long)]
    cursor: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct IncidentArgs {
    #[command(flatten)]
    identity: IncidentLocatorArgs,
}

#[derive(Debug, Args, Clone)]
pub(crate) struct IncidentLocatorArgs {
    office: String,
    phenomena: String,
    significance: String,
    etn: i64,
    /// UTC event year derived from the source issue time, in 1 through 9999.
    #[arg(value_parser = clap::value_parser!(i32).range(1..=9999))]
    event_year: i32,
}

#[derive(Debug, Args, Clone)]
pub(crate) struct IncidentIdentityArgs {
    #[command(flatten)]
    locator: IncidentLocatorArgs,
    #[arg(long, default_value_t = 100)]
    limit: usize,
    #[arg(long)]
    cursor: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct ProductArgs {
    product_id: i64,
}

#[derive(Debug, Args, Clone)]
pub(crate) struct ProductsArgs {
    #[command(flatten)]
    filters: ArchiveFilterArgs,
    #[arg(long, default_value_t = 100)]
    limit: usize,
    #[arg(long)]
    cursor: Option<String>,
}

#[derive(Debug, Args, Clone, Default)]
pub(crate) struct ArchiveFilterArgs {
    /// Quote patterns such as 'AFD*.TXT'. Only * is a wildcard.
    #[arg(long)]
    filename: Option<String>,
    #[arg(long)]
    source_receiver: Option<String>,
    #[arg(long)]
    source: Option<String>,
    #[arg(long)]
    pil: Option<String>,
    /// Parsed product family, for example nws_text_product.
    #[arg(long)]
    family: Option<String>,
    #[arg(long)]
    artifact_kind: Option<String>,
    #[arg(long)]
    container: Option<String>,
    #[arg(long)]
    wmo_prefix: Option<String>,
    /// Product office code, for example OAX. Use --vtec-office for KOAX.
    #[arg(long)]
    office: Option<String>,
    #[arg(long)]
    office_city: Option<String>,
    #[arg(long)]
    office_state: Option<String>,
    #[arg(long)]
    bbb_kind: Option<String>,
    #[arg(long)]
    cccc: Option<String>,
    #[arg(long)]
    ttaaii: Option<String>,
    #[arg(long)]
    afos: Option<String>,
    #[arg(long)]
    bbb: Option<String>,
    #[arg(long)]
    has_issues: Option<String>,
    #[arg(long)]
    issue_kind: Option<String>,
    #[arg(long)]
    issue_code: Option<String>,
    #[arg(long)]
    has_vtec: Option<String>,
    #[arg(long)]
    has_ugc: Option<String>,
    #[arg(long)]
    has_hvtec: Option<String>,
    #[arg(long)]
    has_latlon: Option<String>,
    #[arg(long)]
    has_time_mot_loc: Option<String>,
    #[arg(long)]
    has_wind_hail: Option<String>,
    #[arg(long)]
    state: Option<String>,
    #[arg(long)]
    county: Option<String>,
    #[arg(long)]
    zone: Option<String>,
    #[arg(long)]
    fire_zone: Option<String>,
    #[arg(long)]
    marine_zone: Option<String>,
    #[arg(long)]
    vtec_phenomena: Option<String>,
    #[arg(long)]
    vtec_significance: Option<String>,
    #[arg(long)]
    vtec_action: Option<String>,
    /// Filter by CAP or VTEC status (operational, test, exercise, experimental, draft, system, unknown).
    #[arg(long)]
    transmission: Option<String>,
    #[arg(long)]
    vtec_office: Option<String>,
    /// One or more event tracking numbers separated by commas.
    #[arg(long)]
    etn: Option<String>,
    #[arg(long)]
    hvtec_nwslid: Option<String>,
    #[arg(long)]
    hvtec_severity: Option<String>,
    #[arg(long)]
    hvtec_cause: Option<String>,
    #[arg(long)]
    hvtec_record: Option<String>,
    #[arg(long)]
    wind_hail_kind: Option<String>,
    #[arg(long, allow_negative_numbers = true)]
    lat: Option<f64>,
    #[arg(long, allow_negative_numbers = true)]
    lon: Option<f64>,
    /// Use a positive radius with --lat and --lon. Defaults to 5 miles.
    #[arg(long)]
    distance_miles: Option<f64>,
    /// A bounding box requires both latitude and both longitude limits.
    #[arg(long, allow_negative_numbers = true)]
    min_lat: Option<f64>,
    #[arg(long, allow_negative_numbers = true)]
    max_lat: Option<f64>,
    #[arg(long, allow_negative_numbers = true)]
    min_lon: Option<f64>,
    #[arg(long, allow_negative_numbers = true)]
    max_lon: Option<f64>,
    /// Wind and hail thresholds can match different observations in the same segment.
    #[arg(long)]
    min_wind_mph: Option<f64>,
    #[arg(long)]
    min_hail_inches: Option<f64>,
    /// Minimum size in bytes, inclusive.
    #[arg(long)]
    min_size: Option<usize>,
    /// Maximum size in bytes, inclusive.
    #[arg(long)]
    max_size: Option<usize>,
    /// Earliest source time in Unix seconds, inclusive.
    #[arg(long)]
    source_timestamp_after: Option<i64>,
    /// Latest source time in Unix seconds, inclusive.
    #[arg(long)]
    source_timestamp_before: Option<i64>,
    #[arg(long, value_parser = parse_rfc3339_utc)]
    ingested_after: Option<DateTime<Utc>>,
    #[arg(long, value_parser = parse_rfc3339_utc)]
    ingested_before: Option<DateTime<Utc>>,
}

impl ArchiveFilterArgs {
    fn into_product_list_query(
        self,
        default_limit: usize,
        limit: Option<usize>,
        cursor: Option<String>,
    ) -> CliResult<ProductListQuery> {
        Ok(ArchiveFilterInput::from(self).into_product_list_query(default_limit, limit, cursor)?)
    }
}

impl From<ArchiveFilterArgs> for ArchiveFilterInput {
    fn from(value: ArchiveFilterArgs) -> Self {
        ArchiveFilterInput {
            filename: value.filename,
            source_receiver: value.source_receiver,
            source: value.source,
            pil: value.pil,
            family: value.family,
            artifact_kind: value.artifact_kind,
            container: value.container,
            wmo_prefix: value.wmo_prefix,
            office: value.office,
            office_city: value.office_city,
            office_state: value.office_state,
            bbb_kind: value.bbb_kind,
            cccc: value.cccc,
            ttaaii: value.ttaaii,
            afos: value.afos,
            bbb: value.bbb,
            has_issues: value.has_issues,
            issue_kind: value.issue_kind,
            issue_code: value.issue_code,
            has_vtec: value.has_vtec,
            has_ugc: value.has_ugc,
            has_hvtec: value.has_hvtec,
            has_latlon: value.has_latlon,
            has_time_mot_loc: value.has_time_mot_loc,
            has_wind_hail: value.has_wind_hail,
            state: value.state,
            county: value.county,
            zone: value.zone,
            fire_zone: value.fire_zone,
            marine_zone: value.marine_zone,
            vtec_phenomena: value.vtec_phenomena,
            vtec_significance: value.vtec_significance,
            transmission: value.transmission,
            vtec_action: value.vtec_action,
            vtec_office: value.vtec_office,
            etn: value.etn,
            hvtec_nwslid: value.hvtec_nwslid,
            hvtec_severity: value.hvtec_severity,
            hvtec_cause: value.hvtec_cause,
            hvtec_record: value.hvtec_record,
            wind_hail_kind: value.wind_hail_kind,
            lat: value.lat,
            lon: value.lon,
            distance_miles: value.distance_miles,
            min_lat: value.min_lat,
            max_lat: value.max_lat,
            min_lon: value.min_lon,
            max_lon: value.max_lon,
            min_wind_mph: value.min_wind_mph,
            min_hail_inches: value.min_hail_inches,
            min_size: value.min_size,
            max_size: value.max_size,
            source_timestamp_after: value.source_timestamp_after,
            source_timestamp_before: value.source_timestamp_before,
            ingested_after: value.ingested_after,
            ingested_before: value.ingested_before,
        }
    }
}

#[derive(Debug, Args, Clone)]
pub(crate) struct FeaturesArgs {
    #[command(flatten)]
    filters: ArchiveFilterArgs,
    #[arg(long)]
    kind: Option<String>,
    #[arg(long, default_value_t = 100)]
    limit: usize,
    #[arg(long)]
    cursor: Option<String>,
}

#[derive(Debug, Args, Clone)]
pub(crate) struct FeaturesGeoJsonArgs {
    #[command(flatten)]
    filters: ArchiveFilterArgs,
    #[arg(long)]
    kind: Option<String>,
    #[arg(long, default_value_t = 100)]
    limit: usize,
}

#[derive(Debug, Args, Clone)]
pub(crate) struct FacetAggregateArgs {
    #[command(flatten)]
    filters: ArchiveFilterArgs,
    dimension: String,
    #[arg(long, default_value_t = 20)]
    limit: usize,
}

#[derive(Debug, Args, Clone)]
pub(crate) struct TimeseriesAggregateArgs {
    #[command(flatten)]
    filters: ArchiveFilterArgs,
    measure: String,
    #[arg(long, value_parser = parse_rfc3339_utc)]
    start: DateTime<Utc>,
    #[arg(long, value_parser = parse_rfc3339_utc)]
    end: DateTime<Utc>,
    #[arg(long)]
    bucket: String,
}

#[derive(Debug, Args, Clone)]
pub(crate) struct CellAggregateArgs {
    #[command(flatten)]
    filters: ArchiveFilterArgs,
    measure: String,
    #[arg(long)]
    precision: u8,
    #[arg(long, default_value_t = 100)]
    limit: usize,
}

#[derive(Debug, Args)]
pub(crate) struct IssuesArgs {
    #[arg(long)]
    product_id: Option<i64>,
    #[arg(long)]
    kind: Option<String>,
    #[arg(long)]
    code: Option<String>,
    #[arg(long, default_value_t = 100)]
    limit: usize,
    #[arg(long)]
    cursor: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct IssueArgs {
    issue_id: i64,
}

#[derive(Debug, Args)]
#[command(group(
    ArgGroup::new("sink")
        .required(true)
        .multiple(false)
        .args(["output", "stdout"])
))]
pub(crate) struct ProductRawArgs {
    product_id: i64,
    /// Write raw payload bytes to a file path.
    #[arg(long)]
    output: Option<PathBuf>,
    /// Write raw payload bytes directly to stdout.
    #[arg(long, default_value_t = false)]
    stdout: bool,
}

pub(crate) async fn run(options: QueryOptions) -> CliResult<()> {
    let database_url = options.database_url.trim();
    if database_url.is_empty() {
        return Err(CliError::invalid_argument(
            "--database-url must not be empty",
        ));
    }
    let command = options.command.prepare()?;

    let sink = PostgresMetadataSink::connect(PostgresConfig::new(database_url.to_string())).await?;

    match command {
        PreparedQueryCommand::Incidents(args) => run_incidents(&sink, args).await,
        PreparedQueryCommand::Incident(args) => run_incident(&sink, args).await,
        PreparedQueryCommand::IncidentProducts(args) => run_incident_products(&sink, args).await,
        PreparedQueryCommand::Products(query) => run_products(&sink, query).await,
        PreparedQueryCommand::Product(product_id) => run_product(&sink, product_id).await,
        PreparedQueryCommand::Issues(args) => run_issues(&sink, args).await,
        PreparedQueryCommand::Issue(issue_id) => run_issue(&sink, issue_id).await,
        PreparedQueryCommand::ProductRaw(args) => run_product_raw(&sink, args).await,
        PreparedQueryCommand::Features(query) => run_features(&sink, query).await,
        PreparedQueryCommand::FeaturesGeojson(query) => run_features_geojson(&sink, query).await,
        PreparedQueryCommand::AggregateFacets(query) => run_aggregate_facets(&sink, query).await,
        PreparedQueryCommand::AggregateTimeseries(query) => {
            run_aggregate_timeseries(&sink, query).await
        }
        PreparedQueryCommand::AggregateCells(query) => run_aggregate_cells(&sink, query).await,
    }
}

async fn run_incidents(sink: &PostgresMetadataSink, args: IncidentsArgs) -> CliResult<()> {
    let page = sink
        .list_incidents(IncidentListQuery {
            office: args.office.map(|value| normalize_upper(&value)),
            phenomena: args.phenomena.map(|value| normalize_upper(&value)),
            significance: args.significance.map(|value| normalize_upper(&value)),
            etn: args.etn,
            event_year: args.event_year,
            status: args.status.map(|value| normalize_lower(&value)),
            updated_after: args.updated_after,
            updated_before: args.updated_before,
            active_at: args.active_at,
            limit: args.limit,
            cursor: args.cursor,
        })
        .await?;

    let mut stdout = io::stdout().lock();
    write_json(&mut stdout, &IncidentsResponse::from_page(page))
}

async fn run_incident(sink: &PostgresMetadataSink, args: IncidentLocatorArgs) -> CliResult<()> {
    let key = incident_key(&args);
    let incident = sink
        .get_incident(&key)
        .await?
        .ok_or_else(|| CliError::runtime("incident not found"))?;

    let mut stdout = io::stdout().lock();
    write_json(&mut stdout, &IncidentResponse::from_incident(incident))
}

async fn run_incident_products(
    sink: &PostgresMetadataSink,
    args: IncidentIdentityArgs,
) -> CliResult<()> {
    let key = incident_key(&args.locator);
    let page = sink
        .list_incident_products(
            &key,
            IncidentProductsQuery {
                limit: args.limit,
                cursor: args.cursor,
            },
        )
        .await?;

    let mut stdout = io::stdout().lock();
    write_json(&mut stdout, &IncidentProductsResponse::from_page(page))
}

async fn run_products(sink: &PostgresMetadataSink, query: ProductListQuery) -> CliResult<()> {
    let page = sink.list_archived_products(query).await?;

    let mut stdout = io::stdout().lock();
    write_json(&mut stdout, &ProductsResponse::from_page(page))
}

async fn run_product(sink: &PostgresMetadataSink, product_id: i64) -> CliResult<()> {
    let product = sink
        .get_archived_product(product_id)
        .await?
        .ok_or_else(|| CliError::runtime("archived product not found"))?;

    let mut stdout = io::stdout().lock();
    write_json(&mut stdout, &ArchiveProductResponse::from_product(product))
}

async fn run_issues(sink: &PostgresMetadataSink, args: IssuesArgs) -> CliResult<()> {
    let page = sink
        .list_archived_issues(ArchivedIssueListQuery {
            product_id: args.product_id,
            kind: args.kind.map(|value| normalize_lower(&value)),
            code: args.code.map(|value| normalize_lower(&value)),
            limit: args.limit,
            cursor: args.cursor,
        })
        .await?;

    let mut stdout = io::stdout().lock();
    write_json(&mut stdout, &ArchiveIssuesResponse::from_page(page))
}

async fn run_issue(sink: &PostgresMetadataSink, issue_id: i64) -> CliResult<()> {
    let issue = sink
        .get_archived_issue(issue_id)
        .await?
        .ok_or_else(|| CliError::runtime("archived issue not found"))?;

    let mut stdout = io::stdout().lock();
    write_json(&mut stdout, &ArchiveIssueResponse::from_issue(issue))
}

async fn run_product_raw(sink: &PostgresMetadataSink, args: ProductRawArgs) -> CliResult<()> {
    let payload = sink
        .read_archived_payload(args.product_id)
        .await?
        .ok_or_else(|| CliError::runtime("archived payload not found"))?;

    if let Some(path) = args.output {
        write_payload_to_path(&path, &payload.bytes)?;
        return Ok(());
    }

    let mut stdout = io::stdout().lock();
    write_raw_bytes(&mut stdout, &payload.bytes)
}

async fn run_features(sink: &PostgresMetadataSink, query: FeatureListQuery) -> CliResult<()> {
    let page = sink.list_archived_features(query).await?;

    let mut stdout = io::stdout().lock();
    write_json(&mut stdout, &FeaturesResponse::from_page(page))
}

async fn run_features_geojson(
    sink: &PostgresMetadataSink,
    query: FeatureListQuery,
) -> CliResult<()> {
    let page = sink.list_archived_features(query).await?;

    let mut stdout = io::stdout().lock();
    write_json(&mut stdout, &FeatureCollectionResponse::from_page(page))
}

async fn run_aggregate_facets(
    sink: &PostgresMetadataSink,
    query: FacetAggregateQuery,
) -> CliResult<()> {
    let items = sink.list_facet_aggregate(query.clone()).await?;

    let mut stdout = io::stdout().lock();
    write_json(
        &mut stdout,
        &FacetAggregateResponse {
            dimension: query.dimension.as_str().to_string(),
            completeness: items.completeness,
            items: items.items,
        },
    )
}

async fn run_aggregate_timeseries(
    sink: &PostgresMetadataSink,
    query: TimeseriesAggregateQuery,
) -> CliResult<()> {
    let items = sink.list_timeseries_aggregate(query.clone()).await?;

    let mut stdout = io::stdout().lock();
    write_json(
        &mut stdout,
        &TimeseriesAggregateResponse {
            measure: query.measure.as_str().to_string(),
            bucket: query.bucket.as_str().to_string(),
            start: query.start,
            end: query.end,
            completeness: items.completeness,
            items: items.items,
        },
    )
}

async fn run_aggregate_cells(
    sink: &PostgresMetadataSink,
    query: CellAggregateQuery,
) -> CliResult<()> {
    let items = sink.list_cell_aggregate(query.clone()).await?;

    let mut stdout = io::stdout().lock();
    write_json(
        &mut stdout,
        &CellAggregateResponse {
            measure: query.measure.as_str().to_string(),
            precision: query.precision,
            completeness: items.completeness,
            items: items.items,
        },
    )
}

fn write_payload_to_path(path: &PathBuf, bytes: &[u8]) -> CliResult<()> {
    let file = File::create(path)?;
    let mut writer = BufWriter::new(file);
    writer.write_all(bytes)?;
    writer.flush()?;
    Ok(())
}

/// Build the year-qualified incident key from normalized selector parts.
fn incident_key(args: &IncidentLocatorArgs) -> IncidentKey {
    IncidentKey {
        office: normalize_upper(&args.office),
        phenomena: normalize_upper(&args.phenomena),
        significance: normalize_upper(&args.significance),
        etn: args.etn,
        event_year: args.event_year,
    }
}

fn parse_rfc3339_utc(value: &str) -> Result<DateTime<Utc>, String> {
    DateTime::parse_from_rfc3339(value)
        .map(|parsed| parsed.with_timezone(&Utc))
        .map_err(|err| format!("invalid RFC3339 timestamp `{value}`: {err}"))
}

fn normalize_upper(value: &str) -> String {
    value.trim().to_ascii_uppercase()
}

fn normalize_lower(value: &str) -> String {
    value.trim().to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::{
        IncidentLocatorArgs, incident_key, normalize_lower, normalize_upper, parse_rfc3339_utc,
    };
    use chrono::{TimeZone, Utc};
    use emwin_service::parse_archive_bool;

    #[test]
    fn parse_rfc3339_normalizes_to_utc() {
        let parsed =
            parse_rfc3339_utc("2025-03-05T08:30:00-05:00").expect("timestamp should parse");
        assert_eq!(parsed, Utc.with_ymd_and_hms(2025, 3, 5, 13, 30, 0).unwrap());
    }

    #[test]
    fn normalize_helpers_trim_and_adjust_case() {
        assert_eq!(normalize_upper(" koax "), "KOAX");
        assert_eq!(normalize_lower(" Active "), "active");
    }

    #[test]
    fn incident_key_normalizes_identity_parts() {
        let key = incident_key(&IncidentLocatorArgs {
            office: "koax".to_string(),
            phenomena: "ff".to_string(),
            significance: "w".to_string(),
            etn: 2001,
            event_year: 2025,
        });

        assert_eq!(key.office, "KOAX");
        assert_eq!(key.phenomena, "FF");
        assert_eq!(key.significance, "W");
        assert_eq!(key.etn, 2001);
        assert_eq!(key.event_year, 2025);
    }

    #[test]
    fn parse_bool_flag_rejects_invalid_literal() {
        let error = parse_archive_bool("has_issues", Some("maybe"))
            .expect_err("invalid bool literal should fail");
        assert!(error.to_string().contains("has_issues must be one of"));
    }
}
