use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode, header};
use axum::response::Response;
use serde_json::{Value, json};
use std::sync::Arc;
use tower::ServiceExt;

use crate::fixtures::*;

const SETTINGS: &str = "/api/public-api/settings/instance";
const TOKENS: &str = "/api/public-api/tokens/instance";

async fn session(state: &AppState, user: Id) -> String {
    let (_, set_cookie) =
        soika::auth::session::start_session(&*state.sessions, &*state.clock, &state.config, user)
            .await
            .unwrap();
    set_cookie.split(';').next().unwrap().to_owned()
}

async fn manager_session(state: &AppState) -> (Id, String) {
    let id = insert_user(state, "manager@example.com").await;
    state
        .users
        .set_instance_role(id, InstanceRole::Manager)
        .await
        .unwrap();
    (id, session(state, id).await)
}

fn same_origin(cookie: &str) -> [(&str, &str); 2] {
    [("cookie", cookie), ("origin", "http://localhost")]
}

async fn send(
    app: &Router,
    method: Method,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<Value>,
) -> Response {
    let mut request = Request::builder().method(method).uri(path);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let body = match body {
        Some(json) => {
            request = request.header(header::CONTENT_TYPE, "application/json");
            Body::from(json.to_string())
        }
        None => Body::empty(),
    };
    app.clone()
        .oneshot(request.body(body).unwrap())
        .await
        .unwrap()
}

async fn read_json(response: Response, status: StatusCode) -> Value {
    let actual_status = response.status();
    let body = to_bytes(response.into_body(), 64 * 1024).await.unwrap();
    assert_eq!(actual_status, status, "{}", String::from_utf8_lossy(&body));
    serde_json::from_slice(&body).unwrap()
}

fn create_request(name: &str, permissions: &[&str]) -> Value {
    json!({ "name": name, "permissions": permissions, "lifetime": { "kind": "never" } })
}

fn enabled_app(state: &mut AppState) -> Router {
    Arc::make_mut(&mut state.config)
        .management
        .public_api
        .enabled = true;
    soika::router::build(state.clone())
}

#[tokio::test]
async fn disabled_lifecycle_returns_json_404_before_csrf_and_session_checks() {
    let state = test_db().await;
    let (_, cookie) = manager_session(&state).await;
    let app = soika::router::build(state.clone());
    let id = Id::new_v4();
    for (method, path) in [
        (Method::GET, TOKENS.to_owned()),
        (Method::POST, TOKENS.to_owned()),
        (Method::POST, format!("{TOKENS}/{id}/rotate")),
        (Method::DELETE, format!("{TOKENS}/{id}")),
    ] {
        let res = send(
            &app,
            method,
            &path,
            &[("origin", "https://example.org")],
            None,
        )
        .await;
        assert!(read_json(res, StatusCode::NOT_FOUND).await["error"].is_string());
    }
    let res = send(&app, Method::GET, SETTINGS, &same_origin(&cookie), None).await;
    let settings = read_json(res, StatusCode::OK).await;
    assert_eq!(settings["enabled"], false);
    assert_eq!(settings["policy_source"], "ui");
    assert!(
        settings["available_permissions"]
            .as_array()
            .is_some_and(|permissions| !permissions.is_empty())
    );
}

#[tokio::test]
async fn issuing_rotating_and_revoking_use_session_csrf_and_one_time_secrets() {
    let mut state = test_db().await;
    let (actor, cookie) = manager_session(&state).await;
    let app = enabled_app(&mut state);
    let headers = same_origin(&cookie);

    let res = send(&app, Method::GET, TOKENS, &[], None).await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    for headers in [
        vec![("cookie", cookie.as_str())],
        vec![
            ("cookie", cookie.as_str()),
            ("origin", "https://example.org"),
        ],
    ] {
        let res = send(
            &app,
            Method::POST,
            TOKENS,
            &headers,
            Some(create_request("Invalid origin", &["issues:read"])),
        )
        .await;
        assert_eq!(res.status(), StatusCode::FORBIDDEN);
    }
    let res = send(&app, Method::POST, TOKENS, &headers, Some(json!({
        "name": "Invalid duration", "permissions": ["issues:read"], "lifetime": { "kind": "seconds", "seconds": 0 }
    }))).await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);

    let res = send(&app, Method::POST, TOKENS, &headers, Some(json!({
        "name": "Integration", "permissions": ["issues:resolve"], "lifetime": { "kind": "seconds", "seconds": 604800 }
    }))).await;
    assert!(
        res.headers()[header::CACHE_CONTROL]
            .to_str()
            .unwrap()
            .contains("no-store")
    );
    let issued = read_json(res, StatusCode::CREATED).await;
    let token = &issued["token"];
    let secret = issued["secret"].as_str().unwrap();
    let id = token["id"].as_str().unwrap();
    let expiry = &token["expires_at"];
    assert!(expiry.is_string());
    assert_eq!(token["issuer_id"], actor.to_string());
    assert_eq!(token["permissions"], json!(["issues:resolve"]));
    assert_eq!(token["can_rotate"], true);
    assert_eq!(token["can_revoke"], true);
    assert!(
        state
            .public_api_tokens
            .authenticate(secret, || state.clock.now())
            .await
            .unwrap()
            .is_some()
    );

    let res = send(
        &app,
        Method::GET,
        TOKENS,
        &[("authorization", &format!("Bearer {secret}"))],
        None,
    )
    .await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    let res = send(&app, Method::GET, TOKENS, &headers, None).await;
    let list = read_json(res, StatusCode::OK).await;
    assert_eq!(list, json!([token]));
    assert!(!list.to_string().contains(secret));
    assert!(!list.to_string().contains("secret_hash"));

    let path = format!("{TOKENS}/{id}/rotate");
    let res = send(
        &app,
        Method::POST,
        &path,
        &headers,
        Some(json!({"confirmed": false})),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    assert!(
        state
            .public_api_tokens
            .authenticate(secret, || state.clock.now())
            .await
            .unwrap()
            .is_some()
    );
    let res = send(
        &app,
        Method::POST,
        &path,
        &headers,
        Some(json!({"confirmed": true})),
    )
    .await;
    assert!(
        res.headers()[header::CACHE_CONTROL]
            .to_str()
            .unwrap()
            .contains("no-store")
    );
    let rotated = read_json(res, StatusCode::OK).await;
    assert_eq!(rotated["token"], *token);
    assert_eq!(&rotated["token"]["expires_at"], expiry);
    let replacement = rotated["secret"].as_str().unwrap();
    assert!(replacement != secret);
    assert!(
        state
            .public_api_tokens
            .authenticate(secret, || state.clock.now())
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        state
            .public_api_tokens
            .authenticate(replacement, || state.clock.now())
            .await
            .unwrap()
            .is_some()
    );

    let res = send(
        &app,
        Method::DELETE,
        &format!("{TOKENS}/{id}"),
        &headers,
        None,
    )
    .await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    assert!(
        state
            .public_api_tokens
            .authenticate(replacement, || state.clock.now())
            .await
            .unwrap()
            .is_none()
    );
    let res = send(&app, Method::GET, TOKENS, &headers, None).await;
    let list = read_json(res, StatusCode::OK).await;
    assert!(list[0]["revoked_at"].is_string());
    assert_eq!(list[0]["can_rotate"], false);
    assert_eq!(list[0]["can_revoke"], false);
}

#[tokio::test]
async fn yaml_policy_is_readable_but_locked_and_still_allows_eligible_issuance() {
    use soika::domain::config_file::ManagementSource;

    let mut state = test_db().await;
    let (_, cookie) = manager_session(&state).await;
    let team = insert_team(&state, "Platform").await;
    insert_project(&state, team, "backend-api", "dsn").await;
    let management = &mut Arc::make_mut(&mut state.config).management;
    management.path = "config.example.yaml".into();
    management.public_api.policy_source = ManagementSource::Yaml;
    let mut state = soika::config_sync::synchronize(state).await.unwrap();
    let app = enabled_app(&mut state);
    let headers = same_origin(&cookie);

    let res = send(&app, Method::GET, SETTINGS, &headers, None).await;
    let meta = read_json(res, StatusCode::OK).await;
    assert_eq!(meta["policy_source"], "yaml");
    assert_eq!(meta["can_edit_policy"], false);
    assert_eq!(meta["can_issue_read_only"], true);
    assert_eq!(meta["can_issue_read_write"], false);
    let res = send(
        &app,
        Method::PUT,
        SETTINGS,
        &headers,
        Some(json!({"admin_read_write": true})),
    )
    .await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    let res = send(
        &app,
        Method::POST,
        TOKENS,
        &headers,
        Some(create_request("YAML authorized", &["projects:read"])),
    )
    .await;
    assert_eq!(res.status(), StatusCode::CREATED);
    let res = send(
        &app,
        Method::POST,
        TOKENS,
        &headers,
        Some(create_request("YAML denied", &["issues:resolve"])),
    )
    .await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn project_lifecycle_accepts_the_spa_slug_and_keeps_the_stored_scope_id() {
    let mut state = test_db().await;
    let (_, manager) = manager_session(&state).await;
    let team = insert_team(&state, "Platform").await;
    let project = insert_project(&state, team, "platform-api", "dsn").await;
    let app = enabled_app(&mut state);
    let headers = same_origin(&manager);
    let settings = "/api/public-api/settings/project?scope_id=platform-api";
    let meta = send(&app, Method::GET, settings, &headers, None).await;
    let meta = read_json(meta, StatusCode::OK).await;
    assert!(
        meta["available_permissions"]
            .as_array()
            .unwrap()
            .contains(&json!("issues:resolve"))
    );
    assert!(
        !meta["available_permissions"]
            .as_array()
            .unwrap()
            .contains(&json!("users:create"))
    );

    let url = "/api/public-api/tokens/project?scope_id=platform-api";
    let res = send(
        &app,
        Method::POST,
        url,
        &headers,
        Some(create_request("Project", &["issues:read"])),
    )
    .await;
    let token = read_json(res, StatusCode::CREATED).await["token"].clone();
    assert_eq!(token["scope"], "project");
    assert_eq!(token["scope_id"], project.to_string());

    let url = format!("/api/public-api/tokens/project?scope_id={project}");
    let res = send(&app, Method::GET, &url, &headers, None).await;
    assert_eq!(read_json(res, StatusCode::OK).await, json!([token]));
}

#[tokio::test]
async fn contributors_can_manage_only_their_own_tokens_with_current_scope_access() {
    let mut state = test_db().await;
    let (_, manager) = manager_session(&state).await;
    let contributor = insert_user(&state, "contributor@example.com").await;
    let team_id = insert_team(&state, "Platform").await;
    let other_team = insert_team(&state, "Other").await;
    state
        .teams
        .add_member(team_id, contributor, TeamRole::Contributor)
        .await
        .unwrap();
    let cookie = session(&state, contributor).await;
    let app = enabled_app(&mut state);
    let admin_headers = same_origin(&manager);
    let contributor_headers = same_origin(&cookie);
    let tokens = format!("/api/public-api/tokens/team?scope_id={team_id}");
    let settings = format!("/api/public-api/settings/team?scope_id={team_id}");

    let res = send(
        &app,
        Method::POST,
        &tokens,
        &contributor_headers,
        Some(create_request("Denied", &["issues:read"])),
    )
    .await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    let res = send(
        &app,
        Method::PUT,
        &settings,
        &admin_headers,
        Some(json!({"contributor_read_only": true})),
    )
    .await;
    let metadata = read_json(res, StatusCode::OK).await;
    assert_eq!(metadata["effective_policy"]["contributor_read_only"], true);
    let res = send(
        &app,
        Method::POST,
        &tokens,
        &contributor_headers,
        Some(create_request("Denied", &["issues:resolve"])),
    )
    .await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);

    let res = send(
        &app,
        Method::POST,
        &tokens,
        &contributor_headers,
        Some(create_request("Contributor", &["issues:read"])),
    )
    .await;
    let issued = read_json(res, StatusCode::CREATED).await;
    let secret = issued["secret"].as_str().unwrap();
    let mine = issued["token"].clone();
    assert_eq!(mine["permissions"], json!(["issues:read"]));
    assert_eq!(mine["expires_at"], Value::Null);
    let res = send(
        &app,
        Method::POST,
        &tokens,
        &admin_headers,
        Some(create_request("Manager", &["projects:read"])),
    )
    .await;
    let theirs = read_json(res, StatusCode::CREATED).await["token"].clone();
    let res = send(&app, Method::GET, &tokens, &contributor_headers, None).await;
    assert_eq!(read_json(res, StatusCode::OK).await, json!([mine]));
    let res = send(&app, Method::GET, &tokens, &admin_headers, None).await;
    assert_eq!(
        read_json(res, StatusCode::OK)
            .await
            .as_array()
            .unwrap()
            .len(),
        2
    );

    let my_id = mine["id"].as_str().unwrap();
    let their_id = theirs["id"].as_str().unwrap();
    let my_route = format!("/api/public-api/tokens/team/{my_id}?scope_id={team_id}");
    let their_route = format!("/api/public-api/tokens/team/{their_id}?scope_id={team_id}");
    let res = send(
        &app,
        Method::DELETE,
        &their_route,
        &contributor_headers,
        None,
    )
    .await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    let wrong_scope = format!("/api/public-api/tokens/team/{my_id}?scope_id={other_team}");
    let res = send(&app, Method::DELETE, &wrong_scope, &admin_headers, None).await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);

    let res = send(
        &app,
        Method::PUT,
        &settings,
        &admin_headers,
        Some(json!({
            "contributor_read_only": false, "admin_read_only": false
        })),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    for (id, headers) in [(my_id, contributor_headers), (their_id, admin_headers)] {
        let rotate = format!("/api/public-api/tokens/team/{id}/rotate?scope_id={team_id}");
        let res = send(
            &app,
            Method::POST,
            &rotate,
            &headers,
            Some(json!({"confirmed": true})),
        )
        .await;
        assert_eq!(res.status(), StatusCode::FORBIDDEN);
    }
    assert!(
        state
            .public_api_tokens
            .authenticate(secret, || state.clock.now())
            .await
            .unwrap()
            .is_some()
    );
    let res = send(&app, Method::DELETE, &my_route, &contributor_headers, None).await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    let res = send(&app, Method::DELETE, &their_route, &admin_headers, None).await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);

    state
        .teams
        .remove_member(team_id, contributor)
        .await
        .unwrap();
    let res = send(&app, Method::GET, &tokens, &contributor_headers, None).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn issuance_rejects_invalid_grants_and_checks_policy_for_the_whole_set() {
    let mut state = test_db().await;
    let (_, cookie) = manager_session(&state).await;
    let team = insert_team(&state, "Platform").await;
    insert_project(&state, team, "platform-api", "dsn").await;
    let app = enabled_app(&mut state);
    let headers = same_origin(&cookie);
    let tokens = "/api/public-api/tokens/project?scope_id=platform-api";

    for (permissions, status) in [
        (&[] as &[&str], StatusCode::BAD_REQUEST),
        (&["issues:unknown"][..], StatusCode::UNPROCESSABLE_ENTITY),
        (&["users:create"][..], StatusCode::BAD_REQUEST),
    ] {
        let response = send(
            &app,
            Method::POST,
            tokens,
            &headers,
            Some(create_request("Invalid", permissions)),
        )
        .await;
        assert_eq!(response.status(), status);
    }
    let response = send(&app, Method::GET, tokens, &headers, None).await;
    assert_eq!(read_json(response, StatusCode::OK).await, json!([]));

    let settings = "/api/public-api/settings/project?scope_id=platform-api";
    let response = send(
        &app,
        Method::PUT,
        settings,
        &headers,
        Some(json!({"admin_read_only": false})),
    )
    .await;
    let metadata = read_json(response, StatusCode::OK).await;
    assert_eq!(metadata["can_issue_read_only"], false);
    assert_eq!(metadata["can_issue_read_write"], true);
    let available = metadata["available_permissions"].as_array().unwrap();
    assert!(available.contains(&json!("issues:read")));
    assert!(available.contains(&json!("issues:resolve")));

    let response = send(
        &app,
        Method::POST,
        tokens,
        &headers,
        Some(create_request("Blocked", &["issues:read"])),
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let response = send(
        &app,
        Method::POST,
        tokens,
        &headers,
        Some(create_request("Mixed", &["issues:read", "issues:resolve"])),
    )
    .await;
    let issued = read_json(response, StatusCode::CREATED).await;
    assert_eq!(
        issued["token"]["permissions"],
        json!(["issues:read", "issues:resolve"])
    );
}
