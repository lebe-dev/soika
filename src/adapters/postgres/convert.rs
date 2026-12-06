//! PostgreSQL-specific helpers shared by every adapter.
//!
//! The schema uses native types (`UUID`, `TIMESTAMPTZ`, `BOOLEAN`, `BIGINT`),
//! so ids, timestamps and flags bind and decode directly. What remains here:
//!
//!   * [`ts`] / [`now`] — `TIMESTAMPTZ` stores microseconds, so timestamps are
//!     truncated before they are written; the value an adapter hands back then
//!     equals what a later read returns.
//!   * [`unique_short_id`] — short public ids (see `crate::adapters::short_id`).
//!   * [`conflict_or_db`] — UNIQUE violations (SQLSTATE `23505`) as
//!     [`Error::Conflict`].

use crate::adapters::short_id::generate_short_id;
use crate::domain::{Id, Timestamp};
use crate::error::Error;
use chrono::SubsecRound;
use sqlx::PgPool;

/// Shared handle held by each adapter struct.
pub type Db = PgPool;

/// Hold the project's availability and ownership stable for a write.
pub(crate) async fn require_writable_project(
    conn: &mut sqlx::PgConnection,
    project_id: Id,
    owning_team: Option<Id>,
) -> Result<(), Error> {
    let row: Option<bool> = sqlx::query_scalar(
        "SELECT orphaned_at IS NOT NULL FROM projects
         WHERE id = $1 AND ($2::uuid IS NULL OR team_id = $2) FOR NO KEY UPDATE",
    )
    .bind(project_id)
    .bind(owning_team)
    .fetch_optional(conn)
    .await?;
    match row {
        Some(false) => Ok(()),
        Some(true) => Err(Error::Forbidden("disabled projects are read-only".into())),
        None => Err(Error::not_found("project")),
    }
}

/// Truncate a timestamp to the microsecond precision of `TIMESTAMPTZ`.
pub(crate) fn ts(ts: Timestamp) -> Timestamp {
    ts.trunc_subsecs(6)
}

/// The current time, at `TIMESTAMPTZ` precision.
pub(crate) fn now() -> Timestamp {
    ts(chrono::Utc::now())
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
/// (pass `&mut *tx`) so the check does not borrow a second pooled connection.
pub(crate) async fn unique_short_id_on(
    conn: &mut sqlx::PgConnection,
    table: &str,
) -> Result<String, Error> {
    let sql = format!("SELECT 1 FROM {table} WHERE short_id = $1 LIMIT 1");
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

/// Classify a UNIQUE-constraint violation as a domain [`Error::Conflict`];
/// every other driver error stays an [`Error::Db`].
pub(crate) fn conflict_or_db(err: sqlx::Error, what: impl Into<String>) -> Error {
    if is_unique_violation(&err) {
        return Error::Conflict(what.into());
    }
    Error::Db(err)
}

/// True when `err` is a UNIQUE-constraint violation.
pub(crate) fn is_unique_violation(err: &sqlx::Error) -> bool {
    matches!(err, sqlx::Error::Database(db) if db.is_unique_violation())
}
