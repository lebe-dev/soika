#[path = "mcp_writes.rs"]
mod mcp_writes;

use super::*;
use soika::config::AdminUsers;
use soika::domain::config_file::{ConfigFile, ManagementSource};

async fn user(state: &AppState, email: &str, role: InstanceRole) -> Id {
    state
        .users
        .create(NewUser {
            email: email.into(),
            display_name: email.into(),
            password_hash: "credential".into(),
            instance_role: role,
            auth_provider: AuthProvider::Local,
            status: UserStatus::Active,
        })
        .await
        .unwrap()
        .id
}

async fn request(
    app: &Router,
    method: Method,
    path: &str,
    secret: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut req = Request::builder()
        .method(method)
        .uri(path)
        .header(header::AUTHORIZATION, format!("Bearer {secret}"));
    let body = match body {
        Some(body) => {
            req = req.header(header::CONTENT_TYPE, "application/json");
            Body::from(body.to_string())
        }
        None => Body::empty(),
    };
    let (status, _, response) = send(app, req.body(body).unwrap()).await;
    (status, response)
}

async fn add(app: &Router, team_id: Id, user_id: Id, secret: &str) -> (StatusCode, Value) {
    request(
        app,
        Method::POST,
        &format!("/api/v1/teams/{team_id}/members"),
        secret,
        Some(json!({ "user_id": user_id })),
    )
    .await
}

async fn remove(app: &Router, team_id: Id, user_id: Id, secret: &str) -> StatusCode {
    request(
        app,
        Method::DELETE,
        &format!("/api/v1/teams/{team_id}/members/{user_id}"),
        secret,
        None,
    )
    .await
    .0
}

#[tokio::test]
async fn resolve_permission_controls_rest_and_mcp_independently_of_reads_and_other_writes() {
    use soika::domain::TokenPermission;

    let fixture = Fixture::new().await;
    let team = fixture.team("team").await;
    let disabled = fixture.project(team, "disabled").await;
    let disabled_issue = fixture.issue(disabled.id, "disabled issue", 1).await;
    let mut settings = fixture.state.config.management.clone();
    settings.project_source = ManagementSource::Yaml;
    fixture
        .state
        .config_sync
        .apply(
            &ConfigFile {
                projects: Some(Vec::new()),
                ..Default::default()
            },
            &settings,
            1000,
        )
        .await
        .unwrap();
    let project = fixture.project(team, "project").await;
    let issue = fixture.issue(project.id, "issue", 1).await;
    let token = fixture
        .state
        .public_api_tokens
        .issue_with_permissions(
            TokenScope::Team(team),
            [TokenPermission::IssuesResolve].into_iter().collect(),
            fixture.user,
            "Resolve only",
            TokenLifetime::Never,
            fixture.state.clock.now(),
        )
        .await
        .unwrap();
    let secret = &token.secret;
    let app = fixture.router(true);
    let project_path = format!("/api/v1/projects/{}", project.id);
    let path = format!("{project_path}/issues/{issue}");

    assert_eq!(
        request(&app, Method::POST, &format!("{path}/resolve"), secret, None)
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(get(&app, &path, secret).await.0, StatusCode::FORBIDDEN);
    assert_eq!(
        request(
            &app,
            Method::PATCH,
            &project_path,
            secret,
            Some(json!({"name": "unexpected"})),
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    for action in ["unresolve", "mute"] {
        assert_eq!(
            request(
                &app,
                Method::POST,
                &format!("{path}/{action}"),
                secret,
                None
            )
            .await
            .0,
            StatusCode::FORBIDDEN
        );
    }
    let disabled_path = format!(
        "/api/v1/projects/{}/issues/{disabled_issue}/resolve",
        disabled.id
    );
    assert_eq!(
        request(&app, Method::POST, &disabled_path, secret, None)
            .await
            .0,
        StatusCode::FORBIDDEN
    );

    let (status, _, list) = mcp_request(&app, Some(secret), "tools/list", json!({})).await;
    assert_eq!(status, StatusCode::OK);
    let tools: std::collections::BTreeSet<_> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(tools, ["get_permissions", "resolve_issue"].into());

    let (_, _, permissions) = mcp_request(
        &app,
        Some(secret),
        "tools/call",
        json!({"name": "get_permissions"}),
    )
    .await;
    let permissions = &permissions["result"]["structuredContent"];
    assert_eq!(permissions["mode"], "read_write");
    assert_eq!(permissions["permissions"], json!(["issues:resolve"]));
    assert_eq!(permissions["operations"].as_array().unwrap().len(), 1);
    assert_eq!(permissions["operations"][0]["tool"], "resolve_issue");

    for (tool, project_id, issue_id, allowed) in [
        ("mute_issue", project.id, issue, false),
        ("resolve_issue", disabled.id, disabled_issue, false),
        ("resolve_issue", project.id, issue, true),
    ] {
        let (status, _, reply) = mcp_request(
            &app,
            Some(secret),
            "tools/call",
            json!({"name": tool, "arguments": {"project_id": project_id, "issue_id": issue_id}}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{reply}");
        if allowed {
            assert_eq!(reply["result"]["structuredContent"]["status"], "resolved");
        } else {
            assert_eq!(reply["result"]["isError"], true, "{reply}");
        }
    }
    assert_eq!(
        fixture
            .state
            .issues
            .find_by_id(issue)
            .await
            .unwrap()
            .unwrap()
            .status,
        IssueStatus::Resolved
    );
    assert_eq!(
        fixture
            .state
            .issues
            .find_by_id(disabled_issue)
            .await
            .unwrap()
            .unwrap()
            .status,
        IssueStatus::Unresolved
    );
}

#[tokio::test]
async fn write_modes_and_nested_resource_scopes_are_enforced() {
    let fixture = Fixture::new().await;
    let team = fixture.team("team").await;
    let project = fixture.project(team, "project").await;
    let other = fixture.project(team, "other").await;
    let issue = fixture.issue(project.id, "issue", 1).await;
    let other_issue = fixture.issue(other.id, "other", 1).await;
    let read_only = fixture.token(TokenScope::Project(project.id)).await;
    let writer = fixture
        .token_with_mode(TokenScope::Project(project.id), TokenMode::ReadWrite)
        .await;
    let team_writer = fixture
        .token_with_mode(TokenScope::Team(team), TokenMode::ReadWrite)
        .await;
    let app = fixture.router(true);
    let path = format!("/api/v1/projects/{}/issues/{issue}", project.id);

    assert_eq!(
        request(
            &app,
            Method::POST,
            &format!("{path}/resolve"),
            &read_only.secret,
            None
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        request(
            &app,
            Method::POST,
            &format!(
                "/api/v1/projects/{}/issues/{other_issue}/resolve",
                project.id
            ),
            &writer.secret,
            None
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        request(
            &app,
            Method::POST,
            &format!("/api/v1/projects/{}/issues/{other_issue}/resolve", other.id),
            &writer.secret,
            None
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        request(
            &app,
            Method::POST,
            "/api/v1/teams",
            &team_writer.secret,
            Some(json!({"name":"Forbidden"}))
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        request(
            &app,
            Method::POST,
            &format!("/api/v1/teams/{team}/projects"),
            &writer.secret,
            Some(json!({"name":"Forbidden"}))
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );

    for (action, status) in [
        ("resolve", "resolved"),
        ("unresolve", "unresolved"),
        ("mute", "muted"),
    ] {
        let (code, body) = request(
            &app,
            Method::POST,
            &format!("{path}/{action}"),
            &writer.secret,
            None,
        )
        .await;
        assert_eq!(code, StatusCode::OK);
        assert_eq!(body["status"], status);
    }
    for invalid in [
        json!({ "duration_seconds": i64::MAX }),
        json!({ "duration_seconds": 6_000_000_000_000_i64 }),
        json!({ "events": 1, "window_seconds": i64::MAX }),
        json!({"events": 1}),
        json!({"role":"admin"}),
    ] {
        let (code, body) = request(
            &app,
            Method::POST,
            &format!("{path}/mute"),
            &writer.secret,
            Some(invalid),
        )
        .await;
        assert_eq!(code, StatusCode::BAD_REQUEST);
        assert!(body["error"].is_string());
    }
    let (code, _, body) = send(
        &app,
        Request::post(format!("{path}/mute"))
            .header(header::AUTHORIZATION, format!("Bearer {}", writer.secret))
            .header(header::CONTENT_TYPE, "text/plain")
            .body(Body::from(r#"{"duration_seconds":60}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(code, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert!(body["error"].is_string());
    let (code, body) = request(
        &app,
        Method::POST,
        &format!("{path}/mute"),
        &writer.secret,
        Some(json!({ "events": 2, "window_seconds": 60 })),
    )
    .await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(body["mute_threshold"], 2);
    assert_eq!(body["mute_window_seconds"], 60);
    let (code, body) = request(
        &app,
        Method::POST,
        &format!("{path}/mute"),
        &writer.secret,
        Some(json!({ "duration_seconds": 60 })),
    )
    .await;
    assert_eq!(code, StatusCode::OK);
    assert!(body["muted_until"].is_string());
    assert!(body["mute_threshold"].is_null());
}

#[tokio::test]
async fn project_and_team_management_sources_are_independent() {
    use ManagementSource::{Ui, Yaml};

    let fixture = Fixture::new().await;
    let team = fixture.team("team").await;
    let project = fixture.project(team, "project").await;
    let issue = fixture.issue(project.id, "issue", 1).await;
    let member = user(&fixture.state, "member@example.com", InstanceRole::Member).await;
    let auth = fixture
        .token_with_mode(TokenScope::Team(team), TokenMode::ReadWrite)
        .await;
    let instance = fixture
        .token_with_mode(TokenScope::Instance, TokenMode::ReadWrite)
        .await;
    let secret = &auth.secret;

    for (projects, teams, label) in [
        (Ui, Ui, "ui-ui"),
        (Ui, Yaml, "ui-yaml"),
        (Yaml, Ui, "yaml-ui"),
        (Yaml, Yaml, "yaml-yaml"),
    ] {
        let mut state = fixture.state.clone();
        let settings = &mut Arc::make_mut(&mut state.config).management;
        settings.project_source = projects;
        settings.team_source = teams;
        let app = router::build(state);
        let allowed_project_status = if projects == Ui {
            StatusCode::CREATED
        } else {
            StatusCode::FORBIDDEN
        };
        let (code, body) = request(
            &app,
            Method::POST,
            &format!("/api/v1/teams/{team}/projects"),
            secret,
            Some(json!({"name":label})),
        )
        .await;
        assert_eq!(code, allowed_project_status, "{label}");
        if projects == Ui {
            assert_eq!(body["team_id"], json!(team));
            assert!(body.get("dsn_public_key").is_none());
        }
        let (code, body) = request(
            &app,
            Method::PATCH,
            &format!("/api/v1/projects/{}", project.id),
            secret,
            Some(json!({ "name": label })),
        )
        .await;
        assert_eq!(
            code,
            if projects == Ui {
                StatusCode::OK
            } else {
                StatusCode::FORBIDDEN
            }
        );
        if projects == Ui {
            assert_eq!(body["name"], label);
        }
        let (created, _) = request(
            &app,
            Method::POST,
            "/api/v1/teams",
            &instance.secret,
            Some(json!({"name":label})),
        )
        .await;
        assert_eq!(
            created,
            if teams == Ui {
                StatusCode::CREATED
            } else {
                StatusCode::FORBIDDEN
            }
        );
        assert_eq!(
            add(&app, team, member, secret).await.0,
            if teams == Ui {
                StatusCode::OK
            } else {
                StatusCode::FORBIDDEN
            }
        );
        assert_eq!(
            remove(&app, team, member, secret).await,
            if teams == Ui {
                StatusCode::NO_CONTENT
            } else {
                StatusCode::FORBIDDEN
            }
        );
        assert_eq!(
            request(
                &app,
                Method::POST,
                &format!("/api/v1/projects/{}/issues/{issue}/resolve", project.id),
                secret,
                None
            )
            .await
            .0,
            StatusCode::OK
        );
    }
}

#[tokio::test]
async fn disabled_projects_reject_rename_and_triage() {
    let fixture = Fixture::new().await;
    let team = fixture.team("team").await;
    let project = fixture.project(team, "project").await;
    let issue = fixture.issue(project.id, "issue", 1).await;
    let token = fixture
        .token_with_mode(TokenScope::Project(project.id), TokenMode::ReadWrite)
        .await;
    let mut settings = fixture.state.config.management.clone();
    settings.project_source = ManagementSource::Yaml;
    fixture
        .state
        .config_sync
        .apply(
            &ConfigFile {
                projects: Some(Vec::new()),
                ..Default::default()
            },
            &settings,
            1000,
        )
        .await
        .unwrap();
    assert!(
        fixture
            .state
            .projects
            .find_by_id(project.id)
            .await
            .unwrap()
            .unwrap()
            .orphaned_at
            .is_some()
    );
    let app = fixture.router(true);
    assert_eq!(
        request(
            &app,
            Method::PATCH,
            &format!("/api/v1/projects/{}", project.id),
            &token.secret,
            Some(json!({ "name": "Changed" }))
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    for action in ["resolve", "unresolve", "mute"] {
        assert_eq!(
            request(
                &app,
                Method::POST,
                &format!("/api/v1/projects/{}/issues/{issue}/{action}", project.id),
                &token.secret,
                None
            )
            .await
            .0,
            StatusCode::FORBIDDEN
        );
    }
    assert_eq!(
        fixture
            .state
            .issues
            .find_by_id(issue)
            .await
            .unwrap()
            .unwrap()
            .status,
        IssueStatus::Unresolved
    );
}

#[tokio::test]
async fn contributor_operations_preserve_protected_accounts_and_concurrent_admins() {
    let mut fixture = Fixture::new().await;
    Arc::make_mut(&mut fixture.state.config).admin_users =
        AdminUsers::parse("  env.owner@example.com  ").unwrap();
    let team = fixture.team("team").await;
    let other = fixture.team("other").await;
    let manager = user(&fixture.state, "manager@example.com", InstanceRole::Manager).await;
    let env_owner = user(
        &fixture.state,
        "Env.Owner@Example.COM",
        InstanceRole::Member,
    )
    .await;
    let admin = user(
        &fixture.state,
        "team.admin@example.com",
        InstanceRole::Member,
    )
    .await;
    let member = user(&fixture.state, "member@example.com", InstanceRole::Member).await;
    let teams = &fixture.state.teams;
    teams
        .add_member(team, fixture.user, TeamRole::Admin)
        .await
        .unwrap();
    teams
        .add_member(team, admin, TeamRole::Admin)
        .await
        .unwrap();
    teams
        .add_member(team, manager, TeamRole::Contributor)
        .await
        .unwrap();
    teams
        .add_member(team, env_owner, TeamRole::Contributor)
        .await
        .unwrap();
    let token = fixture
        .token_with_mode(TokenScope::Team(team), TokenMode::ReadWrite)
        .await;
    let secret = &token.secret;
    let app = fixture.router(true);

    for protected in [fixture.user, manager, env_owner, admin] {
        assert_eq!(
            add(&app, team, protected, secret).await.0,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            remove(&app, team, protected, secret).await,
            StatusCode::FORBIDDEN
        );
    }
    assert_eq!(
        teams.member_role(team, admin).await.unwrap(),
        Some(TeamRole::Admin)
    );
    assert_eq!(
        teams.member_role(team, manager).await.unwrap(),
        Some(TeamRole::Contributor)
    );
    assert_eq!(
        teams.member_role(team, env_owner).await.unwrap(),
        Some(TeamRole::Contributor)
    );
    assert_eq!(
        add(&app, other, member, secret).await.0,
        StatusCode::NOT_FOUND
    );
    let (code, _) = request(
        &app,
        Method::POST,
        &format!("/api/v1/teams/{team}/members"),
        secret,
        Some(json!({ "user_id": member, "role": "admin" })),
    )
    .await;
    assert_eq!(code, StatusCode::BAD_REQUEST);

    for _ in 0..2 {
        let (code, body) = add(&app, team, member, secret).await;
        assert_eq!(code, StatusCode::OK);
        assert_eq!(body["role"], "contributor");
        assert_eq!(body["user_id"], json!(member));
    }
    for _ in 0..2 {
        assert_eq!(
            remove(&app, team, member, secret).await,
            StatusCode::NO_CONTENT
        );
    }
    let (added, promoted) = tokio::join!(
        add(&app, team, member, secret),
        teams.add_member(team, member, TeamRole::Admin)
    );
    assert!(matches!(added.0, StatusCode::OK | StatusCode::FORBIDDEN));
    promoted.unwrap();
    assert_eq!(
        teams.member_role(team, member).await.unwrap(),
        Some(TeamRole::Admin)
    );

    teams
        .set_member_role(team, member, TeamRole::Contributor)
        .await
        .unwrap();
    let (removed, promoted) = tokio::join!(
        remove(&app, team, member, secret),
        teams.add_member(team, member, TeamRole::Admin)
    );
    assert!(matches!(
        removed,
        StatusCode::NO_CONTENT | StatusCode::FORBIDDEN
    ));
    promoted.unwrap();
    assert_eq!(
        teams.member_role(team, member).await.unwrap(),
        Some(TeamRole::Admin)
    );
}

const USERS: &str = "/api/v1/users";
const INITIAL_PASSWORD: &str = "ordinary-initial-password";

fn account(email: &str) -> Value {
    json!({
        "email": email,
        "display_name": "  Ordinary User  ",
        "password": INITIAL_PASSWORD,
    })
}

#[tokio::test]
async fn provisions_local_member_once_without_exposing_or_replacing_credentials() {
    let mut fixture = Fixture::new().await;
    let team = fixture.team("Team").await;
    let read_only = fixture.token(TokenScope::Instance).await;
    let team_writer = fixture
        .token_with_mode(TokenScope::Team(team), TokenMode::ReadWrite)
        .await;
    let writer = fixture
        .token_with_mode(TokenScope::Instance, TokenMode::ReadWrite)
        .await;
    Arc::make_mut(&mut fixture.state.config).admin_users =
        AdminUsers::parse("configured-owner@example.com").unwrap();
    let app = fixture.router(true);

    for token in [&read_only, &team_writer] {
        assert_eq!(
            request(
                &app,
                Method::POST,
                USERS,
                &token.secret,
                Some(account("member@example.com")),
            )
            .await
            .0,
            StatusCode::FORBIDDEN
        );
    }

    for (body, expected) in [
        (
            account("  CONFIGURED-OWNER@example.com "),
            StatusCode::FORBIDDEN,
        ),
        (account("bad email"), StatusCode::BAD_REQUEST),
        (
            json!({"email": "member@example.com", "display_name": "Member"}),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({
                "email": "member@example.com",
                "display_name": "Member",
                "password": INITIAL_PASSWORD,
                "instance_role": "owner",
            }),
            StatusCode::BAD_REQUEST,
        ),
    ] {
        assert_eq!(
            request(&app, Method::POST, USERS, &writer.secret, Some(body))
                .await
                .0,
            expected
        );
    }

    let create = || {
        request(
            &app,
            Method::POST,
            USERS,
            &writer.secret,
            Some(account("  Member@EXAMPLE.COM  ")),
        )
    };
    let (first, second) = tokio::join!(create(), create());
    let (created, duplicate) = if first.0 == StatusCode::CREATED {
        (first, second)
    } else {
        (second, first)
    };
    assert_eq!(created.0, StatusCode::CREATED);
    assert_eq!(duplicate.0, StatusCode::CONFLICT);
    let user = fixture
        .state
        .users
        .find_by_email("member@example.com")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        created.1,
        json!({"id": user.id, "email": user.email, "display_name": "Ordinary User"})
    );
    assert_eq!(user.instance_role, InstanceRole::Member);
    assert_eq!(user.auth_provider, AuthProvider::Local);
    assert_eq!(user.status, UserStatus::Active);
    assert!(soika::auth::verify_password(INITIAL_PASSWORD, &user.password_hash).unwrap());
    assert_eq!(
        request(
            &app,
            Method::POST,
            USERS,
            &writer.secret,
            Some(account("owner@example.com")),
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    let owner = fixture
        .state
        .users
        .find_by_id(fixture.user)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(owner.instance_role, InstanceRole::Owner);
    assert_eq!(owner.password_hash, "internal-credential");
    assert_eq!(fixture.state.users.count().await.unwrap(), 2);
}

struct ProvisioningOidc {
    domains: Vec<String>,
}

#[async_trait::async_trait]
impl soika::auth::OidcProvider for ProvisioningOidc {
    fn authorize_url(&self) -> soika::auth::AuthorizeRequest {
        unreachable!("provisioning does not initiate SSO")
    }

    async fn exchange_code(
        &self,
        _: String,
        _: openidconnect::PkceCodeVerifier,
        _: openidconnect::Nonce,
    ) -> soika::Result<soika::auth::OidcClaims> {
        unreachable!("provisioning does not exchange authorization codes")
    }

    fn provider_name(&self) -> &str {
        "Fixture"
    }

    fn allowed_email_domains(&self) -> &[String] {
        &self.domains
    }

    fn require_approval(&self) -> bool {
        true
    }
}

#[tokio::test]
async fn provisions_pending_sso_members_without_credentials_or_yaml_admin_grants() {
    let mut fixture = Fixture::new().await;
    fixture.state.oidc = Some(Arc::new(ProvisioningOidc {
        domains: vec!["example.com".into()],
    }));
    let settings = &mut Arc::make_mut(&mut fixture.state.config).management;
    settings.team_source = ManagementSource::Yaml;
    let yaml = soika::domain::config_file::parse(
        "version: 1\nteams:\n  - name: Managed\n    members:\n      - email: granted@example.com\n        role: admin\n",
        settings,
    )
    .unwrap();
    fixture
        .state
        .config_sync
        .apply(&yaml, settings, 1000)
        .await
        .unwrap();

    let writer = fixture
        .token_with_mode(TokenScope::Instance, TokenMode::ReadWrite)
        .await;
    let app = fixture.router(true);
    for (body, expected) in [
        (
            json!({"email": "  GRANTED@example.com  ", "display_name": "Member"}),
            StatusCode::FORBIDDEN,
        ),
        (
            json!({"email": "someone@other.test", "display_name": "Member"}),
            StatusCode::FORBIDDEN,
        ),
        (account("member@example.com"), StatusCode::BAD_REQUEST),
    ] {
        assert_eq!(
            request(&app, Method::POST, USERS, &writer.secret, Some(body))
                .await
                .0,
            expected
        );
    }
    let (status, body) = request(
        &app,
        Method::POST,
        USERS,
        &writer.secret,
        Some(json!({"email": "member@example.com", "display_name": "Member"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let user = fixture
        .state
        .users
        .find_by_email("member@example.com")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        body,
        json!({"id": user.id, "email": user.email, "display_name": "Member"})
    );
    assert_eq!(user.instance_role, InstanceRole::Member);
    assert_eq!(user.auth_provider, AuthProvider::Oidc);
    assert_eq!(user.status, UserStatus::Pending);
    assert!(user.password_hash.is_empty());
    assert_eq!(fixture.state.users.count().await.unwrap(), 2);
}
