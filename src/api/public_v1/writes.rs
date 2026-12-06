use axum::Json;
use axum::body::{Body, Bytes};
use axum::extract::{FromRequest, FromRequestParts, Request, State};
use axum::http::{StatusCode, request::Parts};
use axum::response::Response;
use serde::{Deserialize, de::DeserializeOwned};

use super::views::{IssueView, MemberView, ProjectView, TeamView, UserView};
use super::{ApiError, ApiPath, owning_team, scoped_project, scoped_team, validate_text};
use crate::api::issues::{MuteRequest, notify_manual_reopen};
use crate::api::projects::{generate_dsn_key, json_error};
use crate::api::teams::validate_team_name;
use crate::auth::email_domain_allowed;
use crate::auth::handlers::{normalize_email, require_email_login, validate_password};
use crate::config_sync::require_ui_management;
use crate::domain::config_file::ManagementSource;
use crate::domain::{
    ApiTokenPrincipal, AuthProvider, Id, InstanceRole, TeamRole, TokenMode, TokenScope, User,
    UserStatus, normalize_display_name, slugify,
};
use crate::error::{Error, Result};
use crate::ports::{IssueTriage, NewProject, NewUser};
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

fn project_name(name: &str) -> Result<&str> {
    validate_text(name)?;
    let name = name.trim();
    if name.is_empty() {
        return Err(Error::validation("project name must not be empty"));
    }
    Ok(name)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::api) struct NameRequest {
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::api) struct CreateProjectRequest {
    name: String,
    slug: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::api) struct CreateUserRequest {
    email: String,
    display_name: String,
    password: Option<String>,
}

pub(super) async fn create_user(
    ReadWriteToken(principal): ReadWriteToken,
    State(state): State<AppState>,
    ApiJson(body): ApiJson<CreateUserRequest>,
) -> std::result::Result<(StatusCode, Json<UserView>), ApiError> {
    let user = create_user_operation(&state, principal, body).await?;
    Ok((StatusCode::CREATED, Json(user)))
}

pub(in crate::api) async fn create_user_operation(
    state: &AppState,
    principal: ApiTokenPrincipal,
    body: CreateUserRequest,
) -> Result<UserView> {
    require_read_write(principal)?;
    require_instance(principal)?;
    let email = normalize_email(&body.email)?;
    if state.config.admin_users.contains(&email) {
        return Err(Error::Forbidden(
            "email grants instance Owner access".into(),
        ));
    }
    let display_name = normalize_display_name(&body.display_name)?;
    validate_text(&display_name)?;
    let (auth_provider, status, password_hash) = if let Some(provider) = &state.oidc {
        if body.password.is_some() {
            return Err(Error::validation("omit the password when SSO is enabled"));
        }
        if !email_domain_allowed(&email, provider.allowed_email_domains()) {
            return Err(Error::Forbidden("email domain is not allowed".into()));
        }
        let status = if provider.require_approval() {
            UserStatus::Pending
        } else {
            UserStatus::Active
        };
        (AuthProvider::Oidc, status, String::new())
    } else {
        require_email_login(state)?;
        let password = body
            .password
            .ok_or_else(|| Error::validation("password is required for a local account"))?;
        validate_password(&password)?;
        (
            AuthProvider::Local,
            UserStatus::Active,
            state
                .public_api_tokens
                .hash_account_password(password)
                .await?,
        )
    };
    let account = NewUser {
        email,
        display_name,
        password_hash,
        instance_role: InstanceRole::Member,
        auth_provider,
        status,
    };
    let result = if state.config.management.team_source == ManagementSource::Yaml {
        state.users.create_without_team_admin_grant(account).await
    } else {
        state.users.create(account).await
    };
    let user = result.map_err(|error| match error {
        Error::Conflict(_) => Error::Conflict("an account with this email already exists".into()),
        error => error,
    })?;
    tracing::info!(token_id = %principal.id, user_id = %user.id, "public API created user");
    Ok(user.into())
}

pub(super) async fn create_team(
    ReadWriteToken(principal): ReadWriteToken,
    State(state): State<AppState>,
    ApiJson(body): ApiJson<NameRequest>,
) -> std::result::Result<(StatusCode, Json<TeamView>), ApiError> {
    let team = create_team_operation(&state, principal, body).await?;
    Ok((StatusCode::CREATED, Json(team)))
}

pub(in crate::api) async fn create_team_operation(
    state: &AppState,
    principal: ApiTokenPrincipal,
    body: NameRequest,
) -> Result<TeamView> {
    require_read_write(principal)?;
    require_instance(principal)?;
    require_ui_management(state, true)?;
    validate_text(&body.name)?;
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

pub(in crate::api) async fn create_project_operation(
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

pub(in crate::api) async fn rename_project_operation(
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
pub(in crate::api) struct PublicMuteRequest {
    duration_seconds: Option<i64>,
    events: Option<i64>,
    window_seconds: Option<i64>,
}

pub(super) struct OptionalMuteBody(PublicMuteRequest);

impl FromRequest<AppState> for OptionalMuteBody {
    type Rejection = Response;

    async fn from_request(
        request: Request,
        state: &AppState,
    ) -> std::result::Result<Self, Response> {
        let (parts, body) = request.into_parts();
        let body = Bytes::from_request(Request::from_parts(parts.clone(), body), state)
            .await
            .map_err(|error| json_error(error.status(), "invalid request body"))?;
        if body.is_empty() {
            return Ok(Self(PublicMuteRequest::default()));
        }
        let ApiJson(body) =
            ApiJson::from_request(Request::from_parts(parts, Body::from(body)), state).await?;
        Ok(Self(body))
    }
}

pub(super) async fn mute(
    ReadWriteToken(principal): ReadWriteToken,
    State(state): State<AppState>,
    ApiPath((project_id, issue_id)): ApiPath<(Id, Id)>,
    OptionalMuteBody(body): OptionalMuteBody,
) -> std::result::Result<Json<IssueView>, ApiError> {
    Ok(Json(
        mute_operation(&state, principal, project_id, issue_id, body).await?,
    ))
}

pub(in crate::api) async fn mute_operation(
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

pub(in crate::api) async fn triage(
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
    let outcome = state
        .issues
        .triage_scoped(
            project_id,
            owning_team(principal),
            issue_id,
            change,
            state.clock.now(),
        )
        .await?;
    let issue = outcome.issue;
    if outcome.reopened {
        match scoped_project(state, principal, project_id).await {
            Ok(project) => notify_manual_reopen(state, &project, &issue).await,
            Err(error) => {
                tracing::warn!(%error, %project_id, %issue_id, "could not load project for notification")
            }
        }
    }
    tracing::info!(token_id = %principal.id, %project_id, %issue_id, status = ?issue.status, "public API updated issue");
    Ok(issue.into())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::api) struct ContributorRequest {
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

pub(in crate::api) async fn add_contributor_operation(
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

pub(in crate::api) async fn remove_contributor_operation(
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
