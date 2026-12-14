//! Issue API handlers (Issues).
//!
//! Session-cookie auth; access scoped to projects the caller can view.
//! Members and admins may both resolve/mute issues.

// Guards return `Result<T, Response>`; axum's `Response` is large — acceptable
// for these short-circuit helpers.
#![allow(clippy::result_large_err)]

use std::str::FromStr;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use chrono::Datelike as _;
use serde::{Deserialize, Serialize};

use crate::api::projects::{CurrentUser, error_response, require_member, resolve_project};
use crate::domain::{Event, Id, Issue, IssueStatus, MuteSchedule, MuteSpec, Project};
use crate::ports::{IssueFilter, IssueSort};
use crate::state::AppState;

/// Query parameters for the issues list (filter by status).
#[derive(Debug, Deserialize, Default)]
pub struct IssueListQuery {
    /// Filter by status: `unresolved` | `resolved` | `muted`.
    #[serde(default)]
    pub status: Option<String>,
    /// Exact-match severity level (`error`, `warning`, ...); free-form per Sentry.
    #[serde(default)]
    pub level: Option<String>,
    /// Exact-match environment (`production`, `staging`, ...).
    #[serde(default)]
    pub environment: Option<String>,
    /// Exact-match release (version/build identifier).
    #[serde(default)]
    pub release: Option<String>,
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub limit: Option<i64>,
    #[serde(default)]
    pub offset: Option<i64>,
    /// Sort order: `recency`/`last_seen` (default) or `frequency`/`event_count`.
    #[serde(default)]
    pub sort: Option<String>,
}

/// Issue as returned to the client.
///
/// Both ids are short public ids, not UUIDs: `id` is the issue's own short id and
/// `project_id` is the parent project's short id — the frontend uses the latter
/// to build the back-link to the project page. See [`IssueView::from_issue`].
#[derive(Debug, Serialize)]
pub struct IssueView {
    pub id: String,
    pub project_id: String,
    pub fingerprint: String,
    pub title: String,
    pub culprit: Option<String>,
    pub level: Option<String>,
    pub environment: Option<String>,
    pub release: Option<String>,
    pub status: IssueStatus,
    /// Time-based mute expiry, if the issue is muted until a fixed time.
    pub muted_until: Option<crate::domain::Timestamp>,
    /// Event-rate mute threshold, if the issue is muted under a rate condition.
    pub mute_threshold: Option<i64>,
    /// Rolling window (seconds) paired with [`mute_threshold`](Self::mute_threshold).
    pub mute_window_seconds: Option<i64>,
    pub first_seen: crate::domain::Timestamp,
    pub last_seen: crate::domain::Timestamp,
    pub event_count: i64,
}

impl IssueView {
    /// Build a view from an issue plus its parent project's slug.
    ///
    /// `project_slug` cannot be derived from the issue alone (it carries the
    /// project UUID), so callers pass it in from the resolved/loaded project.
    pub fn from_issue(issue: Issue, project_slug: String) -> Self {
        IssueView {
            id: issue.short_id,
            project_id: project_slug,
            fingerprint: issue.fingerprint,
            title: issue.title,
            culprit: issue.culprit,
            level: issue.level,
            environment: issue.environment,
            release: issue.release,
            status: issue.status,
            muted_until: issue.muted_until,
            mute_threshold: issue.mute_threshold,
            mute_window_seconds: issue.mute_window_seconds,
            first_seen: issue.first_seen,
            last_seen: issue.last_seen,
            event_count: issue.event_count,
        }
    }
}

/// Event as returned to the client (full payload preserved).
#[derive(Debug, Serialize)]
pub struct EventView {
    pub id: Id,
    pub event_id: String,
    pub issue_id: Id,
    pub project_id: Id,
    pub payload: serde_json::Value,
    pub received_at: crate::domain::Timestamp,
}

impl From<Event> for EventView {
    fn from(event: Event) -> Self {
        EventView {
            id: event.id,
            event_id: event.event_id,
            issue_id: event.issue_id,
            project_id: event.project_id,
            payload: event.payload,
            received_at: event.received_at,
        }
    }
}

/// Translate an [`IssueListQuery`] into a domain [`IssueFilter`], validating the
/// status string.
fn to_filter(query: IssueListQuery) -> std::result::Result<IssueFilter, Response> {
    let status = match query.status.as_deref() {
        Some(s) if !s.trim().is_empty() => Some(IssueStatus::from_str(s.trim()).map_err(|_| {
            crate::api::projects::json_error(StatusCode::BAD_REQUEST, "invalid status filter")
        })?),
        _ => None,
    };

    if let Some(limit) = query.limit
        && limit < 0
    {
        return Err(crate::api::projects::json_error(
            StatusCode::BAD_REQUEST,
            "limit must be non-negative",
        ));
    }
    if let Some(offset) = query.offset
        && offset < 0
    {
        return Err(crate::api::projects::json_error(
            StatusCode::BAD_REQUEST,
            "offset must be non-negative",
        ));
    }

    let sort = match query.sort.as_deref().map(str::trim) {
        None | Some("") => IssueSort::default(),
        Some("recency") | Some("last_seen") => IssueSort::LastSeen,
        Some("frequency") | Some("event_count") => IssueSort::EventCount,
        Some(_) => {
            return Err(crate::api::projects::json_error(
                StatusCode::BAD_REQUEST,
                "invalid sort",
            ));
        }
    };

    // level/environment/release are free-form per Sentry — do NOT validate
    // against an enum (that would reject valid levels). Only blank-guard them so
    // empty query params become None (mirrors the `query` blank-guard).
    let blank_to_none = |s: Option<String>| s.filter(|v| !v.trim().is_empty());

    Ok(IssueFilter {
        owning_team: None,
        status,
        level: blank_to_none(query.level),
        environment: blank_to_none(query.environment),
        release: blank_to_none(query.release),
        query: query.query.filter(|q| !q.trim().is_empty()),
        limit: query.limit,
        offset: query.offset,
        sort,
    })
}

/// Shared implementation for `GET /projects/{id}/issues` (issues list).
///
/// Invoked from [`crate::api::projects::list_issues`] so the issue DTO lives
/// here in one place.
pub async fn list_for_project(
    state: AppState,
    CurrentUser(user): CurrentUser,
    raw_project_id: String,
    query: IssueListQuery,
) -> Response {
    let project = match resolve_project(&state, &raw_project_id).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };

    if let Err(resp) = require_member(&state, &user, project.id).await {
        return resp;
    }

    let filter = match to_filter(query) {
        Ok(f) => f,
        Err(resp) => return resp,
    };

    match state.issues.list(project.id, filter).await {
        Ok(issues) => {
            let views: Vec<IssueView> = issues
                .into_iter()
                .map(|i| IssueView::from_issue(i, project.slug.clone()))
                .collect();
            Json(views).into_response()
        }
        Err(err) => error_response(err),
    }
}

/// Build the default issue list for a project — unresolved issues, most-recent
/// first — matching the project page's initial (unfiltered) view.
///
/// Used by [`crate::api::projects::get`] to seed the project detail response so
/// the page renders its default issue list without a follow-up request. The
/// caller is responsible for access checks (the project detail handler already
/// runs `require_member`).
pub async fn default_project_issues(
    state: &AppState,
    project: &Project,
) -> Result<Vec<IssueView>, crate::error::Error> {
    let filter = IssueFilter {
        status: Some(IssueStatus::Unresolved),
        ..IssueFilter::default()
    };
    let issues = state.issues.list(project.id, filter).await?;
    Ok(issues
        .into_iter()
        .map(|i| IssueView::from_issue(i, project.slug.clone()))
        .collect())
}

/// Resolve an issue by its short public id and verify the caller may view its
/// project; returns the issue together with its parent project.
///
/// The project is returned so callers can build [`IssueView`]s (which need the
/// project's slug) without a second lookup.
async fn authorize_issue(
    state: &AppState,
    user: &crate::domain::User,
    raw_id: &str,
) -> std::result::Result<(Issue, Project), Response> {
    let issue = state
        .issues
        .find_by_short_id(raw_id)
        .await
        .map_err(error_response)?
        .ok_or_else(|| {
            crate::api::projects::json_error(StatusCode::NOT_FOUND, "issue not found")
        })?;
    let project = state
        .projects
        .find_by_id(issue.project_id)
        .await
        .map_err(error_response)?
        .ok_or_else(|| {
            crate::api::projects::json_error(StatusCode::NOT_FOUND, "project not found")
        })?;
    require_member(state, user, project.id).await?;
    Ok((issue, project))
}

/// `GET /issues/{id}` — issue detail (issue + latest event for the viewer).
pub async fn get(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Path(id): Path<String>,
) -> Response {
    let (issue, project) = match authorize_issue(&state, &user, &id).await {
        Ok(pair) => pair,
        Err(resp) => return resp,
    };

    let latest = match state.events.latest_for_issue(issue.id).await {
        Ok(ev) => ev.map(EventView::from),
        Err(err) => return error_response(err),
    };

    let mute_schedule = match state.issues.get_mute_schedule(issue.id).await {
        Ok(schedule) => schedule.map(|stored| MuteScheduleView {
            start_minute: stored.schedule.start_minute,
            end_minute: stored.schedule.end_minute,
            timezone: stored.schedule.timezone.to_string(),
            active: stored.schedule.is_active(state.clock.now()),
        }),
        Err(err) => return error_response(err),
    };

    #[derive(Serialize)]
    struct IssueDetail {
        #[serde(flatten)]
        issue: IssueView,
        latest_event: Option<EventView>,
        mute_schedule: Option<MuteScheduleView>,
    }

    Json(IssueDetail {
        issue: IssueView::from_issue(issue, project.slug),
        latest_event: latest,
        mute_schedule,
    })
    .into_response()
}

#[derive(Serialize)]
struct MuteScheduleView {
    start_minute: u16,
    end_minute: u16,
    timezone: String,
    active: bool,
}

#[derive(Deserialize)]
pub struct MuteScheduleRequest {
    start_minute: u16,
    end_minute: u16,
    timezone: String,
}

pub async fn save_mute_schedule(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Path(id): Path<String>,
    body: Result<Json<MuteScheduleRequest>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let (issue, _) = match authorize_issue(&state, &user, &id).await {
        Ok(pair) => pair,
        Err(resp) => return resp,
    };
    let Ok(Json(req)) = body else {
        return crate::api::projects::json_error(StatusCode::BAD_REQUEST, "invalid mute schedule");
    };
    let Some(schedule) = MuteSchedule::new(req.start_minute, req.end_minute, &req.timezone) else {
        return crate::api::projects::json_error(StatusCode::BAD_REQUEST, "invalid mute schedule");
    };
    match state.issues.save_mute_schedule(issue.id, &schedule).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(err) => error_response(err),
    }
}

pub async fn delete_mute_schedule(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Path(id): Path<String>,
) -> Response {
    let (issue, _) = match authorize_issue(&state, &user, &id).await {
        Ok(pair) => pair,
        Err(resp) => return resp,
    };
    match state.issues.delete_mute_schedule(issue.id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(err) => error_response(err),
    }
}

/// Query parameters for `GET /issues/{id}/events`.
#[derive(Debug, Deserialize)]
pub struct EventsQuery {
    #[serde(default = "default_events_limit")]
    pub limit: i64,
}

fn default_events_limit() -> i64 {
    50
}

/// `GET /issues/{id}/events` — events for an issue (newest first).
pub async fn list_events(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Path(id): Path<String>,
    Query(q): Query<EventsQuery>,
) -> Response {
    let (issue, _project) = match authorize_issue(&state, &user, &id).await {
        Ok(pair) => pair,
        Err(resp) => return resp,
    };

    let limit = q.limit.clamp(1, 200);
    match state.events.recent_events(issue.id, limit).await {
        Ok(events) => {
            let views: Vec<EventView> = events.into_iter().map(EventView::from).collect();
            Json(views).into_response()
        }
        Err(err) => error_response(err),
    }
}

/// `POST /issues/{id}/resolve` — mark resolved.
pub async fn resolve(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Path(id): Path<String>,
) -> Response {
    set_status(state, user, id, IssueStatus::Resolved).await
}

/// Request body for `POST /issues/{id}/mute`.
///
/// Three mutually-exclusive shapes (validated by [`MuteRequest::to_spec`]):
///   * empty body → mute forever;
///   * `{ "duration_seconds": N }` → time-based mute, auto-unmutes after `N`s;
///   * `{ "events": N, "window_seconds": W }` → event-rate mute, auto-unmutes
///     once `N` events arrive within a rolling `W`-second window.
#[derive(Debug, Deserialize, Default)]
pub struct MuteRequest {
    #[serde(default)]
    pub duration_seconds: Option<i64>,
    #[serde(default)]
    pub events: Option<i64>,
    #[serde(default)]
    pub window_seconds: Option<i64>,
}

impl MuteRequest {
    /// Validate and resolve the request into a [`MuteSpec`] anchored at `now`.
    ///
    /// Rejects mixing the duration and event-rate shapes, a partial event-rate
    /// pair, and non-positive values.
    pub(super) fn to_spec(
        &self,
        now: crate::domain::Timestamp,
    ) -> std::result::Result<MuteSpec, &'static str> {
        let has_duration = self.duration_seconds.is_some();
        let has_rate = self.events.is_some() || self.window_seconds.is_some();
        if has_duration && has_rate {
            return Err("specify either duration_seconds or events/window_seconds, not both");
        }

        if let Some(secs) = self.duration_seconds {
            if secs <= 0 {
                return Err("duration_seconds must be positive");
            }
            let until = chrono::TimeDelta::try_seconds(secs)
                .and_then(|duration| now.checked_add_signed(duration))
                .filter(|until| until.year() <= 9999)
                .ok_or("duration_seconds is out of range")?;
            return Ok(MuteSpec::Until(until));
        }

        if has_rate {
            let (Some(events), Some(window_seconds)) = (self.events, self.window_seconds) else {
                return Err("event-rate mute requires both events and window_seconds");
            };
            if events <= 0 || window_seconds <= 0 {
                return Err("events and window_seconds must be positive");
            }
            if chrono::TimeDelta::try_seconds(window_seconds)
                .and_then(|window| now.checked_sub_signed(window))
                .is_none()
            {
                return Err("window_seconds is out of range");
            }
            return Ok(MuteSpec::EventRate {
                threshold: events,
                window_seconds,
            });
        }

        Ok(MuteSpec::Forever)
    }
}

/// `POST /issues/{id}/mute` — mute the issue, optionally for a period or until
/// it exceeds an event rate.
///
/// Mute keeps accepting and counting events; it only suppresses notifications.
/// It never affects ingestion. A time-based mute is auto-cleared by the
/// scheduler; an event-rate mute is auto-cleared by ingestion.
///
/// NOTE: the JSON body extractor consumes the request body, so it MUST be the
/// LAST extractor.
pub async fn mute(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Path(id): Path<String>,
    body: Option<Json<MuteRequest>>,
) -> Response {
    let req = body.map(|Json(r)| r).unwrap_or_default();
    let spec = match req.to_spec(state.clock.now()) {
        Ok(spec) => spec,
        Err(msg) => return crate::api::projects::json_error(StatusCode::BAD_REQUEST, msg),
    };

    let (issue, project) = match authorize_issue(&state, &user, &id).await {
        Ok(pair) => pair,
        Err(resp) => return resp,
    };

    match state.issues.mute(issue.id, spec, state.clock.now()).await {
        Ok(issue) => {
            tracing::info!(issue_id = %issue.id, project_id = %issue.project_id, status = ?issue.status, "issue updated");
            Json(IssueView::from_issue(issue, project.slug)).into_response()
        }
        Err(err) => error_response(err),
    }
}

/// `POST /issues/{id}/unresolve` — re-open a resolved/muted issue.
pub async fn unresolve(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Path(id): Path<String>,
) -> Response {
    set_status(state, user, id, IssueStatus::Unresolved).await
}

/// Request body for `PATCH /issues/{id}/fingerprint`.
#[derive(Debug, Deserialize)]
pub struct UpdateFingerprintRequest {
    pub fingerprint: String,
}

/// `PATCH /issues/{id}/fingerprint` — override an issue fingerprint (merge /
/// split). If another issue in the project already holds the new fingerprint,
/// the two are merged and the surviving issue is returned (its id may differ
/// from `{id}` only in that the *other* row is the one removed; the row
/// addressed by `{id}` always survives). Authorized via project membership.
///
/// NOTE: the JSON body extractor consumes the request body, so it MUST be the
/// LAST extractor (mirrors `projects::update`).
pub async fn update_fingerprint(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Path(id): Path<String>,
    Json(req): Json<UpdateFingerprintRequest>,
) -> Response {
    let trimmed = req.fingerprint.trim();
    if trimmed.is_empty() {
        return crate::api::projects::json_error(
            StatusCode::BAD_REQUEST,
            "fingerprint must not be empty",
        );
    }

    let (issue, project) = match authorize_issue(&state, &user, &id).await {
        Ok(pair) => pair,
        Err(resp) => return resp,
    };

    match state
        .issues
        .override_fingerprint(issue.id, trimmed.to_string())
        .await
    {
        // The surviving issue stays in the same project, so its short id is the
        // one we already loaded.
        Ok(issue) => {
            tracing::info!(issue_id = %issue.id, project_id = %issue.project_id, status = ?issue.status, "issue updated");
            Json(IssueView::from_issue(issue, project.slug)).into_response()
        }
        Err(err) => error_response(err),
    }
}

/// Shared status-transition helper for resolve/mute/unresolve.
async fn set_status(
    state: AppState,
    user: crate::domain::User,
    raw_id: String,
    status: IssueStatus,
) -> Response {
    let (issue, project) = match authorize_issue(&state, &user, &raw_id).await {
        Ok(pair) => pair,
        Err(resp) => return resp,
    };

    let reopened = issue.status != IssueStatus::Unresolved && status == IssueStatus::Unresolved;
    match state.issues.set_status(issue.id, status).await {
        Ok(issue) => {
            if reopened {
                notify_manual_reopen(&state, &project, &issue).await;
            }
            tracing::info!(issue_id = %issue.id, project_id = %issue.project_id, status = ?issue.status, "issue updated");
            Json(IssueView::from_issue(issue, project.slug)).into_response()
        }
        Err(err) => error_response(err),
    }
}

pub(super) async fn notify_manual_reopen(state: &AppState, project: &Project, issue: &Issue) {
    if project.muted || project.orphaned_at.is_some() {
        return;
    }
    let result = async {
        if state
            .issues
            .get_mute_schedule(issue.id)
            .await?
            .is_some_and(|entry| entry.schedule.is_active(state.clock.now()))
        {
            return Ok(());
        }
        crate::alertmanager::notify(state, project, issue, "regression").await
    }
    .await;
    if let Err(error) = result {
        tracing::warn!(%error, issue_id = %issue.id, channel = "alertmanager", "notification delivery failed");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mute_request_empty_is_forever() {
        let now = chrono::Utc::now();
        let spec = MuteRequest::default().to_spec(now).expect("valid");
        assert_eq!(spec, MuteSpec::Forever);
    }

    #[test]
    fn mute_request_duration_resolves_to_until() {
        let now = chrono::Utc::now();
        let req = MuteRequest {
            duration_seconds: Some(86_400),
            ..Default::default()
        };
        match req.to_spec(now).expect("valid") {
            MuteSpec::Until(until) => {
                assert_eq!((until - now).num_seconds(), 86_400);
            }
            other => panic!("expected Until, got {other:?}"),
        }
    }

    #[test]
    fn mute_request_event_rate_resolves() {
        let req = MuteRequest {
            events: Some(5),
            window_seconds: Some(3600),
            ..Default::default()
        };
        assert_eq!(
            req.to_spec(chrono::Utc::now()).expect("valid"),
            MuteSpec::EventRate {
                threshold: 5,
                window_seconds: 3600,
            }
        );
    }

    #[test]
    fn mute_request_rejects_mixing_duration_and_rate() {
        let req = MuteRequest {
            duration_seconds: Some(86_400),
            events: Some(5),
            window_seconds: Some(3600),
        };
        assert!(req.to_spec(chrono::Utc::now()).is_err());
    }

    #[test]
    fn mute_request_rejects_partial_event_rate() {
        let req = MuteRequest {
            events: Some(5),
            ..Default::default()
        };
        assert!(req.to_spec(chrono::Utc::now()).is_err());
    }

    #[test]
    fn mute_request_rejects_non_positive_values() {
        let zero_duration = MuteRequest {
            duration_seconds: Some(0),
            ..Default::default()
        };
        assert!(zero_duration.to_spec(chrono::Utc::now()).is_err());

        let zero_events = MuteRequest {
            events: Some(0),
            window_seconds: Some(3600),
            ..Default::default()
        };
        assert!(zero_events.to_spec(chrono::Utc::now()).is_err());
    }

    #[test]
    fn to_filter_parses_status_and_passes_paging() {
        let q = IssueListQuery {
            status: Some("resolved".into()),
            query: Some("boom".into()),
            limit: Some(10),
            offset: Some(5),
            sort: None,
            ..Default::default()
        };
        let f = to_filter(q).expect("valid filter");
        assert_eq!(f.status, Some(IssueStatus::Resolved));
        assert_eq!(f.query.as_deref(), Some("boom"));
        assert_eq!(f.limit, Some(10));
        assert_eq!(f.offset, Some(5));
        assert_eq!(f.sort, IssueSort::LastSeen);
    }

    #[test]
    fn to_filter_maps_level_environment_release() {
        let q = IssueListQuery {
            level: Some("error".into()),
            environment: Some("production".into()),
            release: Some("1.2.3".into()),
            ..Default::default()
        };
        let f = to_filter(q).expect("valid filter");
        assert_eq!(f.level.as_deref(), Some("error"));
        assert_eq!(f.environment.as_deref(), Some("production"));
        assert_eq!(f.release.as_deref(), Some("1.2.3"));
    }

    #[test]
    fn to_filter_blank_level_environment_release_become_none() {
        let q = IssueListQuery {
            level: Some("  ".into()),
            environment: Some("".into()),
            release: Some("\t".into()),
            ..Default::default()
        };
        let f = to_filter(q).expect("valid filter");
        assert_eq!(f.level, None);
        assert_eq!(f.environment, None);
        assert_eq!(f.release, None);
    }

    #[test]
    fn to_filter_default_sort_is_last_seen() {
        let q = IssueListQuery {
            sort: None,
            ..Default::default()
        };
        let f = to_filter(q).expect("valid");
        assert_eq!(f.sort, IssueSort::LastSeen);
        assert_eq!(f.sort, IssueFilter::default().sort);
    }

    #[test]
    fn to_filter_maps_recency_and_last_seen_to_last_seen() {
        for value in ["recency", "last_seen"] {
            let q = IssueListQuery {
                sort: Some(value.into()),
                ..Default::default()
            };
            assert_eq!(
                to_filter(q).expect("valid").sort,
                IssueSort::LastSeen,
                "{value} should map to LastSeen"
            );
        }
    }

    #[test]
    fn to_filter_maps_frequency_and_event_count_to_event_count() {
        for value in ["frequency", "event_count"] {
            let q = IssueListQuery {
                sort: Some(value.into()),
                ..Default::default()
            };
            assert_eq!(
                to_filter(q).expect("valid").sort,
                IssueSort::EventCount,
                "{value} should map to EventCount"
            );
        }
    }

    #[test]
    fn to_filter_rejects_invalid_sort() {
        let q = IssueListQuery {
            sort: Some("sideways".into()),
            ..Default::default()
        };
        let resp = to_filter(q).expect_err("should reject");
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }

    #[test]
    fn to_filter_empty_status_is_none() {
        let q = IssueListQuery {
            status: Some("  ".into()),
            ..Default::default()
        };
        let f = to_filter(q).expect("valid");
        assert_eq!(f.status, None);
    }

    #[test]
    fn to_filter_rejects_invalid_status() {
        let q = IssueListQuery {
            status: Some("nope".into()),
            ..Default::default()
        };
        let resp = to_filter(q).expect_err("should reject");
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }

    #[test]
    fn to_filter_rejects_negative_paging() {
        let neg_limit = IssueListQuery {
            limit: Some(-1),
            ..Default::default()
        };
        assert_eq!(
            to_filter(neg_limit).expect_err("reject").status(),
            StatusCode::BAD_REQUEST
        );

        let neg_offset = IssueListQuery {
            offset: Some(-1),
            ..Default::default()
        };
        assert_eq!(
            to_filter(neg_offset).expect_err("reject").status(),
            StatusCode::BAD_REQUEST
        );
    }

    #[test]
    fn to_filter_blank_query_becomes_none() {
        let q = IssueListQuery {
            query: Some("   ".into()),
            ..Default::default()
        };
        assert_eq!(to_filter(q).expect("valid").query, None);
    }

    #[test]
    fn default_events_limit_is_fifty() {
        assert_eq!(default_events_limit(), 50);
    }
}
