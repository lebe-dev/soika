//! Integration tests for Sentry-compatible event ingestion.
//!
//! These drive the *real* application router in-process via
//! [`tower::ServiceExt::oneshot`] — no network, no containers. Each test builds
//! a fresh `:memory:` SQLite database, runs the migrations, seeds a project with
//! a known DSN public key, then POSTs raw bodies at the two ingestion wire
//! formats:
//!
//!   * modern  — `POST /api/{id}/envelope/` (newline-delimited envelope),
//!   * legacy  — `POST /api/{id}/store/`   (a single bare JSON event).
//!
//! Assertions go through the same repository ports the handlers use, so a test
//! proves the whole pipeline end-to-end: auth → decode → parse → fingerprint →
//! persist (issue + event) → response.

mod common;

use std::io::Write;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use flate2::Compression;
use flate2::write::GzEncoder;
use serde_json::{Value, json};
use soika::domain::{Issue, IssueStatus, Project, TagMatch};
use soika::ingest::RateLimiter;
use soika::ports::{IssueFilter, NewProject, NewTagMuteRule};
use soika::{AppState, Config, build_state, router};
use tower::ServiceExt; // for `oneshot`

/// The DSN public key every seeded project is reachable by.
const DSN_KEY: &str = "test-public-key";

/// A running application under test: the wired router plus the seeded project
/// and the state (so tests can assert persisted rows via the ports).
struct TestApp {
    router: Router,
    state: AppState,
    project: Project,
}

impl TestApp {
    /// Build a fresh in-memory app with one seeded project and the default
    /// (production) rate-limit budget.
    async fn spawn() -> TestApp {
        Self::spawn_with_rate_limit(None).await
    }

    /// Like [`spawn`], but overrides the per-project rate-limit budget so the
    /// `429` path is reachable in a handful of requests. `None` keeps the
    /// default budget wired by `build_state`.
    async fn spawn_with_rate_limit(limit: Option<u32>) -> TestApp {
        Self::spawn_with(limit, None).await
    }

    /// Like [`spawn`], but enables webhooks and seeds the project with a
    /// `webhook_url` so tests can observe notification delivery or suppression.
    async fn spawn_with_webhook(webhook_url: String) -> TestApp {
        Self::spawn_with(None, Some(webhook_url)).await
    }

    /// Shared builder: optional rate-limit override and optional project webhook.
    async fn spawn_with(limit: Option<u32>, webhook_url: Option<String>) -> TestApp {
        let pool = common::test_db().await;

        let mut config = test_config();
        config.webhooks_enabled = webhook_url.is_some();
        let mut state = build_state(pool, config).unwrap();
        if let Some(limit) = limit {
            // A short window keeps the test fast while still exercising the real
            // fixed-window counter the handler consults.
            state.rate_limiter = Arc::new(RateLimiter::new(limit, Duration::from_secs(60)));
        }

        let team = state
            .teams
            .create("test-team".into())
            .await
            .expect("create team");
        let project = state
            .projects
            .create(NewProject {
                team_id: team.id,
                name: "Test Project".into(),
                slug: "test-project".into(),
                dsn_public_key: DSN_KEY.into(),
                retention_events: 1000,
                retention_days: 0,
                webhook_url,
            })
            .await
            .expect("create project");

        let router = router::build(state.clone());
        TestApp {
            router,
            state,
            project,
        }
    }

    /// The `/envelope/` URI for the seeded project.
    fn envelope_uri(&self) -> String {
        format!("/api/{}/envelope/", self.project.id)
    }

    /// The legacy `/store/` URI for the seeded project.
    fn store_uri(&self) -> String {
        format!("/api/{}/store/", self.project.id)
    }

    /// POST `body` to `uri` with the given headers; returns the status and the
    /// parsed JSON response (or `Value::Null` for an empty body).
    async fn post(
        &self,
        uri: &str,
        headers: &[(&str, &str)],
        body: Vec<u8>,
    ) -> (StatusCode, Value) {
        let (status, _retry_after, json) = self.send(uri, headers, body).await;
        (status, json)
    }

    /// Like [`post`], but also returns the `Retry-After` response header (used by
    /// the rate-limit test).
    async fn send(
        &self,
        uri: &str,
        headers: &[(&str, &str)],
        body: Vec<u8>,
    ) -> (StatusCode, Option<String>, Value) {
        let mut builder = Request::builder()
            .header("x-soika-request", "1")
            .method("POST")
            .extension(axum::extract::ConnectInfo(
                "203.0.113.7:443".parse::<std::net::SocketAddr>().unwrap(),
            ))
            .uri(uri);
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        let request = builder.body(Body::from(body)).expect("build request");

        let response = self
            .router
            .clone()
            .oneshot(request)
            .await
            .expect("router response");
        let status = response.status();
        let retry_after = response
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let bytes = to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("read body");
        let json = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        };
        (status, retry_after, json)
    }

    /// Events currently persisted for the seeded project.
    async fn event_count(&self) -> i64 {
        self.state
            .events
            .count_for_project(self.project.id)
            .await
            .expect("count events")
    }

    /// Issues currently persisted for the seeded project.
    async fn issue_count(&self) -> usize {
        self.state
            .issues
            .list(self.project.id, IssueFilter::default())
            .await
            .expect("list issues")
            .len()
    }

    /// The stored payload of the latest event on the project's (single) issue.
    async fn latest_event_payload(&self) -> Value {
        let issue = self.only_issue().await;
        self.state
            .events
            .latest_for_issue(issue.id)
            .await
            .expect("latest event")
            .expect("an event exists")
            .payload
    }

    /// The project's single persisted issue (panics if there isn't exactly one).
    async fn only_issue(&self) -> Issue {
        let mut issues = self
            .state
            .issues
            .list(self.project.id, IssueFilter::default())
            .await
            .expect("list issues");
        assert_eq!(issues.len(), 1, "expected exactly one issue");
        issues.pop().expect("an issue exists")
    }

    /// Send a request with an explicit method, returning the status and the
    /// `access-control-allow-origin` response header (used by the CORS tests).
    async fn send_method(
        &self,
        method: &str,
        uri: &str,
        headers: &[(&str, &str)],
        body: Vec<u8>,
    ) -> (StatusCode, Option<String>) {
        let mut builder = Request::builder()
            .header("x-soika-request", "1")
            .method(method)
            .uri(uri);
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        let request = builder.body(Body::from(body)).expect("build request");

        let response = self
            .router
            .clone()
            .oneshot(request)
            .await
            .expect("router response");
        let status = response.status();
        let allow_origin = response
            .headers()
            .get("access-control-allow-origin")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        (status, allow_origin)
    }
}

/// A minimal config: in-memory db, no SMTP (NoopMailer), signup disabled.
fn test_config() -> Config {
    Config {
        management: Default::default(),
        organization_name: "test".into(),
        database_url: "sqlite::memory:".into(),
        db: soika::config::DbConfig::default(),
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
        timezone: "UTC".to_string(),
        service_deploy_url: None,
    }
}

/// The `X-Sentry-Auth` header value carrying a DSN public key, as real SDKs send.
fn sentry_auth(key: &str) -> String {
    format!("Sentry sentry_version=7, sentry_key={key}, sentry_client=test/1.0")
}

/// Build a modern envelope body: header line, one `event` item header, payload.
fn envelope_body(event_id: &str, payload: &Value) -> Vec<u8> {
    let header = json!({ "event_id": event_id });
    let item_header = json!({ "type": "event" });
    let payload = serde_json::to_string(payload).expect("serialize payload");
    format!("{header}\n{item_header}\n{payload}\n").into_bytes()
}

/// A representative error event payload shared by the wire-format tests.
fn sample_event(event_id: &str) -> Value {
    json!({
        "event_id": event_id,
        "level": "error",
        "exception": {
            "values": [{
                "type": "ValueError",
                "value": "boom",
            }]
        }
    })
}

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(bytes).expect("gzip write");
    encoder.finish().expect("gzip finish")
}

/// Wait (bounded) until `count` reaches `expected`, returning the last value
/// seen. Background notification delivery settles within milliseconds; the
/// deadline only guards against a hang.
async fn wait_for_count(count: &std::sync::atomic::AtomicUsize, expected: usize) -> usize {
    use std::sync::atomic::Ordering;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let seen = count.load(Ordering::SeqCst);
        if seen >= expected || tokio::time::Instant::now() >= deadline {
            return seen;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}

/// Spawn a webhook capture server that counts every POST it receives and always
/// replies `200`. Returns its base URL and the shared request counter.
///
/// Notification delivery runs in the background after the ingest response is
/// sent, so positive assertions wait for the counter with [`wait_for_count`].
/// The suppression decision (project and tag mute) is still made before the
/// response returns, so "no webhook" assertions need no wait.
async fn spawn_counting_webhook() -> (String, Arc<std::sync::atomic::AtomicUsize>) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let count = Arc::new(AtomicUsize::new(0));
    let server_count = count.clone();

    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let mut buf = vec![0u8; 8192];
            let _ = socket.read(&mut buf).await;
            server_count.fetch_add(1, Ordering::SeqCst);
            let resp = "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            let _ = socket.write_all(resp.as_bytes()).await;
            let _ = socket.flush().await;
        }
    });

    (format!("http://{addr}"), count)
}

/// An error event payload carrying a `tags` map. The exception `type` is
/// caller-supplied so distinct types fingerprint into distinct (new) issues —
/// each triggering its own new-issue notification check.
fn tagged_event(exception_type: &str, tags: &[(&str, &str)]) -> Value {
    let map: serde_json::Map<String, Value> = tags
        .iter()
        .map(|(k, v)| ((*k).to_string(), json!(v)))
        .collect();
    json!({
        "level": "error",
        "exception": { "values": [{ "type": exception_type, "value": "boom" }] },
        "tags": Value::Object(map),
    })
}

// --- Modern envelope endpoint ---------------------------------------------

#[tokio::test]
async fn envelope_accepts_event_and_persists() {
    let app = TestApp::spawn().await;
    let event_id = "aaaaaaaaaaaa4aaaaaaaaaaaaaaaaaaa";
    let body = envelope_body(event_id, &sample_event(event_id));

    let (status, json) = app
        .post(
            &app.envelope_uri(),
            &[("x-sentry-auth", &sentry_auth(DSN_KEY))],
            body,
        )
        .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["id"], event_id);
    assert_eq!(app.event_count().await, 1);
    assert_eq!(app.issue_count().await, 1);
}

#[tokio::test]
async fn envelope_unknown_dsn_is_unauthorized() {
    let app = TestApp::spawn().await;
    let event_id = "bbbbbbbbbbbb4bbbbbbbbbbbbbbbbbbb";
    let body = envelope_body(event_id, &sample_event(event_id));

    let (status, _) = app
        .post(
            &app.envelope_uri(),
            &[("x-sentry-auth", &sentry_auth("wrong-key"))],
            body,
        )
        .await;

    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(app.event_count().await, 0);
}

// --- Legacy store endpoint -------------------------------------------------

#[tokio::test]
async fn store_accepts_legacy_event_and_persists() {
    let app = TestApp::spawn().await;
    let event_id = "cccccccccccc4ccccccccccccccccccc";
    let body = serde_json::to_vec(&sample_event(event_id)).unwrap();

    let (status, json) = app
        .post(
            &app.store_uri(),
            &[("x-sentry-auth", &sentry_auth(DSN_KEY))],
            body,
        )
        .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["id"], event_id);
    assert_eq!(app.event_count().await, 1);
    assert_eq!(app.issue_count().await, 1);
}

#[tokio::test]
async fn store_accepts_key_via_query_param() {
    let app = TestApp::spawn().await;
    let event_id = "dddddddddddd4dddddddddddddddddddd";
    let body = serde_json::to_vec(&sample_event(event_id)).unwrap();
    let uri = format!("{}?sentry_key={DSN_KEY}", app.store_uri());

    let (status, json) = app.post(&uri, &[], body).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["id"], event_id);
    assert_eq!(app.event_count().await, 1);
}

#[tokio::test]
async fn store_accepts_gzip_compressed_body() {
    let app = TestApp::spawn().await;
    let event_id = "eeeeeeeeeeee4eeeeeeeeeeeeeeeeeeee";
    let body = gzip(&serde_json::to_vec(&sample_event(event_id)).unwrap());

    let (status, json) = app
        .post(
            &app.store_uri(),
            &[
                ("x-sentry-auth", &sentry_auth(DSN_KEY)),
                ("content-encoding", "gzip"),
            ],
            body,
        )
        .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["id"], event_id);
    assert_eq!(app.event_count().await, 1);
}

#[tokio::test]
async fn store_missing_sentry_key_is_unauthorized() {
    let app = TestApp::spawn().await;
    let event_id = "ffffffffffff4fffffffffffffffffff";
    let body = serde_json::to_vec(&sample_event(event_id)).unwrap();

    let (status, _) = app.post(&app.store_uri(), &[], body).await;

    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(app.event_count().await, 0);
}

#[tokio::test]
async fn store_malformed_json_is_bad_request() {
    let app = TestApp::spawn().await;

    let (status, _) = app
        .post(
            &app.store_uri(),
            &[("x-sentry-auth", &sentry_auth(DSN_KEY))],
            b"not json at all".to_vec(),
        )
        .await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(app.event_count().await, 0);
}

// --- Server-side enrichment ------------------------------------------------

#[tokio::test]
async fn ingest_enriches_event_with_client_ip_and_browser() {
    let app = TestApp::spawn().await;
    let event_id = "9999999999994999999999999999999a";
    let ua = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
        (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36";

    let (status, _) = app
        .post(
            &app.store_uri(),
            &[
                ("x-sentry-auth", &sentry_auth(DSN_KEY)),
                ("x-forwarded-for", "203.0.113.7, 70.41.3.18"),
                ("user-agent", ua),
                ("referer", "https://app.example.com/dashboard"),
            ],
            serde_json::to_vec(&sample_event(event_id)).unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    let payload = app.latest_event_payload().await;
    // Client IP from the TCP peer; forwarding headers do not override it.
    assert_eq!(payload["user"]["ip_address"], json!("203.0.113.7"));
    assert_eq!(
        payload["request"]["env"]["REMOTE_ADDR"],
        json!("203.0.113.7")
    );
    // Browser / OS parsed from the User-Agent the SDK never sends parsed.
    assert_eq!(payload["contexts"]["browser"]["name"], json!("Chrome"));
    assert_eq!(payload["contexts"]["os"]["name"], json!("Windows"));
    // Reporting page URL captured from the Referer header.
    assert_eq!(
        payload["request"]["url"],
        json!("https://app.example.com/dashboard")
    );
    // Original event data is left intact.
    assert_eq!(
        payload["exception"]["values"][0]["type"],
        json!("ValueError")
    );
}

// --- Parity between the two wire formats -----------------------------------

#[tokio::test]
async fn envelope_and_store_group_into_the_same_issue() {
    let app = TestApp::spawn().await;

    // Same logical event shape (only the event_id differs) must fingerprint to
    // the same issue regardless of which endpoint received it.
    let via_envelope = "11111111111141111111111111111111";
    let via_store = "22222222222242222222222222222222";

    let (s1, _) = app
        .post(
            &app.envelope_uri(),
            &[("x-sentry-auth", &sentry_auth(DSN_KEY))],
            envelope_body(via_envelope, &sample_event(via_envelope)),
        )
        .await;
    let (s2, _) = app
        .post(
            &app.store_uri(),
            &[("x-sentry-auth", &sentry_auth(DSN_KEY))],
            serde_json::to_vec(&sample_event(via_store)).unwrap(),
        )
        .await;

    assert_eq!(s1, StatusCode::OK);
    assert_eq!(s2, StatusCode::OK);
    // Two events, one shared issue — proves modern and legacy share grouping.
    assert_eq!(app.event_count().await, 2);
    assert_eq!(app.issue_count().await, 1);
}

// --- CORS (browser SDKs post cross-origin) ---------------------------------

#[tokio::test]
async fn envelope_post_includes_cors_allow_origin() {
    // Browser SDKs read the ingest response cross-origin; without an
    // `Access-Control-Allow-Origin` header the browser blocks it (the bug that
    // made events appear not to arrive). Auth is by DSN, so `*` is expected.
    let app = TestApp::spawn().await;
    let event_id = "a1a1a1a1a1a141a1a1a1a1a1a1a1a1a1";
    let body = envelope_body(event_id, &sample_event(event_id));

    let (status, allow_origin) = app
        .send_method(
            "POST",
            &app.envelope_uri(),
            &[
                ("x-sentry-auth", &sentry_auth(DSN_KEY)),
                ("origin", "http://localhost:3000"),
            ],
            body,
        )
        .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(allow_origin.as_deref(), Some("*"));
    assert_eq!(app.event_count().await, 1);
}

#[tokio::test]
async fn ingest_preflight_options_is_allowed() {
    // The SDK's preflight OPTIONS carries no DSN; CorsLayer must answer it with
    // `Access-Control-Allow-Origin` before any handler/auth runs.
    let app = TestApp::spawn().await;

    let (status, allow_origin) = app
        .send_method(
            "OPTIONS",
            &app.envelope_uri(),
            &[
                ("origin", "http://localhost:3000"),
                ("access-control-request-method", "POST"),
                (
                    "access-control-request-headers",
                    "x-sentry-auth,content-type",
                ),
            ],
            Vec::new(),
        )
        .await;

    assert!(
        status.is_success(),
        "preflight should succeed, got {status}"
    );
    assert_eq!(allow_origin.as_deref(), Some("*"));
    // A preflight is not an event.
    assert_eq!(app.event_count().await, 0);
}

// --- Status transitions on re-ingest ---------------------------------------

#[tokio::test]
async fn resolved_issue_regresses_to_unresolved_on_new_event() {
    // A resolved issue that sees a new matching event must reopen (regression),
    // not stay resolved — and the counter keeps advancing.
    let app = TestApp::spawn().await;
    let auth = sentry_auth(DSN_KEY);

    let (s1, _) = app
        .post(
            &app.store_uri(),
            &[("x-sentry-auth", &auth)],
            serde_json::to_vec(&sample_event("e1e1e1e1e1e141e1e1e1e1e1e1e1e1e1")).unwrap(),
        )
        .await;
    assert_eq!(s1, StatusCode::OK);

    let issue = app.only_issue().await;
    app.state
        .issues
        .set_status(issue.id, IssueStatus::Resolved)
        .await
        .expect("resolve issue");

    // Same fingerprint (only the event_id differs) → groups into the same issue.
    let (s2, _) = app
        .post(
            &app.store_uri(),
            &[("x-sentry-auth", &auth)],
            serde_json::to_vec(&sample_event("e2e2e2e2e2e242e2e2e2e2e2e2e2e2e2")).unwrap(),
        )
        .await;
    assert_eq!(s2, StatusCode::OK);

    assert_eq!(app.issue_count().await, 1);
    let regressed = app.only_issue().await;
    assert_eq!(regressed.id, issue.id);
    assert_eq!(regressed.status, IssueStatus::Unresolved);
    assert_eq!(regressed.event_count, 2);
}

#[tokio::test]
async fn muted_issue_keeps_accumulating_events() {
    // Muting suppresses notifications but never drops events: a muted issue must
    // keep counting and stay muted (the behaviour behind the "muted doesn't
    // accumulate" report — which was really CORS, not ingest).
    let app = TestApp::spawn().await;
    let auth = sentry_auth(DSN_KEY);

    let (s1, _) = app
        .post(
            &app.store_uri(),
            &[("x-sentry-auth", &auth)],
            serde_json::to_vec(&sample_event("11221122112241122112211221122112")).unwrap(),
        )
        .await;
    assert_eq!(s1, StatusCode::OK);

    let issue = app.only_issue().await;
    app.state
        .issues
        .set_status(issue.id, IssueStatus::Muted)
        .await
        .expect("mute issue");

    let (s2, _) = app
        .post(
            &app.store_uri(),
            &[("x-sentry-auth", &auth)],
            serde_json::to_vec(&sample_event("33443344334443344334433443344334")).unwrap(),
        )
        .await;
    assert_eq!(s2, StatusCode::OK);

    assert_eq!(app.issue_count().await, 1);
    let muted = app.only_issue().await;
    assert_eq!(muted.id, issue.id);
    assert_eq!(muted.status, IssueStatus::Muted);
    assert_eq!(muted.event_count, 2);
}

// --- Rate limiting ---------------------------------------------------------

#[tokio::test]
async fn over_budget_requests_are_rate_limited_with_retry_after() {
    // Budget of 2 accepted events per window: the 3rd request trips the limit.
    let app = TestApp::spawn_with_rate_limit(Some(2)).await;
    let auth = sentry_auth(DSN_KEY);

    // First two are accepted and persisted.
    for i in 0..2 {
        let event_id = format!("a000000000004000000000000000000{i}");
        let (status, _) = app
            .post(
                &app.store_uri(),
                &[("x-sentry-auth", &auth)],
                serde_json::to_vec(&sample_event(&event_id)).unwrap(),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "request {i} should be accepted");
    }

    // The third is rejected with 429 + a non-zero Retry-After, before any
    // parsing/persistence happens.
    let (status, retry_after, json) = app
        .send(
            &app.store_uri(),
            &[("x-sentry-auth", &auth)],
            serde_json::to_vec(&sample_event("b00000000000400000000000000000bb")).unwrap(),
        )
        .await;

    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(json["detail"], "rate limited");
    let retry_after: u64 = retry_after
        .expect("retry-after header present")
        .parse()
        .expect("retry-after is numeric");
    assert!(retry_after >= 1, "retry-after should be non-zero");

    // Only the two in-budget events were stored.
    assert_eq!(app.event_count().await, 2);
}

#[tokio::test]
async fn rate_limit_is_per_project() {
    // One project is saturated, a second (different DSN) still has full budget.
    let app = TestApp::spawn_with_rate_limit(Some(1)).await;
    let auth = sentry_auth(DSN_KEY);

    // Saturate the seeded project.
    let (first, _) = app
        .post(
            &app.store_uri(),
            &[("x-sentry-auth", &auth)],
            serde_json::to_vec(&sample_event("c00000000000400000000000000000c1")).unwrap(),
        )
        .await;
    assert_eq!(first, StatusCode::OK);
    let (second, _) = app
        .post(
            &app.store_uri(),
            &[("x-sentry-auth", &auth)],
            serde_json::to_vec(&sample_event("c00000000000400000000000000000c2")).unwrap(),
        )
        .await;
    assert_eq!(second, StatusCode::TOO_MANY_REQUESTS);

    // A second project on the same instance shares the limiter but is keyed
    // independently, so its first request is still accepted.
    let other = app
        .state
        .projects
        .create(NewProject {
            team_id: app.project.team_id,
            name: "Other".into(),
            slug: "other-project".into(),
            dsn_public_key: "other-public-key".into(),
            retention_events: 1000,
            retention_days: 0,
            webhook_url: None,
        })
        .await
        .expect("create second project");

    let (status, _) = app
        .post(
            &format!("/api/{}/store/", other.id),
            &[("x-sentry-auth", &sentry_auth("other-public-key"))],
            serde_json::to_vec(&sample_event("d00000000000400000000000000000dd")).unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
}

// --- Tag-mute rules (notification suppression) ----------------------------

#[tokio::test]
async fn tag_mute_rule_suppresses_notification_for_matching_event() {
    let (webhook_url, count) = spawn_counting_webhook().await;
    let app = TestApp::spawn_with_webhook(webhook_url).await;

    // Mute events tagged environment=staging on this project.
    app.state
        .mute_rules
        .create(NewTagMuteRule {
            project_id: app.project.id,
            name: Some("staging noise".into()),
            created_by: None,
            tags: vec![TagMatch {
                key: "environment".into(),
                value: "staging".into(),
            }],
        })
        .await
        .expect("create mute rule");

    // A new-issue event whose tags match → ingested, but notification muted.
    let muted_id = "aaaaaaaaaaaa4aaaaaaaaaaaaaaaaaaa";
    let (status, _) = app
        .post(
            &app.envelope_uri(),
            &[("x-sentry-auth", &sentry_auth(DSN_KEY))],
            envelope_body(
                muted_id,
                &tagged_event("StagingError", &[("environment", "staging")]),
            ),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    // Event is still persisted (mute is notification-only, not an inbound drop).
    assert_eq!(app.event_count().await, 1);
    assert_eq!(
        count.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "matching event must not fire a webhook"
    );

    // A new-issue event with a non-matching tag → notification fires.
    let alert_id = "bbbbbbbbbbbb4bbbbbbbbbbbbbbbbbbb";
    let (status, _) = app
        .post(
            &app.envelope_uri(),
            &[("x-sentry-auth", &sentry_auth(DSN_KEY))],
            envelope_body(
                alert_id,
                &tagged_event("ProductionError", &[("environment", "production")]),
            ),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        wait_for_count(&count, 1).await,
        1,
        "non-matching event fires exactly one webhook"
    );
}

#[tokio::test]
async fn android_mapping_chunk_protocol_and_deobfuscation() {
    use soika::domain::{AuthProvider, InstanceRole, UserStatus};
    let app = TestApp::spawn().await;
    let user = app
        .state
        .users
        .create(soika::ports::NewUser {
            email: "android@example.com".into(),
            display_name: "Uploader".into(),
            password_hash: "unused".into(),
            instance_role: InstanceRole::Manager,
            auth_provider: AuthProvider::Local,
            status: UserStatus::Active,
        })
        .await
        .unwrap();
    app.state
        .sessions
        .create(
            "android-upload".into(),
            user.id,
            chrono::Utc::now() + chrono::Duration::hours(1),
        )
        .await
        .unwrap();
    let cookie =
        soika::auth::build_session_cookie(&app.state.config.secret_key, "android-upload", false);
    let token = cookie.split(';').next().unwrap().split_once('=').unwrap().1;
    let team = app
        .state
        .teams
        .find_by_id(app.project.team_id)
        .await
        .unwrap()
        .unwrap();
    let base = format!("/api/0/organizations/{}/chunk-upload/", team.short_id);
    let uri = format!(
        "/api/0/projects/{}/{}/files/difs/assemble/",
        team.short_id, app.project.slug
    );
    let mapping = "com.example.Crash -> a:\n    1:1:void crash():42:42 -> b\n";
    let uuid = proguard::ProguardMapping::new(mapping.as_bytes()).uuid();
    let hash = sha1_smol::Sha1::from(mapping).digest().to_string();
    let assemble =
        json!({hash.clone(): {"name":format!("/proguard/{uuid}.txt"),"chunks":[hash.clone()]}});
    let request = |url: &str, body: String, content: &str| {
        Request::builder()
            .method("POST")
            .uri(url)
            .header("authorization", format!("Bearer {token}"))
            .header("content-type", content)
            .body(Body::from(body))
            .unwrap()
    };
    let response = app
        .router
        .clone()
        .oneshot(request(&uri, assemble.to_string(), "application/json"))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let response: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert_eq!(response[&hash]["state"], "not_found");
    let multipart = format!(
        "--boundary\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{hash}\"\r\nContent-Type: application/octet-stream\r\n\r\n{mapping}\r\n--boundary--\r\n"
    );
    let response = app
        .router
        .clone()
        .oneshot(request(
            &base,
            multipart,
            "multipart/form-data; boundary=boundary",
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let response = app
        .router
        .clone()
        .oneshot(request(&uri, assemble.to_string(), "application/json"))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let response: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert_eq!(response[&hash]["state"], "ok");
    assert_eq!(response[&hash]["dif"]["sha1"], hash);
    let mut event = json!({"debug_meta":{"images":[{"type":"proguard","uuid":uuid}]},"exception":{"values":[{"type":"a","stacktrace":{"frames":[{"module":"a","function":"b","lineno":1}]}}]}});
    soika::ingest::android::deobfuscate(&app.state, app.project.id, &mut event)
        .await
        .unwrap();
    assert_eq!(event["exception"]["values"][0]["type"], "com.example.Crash");
    assert_eq!(
        event
            .pointer("/exception/values/0/stacktrace/frames/0/lineno")
            .unwrap(),
        42
    );
    let original = event.clone();
    soika::ingest::android::deobfuscate(&app.state, uuid, &mut event)
        .await
        .unwrap();
    assert_eq!(event, original, "mapping must be project scoped");
    // Legacy CLI uploads a ZIP archive in the multipart file field.
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    zip.start_file(
        format!("proguard/{uuid}.txt"),
        zip::write::SimpleFileOptions::default(),
    )
    .unwrap();
    zip.write_all(mapping.as_bytes()).unwrap();
    let archive = zip.finish().unwrap().into_inner();
    let mut body=b"--legacy\r\nContent-Disposition: form-data; name=\"file\"; filename=\"mappings.zip\"\r\nContent-Type: application/zip\r\n\r\n".to_vec();
    body.extend(archive);
    body.extend(b"\r\n--legacy--\r\n");
    let legacy_uri = format!(
        "/api/0/projects/{}/{}/files/dsyms/",
        team.short_id, app.project.slug
    );
    let response = app
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(&legacy_uri)
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "multipart/form-data; boundary=legacy")
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let invalid = format!(
        "--boundary\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{hash}\"\r\n\r\nwrong bytes\r\n--boundary--\r\n"
    );
    let response = app
        .router
        .clone()
        .oneshot(request(
            &base,
            invalid,
            "multipart/form-data; boundary=boundary",
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    app.state
        .users
        .set_instance_role(user.id, InstanceRole::Member)
        .await
        .unwrap();
    let denied = app
        .router
        .clone()
        .oneshot(request(&uri, assemble.to_string(), "application/json"))
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
    let anonymous = app
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(&uri)
                .header("content-type", "application/json")
                .body(Body::from(assemble.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn scheduled_mute_waits_for_first_eligible_recurrence() {
    use soika::domain::MuteSchedule;
    use std::sync::{Mutex, atomic::Ordering};
    struct TestClock(Mutex<chrono::DateTime<chrono::Utc>>);
    impl soika::ports::Clock for TestClock {
        fn now(&self) -> chrono::DateTime<chrono::Utc> {
            *self.0.lock().unwrap()
        }
    }
    let (url, count) = spawn_counting_webhook().await;
    let mut app = TestApp::spawn_with_webhook(url).await;
    let clock = Arc::new(TestClock(Mutex::new(
        chrono::DateTime::parse_from_rfc3339("2026-01-01T21:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc),
    )));
    app.state.clock = clock.clone();
    app.router = router::build(app.state.clone());
    let send = |id: &'static str| async {
        app.post(
            &app.store_uri(),
            &[("x-sentry-auth", &sentry_auth(DSN_KEY))],
            serde_json::to_vec(&sample_event(id)).unwrap(),
        )
        .await
        .0
    };
    assert_eq!(
        send("00000000000040000000000000000001").await,
        StatusCode::OK
    );
    assert_eq!(wait_for_count(&count, 1).await, 1);
    let issue = app
        .state
        .issues
        .list(app.project.id, IssueFilter::default())
        .await
        .unwrap()
        .remove(0);
    app.state
        .issues
        .save_mute_schedule(
            issue.id,
            &MuteSchedule::new(22 * 60, 9 * 60, "UTC").unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        send("00000000000040000000000000000007").await,
        StatusCode::OK
    );
    assert_eq!(
        count.load(Ordering::SeqCst),
        1,
        "without an occurrence in the window there is no schedule notification"
    );
    *clock.0.lock().unwrap() += chrono::Duration::hours(2);
    assert_eq!(
        send("00000000000040000000000000000001").await,
        StatusCode::OK
    );
    assert_eq!(app.event_count().await, 2);
    assert!(
        !app.state
            .issues
            .get_mute_schedule(issue.id)
            .await
            .unwrap()
            .unwrap()
            .pending
    );
    assert_eq!(
        send("00000000000040000000000000000002").await,
        StatusCode::OK
    );
    assert_eq!(app.event_count().await, 3);
    assert_eq!(count.load(Ordering::SeqCst), 1);
    assert!(
        app.state
            .issues
            .get_mute_schedule(issue.id)
            .await
            .unwrap()
            .unwrap()
            .pending
    );
    *clock.0.lock().unwrap() += chrono::Duration::hours(11);
    assert_eq!(
        send("00000000000040000000000000000002").await,
        StatusCode::OK
    );
    assert_eq!(app.event_count().await, 3);
    assert!(
        app.state
            .issues
            .get_mute_schedule(issue.id)
            .await
            .unwrap()
            .unwrap()
            .pending
    );
    app.state
        .mute_rules
        .create(NewTagMuteRule {
            project_id: app.project.id,
            name: None,
            created_by: None,
            tags: vec![TagMatch {
                key: "env".into(),
                value: "staging".into(),
            }],
        })
        .await
        .unwrap();
    let mut muted = sample_event("00000000000040000000000000000005");
    muted["tags"] = json!({"env": "staging"});
    assert_eq!(
        app.post(
            &app.store_uri(),
            &[("x-sentry-auth", &sentry_auth(DSN_KEY))],
            serde_json::to_vec(&muted).unwrap()
        )
        .await
        .0,
        StatusCode::OK
    );
    assert!(
        app.state
            .issues
            .get_mute_schedule(issue.id)
            .await
            .unwrap()
            .unwrap()
            .pending
    );
    let (a, b) = tokio::join!(
        send("00000000000040000000000000000003"),
        send("00000000000040000000000000000006")
    );
    assert_eq!((a, b), (StatusCode::OK, StatusCode::OK));
    assert_eq!(wait_for_count(&count, 2).await, 2);
    assert!(
        !app.state
            .issues
            .get_mute_schedule(issue.id)
            .await
            .unwrap()
            .unwrap()
            .pending
    );
    assert_eq!(
        send("00000000000040000000000000000004").await,
        StatusCode::OK
    );
    assert_eq!(count.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn concurrent_duplicate_event_id_is_recorded_once() {
    let app = TestApp::spawn().await;
    let id = "11111111111141111111111111111111";
    let body = serde_json::to_vec(&sample_event(id)).unwrap();
    let headers = [("x-sentry-auth", sentry_auth(DSN_KEY))];
    let headers = [(headers[0].0, headers[0].1.as_str())];
    let uri = app.store_uri();
    let (a, b) = tokio::join!(
        app.post(&uri, &headers, body.clone()),
        app.post(&uri, &headers, body)
    );
    assert_eq!((a.0, b.0), (StatusCode::OK, StatusCode::OK));
    assert_eq!(app.event_count().await, 1);
    let issue = app
        .state
        .issues
        .list(app.project.id, IssueFilter::default())
        .await
        .unwrap()
        .remove(0);
    assert_eq!(issue.event_count, 1);
}

#[tokio::test]
async fn scheduled_pending_survives_mutes_and_shares_regression_dispatch() {
    use soika::domain::{MuteSchedule, MuteSpec};
    use soika::ports::ProjectUpdate;
    use std::sync::{Mutex, atomic::Ordering};
    struct TestClock(Mutex<chrono::DateTime<chrono::Utc>>);
    impl soika::ports::Clock for TestClock {
        fn now(&self) -> chrono::DateTime<chrono::Utc> {
            *self.0.lock().unwrap()
        }
    }
    let (url, count) = spawn_counting_webhook().await;
    let mut app = TestApp::spawn_with_webhook(url).await;
    let clock = Arc::new(TestClock(Mutex::new(
        chrono::DateTime::parse_from_rfc3339("2026-01-01T21:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc),
    )));
    app.state.clock = clock.clone();
    app.router = router::build(app.state.clone());
    let send = |id: &'static str| async {
        app.post(
            &app.store_uri(),
            &[("x-sentry-auth", &sentry_auth(DSN_KEY))],
            serde_json::to_vec(&sample_event(id)).unwrap(),
        )
        .await
        .0
    };
    assert_eq!(
        send("10000000000040000000000000000001").await,
        StatusCode::OK
    );
    assert_eq!(wait_for_count(&count, 1).await, 1);
    let issue = app
        .state
        .issues
        .list(app.project.id, IssueFilter::default())
        .await
        .unwrap()
        .remove(0);
    app.state
        .issues
        .save_mute_schedule(issue.id, &MuteSchedule::new(1320, 540, "UTC").unwrap())
        .await
        .unwrap();
    *clock.0.lock().unwrap() += chrono::Duration::hours(2);
    assert_eq!(
        send("10000000000040000000000000000002").await,
        StatusCode::OK
    );
    *clock.0.lock().unwrap() += chrono::Duration::hours(11);
    app.state
        .projects
        .update(
            app.project.id,
            ProjectUpdate {
                muted: Some(true),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(
        send("10000000000040000000000000000003").await,
        StatusCode::OK
    );
    assert!(
        app.state
            .issues
            .get_mute_schedule(issue.id)
            .await
            .unwrap()
            .unwrap()
            .pending
    );
    app.state
        .projects
        .update(
            app.project.id,
            ProjectUpdate {
                muted: Some(false),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    app.state
        .issues
        .mute(issue.id, MuteSpec::Forever, app.state.clock.now())
        .await
        .unwrap();
    assert_eq!(
        send("10000000000040000000000000000004").await,
        StatusCode::OK
    );
    assert!(
        app.state
            .issues
            .get_mute_schedule(issue.id)
            .await
            .unwrap()
            .unwrap()
            .pending
    );
    assert_eq!(count.load(Ordering::SeqCst), 1);
    app.state
        .issues
        .set_status(issue.id, IssueStatus::Resolved)
        .await
        .unwrap();
    let (a, b) = tokio::join!(
        send("10000000000040000000000000000005"),
        send("10000000000040000000000000000006")
    );
    assert_eq!((a, b), (StatusCode::OK, StatusCode::OK));
    assert_eq!(wait_for_count(&count, 2).await, 2);
    assert!(
        !app.state
            .issues
            .get_mute_schedule(issue.id)
            .await
            .unwrap()
            .unwrap()
            .pending
    );
    assert_eq!(
        send("10000000000040000000000000000007").await,
        StatusCode::OK
    );
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert_eq!(count.load(Ordering::SeqCst), 2);
}
