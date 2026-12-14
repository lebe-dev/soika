//! Complete axum router wiring every route onto stub handlers.
//!
//! Owned by foundation: feature agents fill in handler BODIES, not this file.
//! Routes are grouped: auth (root), the JSON API under `/api/*` (Sentry-compatible
//! ingestion with DSN auth + the session-cookie internal API, including invites),
//! health, and the SPA fallback. The `/api` prefix keeps the root path namespace
//! free for SPA client routes so a direct hit on e.g. `/teams/{id}` serves the
//! app shell, not raw JSON.

use std::time::Duration;

use axum::Router;
use axum::extract::MatchedPath;
use axum::http::{Method, Request, Response};
use axum::routing::{delete, get, patch, post};
use tower_http::compression::CompressionLayer;
use tower_http::cors::{Any, CorsLayer};
use tower_http::trace::TraceLayer;
use uuid::Uuid;

use crate::api;
use crate::auth;
use crate::ingest;
use crate::state::AppState;
use crate::web;

/// `GET /healthz` — liveness probe.
async fn healthz() -> &'static str {
    "ok"
}

/// Build the full application router.
pub fn build(state: AppState) -> Router {
    // --- Ingestion (DSN auth, Sentry-compatible) ---
    // Kept inside the `/api` namespace so the public ingest URLs stay
    // `/api/{project_id}/envelope/` (and the legacy `/store/`) exactly as SDKs
    // expect. Browser SDKs post cross-origin, so these routes carry a permissive
    // CORS layer (any origin, POST + preflight OPTIONS) — auth is by DSN public
    // key, not origin, so `*` is safe. The layer is scoped to ingest only: the
    // cookie-authenticated JSON API is same-origin and must NOT use `Allow-Origin: *`
    // (incompatible with credentials). CorsLayer answers preflight itself.
    let ingest_cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods([Method::POST, Method::OPTIONS])
        .allow_headers(Any);
    let ingest_routes = Router::new()
        .route("/{project_id}/envelope/", post(ingest::envelope))
        // Legacy store endpoint: single bare JSON event (pre-envelope SDKs).
        .route("/{project_id}/store/", post(ingest::store))
        .layer(ingest_cors);

    let android_routes = Router::new()
        .route(
            "/0/projects/{org}/{project}/files/dsyms/",
            post(ingest::android::legacy_upload),
        )
        .route(
            "/0/organizations/{org}/chunk-upload/",
            get(ingest::android::options).post(ingest::android::upload),
        )
        .route(
            "/0/projects/{org}/{project}/files/difs/assemble/",
            post(ingest::android::assemble),
        )
        .layer(axum::extract::DefaultBodyLimit::max(32 * 1024 * 1024));

    let api_routes = Router::new()
        .route("/config", get(api::config::get))
        .route("/client-config", get(api::client_config::get))
        // --- Projects ---
        .route(
            "/projects",
            get(api::projects::list).post(api::projects::create),
        )
        .route(
            "/projects/{id}",
            get(api::projects::get)
                .patch(api::projects::update)
                .delete(api::projects::delete),
        )
        .route(
            "/projects/{id}/alertmanager-severity",
            get(api::notifications::project_severity)
                .put(api::notifications::update_project_severity),
        )
        .route(
            "/projects/{id}/alertmanager-interval",
            get(api::notifications::project_interval)
                .put(api::notifications::update_project_interval),
        )
        .route(
            "/settings/notifications/names",
            axum::routing::put(api::notifications::update_names),
        )
        .route(
            "/settings/notifications/severity",
            axum::routing::put(api::notifications::update_default_severity),
        )
        .route(
            "/settings/notifications/interval",
            axum::routing::put(api::notifications::update_interval),
        )
        .route(
            "/projects/{id}/alertmanager-test",
            get(api::notifications::project_test_status)
                .post(api::notifications::project_test_alert),
        )
        .route("/projects/{id}/team", patch(api::projects::change_team))
        .route("/projects/{id}/issues", get(api::projects::list_issues))
        .route("/projects/{id}/dsn", get(api::projects::dsn))
        .route("/projects/{id}/sdk-setup", get(api::projects::sdk_setup))
        .route("/projects/{id}/mute", post(api::projects::mute))
        .route(
            "/projects/{id}/mute-rules",
            get(api::mute_rules::list).post(api::mute_rules::create),
        )
        .route(
            "/projects/{id}/mute-rules/{rule_id}",
            delete(api::mute_rules::delete),
        )
        .route("/projects/{id}/favorite", post(api::projects::favorite))
        .route(
            "/projects/{id}/regenerate-dsn",
            post(api::projects::regenerate_dsn),
        )
        // --- Issues ---
        .route("/issues/{id}", get(api::issues::get))
        .route("/issues/{id}/events", get(api::issues::list_events))
        .route("/issues/{id}/resolve", post(api::issues::resolve))
        .route("/issues/{id}/mute", post(api::issues::mute))
        .route(
            "/issues/{id}/mute-schedule",
            axum::routing::put(api::issues::save_mute_schedule)
                .delete(api::issues::delete_mute_schedule),
        )
        .route("/issues/{id}/unresolve", post(api::issues::unresolve))
        .route(
            "/issues/{id}/fingerprint",
            patch(api::issues::update_fingerprint),
        )
        // --- Events ---
        .route("/events/{id}", get(api::events::get))
        // --- Teams ---
        .route("/teams", get(api::teams::list).post(api::teams::create))
        .route(
            "/teams/{id}",
            get(api::teams::get)
                .patch(api::teams::update)
                .delete(api::teams::delete),
        )
        .route("/teams/{id}/members", post(api::teams::add_member))
        .route(
            "/teams/{id}/members/{user_id}",
            delete(api::teams::remove_member).patch(api::teams::set_member_role),
        )
        // --- Team invites ---
        .route(
            "/teams/{id}/invites",
            get(api::invites::list).post(api::invites::create),
        )
        .route("/teams/{id}/invites/{token}", delete(api::invites::revoke))
        // --- Passkeys (WebAuthn credential management for the caller) ---
        .route(
            "/passkeys",
            get(auth::passkey_list).post(auth::passkey_register),
        )
        .route("/passkeys/options", post(auth::passkey_register_options))
        .route(
            "/passkeys/{id}",
            patch(auth::passkey_rename).delete(auth::passkey_delete),
        )
        // --- Profile ---
        // Read goes through the bootstrap `/auth/config` (which embeds the
        // current user); only the update verb lives here.
        .route("/profile", patch(api::profile::update))
        // --- Invites (preview/accept). The browser-facing accept *page* is the
        // SPA route `/invite/{token}`; this is the JSON API it calls. ---
        .route(
            "/invite/{token}",
            get(auth::get_invite).post(auth::accept_invite),
        )
        // --- Service settings & admin ---
        .route(
            "/settings",
            get(api::settings::get).patch(api::settings::update),
        )
        .route("/settings/test-email", post(api::settings::test_email))
        .route(
            "/settings/notifications",
            get(api::notifications::get).put(api::notifications::update),
        )
        .route(
            "/settings/notifications/test",
            post(api::notifications::test_alert),
        )
        .route(
            "/settings/notifications/preview",
            post(api::notifications::preview),
        )
        .route("/admin/users", get(api::settings::list_users))
        .route(
            "/admin/users/{id}/approve",
            post(api::settings::approve_user),
        )
        .route(
            "/admin/users/{id}",
            patch(api::settings::set_user_role).delete(api::settings::delete_user),
        )
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            api::projects::protect_disabled_projects,
        ))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            auth::csrf::protect,
        ))
        .merge(ingest_routes)
        .merge(android_routes)
        .merge(api::mcp::router(state.clone()))
        .nest_service("/v1", api::public_v1::router(state.clone()));

    let auth_routes = Router::new()
        .route("/auth/login", post(auth::login))
        .route("/auth/logout", post(auth::logout))
        .route("/auth/register", post(auth::register))
        // First-run admin provisioning; rejected once initialized.
        .route("/auth/setup", post(auth::setup))
        // OIDC / SSO — browser navigations, not JSON.
        .route("/auth/oidc/login", get(auth::oidc_login))
        .route("/auth/oidc/callback", get(auth::oidc_callback))
        // Passkey sign-in — usernameless WebAuthn, no email submitted.
        .route(
            "/auth/passkey/login/options",
            post(auth::passkey_login_options),
        )
        .route("/auth/passkey/login", post(auth::passkey_login))
        .route("/auth/config", get(auth::auth_config))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            auth::csrf::protect,
        ));

    Router::new()
        // Health
        .route("/healthz", get(healthz))
        // Auth lives at the root (no SPA page collides with `/auth/*`, and the
        // OIDC redirect URL is a stable, externally-registered path).
        .merge(auth_routes)
        .nest("/api/public-api", api::public_api_tokens::routes(&state))
        // The entire JSON API (including Sentry-compatible ingestion) lives under
        // `/api/*`, keeping the root path namespace free for SPA client routes
        // (`/teams/{id}`, `/projects/{id}`, …) which the fallback serves.
        .nest("/api", api_routes)
        // SPA + embedded static assets — fallback last.
        .fallback(web::spa_fallback)
        .layer(axum::middleware::from_fn(
            |request: axum::extract::Request, next: axum::middleware::Next| async move {
                let private = request.uri().path().starts_with("/auth/")
                    || request.uri().path().starts_with("/api/");
                let mut response = next.run(request).await;
                let headers = response.headers_mut();
                headers.insert(
                    "x-content-type-options",
                    axum::http::HeaderValue::from_static("nosniff"),
                );
                headers.insert(
                    "x-frame-options",
                    axum::http::HeaderValue::from_static("DENY"),
                );
                headers.insert(
                    "referrer-policy",
                    axum::http::HeaderValue::from_static("no-referrer"),
                );
                if private {
                    headers.insert(
                        "cache-control",
                        axum::http::HeaderValue::from_static("private, no-store"),
                    );
                }
                response
            },
        ))
        .layer(CompressionLayer::new())
        // Per-request span for correlation: every log emitted while handling a
        // request inherits `request_id` (a generated UUID), `method`, and the
        // matched route template.
        // Never log raw paths: invites and SPA URLs can contain credentials.
        // Unmatched/SPA paths use a constant label; queries and headers are omitted.
        .layer(
            TraceLayer::new_for_http()
                .make_span_with(|req: &Request<_>| {
                    tracing::info_span!(
                        "http",
                        method = %req.method(),
                        route = req.extensions().get::<MatchedPath>()
                            .map(MatchedPath::as_str).unwrap_or("<fallback>"),
                        user_id = tracing::field::Empty,
                        project_id = tracing::field::Empty,
                        request_id = %Uuid::new_v4(),
                    )
                })
                .on_request(|_req: &Request<_>, _span: &tracing::Span| {
                    tracing::info!("request received");
                })
                // Causes are logged by the handling boundary; avoid a second
                // generic ERROR for the same 5xx response.
                .on_failure(())
                .on_response(
                    |res: &Response<_>, latency: Duration, _span: &tracing::Span| {
                        tracing::info!(
                            status = res.status().as_u16(),
                            duration_ms = latency.as_millis(),
                            "request completed"
                        );
                    },
                ),
        )
        .with_state(state)
}
