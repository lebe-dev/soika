//! SQLite [`IssueRepository`] adapter.
//!
//! Persistence notes (mirroring `migrations/0001_init.sql`):
//!   * `id` / `project_id` stored as TEXT (UUID v4 string form).
//!   * Timestamps TEXT in RFC3339/ISO-8601 (UTC).
//!   * `status` TEXT (`unresolved` | `resolved` | `muted`).
//!
//! Grouping & regression logic lives in
//! [`upsert_by_fingerprint`]: one issue per `(project_id, fingerprint)`; a new
//! event on a `resolved` issue flips it back to `unresolved` (regression).
//! SQL is ANSI-friendly; the only SQLite-specific bit is TEXT row decoding.

use super::{Db, begin_write, retry_write};
use crate::config::WritePolicy;
use crate::domain::{Id, Issue, IssueStatus, MuteSchedule, MuteSpec, Timestamp};
use crate::error::{Error, Result};
use crate::ports::{
    IssueFilter, IssueRepository, IssueSort, IssueTriage, IssueUpsert, StoredMuteSchedule,
    TriageOutcome, UpsertOutcome,
};
use async_trait::async_trait;
use sqlx::Row;
use std::collections::HashMap;
use std::str::FromStr;

async fn insert_ingest_event(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    issue: &Issue,
    event: &crate::ports::NewEvent,
) -> Result<crate::domain::Event> {
    let id = Id::new_v4();
    sqlx::query("INSERT INTO events (id, event_id, issue_id, project_id, payload, received_at) VALUES (?, ?, ?, ?, ?, ?)")
        .bind(id.to_string()).bind(&event.event_id).bind(issue.id.to_string())
        .bind(event.project_id.to_string()).bind(serde_json::to_string(&event.payload)?)
        .bind(event.received_at.to_rfc3339()).execute(&mut **tx).await?;
    Ok(crate::domain::Event {
        id,
        event_id: event.event_id.clone(),
        issue_id: issue.id,
        project_id: event.project_id,
        payload: event.payload.clone(),
        received_at: event.received_at,
    })
}

#[derive(Clone)]
pub struct SqliteIssueRepository {
    db: Db,
    write: WritePolicy,
}

impl SqliteIssueRepository {
    pub fn new(db: Db) -> Self {
        SqliteIssueRepository {
            db,
            write: WritePolicy::default(),
        }
    }

    /// Override the write retry policy (wired from `DB_WRITE_*` in
    /// `soika::build_state`); [`new`](Self::new) uses the defaults.
    pub fn with_write_policy(mut self, write: WritePolicy) -> Self {
        self.write = write;
        self
    }

    /// One attempt at [`IssueRepository::upsert_by_fingerprint`] — the whole
    /// read-then-write in a single `BEGIN IMMEDIATE` transaction, so
    /// [`retry_write`] can simply re-run it on a lock conflict.
    async fn upsert_once(&self, upsert: &IssueUpsert) -> Result<UpsertOutcome> {
        let mut tx = begin_write(&self.db).await?;
        let outcome = Self::upsert_on(&mut tx, upsert).await?;
        tx.commit().await?;
        Ok(outcome)
    }

    async fn ingest_once(
        &self,
        upsert: &IssueUpsert,
        event: &crate::ports::NewEvent,
    ) -> Result<Option<(UpsertOutcome, crate::domain::Event)>> {
        let mut tx = begin_write(&self.db).await?;
        let duplicate: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM events WHERE project_id = ? AND event_id = ?)",
        )
        .bind(upsert.project_id.to_string())
        .bind(&event.event_id)
        .fetch_one(&mut *tx)
        .await?;
        if duplicate {
            return Ok(None);
        }
        let outcome = Self::upsert_on(&mut tx, upsert).await?;
        let stored = insert_ingest_event(&mut tx, &outcome.issue, event).await?;
        tx.commit().await?;
        Ok(Some((outcome, stored)))
    }

    async fn upsert_on(
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        upsert: &IssueUpsert,
    ) -> Result<UpsertOutcome> {
        let seen = upsert.seen_at.to_rfc3339();

        let existing_sql =
            format!("SELECT {ISSUE_COLS} FROM issues WHERE project_id = ? AND fingerprint = ?");
        let existing = sqlx::query(sqlx::AssertSqlSafe(&*existing_sql))
            .bind(upsert.project_id.to_string())
            .bind(&upsert.fingerprint)
            .fetch_optional(&mut **tx)
            .await?;

        if let Some(row) = existing {
            let current = row_to_issue(&row)?;
            let is_regression = current.status == IssueStatus::Resolved;
            let new_status = if is_regression {
                IssueStatus::Unresolved
            } else {
                current.status
            };
            let update_sql = format!(
                "UPDATE issues SET \
                    max_event_severity = MAX(max_event_severity, ?), \
                    status = ?, \
                    title = ?, \
                    last_seen = ?, \
                    event_count = event_count + 1, \
                    updated_at = ? \
                 WHERE id = ? RETURNING {ISSUE_COLS}"
            );
            let updated_row = sqlx::query(sqlx::AssertSqlSafe(&*update_sql))
                .bind(crate::domain::notifications::event_severity_rank(
                    upsert.level.as_deref(),
                ))
                .bind(new_status.as_str())
                .bind(&upsert.title)
                .bind(&seen)
                .bind(&seen)
                .bind(current.id.to_string())
                .fetch_one(&mut **tx)
                .await?;
            let issue = row_to_issue(&updated_row)?;
            return Ok(UpsertOutcome {
                issue,
                is_new: false,
                is_regression,
            });
        }

        let short_id = super::unique_short_id_on(tx, "issues").await?;
        let id = Id::new_v4();
        let insert_sql = format!(
            "INSERT INTO issues \
                (id, short_id, project_id, fingerprint, title, culprit, level, \
                 environment, release, status, \
                 first_seen, last_seen, event_count, created_at, updated_at, max_event_severity) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 'unresolved', ?, ?, 1, ?, ?, ?) \
             RETURNING {ISSUE_COLS}"
        );
        let inserted = sqlx::query(sqlx::AssertSqlSafe(&*insert_sql))
            .bind(id.to_string())
            .bind(short_id)
            .bind(upsert.project_id.to_string())
            .bind(&upsert.fingerprint)
            .bind(&upsert.title)
            .bind(&upsert.culprit)
            .bind(&upsert.level)
            .bind(&upsert.environment)
            .bind(&upsert.release)
            .bind(&seen)
            .bind(&seen)
            .bind(&seen)
            .bind(&seen)
            .bind(crate::domain::notifications::event_severity_rank(
                upsert.level.as_deref(),
            ))
            .fetch_one(&mut **tx)
            .await?;
        let issue = row_to_issue(&inserted)?;
        Ok(UpsertOutcome {
            issue,
            is_new: true,
            is_regression: false,
        })
    }

    /// One attempt at [`IssueRepository::override_fingerprint`]: a single
    /// `BEGIN IMMEDIATE` transaction, re-runnable by [`retry_write`].
    async fn override_fingerprint_once(
        &self,
        issue_id: Id,
        new_fingerprint: &str,
    ) -> Result<Issue> {
        // One write transaction so the collision check + merge/rename is atomic
        // and respects the unique (project_id, fingerprint) index under
        // concurrency. `BEGIN IMMEDIATE`, not a deferred `BEGIN`: the read-then-
        // write would otherwise fail outright once another writer commits.
        let mut tx = begin_write(&self.db).await?;
        let now = chrono::Utc::now().to_rfc3339();

        // 1. Load the target issue (the row identified by `issue_id` always
        //    survives — a merge deletes the *other* colliding row).
        let target_sql = format!("SELECT {ISSUE_COLS} FROM issues WHERE id = ?");
        let target_row = sqlx::query(sqlx::AssertSqlSafe(&*target_sql))
            .bind(issue_id.to_string())
            .fetch_optional(&mut *tx)
            .await?;
        let target = match target_row {
            Some(row) => row_to_issue(&row)?,
            None => return Err(Error::not_found(format!("issue {issue_id}"))),
        };

        // 2. No-op: the fingerprint is unchanged. Avoid a pointless UPDATE and
        //    any same-row collision logic.
        if target.fingerprint == new_fingerprint {
            tx.commit().await?;
            return Ok(target);
        }

        // 3. Look for a colliding issue in the same project (the merge source).
        let collision_sql = format!(
            "SELECT {ISSUE_COLS} FROM issues \
             WHERE project_id = ? AND fingerprint = ? AND id <> ?"
        );
        let collision_row = sqlx::query(sqlx::AssertSqlSafe(&*collision_sql))
            .bind(target.project_id.to_string())
            .bind(new_fingerprint)
            .bind(issue_id.to_string())
            .fetch_optional(&mut *tx)
            .await?;

        let updated_row = if let Some(row) = collision_row {
            // --- MERGE branch ------------------------------------------------
            let source = row_to_issue(&row)?;

            // Fold aggregates in Rust (earliest first_seen, latest last_seen).
            let first_seen = target.first_seen.min(source.first_seen);
            let last_seen = target.last_seen.max(source.last_seen);
            let event_count = target.event_count + source.event_count;

            sqlx::query("UPDATE issues SET max_event_severity = MAX(max_event_severity, (SELECT max_event_severity FROM issues WHERE id = ?)) WHERE id = ?")
                .bind(source.id.to_string()).bind(target.id.to_string()).execute(&mut *tx).await?;

            // (a) Re-point the source's events onto the target FIRST, so the
            //     subsequent DELETE does not CASCADE-delete them.
            sqlx::query("UPDATE events SET issue_id = ? WHERE issue_id = ?")
                .bind(target.id.to_string())
                .bind(source.id.to_string())
                .execute(&mut *tx)
                .await?;

            // (b) Delete the source BEFORE assigning its fingerprint to the
            //     target, otherwise the unique index would transiently see two
            //     rows holding `new_fingerprint`.
            sqlx::query("DELETE FROM issues WHERE id = ?")
                .bind(source.id.to_string())
                .execute(&mut *tx)
                .await?;

            // (c) Fold the aggregates onto the surviving target and adopt the
            //     new fingerprint.
            let update_sql = format!(
                "UPDATE issues SET \
                    fingerprint = ?, \
                    event_count = ?, \
                    first_seen = ?, \
                    last_seen = ?, \
                    updated_at = ? \
                 WHERE id = ? RETURNING {ISSUE_COLS}"
            );
            sqlx::query(sqlx::AssertSqlSafe(&*update_sql))
                .bind(new_fingerprint)
                .bind(event_count)
                .bind(first_seen.to_rfc3339())
                .bind(last_seen.to_rfc3339())
                .bind(&now)
                .bind(target.id.to_string())
                .fetch_one(&mut *tx)
                .await?
        } else {
            // --- RENAME branch (split) --------------------------------------
            let update_sql = format!(
                "UPDATE issues SET fingerprint = ?, updated_at = ? \
                 WHERE id = ? RETURNING {ISSUE_COLS}"
            );
            sqlx::query(sqlx::AssertSqlSafe(&*update_sql))
                .bind(new_fingerprint)
                .bind(&now)
                .bind(target.id.to_string())
                .fetch_one(&mut *tx)
                .await?
        };

        let issue = row_to_issue(&updated_row)?;
        tx.commit().await?;
        Ok(issue)
    }
}

const ISSUE_COLS: &str = "id, short_id, project_id, fingerprint, title, culprit, level, \
     environment, release, status, \
     muted_at, muted_until, mute_threshold, mute_window_seconds, \
     first_seen, last_seen, event_count, created_at, updated_at";

fn row_to_issue(row: &sqlx::sqlite::SqliteRow) -> Result<Issue> {
    let status: String = row.try_get("status")?;
    Ok(Issue {
        id: parse_id(row.try_get::<String, _>("id")?)?,
        short_id: row.try_get("short_id")?,
        project_id: parse_id(row.try_get::<String, _>("project_id")?)?,
        fingerprint: row.try_get("fingerprint")?,
        title: row.try_get("title")?,
        culprit: row.try_get("culprit")?,
        level: row.try_get("level")?,
        environment: row.try_get("environment")?,
        release: row.try_get("release")?,
        status: IssueStatus::from_str(&status)?,
        muted_at: parse_ts_opt(row.try_get::<Option<String>, _>("muted_at")?)?,
        muted_until: parse_ts_opt(row.try_get::<Option<String>, _>("muted_until")?)?,
        mute_threshold: row.try_get("mute_threshold")?,
        mute_window_seconds: row.try_get("mute_window_seconds")?,
        first_seen: parse_ts(row.try_get::<String, _>("first_seen")?)?,
        last_seen: parse_ts(row.try_get::<String, _>("last_seen")?)?,
        event_count: row.try_get("event_count")?,
        created_at: parse_ts(row.try_get::<String, _>("created_at")?)?,
        updated_at: parse_ts(row.try_get::<String, _>("updated_at")?)?,
    })
}

fn parse_id(s: String) -> Result<Id> {
    Id::parse_str(&s).map_err(|e| Error::internal(format!("invalid uuid in db: {e}")))
}

fn parse_ts(s: String) -> Result<Timestamp> {
    chrono::DateTime::parse_from_rfc3339(&s)
        .map(|dt| dt.with_timezone(&chrono::Utc))
        .map_err(|e| Error::internal(format!("invalid timestamp in db: {e}")))
}

/// Decode a nullable timestamp column (`None` → `None`).
fn parse_ts_opt(s: Option<String>) -> Result<Option<Timestamp>> {
    s.map(parse_ts).transpose()
}

#[async_trait]
impl IssueRepository for SqliteIssueRepository {
    async fn ingest_atomic(
        &self,
        upsert: IssueUpsert,
        event: crate::ports::NewEvent,
    ) -> Result<Option<(UpsertOutcome, crate::domain::Event)>> {
        if upsert.project_id != event.project_id {
            return Err(Error::validation(
                "event project does not match issue project",
            ));
        }
        retry_write(&self.write, "ingest event", || {
            self.ingest_once(&upsert, &event)
        })
        .await
    }

    async fn get_mute_schedule(&self, issue_id: Id) -> Result<Option<StoredMuteSchedule>> {
        let row = sqlx::query("SELECT start_minute, end_minute, timezone, version, pending FROM issue_mute_schedules WHERE issue_id = ?")
            .bind(issue_id.to_string()).fetch_optional(&self.db).await?;
        row.map(|row| {
            let start: i64 = row.try_get("start_minute")?;
            let end: i64 = row.try_get("end_minute")?;
            let timezone: String = row.try_get("timezone")?;
            let schedule = u16::try_from(start)
                .ok()
                .zip(u16::try_from(end).ok())
                .and_then(|(start, end)| MuteSchedule::new(start, end, &timezone))
                .ok_or_else(|| Error::internal("invalid stored mute schedule"))?;
            Ok(StoredMuteSchedule {
                schedule,
                version: parse_id(row.try_get("version")?)?,
                pending: row.try_get::<i64, _>("pending")? != 0,
            })
        })
        .transpose()
    }

    async fn save_mute_schedule(&self, issue_id: Id, schedule: &MuteSchedule) -> Result<()> {
        let version = Id::new_v4();
        retry_write(&self.write, "save issue mute schedule", || async {
            sqlx::query("INSERT INTO issue_mute_schedules (issue_id, start_minute, end_minute, timezone, version, pending) VALUES (?, ?, ?, ?, ?, 0) ON CONFLICT(issue_id) DO UPDATE SET start_minute = excluded.start_minute, end_minute = excluded.end_minute, timezone = excluded.timezone, version = excluded.version, pending = 0")
                .bind(issue_id.to_string()).bind(i64::from(schedule.start_minute)).bind(i64::from(schedule.end_minute)).bind(schedule.timezone.to_string()).bind(version.to_string()).execute(&self.db).await?;
            Ok(())
        }).await
    }

    async fn delete_mute_schedule(&self, issue_id: Id) -> Result<()> {
        retry_write(&self.write, "delete issue mute schedule", || async {
            sqlx::query("DELETE FROM issue_mute_schedules WHERE issue_id = ?")
                .bind(issue_id.to_string())
                .execute(&self.db)
                .await?;
            Ok(())
        })
        .await
    }

    async fn arm_mute_schedule(&self, issue_id: Id, version: Id) -> Result<bool> {
        retry_write(&self.write, "arm issue mute schedule", || async {
            Ok(sqlx::query("UPDATE issue_mute_schedules SET pending = 1 WHERE issue_id = ? AND version = ? AND pending = 0")
                .bind(issue_id.to_string()).bind(version.to_string()).execute(&self.db).await?.rows_affected() != 0)
        }).await
    }

    async fn claim_mute_schedule(&self, issue_id: Id, version: Id) -> Result<bool> {
        retry_write(&self.write, "claim issue mute schedule", || async {
            Ok(sqlx::query("UPDATE issue_mute_schedules SET pending = 0 WHERE issue_id = ? AND version = ? AND pending = 1")
                .bind(issue_id.to_string()).bind(version.to_string()).execute(&self.db).await?.rows_affected() != 0)
        }).await
    }

    async fn find_by_id(&self, id: Id) -> Result<Option<Issue>> {
        let sql = format!("SELECT {ISSUE_COLS} FROM issues WHERE id = ?");
        let row = sqlx::query(sqlx::AssertSqlSafe(&*sql))
            .bind(id.to_string())
            .fetch_optional(&self.db)
            .await?;
        row.as_ref().map(row_to_issue).transpose()
    }

    async fn find_by_short_id(&self, short_id: &str) -> Result<Option<Issue>> {
        let sql = format!("SELECT {ISSUE_COLS} FROM issues WHERE short_id = ?");
        let row = sqlx::query(sqlx::AssertSqlSafe(&*sql))
            .bind(short_id)
            .fetch_optional(&self.db)
            .await?;
        row.as_ref().map(row_to_issue).transpose()
    }

    async fn find_by_fingerprint(
        &self,
        project_id: Id,
        fingerprint: &str,
    ) -> Result<Option<Issue>> {
        let sql =
            format!("SELECT {ISSUE_COLS} FROM issues WHERE project_id = ? AND fingerprint = ?");
        let row = sqlx::query(sqlx::AssertSqlSafe(&*sql))
            .bind(project_id.to_string())
            .bind(fingerprint)
            .fetch_optional(&self.db)
            .await?;
        row.as_ref().map(row_to_issue).transpose()
    }

    async fn upsert_by_fingerprint(&self, upsert: IssueUpsert) -> Result<UpsertOutcome> {
        // This is the hottest write in the system (one per ingested event) and
        // the one that contends with every other writer, so it is retried as a
        // whole: `upsert_once` is a single transaction, hence safe to re-run.
        retry_write(&self.write, "upsert issue by fingerprint", || {
            self.upsert_once(&upsert)
        })
        .await
    }

    async fn set_status(&self, issue_id: Id, status: IssueStatus) -> Result<Issue> {
        // Any non-muted status clears the mute bookkeeping so a re-opened or
        // resolved issue never carries a stale expiry/threshold. (This method
        // is only used for resolve/unresolve; muting goes through `mute`.)
        let sql = format!(
            "UPDATE issues SET status = ?, \
                muted_at = NULL, muted_until = NULL, \
                mute_threshold = NULL, mute_window_seconds = NULL, \
                updated_at = ? \
             WHERE id = ? RETURNING {ISSUE_COLS}"
        );
        let row = sqlx::query(sqlx::AssertSqlSafe(&*sql))
            .bind(status.as_str())
            .bind(chrono::Utc::now().to_rfc3339())
            .bind(issue_id.to_string())
            .fetch_optional(&self.db)
            .await?;
        match row {
            Some(r) => row_to_issue(&r),
            None => Err(Error::not_found(format!("issue {issue_id}"))),
        }
    }

    async fn mute(&self, issue_id: Id, spec: MuteSpec, now: Timestamp) -> Result<Issue> {
        // Translate the spec into the three mutually-exclusive column groups;
        // `Forever` leaves period/rate NULL (only `muted_at` is recorded).
        let (until, threshold, window) = match spec {
            MuteSpec::Forever => (None, None, None),
            MuteSpec::Until(until) => (Some(until.to_rfc3339()), None, None),
            MuteSpec::EventRate {
                threshold,
                window_seconds,
            } => (None, Some(threshold), Some(window_seconds)),
        };
        let now = now.to_rfc3339();
        let sql = format!(
            "UPDATE issues SET status = 'muted', \
                muted_at = ?, muted_until = ?, \
                mute_threshold = ?, mute_window_seconds = ?, \
                updated_at = ? \
             WHERE id = ? RETURNING {ISSUE_COLS}"
        );
        let row = sqlx::query(sqlx::AssertSqlSafe(&*sql))
            .bind(&now)
            .bind(&until)
            .bind(threshold)
            .bind(window)
            .bind(&now)
            .bind(issue_id.to_string())
            .fetch_optional(&self.db)
            .await?;
        match row {
            Some(r) => row_to_issue(&r),
            None => Err(Error::not_found(format!("issue {issue_id}"))),
        }
    }

    async fn triage_scoped(
        &self,
        project_id: Id,
        owning_team: Option<Id>,
        issue_id: Id,
        triage: IssueTriage,
        now: Timestamp,
    ) -> Result<TriageOutcome> {
        let may_reopen = matches!(triage, IssueTriage::Unresolve);
        let fields = triage.fields(now);
        retry_write(&self.write, "triage scoped issue", || async {
            let mut tx = super::write::begin_write(&self.db).await?;
            super::require_writable_project(&mut tx, project_id, owning_team).await?;
            let reopened = if may_reopen {
                let status: String =
                    sqlx::query_scalar("SELECT status FROM issues WHERE id = ? AND project_id = ?")
                        .bind(issue_id.to_string())
                        .bind(project_id.to_string())
                        .fetch_optional(&mut *tx)
                        .await?
                        .ok_or_else(|| Error::not_found("issue"))?;
                status != IssueStatus::Unresolved.as_str()
            } else {
                false
            };
            let sql = format!(
                "UPDATE issues SET status = ?, muted_at = ?, muted_until = ?,
                 mute_threshold = ?, mute_window_seconds = ?, updated_at = ?
                 WHERE id = ? AND project_id = ? RETURNING {ISSUE_COLS}"
            );
            let row = sqlx::query(sqlx::AssertSqlSafe(&*sql))
                .bind(fields.status.as_str())
                .bind(fields.muted_at.map(|value| value.to_rfc3339()))
                .bind(fields.muted_until.map(|value| value.to_rfc3339()))
                .bind(fields.mute_threshold)
                .bind(fields.mute_window_seconds)
                .bind(now.to_rfc3339())
                .bind(issue_id.to_string())
                .bind(project_id.to_string())
                .fetch_optional(&mut *tx)
                .await?
                .ok_or_else(|| Error::not_found("issue"))?;
            let issue = row_to_issue(&row)?;
            tx.commit().await?;
            Ok(TriageOutcome { issue, reopened })
        })
        .await
    }

    async fn clear_expired_mutes(&self, now: Timestamp) -> Result<u64> {
        // Time-based mutes only (muted_until set & passed). Event-rate mutes
        // (muted_until NULL) are resurfaced by ingestion, never here.
        let result = sqlx::query(
            "UPDATE issues SET status = 'unresolved', \
                muted_at = NULL, muted_until = NULL, \
                mute_threshold = NULL, mute_window_seconds = NULL, \
                updated_at = ? \
             WHERE status = 'muted' AND muted_until IS NOT NULL AND muted_until <= ?",
        )
        .bind(now.to_rfc3339())
        .bind(now.to_rfc3339())
        .execute(&self.db)
        .await?;
        Ok(result.rows_affected())
    }

    async fn list(&self, project_id: Id, filter: IssueFilter) -> Result<Vec<Issue>> {
        // Each optional filter adds its predicate only when it is set. A static
        // `(? IS NULL OR status = ?)` form would hide the column from the
        // planner, so the `(project_id, status, last_seen)` index could not
        // serve the common "unresolved, newest first" page. Predicates are fixed
        // literals; every value is bound.
        let limit = filter.limit.unwrap_or(50).clamp(1, 500);
        let offset = filter.offset.unwrap_or(0).max(0);

        let mut sql = format!("SELECT {ISSUE_COLS} FROM issues WHERE project_id = ?");
        let mut binds = vec![project_id.to_string()];
        if let Some(team_id) = filter.owning_team {
            sql.push_str(
                " AND EXISTS (SELECT 1 FROM projects WHERE id = issues.project_id AND team_id = ?)",
            );
            binds.push(team_id.to_string());
        }
        let exact = [
            ("status", filter.status.map(|s| s.as_str().to_string())),
            ("level", filter.level),
            ("environment", filter.environment),
            ("release", filter.release),
        ];
        for (column, value) in exact {
            let Some(value) = value else { continue };
            sql.push_str(&format!(" AND {column} = ?"));
            binds.push(value);
        }
        if let Some(query) = filter.query {
            let like = format!("%{query}%");
            sql.push_str(" AND (title LIKE ? OR culprit LIKE ?)");
            binds.push(like.clone());
            binds.push(like);
        }

        // ORDER BY is selected from fixed literals via an exhaustive enum match
        // (never from raw user input), so it stays injection-safe.
        let order_by = match filter.sort {
            IssueSort::LastSeen => "last_seen DESC",
            IssueSort::EventCount => "event_count DESC, last_seen DESC",
        };
        sql.push_str(&format!(" ORDER BY {order_by}, id DESC LIMIT ? OFFSET ?"));

        let mut query = sqlx::query(sqlx::AssertSqlSafe(&*sql));
        for value in binds {
            query = query.bind(value);
        }
        let rows = query.bind(limit).bind(offset).fetch_all(&self.db).await?;
        rows.iter().map(row_to_issue).collect()
    }

    async fn unresolved_counts(&self, project_ids: &[Id]) -> Result<HashMap<Id, i64>> {
        if project_ids.is_empty() {
            return Ok(HashMap::new());
        }

        // Bind every id as a parameter (the count is bounded by the caller's
        // project list, never user-supplied text) so the IN-list stays
        // injection-safe. Projects with zero unresolved issues drop out of the
        // GROUP BY and are simply absent from the returned map.
        let placeholders = vec!["?"; project_ids.len()].join(",");
        let sql = format!(
            "SELECT project_id, COUNT(*) AS cnt FROM issues \
             WHERE status = 'unresolved' AND project_id IN ({placeholders}) \
             GROUP BY project_id"
        );
        let mut query = sqlx::query(sqlx::AssertSqlSafe(&*sql));
        for id in project_ids {
            query = query.bind(id.to_string());
        }
        let rows = query.fetch_all(&self.db).await?;

        let mut counts = HashMap::with_capacity(rows.len());
        for row in &rows {
            let project_id = parse_id(row.try_get::<String, _>("project_id")?)?;
            counts.insert(project_id, row.try_get::<i64, _>("cnt")?);
        }
        Ok(counts)
    }

    async fn last_seen_per_project(&self, project_ids: &[Id]) -> Result<HashMap<Id, Timestamp>> {
        if project_ids.is_empty() {
            return Ok(HashMap::new());
        }
        let placeholders = vec!["?"; project_ids.len()].join(",");
        let sql = format!(
            "SELECT project_id, MAX(last_seen) AS last_seen FROM issues \
             WHERE status = 'unresolved' AND project_id IN ({placeholders}) \
             GROUP BY project_id"
        );
        let mut query = sqlx::query(sqlx::AssertSqlSafe(&*sql));
        for id in project_ids {
            query = query.bind(id.to_string());
        }
        let rows = query.fetch_all(&self.db).await?;
        let mut result = HashMap::with_capacity(rows.len());
        for row in &rows {
            let project_id = parse_id(row.try_get::<String, _>("project_id")?)?;
            let last_seen = parse_ts(row.try_get::<String, _>("last_seen")?)?;
            result.insert(project_id, last_seen);
        }
        Ok(result)
    }

    async fn override_fingerprint(&self, issue_id: Id, new_fingerprint: String) -> Result<Issue> {
        retry_write(&self.write, "override issue fingerprint", || {
            self.override_fingerprint_once(issue_id, &new_fingerprint)
        })
        .await
    }

    async fn delete(&self, id: Id) -> Result<()> {
        sqlx::query("DELETE FROM issues WHERE id = ?")
            .bind(id.to_string())
            .execute(&self.db)
            .await?;
        Ok(())
    }
}
