//! SQLite-specific representation helpers, shared by every adapter.
//!
//! The PostgreSQL adapters (`crate::adapters::postgres`) use native types; the
//! SQLite-specific choices are isolated here:
//!
//!   * UUID ids are stored as TEXT (lowercase hyphenated) — [`id_to_db`]/[`id_from_db`].
//!   * Timestamps are stored as TEXT in RFC3339/ISO-8601 (UTC) — [`ts_to_db`]/[`ts_from_db`].
//!   * Booleans are stored as INTEGER 0/1 — [`bool_to_db`]/[`bool_from_db`].

use crate::domain::{Id, Timestamp};
use crate::error::Error;
use chrono::{DateTime, Utc};
use sqlx::SqlitePool;

/// Shared handle held by each adapter struct.
pub type Db = SqlitePool;

/// Check availability and ownership inside an immediate write transaction.
pub(crate) async fn require_writable_project(
    conn: &mut sqlx::SqliteConnection,
    project_id: Id,
    owning_team: Option<Id>,
) -> Result<(), Error> {
    let row: Option<i64> = sqlx::query_scalar(
        "SELECT orphaned_at IS NOT NULL FROM projects WHERE id = ?1 AND (?2 IS NULL OR team_id = ?2)",
    )
    .bind(id_to_db(project_id))
    .bind(owning_team.map(id_to_db))
    .fetch_optional(conn)
    .await?;
    match row {
        Some(0) => Ok(()),
        Some(_) => Err(Error::Forbidden("disabled projects are read-only".into())),
        None => Err(Error::not_found("project")),
    }
}

/// Serialize an [`Id`] (UUID) to its TEXT database form.
pub(crate) fn id_to_db(id: Id) -> String {
    id.to_string()
}

/// Parse an [`Id`] (UUID) from its TEXT database form.
pub(crate) fn id_from_db(s: &str) -> Result<Id, Error> {
    Id::parse_str(s).map_err(|e| Error::internal(format!("invalid uuid in db: {s}: {e}")))
}

/// Serialize a [`Timestamp`] to its TEXT database form (RFC3339, UTC).
pub(crate) fn ts_to_db(ts: Timestamp) -> String {
    ts.to_rfc3339()
}

/// Parse a [`Timestamp`] from its TEXT database form (RFC3339, UTC).
pub(crate) fn ts_from_db(s: &str) -> Result<Timestamp, Error> {
    DateTime::parse_from_rfc3339(s)
        .map(|dt| dt.with_timezone(&Utc))
        .map_err(|e| Error::internal(format!("invalid timestamp in db: {s}: {e}")))
}

/// Map an SQLite integer boolean (0/1) to a Rust `bool`.
pub(crate) fn bool_from_db(v: i64) -> bool {
    v != 0
}

/// Map a Rust `bool` to its SQLite integer form (0/1).
pub(crate) fn bool_to_db(v: bool) -> i64 {
    i64::from(v)
}

pub(crate) use crate::adapters::short_id::generate_short_id;

/// Assign a unique random short id to every project/issue row still missing one.
///
/// Runs once at startup, right after migrations: migration 0007 adds the
/// `short_id` column (leaving existing rows NULL) and the backfill cannot live in
/// SQL because a random value there could collide and abort the UNIQUE-index
/// build. Here each NULL row gets a code from [`unique_short_id`], which retries
/// until it finds a free one — random *and* guaranteed unique. A no-op on a fresh
/// database (and on every subsequent boot once all rows are filled).
pub async fn backfill_short_ids(db: &Db) -> Result<(), Error> {
    for table in ["projects", "issues"] {
        let select = format!("SELECT id FROM {table} WHERE short_id IS NULL LIMIT 1");
        let update = format!("UPDATE {table} SET short_id = ? WHERE id = ?");
        while let Some(row) = sqlx::query(sqlx::AssertSqlSafe(&*select))
            .fetch_optional(db)
            .await?
        {
            let id: String = sqlx::Row::try_get(&row, "id")?;
            let code = unique_short_id(db, table).await?;
            sqlx::query(sqlx::AssertSqlSafe(&*update))
                .bind(code)
                .bind(id)
                .execute(db)
                .await?;
        }
    }
    Ok(())
}

/// Generate a short id not already present in `table.short_id`.
///
/// Pre-checks for a free code (rather than relying on the UNIQUE constraint and
/// distinguishing it from the slug/DSN constraints on the same INSERT). The loop
/// is bounded; with a 2.1-billion keyspace it effectively never iterates twice.
pub(crate) async fn unique_short_id(db: &Db, table: &str) -> Result<String, Error> {
    let mut conn = db.acquire().await?;
    unique_short_id_on(&mut conn, table).await
}

/// [`unique_short_id`] on a given connection — use it inside a transaction
/// (pass `&mut *tx`) so the check sees the transaction's own view and does not
/// need a second pooled connection.
pub(crate) async fn unique_short_id_on(
    conn: &mut sqlx::SqliteConnection,
    table: &str,
) -> Result<String, Error> {
    let sql = format!("SELECT 1 FROM {table} WHERE short_id = ? LIMIT 1");
    for _ in 0..16 {
        let candidate = generate_short_id();
        let taken = sqlx::query(sqlx::AssertSqlSafe(&*sql))
            .bind(&candidate)
            .fetch_optional(&mut *conn)
            .await?
            .is_some();
        if !taken {
            return Ok(candidate);
        }
    }
    Err(Error::internal("could not allocate a unique short id"))
}

/// Inspect an `INSERT`/`UPDATE` error and classify a UNIQUE-constraint
/// violation as a domain [`Error::Conflict`]. SQLite surfaces these as a
/// `Database` error whose message mentions "UNIQUE constraint failed"; this
/// check is the only SQLite-dialect-aware bit and is isolated here.
pub(crate) fn conflict_or_db(err: sqlx::Error, what: impl Into<String>) -> Error {
    if let sqlx::Error::Database(db_err) = &err {
        let msg = db_err.message().to_ascii_lowercase();
        if msg.contains("unique constraint") || msg.contains("constraint failed") {
            return Error::Conflict(what.into());
        }
    }
    Error::Db(err)
}
