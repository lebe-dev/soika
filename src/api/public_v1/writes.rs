use axum::Json;
use axum::body::Bytes;
use axum::extract::{FromRequest, FromRequestParts, Request, State};
use axum::http::{StatusCode, request::Parts};
use axum::response::Response;
use serde::{Deserialize, de::DeserializeOwned};

use super::views::{IssueView, MemberView, ProjectView, TeamView};
use super::{ApiError, ApiPath, scoped_project, scoped_team};
use crate::api::issues::MuteRequest;
use crate::api::projects::{generate_dsn_key, json_error};
use crate::api::teams::validate_team_name;
use crate::config_sync::require_ui_management;
use crate::domain::{ApiTokenPrincipal, Id, TeamRole, TokenMode, TokenScope, User, slugify};
use crate::error::{Error, Result};
use crate::ports::{IssueTriage, NewProject};
use crate::state::AppState;

pub(super) struct ReadWriteToken(ApiTokenPrincipal);

impl FromRequestParts<AppState> for ReadWriteToken {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        _: &AppState,
    ) -> std::result::Result<Self, ApiError> {
        let principal = parts
            .extensions
            .get::<ApiTokenPrincipal>()
            .copied()
            .ok_or_else(|| Error::internal("public API principal missing"))?;
        require_read_write(principal)?;
        Ok(Self(principal))
    }
}

pub(super) struct ApiJson<T>(T);

impl<T: DeserializeOwned> FromRequest<AppState> for ApiJson<T> {
    type Rejection = Response;

    async fn from_request(
        request: Request,
        state: &AppState,
    ) -> std::result::Result<Self, Response> {
        Json::from_request(request, state)
            .await
            .map(|Json(value)| Self(value))
            .map_err(|error| {
                let status = match error.status() {
                    StatusCode::UNPROCESSABLE_ENTITY => StatusCode::BAD_REQUEST,
                    status => status,
                };
                json_error(status, "invalid JSON request body")
            })
    }
}

fn require_read_write(principal: ApiTokenPrincipal) -> Result<()> {
    if principal.mode != TokenMode::ReadWrite {
        return Err(Error::Forbidden("read-write token required".into()));
    }
    Ok(())
}

fn require_instance(principal: ApiTokenPrincipal) -> Result<()> {
    if principal.scope != TokenScope::Instance {
        return Err(Error::Forbidden("instance scope required".into()));
    }
    Ok(())
}

fn require_team_scope(principal: ApiTokenPrincipal) -> Result<()> {
    if matches!(principal.scope, TokenScope::Project(_)) {
        return Err(Error::Forbidden("team or instance scope required".into()));
    }
    Ok(())
}

fn owning_team(principal: ApiTokenPrincipal) -> Option<Id> {
    match principal.scope {
        TokenScope::Team(id) => Some(id),
        TokenScope::Instance | TokenScope::Project(_) => None,
    }
}

fn project_name(name: &str) -> Result<&str> {
    let name = name.trim();
    if name.is_empty() {
        return Err(Error::validation("project name must not be empty"));
    }
    Ok(name)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NameRequest {
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CreateProjectRequest {
    name: String,
    slug: Option<String>,
}

pub(super) async fn create_team(
    ReadWriteToken(principal): ReadWriteToken,
    State(state): State<AppState>,
    ApiJson(body): ApiJson<NameRequest>,
) -> std::result::Result<(StatusCode, Json<TeamView>), ApiError> {
    let team = create_team_operation(&state, principal, body).await?;
    Ok((StatusCode::CREATED, Json(team)))
}

pub(crate) async fn create_team_operation(
    state: &AppState,
    principal: ApiTokenPrincipal,
    body: NameRequest,
) -> Result<TeamView> {
    require_read_write(principal)?;
    require_instance(principal)?;
    require_ui_management(state, true)?;
    let team = state.teams.create(validate_team_name(&body.name)?).await?;
    tracing::info!(token_id = %principal.id, team_id = %team.id, "public API created team");
    Ok(team.into())
}

pub(super) async fn create_project(
    ReadWriteToken(principal): ReadWriteToken,
    State(state): State<AppState>,
    ApiPath(team_id): ApiPath<Id>,
    ApiJson(body): ApiJson<CreateProjectRequest>,
) -> std::result::Result<(StatusCode, Json<ProjectView>), ApiError> {
    let project = create_project_operation(&state, principal, team_id, body).await?;
    Ok((StatusCode::CREATED, Json(project)))
}

pub(crate) async fn create_project_operation(
    state: &AppState,
    principal: ApiTokenPrincipal,
    team_id: Id,
    body: CreateProjectRequest,
) -> Result<ProjectView> {
    require_read_write(principal)?;
    require_team_scope(principal)?;
    let team = scoped_team(state, principal, team_id).await?;
    require_ui_management(state, false)?;
    let name = project_name(&body.name)?;
    let slug = body
        .slug
        .as_deref()
        .map(str::trim)
        .filter(|slug| !slug.is_empty())
        .unwrap_or(name);
    let project = state
        .projects
        .create(NewProject {
            team_id: team.id,
            name: name.to_owned(),
            slug: slugify(slug),
            dsn_public_key: generate_dsn_key(),
            retention_events: state.config.default_events_retention,
            retention_days: 0,
            webhook_url: None,
        })
        .await?;
    tracing::info!(token_id = %principal.id, project_id = %project.id, team_id = %team.id, "public API created project");
    Ok(project.into())
}

pub(super) async fn rename_project(
    ReadWriteToken(principal): ReadWriteToken,
    State(state): State<AppState>,
    ApiPath(project_id): ApiPath<Id>,
    ApiJson(body): ApiJson<NameRequest>,
) -> std::result::Result<Json<ProjectView>, ApiError> {
    Ok(Json(
        rename_project_operation(&state, principal, project_id, body).await?,
    ))
}

pub(crate) async fn rename_project_operation(
    state: &AppState,
    principal: ApiTokenPrincipal,
    project_id: Id,
    body: NameRequest,
) -> Result<ProjectView> {
    require_read_write(principal)?;
    let project = scoped_project(state, principal, project_id).await?;
    require_ui_management(state, false)?;
    let project = state
        .projects
        .rename_active(
            project.id,
            owning_team(principal),
            project_name(&body.name)?,
        )
        .await?;
    tracing::info!(token_id = %principal.id, project_id = %project.id, "public API renamed project");
    Ok(project.into())
}

pub(super) async fn resolve(
    ReadWriteToken(principal): ReadWriteToken,
    State(state): State<AppState>,
    ApiPath((project_id, issue_id)): ApiPath<(Id, Id)>,
) -> std::result::Result<Json<IssueView>, ApiError> {
    Ok(Json(
        triage(
            &state,
            principal,
            project_id,
            issue_id,
            IssueTriage::Resolve,
        )
        .await?,
    ))
}

pub(super) async fn unresolve(
    ReadWriteToken(principal): ReadWriteToken,
    State(state): State<AppState>,
    ApiPath((project_id, issue_id)): ApiPath<(Id, Id)>,
) -> std::result::Result<Json<IssueView>, ApiError> {
    Ok(Json(
        triage(
            &state,
            principal,
            project_id,
            issue_id,
            IssueTriage::Unresolve,
        )
        .await?,
    ))
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PublicMuteRequest {
    duration_seconds: Option<i64>,
    events: Option<i64>,
    window_seconds: Option<i64>,
}

pub(super) async fn mute(
    ReadWriteToken(principal): ReadWriteToken,
    State(state): State<AppState>,
    ApiPath((project_id, issue_id)): ApiPath<(Id, Id)>,
    body: Bytes,
) -> std::result::Result<Json<IssueView>, ApiError> {
    let body: PublicMuteRequest = if body.is_empty() {
        PublicMuteRequest::default()
    } else {
        serde_json::from_slice(&body).map_err(|_| Error::validation("invalid JSON request body"))?
    };
    Ok(Json(
        mute_operation(&state, principal, project_id, issue_id, body).await?,
    ))
}

pub(crate) async fn mute_operation(
    state: &AppState,
    principal: ApiTokenPrincipal,
    project_id: Id,
    issue_id: Id,
    body: PublicMuteRequest,
) -> Result<IssueView> {
    require_read_write(principal)?;
    let request = MuteRequest {
        duration_seconds: body.duration_seconds,
        events: body.events,
        window_seconds: body.window_seconds,
    };
    let spec = request
        .to_spec(state.clock.now())
        .map_err(Error::validation)?;
    triage(
        state,
        principal,
        project_id,
        issue_id,
        IssueTriage::Mute(spec),
    )
    .await
}

pub(crate) async fn triage(
    state: &AppState,
    principal: ApiTokenPrincipal,
    project_id: Id,
    issue_id: Id,
    change: IssueTriage,
) -> Result<IssueView> {
    require_read_write(principal)?;
    if let TokenScope::Project(id) = principal.scope
        && id != project_id
    {
        return Err(Error::not_found("project"));
    }
    let issue = state
        .issues
        .triage_scoped(
            project_id,
            owning_team(principal),
            issue_id,
            change,
            state.clock.now(),
        )
        .await?;
    tracing::info!(token_id = %principal.id, %project_id, %issue_id, status = ?issue.status, "public API updated issue");
    Ok(issue.into())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ContributorRequest {
    user_id: Id,
}

pub(super) async fn add_contributor(
    ReadWriteToken(principal): ReadWriteToken,
    State(state): State<AppState>,
    ApiPath(team_id): ApiPath<Id>,
    ApiJson(body): ApiJson<ContributorRequest>,
) -> std::result::Result<Json<MemberView>, ApiError> {
    Ok(Json(
        add_contributor_operation(&state, principal, team_id, body).await?,
    ))
}

pub(crate) async fn add_contributor_operation(
    state: &AppState,
    principal: ApiTokenPrincipal,
    team_id: Id,
    body: ContributorRequest,
) -> Result<MemberView> {
    let user = change_contributor(state, principal, team_id, body.user_id, true).await?;
    Ok((user, TeamRole::Contributor).into())
}

pub(super) async fn remove_contributor(
    ReadWriteToken(principal): ReadWriteToken,
    State(state): State<AppState>,
    ApiPath((team_id, user_id)): ApiPath<(Id, Id)>,
) -> std::result::Result<StatusCode, ApiError> {
    remove_contributor_operation(&state, principal, team_id, user_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn remove_contributor_operation(
    state: &AppState,
    principal: ApiTokenPrincipal,
    team_id: Id,
    user_id: Id,
) -> Result<()> {
    change_contributor(state, principal, team_id, user_id, false).await?;
    Ok(())
}

async fn change_contributor(
    state: &AppState,
    principal: ApiTokenPrincipal,
    team_id: Id,
    user_id: Id,
    present: bool,
) -> Result<User> {
    require_read_write(principal)?;
    require_team_scope(principal)?;
    let team = scoped_team(state, principal, team_id).await?;
    require_ui_management(state, true)?;
    let user = state
        .users
        .find_by_id(user_id)
        .await?
        .ok_or_else(|| Error::not_found("user"))?;
    if state.config.admin_users.contains(&user.email) {
        return Err(Error::Forbidden(
            "instance administrator cannot be modified".into(),
        ));
    }
    state
        .teams
        .set_contributor(team.id, user.id, present)
        .await?;
    tracing::info!(token_id = %principal.id, %team_id, target_user_id = %user.id, present, "public API changed Contributor membership");
    Ok(user)
}
