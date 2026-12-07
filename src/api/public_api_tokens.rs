//! Session-authenticated token and issuance policy operations.

use axum::extract::{Path, Query, Request, State};
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

use crate::api::projects::CurrentUser;
use crate::api::teams::ApiError;
use crate::auth::csrf;
use crate::domain::config_file::IssuancePolicy;
use crate::domain::{
    ApiToken, Id, Timestamp, TokenLifetime, TokenMode, TokenPermissions, TokenScope,
};
use crate::public_api_policy::{self, IssuanceSettings, ScopeAccess};
use crate::{AppState, Error};

pub(crate) fn routes(state: &AppState) -> Router<AppState> {
    let token_routes = Router::new()
        .route("/tokens/{scope}", get(list).post(issue))
        .route("/tokens/{scope}/{token_id}/rotate", post(rotate))
        .route("/tokens/{scope}/{token_id}", delete(revoke))
        .layer(middleware::from_fn_with_state(state.clone(), csrf::protect))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            require_enabled,
        ));

    Router::new()
        .route("/settings/{scope}", get(settings).put(update_settings))
        .layer(middleware::from_fn_with_state(state.clone(), csrf::protect))
        .merge(token_routes)
}

async fn require_enabled(State(state): State<AppState>, request: Request, next: Next) -> Response {
    if !state.config.management.public_api.enabled {
        return ApiError(Error::not_found("public API")).into_response();
    }
    next.run(request).await
}

#[derive(Deserialize)]
struct ScopeQuery {
    scope_id: Option<String>,
}

impl ScopeQuery {
    async fn resolve(self, state: &AppState, scope: &str) -> crate::Result<TokenScope> {
        match (scope, self.scope_id.as_deref()) {
            ("instance", None) => Ok(TokenScope::Instance),
            ("team", Some(id)) => Id::parse_str(id)
                .map(TokenScope::Team)
                .map_err(|_| Error::validation("invalid team scope_id")),
            ("project", Some(id)) => {
                if let Some(project) = state.projects.find_by_slug(id).await? {
                    return Ok(TokenScope::Project(project.id));
                }
                Id::parse_str(id)
                    .map(TokenScope::Project)
                    .map_err(|_| Error::not_found("project"))
            }
            _ => Err(Error::validation("invalid token scope or scope_id")),
        }
    }
}

fn scope_fields(scope: TokenScope) -> (&'static str, Option<Id>) {
    match scope {
        TokenScope::Instance => ("instance", None),
        TokenScope::Team(id) => ("team", Some(id)),
        TokenScope::Project(id) => ("project", Some(id)),
    }
}

#[derive(Serialize)]
struct TokenView {
    id: Id,
    scope: &'static str,
    scope_id: Option<Id>,
    mode: TokenMode,
    permissions: TokenPermissions,
    name: String,
    issuer_id: Option<Id>,
    created_at: Timestamp,
    expires_at: Option<Timestamp>,
    revoked_at: Option<Timestamp>,
    can_rotate: bool,
    can_revoke: bool,
}

impl TokenView {
    fn new(token: ApiToken, settings: &IssuanceSettings, now: Timestamp) -> Self {
        let (scope, scope_id) = scope_fields(token.scope);
        let can_rotate = token.is_active_at(now)
            && settings.can_issue_permissions(token.scope, token.permissions);
        Self {
            id: token.id,
            scope,
            scope_id,
            mode: token.permissions.mode(),
            permissions: token.permissions,
            name: token.name,
            issuer_id: token.issuer_id,
            created_at: token.created_at,
            expires_at: token.expires_at,
            revoked_at: token.revoked_at,
            can_rotate,
            can_revoke: token.revoked_at.is_none(),
        }
    }
}

#[derive(Serialize)]
struct SecretResponse {
    token: TokenView,
    secret: String,
}

async fn settings(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Path(scope): Path<String>,
    Query(query): Query<ScopeQuery>,
) -> Result<Json<IssuanceSettings>, ApiError> {
    let scope = query.resolve(&state, &scope).await?;
    Ok(Json(
        public_api_policy::issuance_settings(&state, &user, scope).await?,
    ))
}

async fn update_settings(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Path(scope): Path<String>,
    Query(query): Query<ScopeQuery>,
    Json(policy): Json<IssuancePolicy>,
) -> Result<Json<IssuanceSettings>, ApiError> {
    let scope = query.resolve(&state, &scope).await?;
    public_api_policy::set_issuance_policy(&state, &user, scope, policy).await?;
    let (scope_kind, scope_id) = scope_fields(scope);
    tracing::info!(actor_id = %user.id, scope = scope_kind, ?scope_id, "API token issuance policy updated");
    Ok(Json(
        public_api_policy::issuance_settings(&state, &user, scope).await?,
    ))
}

async fn list(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Path(scope): Path<String>,
    Query(query): Query<ScopeQuery>,
) -> Result<Json<Vec<TokenView>>, ApiError> {
    let scope = query.resolve(&state, &scope).await?;
    let settings = public_api_policy::issuance_settings(&state, &user, scope).await?;
    let now = state.clock.now();
    let rows = state.public_api_tokens.list(scope).await?;
    Ok(Json(
        rows.into_iter()
            .filter(|token| can_manage(token, scope, user.id, settings.access))
            .map(|token| TokenView::new(token, &settings, now))
            .collect(),
    ))
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum LifetimeRequest {
    Seconds { seconds: i64 },
    Never,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct IssueRequest {
    name: String,
    permissions: TokenPermissions,
    lifetime: LifetimeRequest,
}

async fn issue(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Path(scope): Path<String>,
    Query(query): Query<ScopeQuery>,
    Json(body): Json<IssueRequest>,
) -> Result<(StatusCode, Json<SecretResponse>), ApiError> {
    let scope = query.resolve(&state, &scope).await?;
    let settings = public_api_policy::issuance_settings(&state, &user, scope).await?;
    settings.require_permissions(scope, body.permissions)?;
    let lifetime = match body.lifetime {
        LifetimeRequest::Seconds { seconds } => TokenLifetime::Seconds(seconds),
        LifetimeRequest::Never => TokenLifetime::Never,
    };
    let now = state.clock.now();
    let result = state
        .public_api_tokens
        .issue_with_permissions(scope, body.permissions, user.id, &body.name, lifetime, now)
        .await?;
    audit("issue", &result.token, user.id);
    Ok((
        StatusCode::CREATED,
        Json(SecretResponse {
            token: TokenView::new(result.token, &settings, now),
            secret: result.secret,
        }),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RotationRequest {
    #[serde(default)]
    confirmed: bool,
}

async fn rotate(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Path((scope, token_id)): Path<(String, Id)>,
    Query(query): Query<ScopeQuery>,
    Json(body): Json<RotationRequest>,
) -> Result<Json<SecretResponse>, ApiError> {
    if !body.confirmed {
        return Err(Error::validation("token rotation must be confirmed").into());
    }
    let scope = query.resolve(&state, &scope).await?;
    let settings = public_api_policy::issuance_settings(&state, &user, scope).await?;
    let token = managed_token(&state, scope, token_id, user.id, settings.access).await?;
    settings.require_permissions(scope, token.permissions)?;
    let result = state
        .public_api_tokens
        .rotate(&token, || state.clock.now())
        .await?;
    let now = state.clock.now();
    audit("rotate", &result.token, user.id);
    Ok(Json(SecretResponse {
        token: TokenView::new(result.token, &settings, now),
        secret: result.secret,
    }))
}

async fn revoke(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Path((scope, token_id)): Path<(String, Id)>,
    Query(query): Query<ScopeQuery>,
) -> Result<StatusCode, ApiError> {
    let scope = query.resolve(&state, &scope).await?;
    let access = public_api_policy::scope_access(&state, &user, scope).await?;
    let token = managed_token(&state, scope, token_id, user.id, access).await?;
    if state
        .public_api_tokens
        .revoke(token.id, state.clock.now())
        .await?
    {
        audit("revoke", &token, user.id);
    }
    Ok(StatusCode::NO_CONTENT)
}

fn can_manage(token: &ApiToken, scope: TokenScope, user_id: Id, access: ScopeAccess) -> bool {
    token.scope == scope && (access == ScopeAccess::Admin || token.issuer_id == Some(user_id))
}

async fn managed_token(
    state: &AppState,
    scope: TokenScope,
    token_id: Id,
    user_id: Id,
    access: ScopeAccess,
) -> crate::Result<ApiToken> {
    state
        .public_api_tokens
        .find(token_id)
        .await?
        .filter(|token| can_manage(token, scope, user_id, access))
        .ok_or_else(|| Error::not_found("API token"))
}

fn audit(action: &'static str, token: &ApiToken, actor_id: Id) {
    let (scope, scope_id) = scope_fields(token.scope);
    tracing::info!(action, token_id = %token.id, actor_id = %actor_id, scope, ?scope_id, "API token changed");
}
