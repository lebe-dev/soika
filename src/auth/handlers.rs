//! Auth & invite HTTP handlers.
//!
//! These are the route bodies referenced by `crate::router`:
//!   * `POST /auth/login`     — authenticate, start a session, set the cookie.
//!   * `POST /auth/logout`    — destroy the session, clear the cookie.
//!   * `POST /auth/register`  — self-registration (only when `allow_signup`).
//!   * `GET  /invite/{token}` — inspect a pending invite.
//!   * `POST /invite/{token}` — accept an invite (existing user joins; new email
//!     registers then joins).
//!
//! Errors render as `{ "error": "..." }` JSON with the mapped HTTP status.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};

use crate::domain::{Id, InstanceRole, Invite, TeamRole, User, normalize_display_name};
use crate::error::Error;
use crate::state::AppState;

use super::extractor::{CurrentUser, PeerAddr};
use super::invite_token::check_invite_usable;
use super::lockout::{LockoutDecision, client_ip, lockout_key};
use super::password::{hash_password, verify_password};
use super::session::{end_session, set_cookie_header, start_session};

// ---------------------------------------------------------------------------
// Error rendering
// ---------------------------------------------------------------------------

/// JSON error wrapper local to the auth module, mirroring `api::ApiError`'s
/// status mapping so auth responses are consistent with the rest of the API.
pub struct AuthError(pub Error);

impl From<Error> for AuthError {
    fn from(err: Error) -> Self {
        AuthError(err)
    }
}

impl IntoResponse for AuthError {
    fn into_response(self) -> Response {
        let status = status_for(&self.0);
        // Internal causes belong in server logs, not in the HTTP response.
        if self.0.is_busy() {
            tracing::warn!(error = %self.0, "auth request failed: database is busy");
        } else if status.is_server_error() {
            tracing::error!(error = %self.0, "auth request failed");
        }
        (
            status,
            Json(ErrorBody {
                error: if status.is_server_error() {
                    "internal server error".into()
                } else {
                    self.0.to_string()
                },
            }),
        )
            .into_response()
    }
}

fn status_for(err: &Error) -> StatusCode {
    match err {
        Error::NotFound(_) => StatusCode::NOT_FOUND,
        Error::Validation(_) => StatusCode::BAD_REQUEST,
        Error::Auth(_) => StatusCode::UNAUTHORIZED,
        Error::Forbidden(_) => StatusCode::FORBIDDEN,
        Error::Conflict(_) => StatusCode::CONFLICT,
        Error::RateLimited => StatusCode::TOO_MANY_REQUESTS,
        Error::DbBusy { .. } => StatusCode::SERVICE_UNAVAILABLE,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

#[derive(Debug, Serialize)]
struct ErrorBody {
    error: String,
}

/// `429 Too Many Requests` with a `Retry-After` hint, returned when the
/// brute-force guard has locked the (IP, email) key. Built directly rather than
/// via [`AuthError`] so the `Retry-After` header is included.
fn locked_response(retry_after_secs: u64) -> Response {
    (
        StatusCode::TOO_MANY_REQUESTS,
        [("retry-after", retry_after_secs.to_string())],
        Json(ErrorBody {
            error: "too many failed attempts; try again later".to_string(),
        }),
    )
        .into_response()
}

// ---------------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------------

/// Client-safe view of a user (no password hash).
#[derive(Debug, Serialize)]
pub struct UserView {
    pub id: Id,
    pub email: String,
    pub display_name: String,
    /// Instance-wide role (`owner | manager | member`).
    pub instance_role: InstanceRole,
    pub notifications_enabled: bool,
    pub locale: Option<crate::domain::Locale>,
    /// Account origin: `"local"` or `"oidc"` (lets the UI hide "change password").
    pub auth_provider: crate::domain::AuthProvider,
}

impl From<User> for UserView {
    fn from(u: User) -> Self {
        UserView {
            id: u.id,
            email: u.email,
            display_name: u.display_name,
            instance_role: u.instance_role,
            notifications_enabled: u.notifications_enabled,
            locale: u.locale,
            auth_provider: u.auth_provider,
        }
    }
}

/// `POST /auth/login` body.
#[derive(Debug, Deserialize)]
pub struct LoginRequest {
    pub email: String,
    pub password: String,
}

/// `POST /auth/register` body.
#[derive(Debug, Deserialize)]
pub struct RegisterRequest {
    pub email: String,
    pub password: String,
    pub display_name: String,
}

/// `POST /auth/setup` body — first-run provisioning of the built-in admin.
#[derive(Debug, Deserialize)]
pub struct SetupRequest {
    pub email: String,
    pub password: String,
    pub display_name: String,
    pub org_name: String,
}

/// `GET /invite/{token}` response — what the accept page needs to render.
#[derive(Debug, Serialize)]
pub struct InviteView {
    pub token: String,
    /// Target team id.
    pub team_id: Id,
    /// Target team's short public id, so the accept flow can route to
    /// `/teams/{team_short_id}` after joining.
    pub team_short_id: String,
    /// Team name, for display on the accept page.
    pub team_name: String,
    pub role: TeamRole,
    pub email: Option<String>,
    /// True when no account exists for the invite's target email, so the UI
    /// should prompt for registration rather than just "join".
    pub requires_registration: bool,
}

/// `POST /invite/{token}` body. For an existing/logged-in user the credential
/// fields may be omitted; a new email must supply password + display name.
#[derive(Debug, Default, Deserialize)]
pub struct AcceptInviteRequest {
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub display_name: Option<String>,
}

// ---------------------------------------------------------------------------
// Validation helpers
// ---------------------------------------------------------------------------

pub(crate) fn normalize_email(email: &str) -> Result<String, Error> {
    let e = email.trim().to_ascii_lowercase();
    if e.len() > 254
        || e.chars().any(|c| c.is_whitespace() || c.is_control())
        || !e.split_once('@').is_some_and(|(local, domain)| {
            !local.is_empty() && !domain.is_empty() && !domain.contains('@')
        })
    {
        return Err(Error::validation("a valid email is required"));
    }
    Ok(e)
}

pub(crate) fn validate_password(password: &str) -> Result<(), Error> {
    if password.len() < 8 {
        return Err(Error::validation("password must be at least 8 characters"));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

/// `POST /auth/login` — verify credentials, create a session, set the cookie.
///
/// Brute-force protected: failures are counted per (client IP, email) and the
/// key is temporarily locked once they cross the configured threshold (see
/// [`super::lockout`]). The lock is checked *before* the argon2 verify so a
/// locked key can't be used to burn CPU.
pub async fn login(
    State(state): State<AppState>,
    headers: HeaderMap,
    PeerAddr(peer): PeerAddr,
    Json(body): Json<LoginRequest>,
) -> Result<Response, AuthError> {
    require_email_login(&state)?;
    let email = normalize_email(&body.email)?;

    let ip = client_ip(&headers, peer);
    let key = lockout_key(&ip, &email);
    if let LockoutDecision::Locked { retry_after_secs } = state.login_guard.check(&key) {
        // Security event: a brute-force-locked key was used. Log the client IP
        // only — never the email or password.
        tracing::warn!(client_ip = %ip, retry_after_secs, "login blocked: account/IP temporarily locked");
        return Ok(locked_response(retry_after_secs));
    }

    // Coexistence with SSO: when OAuth is enabled, password login is
    // reserved for effective Owners (stored role or ADMIN_USERS). Everyone else —
    // including any OIDC-provisioned account whose `password_hash` is the empty
    // sentinel — must use SSO. We still spend the same hashing effort on the
    // rejected path so the anti-enumeration timing profile is unchanged.
    let oauth_enabled = state.oidc.is_some();

    // Constant-ish work whether or not the user exists, to avoid user enumeration.
    let user = state
        .users
        .find_by_email(&email)
        .await?
        .map(|user| state.config.admin_users.apply(user));
    let verified = match &user {
        Some(u) if !u.password_hash.is_empty() => {
            verify_password(&body.password, &u.password_hash)?
        }
        _ => {
            // Unknown and SSO-only accounts spend the same hashing effort.
            let _ = verify_password(&body.password, dummy_hash());
            false
        }
    };
    let ok = verified
        && user.as_ref().is_some_and(|u| {
            !u.status.is_pending() && (!oauth_enabled || u.instance_role.is_owner())
        });

    if !ok {
        // Only a proven local credential may reveal that SSO is required.
        // Bad guesses for existing accounts use the same response and failure
        // budget as unknown addresses.
        if verified
            && oauth_enabled
            && let Some(u) = &user
            && !u.status.is_pending()
            && !u.instance_role.is_owner()
        {
            return Err(AuthError(Error::Forbidden(
                "password login is disabled; use SSO".into(),
            )));
        }
        // A genuine credential failure (bad password or unknown email): count it.
        state.login_guard.record_failure(&key);
        return Err(AuthError(Error::Auth("invalid email or password".into())));
    }
    let user = user.expect("ok implies a user was found");

    // Successful login clears any accrued failures / lockout for this key.
    state.login_guard.record_success(&key);

    let (_, cookie) =
        start_session(&*state.sessions, &*state.clock, &state.config, user.id).await?;

    // Security event: a successful password sign-in. Log the user id (not the
    // email or password) plus the client IP.
    tracing::info!(user_id = %user.id, client_ip = %ip, "password login succeeded");

    let mut out = HeaderMap::new();
    set_cookie_header(&mut out, &cookie)?;
    Ok((out, Json(UserView::from(user))).into_response())
}

/// `POST /auth/setup` — first-run provisioning of the instance owner.
///
/// Replaces the old `ADMIN_EMAIL`/`ADMIN_PASSWORD` env bootstrap: the instance
/// owner now lives in the database and is created here on first run. Allowed
/// only while the service is uninitialized (no Owner exists); once an Owner is
/// present this returns `409 Conflict` so the route can never be used to mint a
/// second privileged account. On success it creates the Owner, persists the
/// organization name, starts a session and returns the user — logging the
/// operator straight in.
pub async fn setup(
    State(state): State<AppState>,
    Json(body): Json<SetupRequest>,
) -> Result<Response, AuthError> {
    if !state.config.admin_enabled {
        return Err(AuthError(Error::not_found("setup is disabled")));
    }
    if !state.config.admin_users.is_empty() {
        return Err(AuthError(Error::Forbidden(
            "setup is disabled when ADMIN_USERS is configured".into(),
        )));
    }

    // Gate on current state: refuse once any admin exists. This is the same
    // check the SPA uses via `/auth/config`, re-enforced server-side so the
    // endpoint is safe even if called directly.
    if state.users.count_owners().await? > 0 {
        return Err(AuthError(Error::Conflict(
            "the service is already initialized".into(),
        )));
    }

    let email = normalize_email(&body.email)?;
    validate_password(&body.password)?;
    let display_name = normalize_display_name(&body.display_name)?;
    let org_name = body.org_name.trim();
    if org_name.is_empty() {
        return Err(AuthError(Error::validation(
            "organization name must not be empty",
        )));
    }

    let password_hash = hash_password(&body.password)?;
    let new = crate::ports::NewUser {
        email,
        display_name,
        password_hash,
        instance_role: InstanceRole::Owner,
        auth_provider: crate::domain::AuthProvider::Local,
        status: crate::domain::UserStatus::Active,
    };
    // Owner-count checking and creation are atomic in the repository. Map a
    // concurrent setup or duplicate email to the same initialized outcome.
    let user = match state.users.create_initial_owner(new).await {
        Ok(user) => user,
        Err(Error::Conflict(_)) => {
            return Err(AuthError(Error::Conflict(
                "the service is already initialized".into(),
            )));
        }
        Err(e) => return Err(AuthError(e)),
    };

    if state.config.management.service_source != crate::domain::config_file::ManagementSource::Env {
        state.settings.set_org_name(org_name.to_string()).await?;
    }
    tracing::info!(user_id = %user.id, "instance initialized");

    let (_, cookie) =
        start_session(&*state.sessions, &*state.clock, &state.config, user.id).await?;

    let mut headers = HeaderMap::new();
    set_cookie_header(&mut headers, &cookie)?;
    Ok((StatusCode::CREATED, headers, Json(UserView::from(user))).into_response())
}

/// `POST /auth/logout` — destroy the current session and clear the cookie.
pub async fn logout(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, AuthError> {
    let clearing = end_session(&*state.sessions, &state.config, &headers).await?;
    tracing::info!("logout completed");
    let mut out = HeaderMap::new();
    set_cookie_header(&mut out, &clearing)?;
    Ok((out, StatusCode::NO_CONTENT).into_response())
}

/// `POST /auth/register` — self-registration, only when `allow_signup` is on.
///
/// `allow_signup` is read from the persisted service settings (UI-toggleable,
/// ), falling back to the config default. Invite-based registration is a
/// separate path (`accept_invite`) and is NOT gated by this flag.
pub async fn register(
    State(state): State<AppState>,
    Json(body): Json<RegisterRequest>,
) -> Result<Response, AuthError> {
    crate::config_sync::require_ui_management(&state, true)?;
    require_email_login(&state)?;

    // Coexistence with SSO: when OAuth is enabled, self-registration
    // is disabled regardless of `allow_signup` — new accounts are provisioned via
    // SSO sign-in. Admin is bootstrapped at startup, not via this endpoint.
    if state.oidc.is_some() {
        return Err(AuthError(Error::Forbidden(
            "self-registration is disabled; use SSO".into(),
        )));
    }

    let allow_signup = state.settings.get().await?.allow_signup;
    if !allow_signup {
        return Err(AuthError(Error::Forbidden(
            "public sign-up is disabled".into(),
        )));
    }

    let user = create_user(&state, &body.email, &body.password, &body.display_name).await?;
    tracing::info!(user_id = %user.id, "user registered");
    let (_, cookie) =
        start_session(&*state.sessions, &*state.clock, &state.config, user.id).await?;

    let mut headers = HeaderMap::new();
    set_cookie_header(&mut headers, &cookie)?;
    Ok((StatusCode::CREATED, headers, Json(UserView::from(user))).into_response())
}

/// `GET /invite/{token}` — inspect a pending invite so the UI can render the
/// accept flow. Returns `401` for expired/accepted/unknown tokens.
pub async fn get_invite(
    State(state): State<AppState>,
    Path(token): Path<String>,
) -> Result<Json<InviteView>, AuthError> {
    let invite = load_usable_invite(&state, &token).await?;

    let requires_registration = match &invite.email {
        Some(email) => state.users.find_by_email(email).await?.is_none(),
        None => false,
    };

    // The accept page shows the team being joined; resolve its name here.
    let team = state
        .teams
        .find_by_id(invite.team_id)
        .await?
        .ok_or_else(|| Error::not_found("team"))?;

    Ok(Json(InviteView {
        token: invite.token,
        team_id: team.id,
        team_short_id: team.short_id,
        team_name: team.name,
        role: invite.role,
        email: invite.email,
        requires_registration,
    }))
}

/// `POST /invite/{token}` — accept an invite.
///
/// Three cases:
///   1. A logged-in user → joins the team with the invite's team role.
///   2. An existing account (by email + password) → authenticates, then joins.
///   3. A new email → registers (independent of `allow_signup`), then joins.
///
/// The anonymous branch verifies a password (case 2), so it is brute-force
/// protected the same way as `login`. A logged-in acceptance (case 1) verifies
/// no credentials and is not gated.
pub async fn accept_invite(
    State(state): State<AppState>,
    current: Option<CurrentUser>,
    Path(token): Path<String>,
    headers: HeaderMap,
    PeerAddr(peer): PeerAddr,
    body: Option<Json<AcceptInviteRequest>>,
) -> Result<Response, AuthError> {
    crate::config_sync::require_invites_enabled(&state)?;
    let invite = load_usable_invite(&state, &token).await?;
    let req = body.map(|Json(b)| b).unwrap_or_default();
    if let Some(target) = &invite.email {
        let accepting_email = current
            .as_ref()
            .map(|u| u.email.as_str())
            .or(req.email.as_deref())
            .unwrap_or(target);
        if !target.eq_ignore_ascii_case(accepting_email.trim()) {
            return Err(AuthError(Error::Forbidden(
                "invite is addressed to a different account".into(),
            )));
        }
    }

    // Resolve which user is accepting, plus whether we minted a new session.
    let (user, set_cookie): (User, Option<String>) = if let Some(CurrentUser(u)) = current {
        (u, None)
    } else {
        // Key the guard on the candidate email (request, else invite target) so
        // a password-guessing loop against an existing account is throttled.
        let candidate_email = req
            .email
            .as_deref()
            .or(invite.email.as_deref())
            .unwrap_or("unknown")
            .trim()
            .to_ascii_lowercase();
        let ip = client_ip(&headers, peer);
        let key = lockout_key(&ip, &candidate_email);
        if let LockoutDecision::Locked { retry_after_secs } = state.login_guard.check(&key) {
            // Security event: a brute-force-locked key was used on the invite
            // accept path. Log the client IP only — never the email or password.
            tracing::warn!(client_ip = %ip, retry_after_secs, "invite accept blocked: account/IP temporarily locked");
            return Ok(locked_response(retry_after_secs));
        }

        match resolve_or_register_invitee(&state, &invite, &req).await {
            Ok((u, cookie)) => {
                state.login_guard.record_success(&key);
                (u, Some(cookie))
            }
            // Only a credential failure feeds the brute-force budget; validation
            // / forbidden errors are deterministic and pass straight through.
            Err(e @ Error::Auth(_)) => {
                state.login_guard.record_failure(&key);
                return Err(AuthError(e));
            }
            Err(e) => return Err(AuthError(e)),
        }
    };

    state
        .invites
        .accept(&invite.token, user.id, state.clock.now())
        .await?;

    tracing::info!(user_id = %user.id, team_id = %invite.team_id, role = ?invite.role, "invite accepted");
    let view = Json(UserView::from(state.config.admin_users.apply(user)));
    match set_cookie {
        Some(cookie) => {
            let mut headers = HeaderMap::new();
            set_cookie_header(&mut headers, &cookie)?;
            Ok((headers, view).into_response())
        }
        None => Ok(view.into_response()),
    }
}

// ---------------------------------------------------------------------------
// Shared logic
// ---------------------------------------------------------------------------

/// Require email sign-in for local password flows.
pub(crate) fn require_email_login(state: &AppState) -> Result<(), Error> {
    if !state.config.email_login_enabled {
        return Err(Error::Forbidden(
            "email/password sign-in is disabled".into(),
        ));
    }
    Ok(())
}

/// Create a user with validated inputs and a hashed password. Maps a duplicate
/// email to `Error::Conflict`.
async fn create_user(
    state: &AppState,
    email: &str,
    password: &str,
    display_name: &str,
) -> Result<User, Error> {
    let email = normalize_email(email)?;
    // A local registration does not prove mailbox ownership. Never allow it
    // to claim an environment-granted Owner identity, even through an invite.
    if state.config.admin_users.contains(&email) {
        return Err(Error::Forbidden(
            "this address requires administrator provisioning or verified SSO".into(),
        ));
    }
    validate_password(password)?;
    let display_name = normalize_display_name(display_name)?;

    if state.users.find_by_email(&email).await?.is_some() {
        return Err(Error::Conflict(
            "an account with this email already exists".into(),
        ));
    }

    let password_hash = hash_password(password)?;
    let new = crate::ports::NewUser {
        email,
        display_name,
        password_hash,
        instance_role: InstanceRole::Member,
        auth_provider: crate::domain::AuthProvider::Local,
        status: crate::domain::UserStatus::Active,
    };
    state
        .users
        .create(new)
        .await
        .map(|user| state.config.admin_users.apply(user))
}

/// Load an invite by token and ensure it is still usable (unexpired, unaccepted).
async fn load_usable_invite(state: &AppState, token: &str) -> Result<Invite, Error> {
    let invite = state
        .invites
        .find_by_token(token)
        .await?
        .ok_or_else(|| Error::Auth("unknown invite".into()))?;
    check_invite_usable(&invite, state.clock.now())?;
    Ok(invite)
}

/// For an anonymous invite acceptance, either authenticate an existing account
/// or register a new one, returning the user plus the session cookie to set.
async fn resolve_or_register_invitee(
    state: &AppState,
    invite: &Invite,
    req: &AcceptInviteRequest,
) -> Result<(User, String), Error> {
    require_email_login(state)?;

    let email = req
        .email
        .as_deref()
        .or(invite.email.as_deref())
        .ok_or_else(|| Error::validation("email is required to accept this invite"))?;
    let email = normalize_email(email)?;
    let password = req
        .password
        .as_deref()
        .ok_or_else(|| Error::validation("password is required to accept this invite"))?;

    let user = match state.users.find_by_email(&email).await? {
        Some(existing) => {
            if state.oidc.is_some()
                && !state
                    .config
                    .admin_users
                    .apply(existing.clone())
                    .instance_role
                    .is_owner()
            {
                return Err(Error::Forbidden(
                    "sign in with SSO first, then accept this invite".into(),
                ));
            }
            // Existing account → must authenticate before joining.
            if existing.status.is_pending() || !verify_password(password, &existing.password_hash)?
            {
                return Err(Error::Auth("invalid email or password".into()));
            }
            existing
        }
        None => {
            // Coexistence with SSO: under OAuth we do not mint a
            // password-backed account from an invite. Behaviour: the invitee
            // must first sign in via SSO (which find-or-creates their account),
            // then accept the invite while logged in. We surface this as a
            // Forbidden so the UI can route them to SSO. Chosen for simplicity —
            // no OIDC-from-invite onboarding in the first pass.
            if state.oidc.is_some() {
                return Err(Error::Forbidden(
                    "sign in with SSO first, then accept this invite".into(),
                ));
            }
            // New email → register (invite authorizes regardless of allow_signup).
            let display_name = req.display_name.as_deref().unwrap_or(&email);
            create_user(state, &email, password, display_name).await?
        }
    };

    let (_, cookie) =
        start_session(&*state.sessions, &*state.clock, &state.config, user.id).await?;
    Ok((user, cookie))
}

/// A valid argon2 PHC hash of a fixed string, computed once and reused as a
/// timing-equalizer for logins against non-existent accounts. Verifying a real
/// hash here keeps the work comparable to the happy path, mitigating user
/// enumeration via response timing. Verification always fails for real inputs.
fn dummy_hash() -> &'static str {
    use std::sync::OnceLock;
    static DUMMY: OnceLock<String> = OnceLock::new();
    DUMMY
        .get_or_init(|| {
            hash_password("timing-equalizer-not-a-real-password")
                .expect("hashing a fixed non-empty string cannot fail")
        })
        .as_str()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_email_lowercases_and_trims() {
        assert_eq!(normalize_email("  Foo@Bar.COM ").unwrap(), "foo@bar.com");
        assert!(normalize_email("not-an-email").is_err());
        assert!(normalize_email("   ").is_err());
        for email in ["a@@example.com", "@example.com", "a@", "a\n@example.com"] {
            assert!(normalize_email(email).is_err());
        }
        assert!(normalize_email(&format!("{}@example.com", "a".repeat(255))).is_err());
    }

    #[test]
    fn password_minimum_length_enforced() {
        assert!(validate_password("short").is_err());
        assert!(validate_password("longenough").is_ok());
    }

    #[test]
    fn error_status_mapping_is_consistent() {
        assert_eq!(
            status_for(&Error::Auth("x".into())),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            status_for(&Error::Forbidden("x".into())),
            StatusCode::FORBIDDEN
        );
        assert_eq!(status_for(&Error::validation("x")), StatusCode::BAD_REQUEST);
        assert_eq!(
            status_for(&Error::Conflict("x".into())),
            StatusCode::CONFLICT
        );
        assert_eq!(status_for(&Error::not_found("x")), StatusCode::NOT_FOUND);
    }
}
