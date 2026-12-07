//! Bearer-authenticated public routes.

pub(super) mod access;
pub(super) mod read_operations;
mod reads;
mod views;
pub(super) mod writes;

use axum::extract::{FromRequestParts, Path, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header, request::Parts};
use axum::middleware::{Next, from_fn, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodRouter, delete, get, patch, post};
use axum::{Extension, Router};
use serde::de::DeserializeOwned;

use self::access::WriteOperation;
use crate::api::projects::{error_response, json_error};
use crate::domain::{ApiTokenPrincipal, Id, Issue, Project, Team, TokenScope};
use crate::error::{Error, Result};
use crate::state::AppState;

pub(crate) fn router(state: AppState) -> Router {
    Router::new()
        .route("/projects", get(reads::projects))
        .route(
            "/projects/{project_id}",
            get(reads::project).merge(authorize_before_body(
                WriteOperation::RenameProject,
                patch(writes::rename_project),
            )),
        )
        .route("/projects/{project_id}/issues", get(reads::issues))
        .route(
            "/projects/{project_id}/issues/{issue_id}",
            get(reads::issue),
        )
        .route(
            "/projects/{project_id}/issues/{issue_id}/events",
            get(reads::events),
        )
        .route(
            "/projects/{project_id}/issues/{issue_id}/events/{event_id}",
            get(reads::event),
        )
        .route(
            "/projects/{project_id}/issues/{issue_id}/resolve",
            post(writes::resolve),
        )
        .route(
            "/projects/{project_id}/issues/{issue_id}/unresolve",
            post(writes::unresolve),
        )
        .route(
            "/projects/{project_id}/issues/{issue_id}/mute",
            authorize_before_body(WriteOperation::MuteIssue, post(writes::mute)),
        )
        .route(
            "/teams",
            get(reads::teams).merge(authorize_before_body(
                WriteOperation::CreateTeam,
                post(writes::create_team),
            )),
        )
        .route("/teams/{team_id}", get(reads::team))
        .route(
            "/teams/{team_id}/members",
            get(reads::members).merge(authorize_before_body(
                WriteOperation::AddContributor,
                post(writes::add_contributor),
            )),
        )
        .route(
            "/teams/{team_id}/members/{user_id}",
            delete(writes::remove_contributor),
        )
        .route(
            "/teams/{team_id}/projects",
            get(reads::team_projects).merge(authorize_before_body(
                WriteOperation::CreateProject,
                post(writes::create_project),
            )),
        )
        .route(
            "/users",
            get(reads::users).merge(authorize_before_body(
                WriteOperation::CreateUser,
                post(writes::create_user),
            )),
        )
        .fallback(not_found)
        .method_not_allowed_fallback(|| async {
            json_error(StatusCode::METHOD_NOT_ALLOWED, "method not allowed")
        })
        .layer(from_fn_with_state(state.clone(), authenticate))
        .with_state(state)
}

fn authorize_before_body(
    operation: WriteOperation,
    routes: MethodRouter<AppState>,
) -> MethodRouter<AppState> {
    routes.route_layer(from_fn(
        move |Extension(principal): Extension<ApiTokenPrincipal>, request: Request, next: Next| {
            async move {
                operation.access().require(principal)?;
                Ok::<_, ApiError>(next.run(request).await)
            }
        },
    ))
}

async fn not_found() -> Response {
    json_error(StatusCode::NOT_FOUND, "public API endpoint not found")
}

pub(crate) async fn authenticate(
    State(state): State<AppState>,
    mut request: Request,
    next: Next,
) -> Response {
    if !state.config.management.public_api.enabled {
        return not_found().await;
    }
    let Some(bearer) = bearer_token(request.headers()) else {
        return unauthorized();
    };
    let principal = match state
        .public_api_tokens
        .authenticate(bearer, || state.clock.now())
        .await
    {
        Ok(Some(principal)) => principal,
        Ok(None) => return unauthorized(),
        Err(error) => return error_response(error),
    };
    request.headers_mut().remove(header::AUTHORIZATION);
    request.headers_mut().remove(header::COOKIE);
    request.extensions_mut().insert(principal);
    next.run(request).await
}

fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    let mut headers = headers.get_all(header::AUTHORIZATION).iter();
    let authorization = headers.next()?.to_str().ok()?;
    if headers.next().is_some() {
        return None;
    }
    let (scheme, token) = authorization.split_once(' ')?;
    scheme
        .eq_ignore_ascii_case("bearer")
        .then(|| token.trim_start_matches(' '))
}

fn unauthorized() -> Response {
    let mut response = json_error(StatusCode::UNAUTHORIZED, "valid bearer token required");
    response
        .headers_mut()
        .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
    response
}

struct ApiError(Error);

impl From<Error> for ApiError {
    fn from(error: Error) -> Self {
        Self(error)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        error_response(self.0)
    }
}

struct ApiPath<T>(T);

impl<T: DeserializeOwned + Send> FromRequestParts<AppState> for ApiPath<T> {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> std::result::Result<Self, ApiError> {
        Path::from_request_parts(parts, state)
            .await
            .map(|Path(value)| Self(value))
            .map_err(|_| Error::validation("invalid resource ID").into())
    }
}

struct ApiQuery<T>(T);

impl<T: DeserializeOwned + Send> FromRequestParts<AppState> for ApiQuery<T> {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> std::result::Result<Self, ApiError> {
        Query::from_request_parts(parts, state)
            .await
            .map(|Query(value)| Self(value))
            .map_err(|_| Error::validation("invalid query parameter").into())
    }
}

async fn scoped_project(state: &AppState, principal: ApiTokenPrincipal, id: Id) -> Result<Project> {
    state
        .projects
        .find_by_id(id)
        .await?
        .filter(|project| match principal.scope {
            TokenScope::Instance => true,
            TokenScope::Team(team_id) => project.team_id == team_id,
            TokenScope::Project(project_id) => project.id == project_id,
        })
        .ok_or_else(|| Error::not_found("project"))
}

async fn scoped_team(state: &AppState, principal: ApiTokenPrincipal, id: Id) -> Result<Team> {
    if !matches!(principal.scope, TokenScope::Instance) && principal.scope != TokenScope::Team(id) {
        return Err(Error::not_found("team"));
    }
    state
        .teams
        .find_by_id(id)
        .await?
        .ok_or_else(|| Error::not_found("team"))
}

async fn scoped_issue(
    state: &AppState,
    principal: ApiTokenPrincipal,
    project_id: Id,
    issue_id: Id,
) -> Result<(Project, Issue)> {
    let issue = state
        .issues
        .find_by_id(issue_id)
        .await?
        .filter(|issue| issue.project_id == project_id);
    let project = scoped_project(state, principal, project_id).await?;
    let issue = issue.ok_or_else(|| Error::not_found("issue"))?;
    Ok((project, issue))
}

fn owning_team(principal: ApiTokenPrincipal) -> Option<Id> {
    match principal.scope {
        TokenScope::Team(id) => Some(id),
        TokenScope::Instance | TokenScope::Project(_) => None,
    }
}

fn validate_text(value: &str) -> Result<()> {
    if value.contains('\0') {
        return Err(Error::validation("text must not contain NUL characters"));
    }
    Ok(())
}
