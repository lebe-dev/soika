mod common;
#[path = "public_api_v1/mcp_permissions.rs"]
mod mcp_permissions;
#[path = "public_api_v1/mcp_reads.rs"]
mod mcp_reads;
#[path = "public_api_v1/mcp_routes.rs"]
mod mcp_routes;
#[path = "public_api_v1/writes.rs"]
mod writes;

use std::sync::Arc;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use chrono::TimeDelta;
use serde_json::{Value, json};
use soika::auth::start_session;
use soika::domain::{
    AuthProvider, Id, InstanceRole, IssueStatus, Project, TeamRole, TokenLifetime, TokenMode,
    TokenScope, UserStatus,
};
use soika::ports::{IssueUpsert, NewEvent, NewProject, NewUser, ProjectUpdate};
use soika::public_api_tokens::IssuedApiToken;
use soika::{AppState, Config, build_state, router};
use tower::ServiceExt;

struct Fixture {
    state: AppState,
    user: Id,
}

impl Fixture {
    async fn new() -> Self {
        let mut config = Config {
            management: Default::default(),
            organization_name: "test".into(),
            database_url: "sqlite::memory:".into(),
            db: Default::default(),
            bind_addr: "127.0.0.1:0".into(),
            base_url: "http://localhost".into(),
            secret_key: "test-secret-key".into(),
            allow_signup: false,
            allow_invites: false,
            admin_enabled: true,
            email_login_enabled: true,
            sso_allow_display_name_change: false,
            admin_users: Default::default(),
            default_events_retention: 1000,
            default_retention_days: 0,
            retention_cron: "0 0 * * * *".into(),
            notifications_alertmanager_enabled: false,
            alertmanager_url: None,
            alertmanager_severity_critical: "SoikaIssueCritical".into(),
            alertmanager_severity_warning: "SoikaIssueWarning".into(),
            alertmanager_severity_info: "SoikaIssueInfo".into(),
            alertmanager_test_alert_kind: "SoikaIssueCritical".into(),
            alertmanager_default_interval_seconds: 60,
            alertmanager_severity_mode: Default::default(),
            alertmanager_default_severity: None,
            alertmanager_skip_tls: false,
            webhooks_enabled: false,
            smtp_enabled: false,
            smtp: None,
            oidc: None,
            passkey: None,
            sentry: None,
            lockout: Default::default(),
            timezone: "UTC".into(),
            service_deploy_url: None,
        };
        config.management.public_api.enabled = true;
        config.management.mcp_enabled = true;
        let state = build_state(common::test_db().await, config).unwrap();
        let user = state
            .users
            .create(NewUser {
                email: "owner@example.com".into(),
                display_name: "Owner".into(),
                password_hash: "internal-credential".into(),
                instance_role: InstanceRole::Owner,
                auth_provider: AuthProvider::Local,
                status: UserStatus::Active,
            })
            .await
            .unwrap();
        Self {
            state,
            user: user.id,
        }
    }

    fn router(&self, enabled: bool) -> Router {
        let mut state = self.state.clone();
        Arc::make_mut(&mut state.config)
            .management
            .public_api
            .enabled = enabled;
        router::build(state)
    }

    async fn team(&self, name: &str) -> Id {
        self.state.teams.create(name.into()).await.unwrap().id
    }

    async fn project(&self, team_id: Id, name: &str) -> Project {
        self.state
            .projects
            .create(NewProject {
                team_id,
                name: name.into(),
                slug: name.into(),
                dsn_public_key: format!("key-{name}"),
                retention_events: 1000,
                retention_days: 0,
                webhook_url: Some("https://webhook.example.com/secret".into()),
            })
            .await
            .unwrap()
    }

    async fn issue(&self, project_id: Id, name: &str, seconds_ago: i64) -> Id {
        self.state
            .issues
            .upsert_by_fingerprint(IssueUpsert {
                project_id,
                fingerprint: name.into(),
                title: name.into(),
                culprit: None,
                level: Some("error".into()),
                environment: None,
                release: None,
                seen_at: self.state.clock.now() - TimeDelta::seconds(seconds_ago),
            })
            .await
            .unwrap()
            .issue
            .id
    }

    async fn event(&self, project_id: Id, issue_id: Id, seconds_ago: i64) -> Id {
        self.state
            .events
            .insert(NewEvent {
                event_id: Id::new_v4().simple().to_string(),
                project_id,
                issue_id,
                payload: json!({ "message": "recorded event" }),
                received_at: self.state.clock.now() - TimeDelta::seconds(seconds_ago),
            })
            .await
            .unwrap()
            .id
    }

    async fn token(&self, scope: TokenScope) -> IssuedApiToken {
        self.token_with_mode(scope, TokenMode::ReadOnly).await
    }

    async fn token_with_mode(&self, scope: TokenScope, mode: TokenMode) -> IssuedApiToken {
        self.state
            .public_api_tokens
            .issue(
                scope,
                mode,
                self.user,
                "Test",
                TokenLifetime::Never,
                self.state.clock.now(),
            )
            .await
            .unwrap()
    }
}

async fn send(app: &Router, request: Request<Body>) -> (StatusCode, HeaderMap, Value) {
    let response = app.clone().oneshot(request).await.unwrap();
    let (parts, body) = response.into_parts();
    let bytes = to_bytes(body, 1024 * 1024).await.unwrap();
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (parts.status, parts.headers, value)
}

async fn get(app: &Router, uri: &str, token: &str) -> (StatusCode, Value) {
    let (status, _, value) = send(
        app,
        Request::builder()
            .uri(uri)
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    (status, value)
}

async fn mcp_request(
    app: &Router,
    token: Option<&str>,
    method: &str,
    params: Value,
) -> (StatusCode, HeaderMap, Value) {
    let mut request = Request::builder()
        .method(Method::POST)
        .uri("/api/mcp")
        .header(header::HOST, "localhost")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json, text/event-stream")
        .header("MCP-Protocol-Version", "2025-11-25");
    if let Some(token) = token {
        request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    send(
        app,
        request
            .body(Body::from(
                json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).to_string(),
            ))
            .unwrap(),
    )
    .await
}

#[tokio::test]
async fn v1_is_gated_and_accepts_only_active_bearer_tokens() {
    let fixture = Fixture::new().await;
    let token = fixture.token(TokenScope::Instance).await;
    let state = &fixture.state;
    let (_, session) = start_session(&*state.sessions, &*state.clock, &state.config, fixture.user)
        .await
        .unwrap();
    let cookie = session.split(';').next().unwrap();
    let enabled = fixture.router(true);
    let disabled = fixture.router(false);
    let path = "/api/v1/projects";

    for uri in [
        path,
        "/api/v1",
        "/api/v1/",
        "/api/v1/unrecognized",
        "/api/v1/envelope/",
    ] {
        let (status, result) = get(&disabled, uri, &token.secret).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
        assert!(result["error"].is_string(), "{uri}");
    }
    let (status, headers, _) = send(
        &enabled,
        Request::builder()
            .uri(path)
            .header(header::COOKIE, cookie)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(headers[header::WWW_AUTHENTICATE], "Bearer");
    assert_eq!(
        get(&enabled, "/api/projects", &token.secret).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        get(&enabled, path, "invalid").await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(get(&enabled, path, &token.secret).await.0, StatusCode::OK);

    let expired = state
        .public_api_tokens
        .issue(
            TokenScope::Instance,
            TokenMode::ReadOnly,
            fixture.user,
            "Expired",
            TokenLifetime::Seconds(1),
            state.clock.now() - TimeDelta::seconds(5),
        )
        .await
        .unwrap();
    let revoked = fixture.token(TokenScope::Instance).await;
    assert!(
        state
            .public_api_tokens
            .revoke(revoked.token.id, state.clock.now())
            .await
            .unwrap()
    );
    for invalid in [expired, revoked] {
        assert_eq!(
            get(&enabled, path, &invalid.secret).await.0,
            StatusCode::UNAUTHORIZED
        );
    }

    let (status, headers, _) = send(
        &enabled,
        Request::builder()
            .uri(path)
            .method(Method::OPTIONS)
            .header(header::ORIGIN, "https://another.example.com")
            .header(header::ACCESS_CONTROL_REQUEST_METHOD, "GET")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(!headers.contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN));
}

#[tokio::test]
async fn collections_apply_scope_and_filters_before_pagination() {
    let fixture = Fixture::new().await;
    let own_team = fixture.team("own").await;
    let other_team = fixture.team("other").await;
    fixture.project(other_team, "a-other").await;
    let project = fixture.project(own_team, "b-first").await;
    let next = fixture.project(own_team, "c-next").await;
    let ignored = fixture.issue(project.id, "resolved", 0).await;
    fixture
        .state
        .issues
        .set_status(ignored, IssueStatus::Resolved)
        .await
        .unwrap();
    let newest = fixture.issue(project.id, "newest", 1).await;
    let oldest = fixture.issue(project.id, "oldest", 2).await;
    let team = fixture.token(TokenScope::Team(own_team)).await;
    let scoped = fixture.token(TokenScope::Project(project.id)).await;
    let app = fixture.router(true);

    let (status, page) = get(&app, "/api/v1/projects?limit=1", &team.secret).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(page["items"][0]["id"], json!(project.id));
    assert_eq!(page["next_offset"], 1);
    assert!(page["items"][0].get("dsn_public_key").is_none());
    assert!(page["items"][0].get("webhook_url").is_none());
    let (_, page) = get(&app, "/api/v1/projects?limit=1&offset=1", &team.secret).await;
    assert_eq!(page["items"][0]["id"], json!(next.id));
    assert!(page["next_offset"].is_null());
    let (_, page) = get(&app, "/api/v1/projects?offset=1", &scoped.secret).await;
    assert_eq!(page["items"], json!([]));

    let path = format!(
        "/api/v1/projects/{}/issues?status=unresolved&limit=1",
        project.id
    );
    let (_, page) = get(&app, &path, &scoped.secret).await;
    assert_eq!(page["items"][0]["id"], json!(newest));
    assert_eq!(page["next_offset"], 1);
    let (_, page) = get(&app, &format!("{path}&offset=1"), &scoped.secret).await;
    assert_eq!(page["items"][0]["id"], json!(oldest));
    assert!(page["next_offset"].is_null());
    let (_, blank) = get(
        &app,
        &format!(
            "/api/v1/projects/{}/issues?level=&environment=&release=&query=",
            project.id
        ),
        &scoped.secret,
    )
    .await;
    assert_eq!(blank["items"].as_array().unwrap().len(), 3);
    let (status, _) = get(
        &app,
        &format!("/api/v1/projects/{}/issues?query=%00", project.id),
        &scoped.secret,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, error) = get(&app, "/api/v1/projects?offset=invalid", &scoped.secret).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(error["error"].is_string());
}

#[tokio::test]
async fn nested_events_require_the_actual_project_and_issue() {
    let fixture = Fixture::new().await;
    let team = fixture.team("team").await;
    let project = fixture.project(team, "in-scope").await;
    let other = fixture.project(team, "outside").await;
    let issue = fixture.issue(project.id, "first", 1).await;
    let sibling = fixture.issue(project.id, "sibling", 1).await;
    let unrelated = fixture.issue(other.id, "outside", 1).await;
    let newest = fixture.event(project.id, issue, 1).await;
    let oldest = fixture.event(project.id, issue, 2).await;
    let wrong_issue = fixture.event(project.id, sibling, 0).await;
    let wrong_project = fixture.event(other.id, issue, 0).await;
    let token = fixture.token(TokenScope::Project(project.id)).await;
    let app = fixture.router(true);
    let path = format!("/api/v1/projects/{}/issues/{issue}", project.id);

    let (status, resource) = get(&app, &path, &token.secret).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(resource["id"], json!(issue));
    for uri in [
        format!("/api/v1/projects/{}/issues/{unrelated}", project.id),
        format!("{path}/events/{wrong_issue}"),
        format!("{path}/events/{wrong_project}"),
    ] {
        assert_eq!(
            get(&app, &uri, &token.secret).await.0,
            StatusCode::NOT_FOUND
        );
    }
    let (_, page) = get(&app, &format!("{path}/events?limit=1"), &token.secret).await;
    assert_eq!(page["items"][0]["id"], json!(newest));
    assert_eq!(page["next_offset"], 1);
    let (_, page) = get(
        &app,
        &format!("{path}/events?limit=1&offset=1"),
        &token.secret,
    )
    .await;
    assert_eq!(page["items"][0]["id"], json!(oldest));
    assert!(page["next_offset"].is_null());
    let (status, resource) = get(&app, &format!("{path}/events/{newest}"), &token.secret).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(resource["payload"], json!({ "message": "recorded event" }));
}

#[tokio::test]
async fn team_reads_follow_current_ownership_and_directory_reads_require_instance_scope() {
    let fixture = Fixture::new().await;
    let origin = fixture.team("origin").await;
    let destination = fixture.team("destination").await;
    let project = fixture.project(origin, "moved").await;
    let issue = fixture.issue(project.id, "moved issue", 0).await;
    let event = fixture.event(project.id, issue, 0).await;
    fixture
        .state
        .teams
        .add_member(origin, fixture.user, TeamRole::Admin)
        .await
        .unwrap();
    let origin_token = fixture.token(TokenScope::Team(origin)).await;
    let destination_token = fixture.token(TokenScope::Team(destination)).await;
    let instance = fixture.token(TokenScope::Instance).await;
    let app = fixture.router(true);
    let path = format!("/api/v1/projects/{}", project.id);
    let issues_path = format!("{path}/issues?status=unresolved&query=moved");
    let event_path = format!("{path}/issues/{issue}/events/{event}");

    let (_, teams) = get(&app, "/api/v1/teams", &origin_token.secret).await;
    assert_eq!(teams["items"].as_array().unwrap().len(), 1);
    assert_eq!(teams["items"][0]["id"], json!(origin));
    let (_, member) = get(
        &app,
        &format!("/api/v1/teams/{origin}/members"),
        &origin_token.secret,
    )
    .await;
    assert_eq!(member["items"][0]["user_id"], json!(fixture.user));
    assert_eq!(member["items"][0]["role"], "admin");
    assert!(member["items"][0].get("email").is_none());
    assert_eq!(
        get(&app, "/api/v1/users", &origin_token.secret).await.0,
        StatusCode::FORBIDDEN
    );
    let other = fixture
        .state
        .users
        .create(NewUser {
            email: "z@example.com".into(),
            display_name: "Owner".into(),
            password_hash: "internal-credential".into(),
            instance_role: InstanceRole::Member,
            auth_provider: AuthProvider::Local,
            status: UserStatus::Active,
        })
        .await
        .unwrap();
    fixture
        .state
        .teams
        .add_member(origin, other.id, TeamRole::Contributor)
        .await
        .unwrap();
    let (_, users) = get(&app, "/api/v1/users?limit=1", &instance.secret).await;
    assert_eq!(
        users["items"][0],
        json!({ "id": fixture.user, "email": "owner@example.com", "display_name": "Owner" })
    );
    assert_eq!(users["next_offset"], 1);
    let (_, users) = get(&app, "/api/v1/users?limit=1&offset=1", &instance.secret).await;
    assert_eq!(users["items"][0]["id"], json!(other.id));
    assert!(users["next_offset"].is_null());

    let mut ordered_ids = [fixture.user, other.id];
    ordered_ids.sort_unstable();
    for (offset, id) in ordered_ids.into_iter().enumerate() {
        let (_, page) = get(
            &app,
            &format!("/api/v1/teams/{origin}/members?limit=1&offset={offset}"),
            &origin_token.secret,
        )
        .await;
        assert_eq!(page["items"][0]["user_id"], json!(id));
    }

    assert_eq!(
        get(&app, &path, &origin_token.secret).await.0,
        StatusCode::OK
    );
    let (status, page) = get(&app, &issues_path, &origin_token.secret).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(page["items"][0]["id"], json!(issue));
    assert_eq!(
        get(&app, &event_path, &origin_token.secret).await.0,
        StatusCode::OK
    );
    assert_eq!(
        get(&app, &path, &destination_token.secret).await.0,
        StatusCode::NOT_FOUND
    );
    fixture
        .state
        .projects
        .update(
            project.id,
            ProjectUpdate {
                team_id: Some(destination),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(
        get(&app, &path, &origin_token.secret).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        get(&app, &path, &destination_token.secret).await.0,
        StatusCode::OK
    );
    for path in [issues_path, event_path] {
        assert_eq!(
            get(&app, &path, &origin_token.secret).await.0,
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            get(&app, &path, &destination_token.secret).await.0,
            StatusCode::OK
        );
    }
    let (_, page) = get(
        &app,
        &format!("/api/v1/teams/{origin}/projects"),
        &origin_token.secret,
    )
    .await;
    assert_eq!(page["items"], json!([]));
}
