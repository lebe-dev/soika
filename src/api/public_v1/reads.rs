use axum::{Extension, Json, extract::State};
use serde::{Deserialize, Serialize};

use super::views::{
    EventDetail, EventView, IssueView, MemberView, ProjectView, TeamView, UserView,
};
use super::{ApiError, ApiPath, ApiQuery, scoped_issue, scoped_project, scoped_team};
use crate::domain::{ApiTokenPrincipal, Id, IssueStatus, Project, TokenScope};
use crate::error::{Error, Result};
use crate::ports::{IssueFilter, IssueSort};
use crate::state::AppState;

const DEFAULT_LIMIT: i64 = 50;
const MAX_LIMIT: i64 = 100;

#[derive(Deserialize)]
pub(super) struct PageQuery {
    limit: Option<i64>,
    offset: Option<i64>,
}

#[derive(Clone, Copy)]
struct Pagination {
    limit: i64,
    offset: i64,
}

impl Pagination {
    fn new(limit: Option<i64>, offset: Option<i64>) -> Result<Self> {
        let limit = limit.unwrap_or(DEFAULT_LIMIT);
        let offset = offset.unwrap_or_default();
        if !(1..=MAX_LIMIT).contains(&limit) {
            return Err(Error::validation(format!(
                "limit must be between 1 and {MAX_LIMIT}"
            )));
        }
        if offset < 0 {
            return Err(Error::validation("offset must be non-negative"));
        }
        Ok(Self { limit, offset })
    }

    fn in_memory<T>(self, items: impl Iterator<Item = T>) -> Json<Page<T>> {
        let offset = usize::try_from(self.offset).unwrap_or(usize::MAX);
        self.collect_page(items.skip(offset))
    }

    fn collect_page<T>(self, items: impl Iterator<Item = T>) -> Json<Page<T>> {
        let limit = self.limit as usize;
        let mut items: Vec<_> = items.take(limit + 1).collect();
        let next_offset = if items.len() > limit {
            items.truncate(limit);
            self.offset.checked_add(self.limit)
        } else {
            None
        };
        Json(Page {
            items,
            limit: self.limit,
            offset: self.offset,
            next_offset,
        })
    }
}

impl TryFrom<PageQuery> for Pagination {
    type Error = Error;

    fn try_from(query: PageQuery) -> Result<Self> {
        Self::new(query.limit, query.offset)
    }
}

#[derive(Serialize)]
pub(super) struct Page<T> {
    items: Vec<T>,
    limit: i64,
    offset: i64,
    next_offset: Option<i64>,
}

type PublicResult<T> = std::result::Result<Json<T>, ApiError>;

pub(super) async fn projects(
    State(state): State<AppState>,
    Extension(principal): Extension<ApiTokenPrincipal>,
    ApiQuery(query): ApiQuery<PageQuery>,
) -> PublicResult<Page<ProjectView>> {
    let page = Pagination::try_from(query)?;
    let projects = match principal.scope {
        TokenScope::Instance => state.projects.list().await?,
        TokenScope::Team(id) => state.projects.list_for_team(id).await?,
        TokenScope::Project(id) => state.projects.find_by_id(id).await?.into_iter().collect(),
    };
    Ok(project_page(projects, page))
}

pub(super) async fn project(
    State(state): State<AppState>,
    Extension(principal): Extension<ApiTokenPrincipal>,
    ApiPath(id): ApiPath<Id>,
) -> PublicResult<ProjectView> {
    let project = scoped_project(&state, principal, id).await?;
    Ok(Json(project.into()))
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum SortOrder {
    #[default]
    LastSeen,
    EventCount,
}

#[derive(Deserialize)]
pub(super) struct IssueQuery {
    limit: Option<i64>,
    offset: Option<i64>,
    status: Option<IssueStatus>,
    level: Option<String>,
    environment: Option<String>,
    release: Option<String>,
    query: Option<String>,
    #[serde(default)]
    sort: SortOrder,
}

pub(super) async fn issues(
    State(state): State<AppState>,
    Extension(principal): Extension<ApiTokenPrincipal>,
    ApiPath(id): ApiPath<Id>,
    ApiQuery(query): ApiQuery<IssueQuery>,
) -> PublicResult<Page<IssueView>> {
    let project = scoped_project(&state, principal, id).await?;
    let page = Pagination::new(query.limit, query.offset)?;
    let sort = match query.sort {
        SortOrder::LastSeen => IssueSort::LastSeen,
        SortOrder::EventCount => IssueSort::EventCount,
    };
    let blank_to_none = |value: Option<String>| value.filter(|v| !v.trim().is_empty());
    let filter = IssueFilter {
        status: query.status,
        level: blank_to_none(query.level),
        environment: blank_to_none(query.environment),
        release: blank_to_none(query.release),
        query: blank_to_none(query.query),
        limit: Some(page.limit + 1),
        offset: Some(page.offset),
        sort,
    };
    let issues = state.issues.list(project.id, filter).await?;
    Ok(page.collect_page(issues.into_iter().map(IssueView::from)))
}

pub(super) async fn issue(
    State(state): State<AppState>,
    Extension(principal): Extension<ApiTokenPrincipal>,
    ApiPath((project_id, issue_id)): ApiPath<(Id, Id)>,
) -> PublicResult<IssueView> {
    let (_, issue) = scoped_issue(&state, principal, project_id, issue_id).await?;
    Ok(Json(issue.into()))
}

pub(super) async fn events(
    State(state): State<AppState>,
    Extension(principal): Extension<ApiTokenPrincipal>,
    ApiPath((project_id, issue_id)): ApiPath<(Id, Id)>,
    ApiQuery(query): ApiQuery<PageQuery>,
) -> PublicResult<Page<EventView>> {
    let (project, issue) = scoped_issue(&state, principal, project_id, issue_id).await?;
    let page = Pagination::try_from(query)?;
    let events = state
        .events
        .list_summaries(project.id, issue.id, page.limit + 1, page.offset)
        .await?;
    Ok(page.collect_page(events.into_iter().map(EventView::from)))
}

pub(super) async fn event(
    State(state): State<AppState>,
    Extension(principal): Extension<ApiTokenPrincipal>,
    ApiPath((project_id, issue_id, event_id)): ApiPath<(Id, Id, Id)>,
) -> PublicResult<EventDetail> {
    let (project, issue) = scoped_issue(&state, principal, project_id, issue_id).await?;
    let event = state
        .events
        .find_for_issue(project.id, issue.id, event_id)
        .await?
        .ok_or_else(|| Error::not_found("event"))?;
    Ok(Json(event.into()))
}

pub(super) async fn teams(
    State(state): State<AppState>,
    Extension(principal): Extension<ApiTokenPrincipal>,
    ApiQuery(query): ApiQuery<PageQuery>,
) -> PublicResult<Page<TeamView>> {
    let page = Pagination::try_from(query)?;
    let mut teams = match principal.scope {
        TokenScope::Instance => state.teams.list().await?,
        TokenScope::Team(id) => state.teams.find_by_id(id).await?.into_iter().collect(),
        TokenScope::Project(_) => {
            return Err(Error::Forbidden("token cannot list teams".into()).into());
        }
    };
    teams.sort_unstable_by(|left, right| left.name.cmp(&right.name));
    Ok(page.in_memory(teams.into_iter().map(TeamView::from)))
}

pub(super) async fn team(
    State(state): State<AppState>,
    Extension(principal): Extension<ApiTokenPrincipal>,
    ApiPath(id): ApiPath<Id>,
) -> PublicResult<TeamView> {
    let team = scoped_team(&state, principal, id).await?;
    Ok(Json(team.into()))
}

pub(super) async fn members(
    State(state): State<AppState>,
    Extension(principal): Extension<ApiTokenPrincipal>,
    ApiPath(id): ApiPath<Id>,
    ApiQuery(query): ApiQuery<PageQuery>,
) -> PublicResult<Page<MemberView>> {
    let team = scoped_team(&state, principal, id).await?;
    let page = Pagination::try_from(query)?;
    let mut members = state.teams.members(team.id).await?;
    members.sort_unstable_by(|(left, _), (right, _)| {
        (&left.display_name, left.id).cmp(&(&right.display_name, right.id))
    });
    Ok(page.in_memory(members.into_iter().map(MemberView::from)))
}

pub(super) async fn team_projects(
    State(state): State<AppState>,
    Extension(principal): Extension<ApiTokenPrincipal>,
    ApiPath(id): ApiPath<Id>,
    ApiQuery(query): ApiQuery<PageQuery>,
) -> PublicResult<Page<ProjectView>> {
    let team = scoped_team(&state, principal, id).await?;
    let page = Pagination::try_from(query)?;
    Ok(project_page(
        state.projects.list_for_team(team.id).await?,
        page,
    ))
}

fn project_page(mut projects: Vec<Project>, page: Pagination) -> Json<Page<ProjectView>> {
    projects.sort_unstable_by(|left, right| (&left.name, left.id).cmp(&(&right.name, right.id)));
    page.in_memory(projects.into_iter().map(ProjectView::from))
}

pub(super) async fn users(
    State(state): State<AppState>,
    Extension(principal): Extension<ApiTokenPrincipal>,
    ApiQuery(query): ApiQuery<PageQuery>,
) -> PublicResult<Page<UserView>> {
    if principal.scope != TokenScope::Instance {
        return Err(Error::Forbidden("instance scope required".into()).into());
    }
    let page = Pagination::try_from(query)?;
    let mut users = state.users.list().await?;
    users.sort_unstable_by(|left, right| left.email.cmp(&right.email));
    Ok(page.in_memory(users.into_iter().map(UserView::from)))
}
