use serde::{Deserialize, Serialize};

use super::access::ReadOperation;
use super::views::{
    EventDetail, EventView, IssueView, MemberView, ProjectView, TeamView, UserView,
};
use super::{owning_team, scoped_issue, scoped_project, scoped_team, validate_text};
use crate::domain::{ApiTokenPrincipal, Id, IssueStatus, TokenScope};
use crate::error::{Error, Result};
use crate::ports::{IssueFilter, IssueSort};
use crate::state::AppState;

pub(in crate::api) const DEFAULT_LIMIT: i64 = 50;
pub(in crate::api) const MAX_LIMIT: i64 = 100;

#[derive(Deserialize)]
pub(in crate::api) struct PageQuery {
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

    fn collect_page<T>(self, items: impl Iterator<Item = T>) -> Page<T> {
        let limit = self.limit as usize;
        let mut items: Vec<_> = items.take(limit + 1).collect();
        let next_offset = if items.len() > limit {
            items.truncate(limit);
            self.offset.checked_add(self.limit)
        } else {
            None
        };
        Page {
            items,
            limit: self.limit,
            offset: self.offset,
            next_offset,
        }
    }
}

impl TryFrom<PageQuery> for Pagination {
    type Error = Error;

    fn try_from(query: PageQuery) -> Result<Self> {
        Self::new(query.limit, query.offset)
    }
}

#[derive(Serialize)]
pub(in crate::api) struct Page<T> {
    items: Vec<T>,
    limit: i64,
    offset: i64,
    next_offset: Option<i64>,
}

pub(in crate::api) async fn projects(
    state: &AppState,
    principal: ApiTokenPrincipal,
    query: PageQuery,
) -> Result<Page<ProjectView>> {
    ReadOperation::ListProjects.access().require(principal)?;
    let page = Pagination::try_from(query)?;
    let team_id = match principal.scope {
        TokenScope::Instance => None,
        TokenScope::Team(id) => Some(id),
        TokenScope::Project(id) => {
            let project = if page.offset == 0 {
                state.projects.find_by_id(id).await?
            } else {
                None
            };
            return Ok(page.collect_page(project.into_iter().map(ProjectView::from)));
        }
    };
    projects_page(state, team_id, page).await
}

pub(in crate::api) async fn project(
    state: &AppState,
    principal: ApiTokenPrincipal,
    id: Id,
) -> Result<ProjectView> {
    ReadOperation::GetProject.access().require(principal)?;
    let project = scoped_project(state, principal, id).await?;
    Ok(project.into())
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum SortOrder {
    #[default]
    LastSeen,
    EventCount,
}

#[derive(Deserialize)]
pub(in crate::api) struct IssueQuery {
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

pub(in crate::api) async fn issues(
    state: &AppState,
    principal: ApiTokenPrincipal,
    id: Id,
    query: IssueQuery,
) -> Result<Page<IssueView>> {
    ReadOperation::ListIssues.access().require(principal)?;
    let project = scoped_project(state, principal, id).await?;
    let page = Pagination::new(query.limit, query.offset)?;
    for value in [
        &query.level,
        &query.environment,
        &query.release,
        &query.query,
    ]
    .into_iter()
    .flatten()
    {
        validate_text(value)?;
    }
    let sort = match query.sort {
        SortOrder::LastSeen => IssueSort::LastSeen,
        SortOrder::EventCount => IssueSort::EventCount,
    };
    let blank_to_none = |value: Option<String>| value.filter(|v| !v.trim().is_empty());
    let filter = IssueFilter {
        owning_team: owning_team(principal),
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

pub(in crate::api) async fn issue(
    state: &AppState,
    principal: ApiTokenPrincipal,
    project_id: Id,
    issue_id: Id,
) -> Result<IssueView> {
    ReadOperation::GetIssue.access().require(principal)?;
    let (_, issue) = scoped_issue(state, principal, project_id, issue_id).await?;
    Ok(issue.into())
}

pub(in crate::api) async fn events(
    state: &AppState,
    principal: ApiTokenPrincipal,
    project_id: Id,
    issue_id: Id,
    query: PageQuery,
) -> Result<Page<EventView>> {
    ReadOperation::ListEvents.access().require(principal)?;
    let (project, issue) = scoped_issue(state, principal, project_id, issue_id).await?;
    let page = Pagination::try_from(query)?;
    let events = state
        .events
        .list_summaries(
            project.id,
            owning_team(principal),
            issue.id,
            page.limit + 1,
            page.offset,
        )
        .await?;
    Ok(page.collect_page(events.into_iter().map(EventView::from)))
}

pub(in crate::api) async fn event(
    state: &AppState,
    principal: ApiTokenPrincipal,
    project_id: Id,
    issue_id: Id,
    event_id: Id,
) -> Result<EventDetail> {
    ReadOperation::GetEvent.access().require(principal)?;
    let (project, issue) = scoped_issue(state, principal, project_id, issue_id).await?;
    let event = state
        .events
        .find_for_issue(project.id, owning_team(principal), issue.id, event_id)
        .await?
        .ok_or_else(|| Error::not_found("event"))?;
    Ok(event.into())
}

pub(in crate::api) async fn teams(
    state: &AppState,
    principal: ApiTokenPrincipal,
    query: PageQuery,
) -> Result<Page<TeamView>> {
    ReadOperation::ListTeams.access().require(principal)?;
    let page = Pagination::try_from(query)?;
    let teams = match principal.scope {
        TokenScope::Instance => state.teams.list_page(page.limit + 1, page.offset).await?,
        TokenScope::Team(id) if page.offset == 0 => {
            state.teams.find_by_id(id).await?.into_iter().collect()
        }
        TokenScope::Team(_) => Vec::new(),
        TokenScope::Project(_) => {
            return Err(Error::Forbidden("token cannot list teams".into()));
        }
    };
    Ok(page.collect_page(teams.into_iter().map(TeamView::from)))
}

pub(in crate::api) async fn team(
    state: &AppState,
    principal: ApiTokenPrincipal,
    id: Id,
) -> Result<TeamView> {
    ReadOperation::GetTeam.access().require(principal)?;
    let team = scoped_team(state, principal, id).await?;
    Ok(team.into())
}

pub(in crate::api) async fn members(
    state: &AppState,
    principal: ApiTokenPrincipal,
    id: Id,
    query: PageQuery,
) -> Result<Page<MemberView>> {
    ReadOperation::ListTeamMembers.access().require(principal)?;
    let team = scoped_team(state, principal, id).await?;
    let page = Pagination::try_from(query)?;
    let members = state
        .teams
        .member_page(team.id, page.limit + 1, page.offset)
        .await?;
    Ok(page.collect_page(members.into_iter().map(MemberView::from)))
}

pub(in crate::api) async fn team_projects(
    state: &AppState,
    principal: ApiTokenPrincipal,
    id: Id,
    query: PageQuery,
) -> Result<Page<ProjectView>> {
    ReadOperation::ListTeamProjects
        .access()
        .require(principal)?;
    let team = scoped_team(state, principal, id).await?;
    let page = Pagination::try_from(query)?;
    projects_page(state, Some(team.id), page).await
}

async fn projects_page(
    state: &AppState,
    team_id: Option<Id>,
    page: Pagination,
) -> Result<Page<ProjectView>> {
    let projects = state
        .projects
        .list_page(team_id, page.limit + 1, page.offset)
        .await?;
    Ok(page.collect_page(projects.into_iter().map(ProjectView::from)))
}

pub(in crate::api) async fn users(
    state: &AppState,
    principal: ApiTokenPrincipal,
    query: PageQuery,
) -> Result<Page<UserView>> {
    ReadOperation::ListUsers.access().require(principal)?;
    let page = Pagination::try_from(query)?;
    let users = state
        .users
        .directory_page(page.limit + 1, page.offset)
        .await?;
    Ok(page.collect_page(users.into_iter().map(UserView::from)))
}
