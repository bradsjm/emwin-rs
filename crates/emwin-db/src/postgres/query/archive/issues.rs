//! Issue archive queries and cursor helpers.

use super::super::mappers::archived_issue_from_row;
use super::super::{
    archived_issue_select_sql, decode_optional_cursor, encode_cursor, normalize_page_limit,
};
use crate::error::{PersistError, PersistResult};
use emwin_service::{
    ArchivedIssue, ArchivedIssueCursor, ArchivedIssueListQuery, PaginatedResponse,
};
use sqlx::{PgPool, Postgres, QueryBuilder, Row};

pub(crate) async fn list_archived_issues_query(
    pool: &PgPool,
    query: ArchivedIssueListQuery,
) -> PersistResult<PaginatedResponse<ArchivedIssue>> {
    let limit = normalize_page_limit(query.limit);
    let cursor = decode_optional_cursor::<ArchivedIssueCursor>(query.cursor.as_deref())?;
    let mut builder = QueryBuilder::<Postgres>::new(archived_issue_select_sql());
    builder.push(" WHERE 1 = 1");

    if let Some(product_id) = query.product_id {
        builder
            .push(" AND product_issues.product_id = ")
            .push_bind(product_id);
    }
    if let Some(kind) = query.kind.as_deref() {
        builder
            .push(" AND product_issues.kind = ")
            .push_bind(kind.trim().to_ascii_lowercase());
    }
    if let Some(code) = query.code.as_deref() {
        builder
            .push(" AND product_issues.code = ")
            .push_bind(code.trim().to_ascii_lowercase());
    }
    if let Some(cursor) = cursor.as_ref() {
        builder
            .push(" AND (products.source_timestamp_utc < ")
            .push_bind(cursor.source_timestamp_utc)
            .push(" OR (products.source_timestamp_utc = ")
            .push_bind(cursor.source_timestamp_utc)
            .push(" AND (product_issues.product_id < ")
            .push_bind(cursor.product_id)
            .push(" OR (product_issues.product_id = ")
            .push_bind(cursor.product_id)
            .push(" AND product_issues.id < ")
            .push_bind(cursor.issue_id)
            .push("))))");
    }

    builder.push(
        " ORDER BY products.source_timestamp_utc DESC, product_issues.product_id DESC, product_issues.id DESC LIMIT ",
    );
    builder.push_bind(i64::try_from(limit + 1).expect("limit should fit in i64"));

    // Capture cursor values from this snapshot, even if ingestion replaces the issues later.
    let mut rows = builder.build().fetch_all(pool).await?;
    // Never advance past the first row of the next page.
    let next_cursor = if rows.len() > limit {
        rows.truncate(limit);
        // The normalized page limit is at least one.
        let tail = &rows[limit - 1];
        Some(encode_cursor(&ArchivedIssueCursor {
            source_timestamp_utc: tail.try_get("source_timestamp_utc")?,
            product_id: tail.try_get("product_id")?,
            issue_id: tail.try_get("id")?,
        })?)
    } else {
        None
    };
    // Public issue records omit the timestamp used for sorting.
    let items = rows.iter().map(archived_issue_from_row).collect();
    Ok(PaginatedResponse { items, next_cursor })
}

pub(crate) async fn get_archived_issue_query(
    pool: &PgPool,
    issue_id: i64,
) -> PersistResult<Option<ArchivedIssue>> {
    let mut builder = QueryBuilder::<Postgres>::new(archived_issue_select_sql());
    builder
        .push(" WHERE product_issues.id = ")
        .push_bind(issue_id)
        .push(
            " ORDER BY products.source_timestamp_utc DESC, product_issues.product_id DESC, product_issues.id DESC",
        );
    builder
        .build()
        .fetch_optional(pool)
        .await
        .map(|row| row.map(|row| archived_issue_from_row(&row)))
        .map_err(PersistError::from)
}
