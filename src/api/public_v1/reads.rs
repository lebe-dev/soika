use axum::{Extension, Json, extract::State};

use super::read_operations::{self, IssueQuery, Page, PageQuery};
use super::views::{
    EventDetail, EventView, IssueView, MemberView, ProjectView, TeamView, UserView,
};
use super::{ApiError, ApiPath, ApiQuery};
use crate::domain::{ApiTokenPrincipal, Id};
use crate::state::AppState;

type PublicResult<T> = std::result::Result<Json<T>, ApiError>;

pub(super) async fn projects(
    State(state): State<AppState>,
    Extension(principal): Extension<ApiTokenPrincipal>,
    ApiQuery(query): ApiQuery<PageQuery>,
) -> PublicResult<Page<ProjectView>> {
    Ok(Json(
        read_operations::projects(&state, principal, query).await?,
    ))
}

pub(super) async fn project(
    State(state): State<AppState>,
    Extension(principal): Extension<ApiTokenPrincipal>,
    ApiPath(id): ApiPath<Id>,
) -> PublicResult<ProjectView> {
    Ok(Json(read_operations::project(&state, principal, id).await?))
}

pub(super) async fn issues(
    State(state): State<AppState>,
    Extension(principal): Extension<ApiTokenPrincipal>,
    ApiPath(id): ApiPath<Id>,
    ApiQuery(query): ApiQuery<IssueQuery>,
) -> PublicResult<Page<IssueView>> {
    Ok(Json(
        read_operations::issues(&state, principal, id, query).await?,
    ))
}

pub(super) async fn issue(
    State(state): State<AppState>,
    Extension(principal): Extension<ApiTokenPrincipal>,
    ApiPath((project_id, issue_id)): ApiPath<(Id, Id)>,
) -> PublicResult<IssueView> {
    Ok(Json(
        read_operations::issue(&state, principal, project_id, issue_id).await?,
    ))
}

pub(super) async fn events(
    State(state): State<AppState>,
    Extension(principal): Extension<ApiTokenPrincipal>,
    ApiPath((project_id, issue_id)): ApiPath<(Id, Id)>,
    ApiQuery(query): ApiQuery<PageQuery>,
) -> PublicResult<Page<EventView>> {
    Ok(Json(
        read_operations::events(&state, principal, project_id, issue_id, query).await?,
    ))
}

pub(super) async fn event(
    State(state): State<AppState>,
    Extension(principal): Extension<ApiTokenPrincipal>,
    ApiPath((project_id, issue_id, event_id)): ApiPath<(Id, Id, Id)>,
) -> PublicResult<EventDetail> {
    Ok(Json(
        read_operations::event(&state, principal, project_id, issue_id, event_id).await?,
    ))
}

pub(super) async fn teams(
    State(state): State<AppState>,
    Extension(principal): Extension<ApiTokenPrincipal>,
    ApiQuery(query): ApiQuery<PageQuery>,
) -> PublicResult<Page<TeamView>> {
    Ok(Json(
        read_operations::teams(&state, principal, query).await?,
    ))
}

pub(super) async fn team(
    State(state): State<AppState>,
    Extension(principal): Extension<ApiTokenPrincipal>,
    ApiPath(id): ApiPath<Id>,
) -> PublicResult<TeamView> {
    Ok(Json(read_operations::team(&state, principal, id).await?))
}

pub(super) async fn members(
    State(state): State<AppState>,
    Extension(principal): Extension<ApiTokenPrincipal>,
    ApiPath(id): ApiPath<Id>,
    ApiQuery(query): ApiQuery<PageQuery>,
) -> PublicResult<Page<MemberView>> {
    Ok(Json(
        read_operations::members(&state, principal, id, query).await?,
    ))
}

pub(super) async fn team_projects(
    State(state): State<AppState>,
    Extension(principal): Extension<ApiTokenPrincipal>,
    ApiPath(id): ApiPath<Id>,
    ApiQuery(query): ApiQuery<PageQuery>,
) -> PublicResult<Page<ProjectView>> {
    Ok(Json(
        read_operations::team_projects(&state, principal, id, query).await?,
    ))
}

pub(super) async fn users(
    State(state): State<AppState>,
    Extension(principal): Extension<ApiTokenPrincipal>,
    ApiQuery(query): ApiQuery<PageQuery>,
) -> PublicResult<Page<UserView>> {
    Ok(Json(
        read_operations::users(&state, principal, query).await?,
    ))
}
