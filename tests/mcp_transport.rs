mod common;

use std::sync::Arc;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use chrono::TimeDelta;
use serde_json::{Value, json};
use soika::auth::start_session;
use soika::domain::{
    AuthProvider, Id, InstanceRole, TokenLifetime, TokenMode, TokenScope, UserStatus,
};
use soika::ports::NewUser;
use soika::public_api_tokens::IssuedApiToken;
use soika::{AppState, Config, build_state, router};
use tower::ServiceExt;

struct Fixture {
    state: AppState,
    user: Id,
}

impl Fixture {
    async fn new() -> Self {
        let config = Config {
            management: Default::default(),
            organization_name: "test".into(),
            database_url: "sqlite::memory:".into(),
            db: Default::default(),
            bind_addr: "127.0.0.1:0".into(),
            base_url: "https://soika.example.com/deploy".into(),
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

    fn router(&self, public_api_enabled: bool, mcp_enabled: bool) -> Router {
        let mut state = self.state.clone();
        let management = &mut Arc::make_mut(&mut state.config).management;
        management.public_api.enabled = public_api_enabled;
        management.mcp_enabled = mcp_enabled;
        router::build(state)
    }

    async fn token(&self, expired: bool) -> IssuedApiToken {
        let now = self.state.clock.now();
        let (lifetime, issued_at) = if expired {
            (TokenLifetime::Seconds(1), now - TimeDelta::seconds(5))
        } else {
            (TokenLifetime::Never, now)
        };
        self.state
            .public_api_tokens
            .issue(
                TokenScope::Instance,
                TokenMode::ReadOnly,
                self.user,
                "Transport test",
                lifetime,
                issued_at,
            )
            .await
            .unwrap()
    }
}

fn post(message: Value, token: Option<&str>) -> Request<Body> {
    let mut request = Request::builder()
        .method(Method::POST)
        .uri("/api/mcp")
        .header(header::HOST, "soika.example.com")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json, text/event-stream");
    if let Some(token) = token {
        request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    request.body(Body::from(message.to_string())).unwrap()
}

fn initialize(version: &str, token: Option<&str>) -> Request<Body> {
    post(
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": version,
                "capabilities": {},
                "clientInfo": {"name": "transport-test", "version": "1"}
            }
        }),
        token,
    )
}

#[tokio::test]
async fn mcp_rejects_an_invalid_tools_cursor() {
    let fixture = Fixture::new().await;
    let token = fixture.token(false).await;
    let app = fixture.router(true, true);
    let request = post(
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/list",
            "params": {"cursor": "invalid"}
        }),
        Some(&token.secret),
    );
    let (status, _, body) = send(&app, request).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["error"]["code"], -32602, "{body}");
}

#[tokio::test]
async fn mcp_rejects_invalid_request_headers_before_authentication() {
    let fixture = Fixture::new().await;
    let app = fixture.router(true, true);

    let mut origin = initialize("2025-11-25", None);
    origin
        .headers_mut()
        .insert(header::ORIGIN, "https://other.example.com".parse().unwrap());
    assert_eq!(send(&app, origin).await.0, StatusCode::FORBIDDEN);

    let mut host = initialize("2025-11-25", None);
    host.headers_mut()
        .append(header::HOST, "soika.example.com".parse().unwrap());
    assert_eq!(send(&app, host).await.0, StatusCode::BAD_REQUEST);
}

async fn send(app: &Router, request: Request<Body>) -> (StatusCode, HeaderMap, Value) {
    let response = app.clone().oneshot(request).await.unwrap();
    let (parts, body) = response.into_parts();
    let bytes = to_bytes(body, 1024 * 1024).await.unwrap();
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (parts.status, parts.headers, value)
}

#[tokio::test]
async fn mcp_negotiates_stateless_protocol_revisions() {
    let fixture = Fixture::new().await;
    let token = fixture.token(false).await;
    let app = fixture.router(true, true);
    let secret = Some(token.secret.as_str());

    for version in ["2025-03-26", "2025-06-18", "2025-11-25"] {
        let (status, headers, body) = send(&app, initialize(version, secret)).await;
        assert_eq!(status, StatusCode::OK, "{version}");
        assert_eq!(headers[header::CONTENT_TYPE], "application/json");
        assert_eq!(headers[header::CACHE_CONTROL], "private, no-store");
        assert!(!headers.contains_key("mcp-session-id"));
        assert_eq!(body["result"]["protocolVersion"], version);
        assert!(body["result"]["capabilities"]["tools"].is_object());
    }

    let mut discover = post(
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "server/discover",
            "params": {
                "_meta": {
                    "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                    "io.modelcontextprotocol/clientInfo": {"name": "transport-test", "version": "1"},
                    "io.modelcontextprotocol/clientCapabilities": {}
                }
            }
        }),
        secret,
    );
    discover
        .headers_mut()
        .insert("mcp-protocol-version", "2026-07-28".parse().unwrap());
    discover
        .headers_mut()
        .insert("mcp-method", "server/discover".parse().unwrap());
    let (status, _, body) = send(&app, discover).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["result"]["supportedVersions"],
        json!(["2025-03-26", "2025-06-18", "2025-11-25", "2026-07-28"])
    );
    assert!(body["result"]["capabilities"]["tools"].is_object());

    let mut list = post(
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/list",
            "params": {
                "_meta": {
                    "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                    "io.modelcontextprotocol/clientCapabilities": {}
                }
            }
        }),
        secret,
    );
    list.headers_mut()
        .insert("mcp-protocol-version", "2026-07-28".parse().unwrap());
    list.headers_mut()
        .insert("mcp-method", "tools/list".parse().unwrap());
    let (status, _, body) = send(&app, list).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["result"]["tools"].is_array(), "{body}");

    let get = Request::builder()
        .uri("/api/mcp")
        .header(header::HOST, "soika.example.com")
        .header(header::ACCEPT, "text/event-stream")
        .header(header::AUTHORIZATION, format!("Bearer {}", token.secret))
        .body(Body::empty())
        .unwrap();
    assert_eq!(send(&app, get).await.0, StatusCode::METHOD_NOT_ALLOWED);
}

#[tokio::test]
async fn mcp_endpoint_and_admin_status_follow_deployment_flags() {
    let fixture = Fixture::new().await;
    let token = fixture.token(false).await;
    let state = &fixture.state;
    let (_, session) = start_session(&*state.sessions, &*state.clock, &state.config, fixture.user)
        .await
        .unwrap();
    let cookie = session.split(';').next().unwrap();

    for (public_api_enabled, mcp_enabled, available) in [
        (false, false, false),
        (false, true, false),
        (true, false, false),
        (true, true, true),
    ] {
        let app = fixture.router(public_api_enabled, mcp_enabled);
        let expected = json!({
            "available": available,
            "configured_enabled": mcp_enabled,
            "public_api_enabled": public_api_enabled,
            "endpoint_url": available.then_some("https://soika.example.com/deploy/api/mcp"),
        });
        for (path, pointer) in [
            ("/api/settings", "/mcp"),
            ("/api/config", "/admin/settings/mcp"),
        ] {
            let request = Request::builder()
                .uri(path)
                .header(header::COOKIE, cookie)
                .body(Body::empty())
                .unwrap();
            let (status, _, body) = send(&app, request).await;
            assert_eq!(status, StatusCode::OK, "{path}: {body}");
            assert_eq!(body.pointer(pointer), Some(&expected), "{path}: {body}");
        }

        let request = Request::builder()
            .uri("/api/v1/projects")
            .header(header::AUTHORIZATION, format!("Bearer {}", token.secret))
            .body(Body::empty())
            .unwrap();
        let rest_status = if public_api_enabled {
            StatusCode::OK
        } else {
            StatusCode::NOT_FOUND
        };
        assert_eq!(send(&app, request).await.0, rest_status);

        if available {
            let request = initialize("2025-11-25", Some(&token.secret));
            assert_eq!(send(&app, request).await.0, StatusCode::OK);
            continue;
        }

        for secret in [Some(token.secret.as_str()), None] {
            let mut request = initialize("2025-11-25", secret);
            request
                .headers_mut()
                .insert(header::ORIGIN, "https://other.example.com".parse().unwrap());
            assert_eq!(send(&app, request).await.0, StatusCode::NOT_FOUND);
        }
    }
}

#[tokio::test]
async fn mcp_authenticates_each_request() {
    let fixture = Fixture::new().await;
    let token = fixture.token(false).await;
    let enabled = fixture.router(true, true);
    let secret = Some(token.secret.as_str());

    assert_eq!(
        send(&enabled, initialize("2025-11-25", secret)).await.0,
        StatusCode::OK
    );

    let state = &fixture.state;
    let (_, session) = start_session(&*state.sessions, &*state.clock, &state.config, fixture.user)
        .await
        .unwrap();
    let mut session_only = initialize("2025-11-25", None);
    session_only.headers_mut().insert(
        header::COOKIE,
        session.split(';').next().unwrap().parse().unwrap(),
    );

    let revoked = fixture.token(false).await;
    assert!(
        state
            .public_api_tokens
            .revoke(revoked.token.id, state.clock.now())
            .await
            .unwrap()
    );
    let expired = fixture.token(true).await;
    let rotated = state
        .public_api_tokens
        .rotate(&token.token, || state.clock.now())
        .await
        .unwrap();
    for request in [
        initialize("2025-11-25", None),
        initialize("2025-11-25", Some("invalid")),
        initialize("2025-11-25", Some(&revoked.secret)),
        initialize("2025-11-25", Some(&expired.secret)),
        post(
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
            secret,
        ),
        session_only,
    ] {
        let (status, headers, _) = send(&enabled, request).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(headers[header::WWW_AUTHENTICATE], "Bearer");
    }
    assert_eq!(
        send(&enabled, initialize("2025-11-25", Some(&rotated.secret)))
            .await
            .0,
        StatusCode::OK
    );
}

#[tokio::test]
async fn mcp_checks_origin_against_the_public_origin() {
    let fixture = Fixture::new().await;
    let token = fixture.token(false).await;
    let app = fixture.router(true, true);
    let secret = Some(token.secret.as_str());
    for (origin, expected) in [
        ("https://soika.example.com", StatusCode::OK),
        ("https://soika.example.com:443", StatusCode::OK),
        ("https://soika.example.com:8443", StatusCode::FORBIDDEN),
        ("http://soika.example.com", StatusCode::FORBIDDEN),
        ("https://another.example.com", StatusCode::FORBIDDEN),
        ("https://soika.example.com/path", StatusCode::FORBIDDEN),
        ("null", StatusCode::FORBIDDEN),
        ("invalid", StatusCode::FORBIDDEN),
    ] {
        let mut request = initialize("2025-11-25", secret);
        request
            .headers_mut()
            .insert(header::ORIGIN, origin.parse().unwrap());
        let (status, headers, _) = send(&app, request).await;
        assert_eq!(status, expected, "{origin}");
        assert!(!headers.contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN));
    }

    let mut duplicate = initialize("2025-11-25", secret);
    duplicate
        .headers_mut()
        .append(header::ORIGIN, "https://soika.example.com".parse().unwrap());
    duplicate.headers_mut().append(
        header::ORIGIN,
        "https://another.example.com".parse().unwrap(),
    );
    assert_eq!(send(&app, duplicate).await.0, StatusCode::FORBIDDEN);
}
