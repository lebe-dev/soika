use super::*;

async fn call(app: &Router, secret: &str, tool: &str, args: Value) -> Value {
    let request = Request::builder()
        .method(Method::POST)
        .uri("/api/mcp")
        .header(header::HOST, "localhost")
        .header(header::AUTHORIZATION, format!("Bearer {secret}"))
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json, text/event-stream")
        .header("mcp-protocol-version", "2025-11-25")
        .body(Body::from(
            json!({
                "jsonrpc": "2.0",
                "method": "tools/call",
                "id": 1,
                "params": {"name": tool, "arguments": args},
            })
            .to_string(),
        ))
        .unwrap();
    let (status, _, body) = send(app, request).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body["result"].is_object(), "{tool}: {body}");
    body["result"].clone()
}

fn data(result: &Value) -> &Value {
    assert_ne!(result["isError"], true, "{result}");
    assert!(result["structuredContent"].is_object(), "{result}");
    &result["structuredContent"]
}

fn error(result: &Value) -> &str {
    assert_eq!(result["isError"], true, "{result}");
    assert!(result["structuredContent"].is_null(), "{result}");
    result["content"][0]["text"].as_str().unwrap()
}

#[tokio::test]
async fn writes_return_rest_fields_and_apply_rest_side_effects() {
    let fixture = Fixture::new().await;
    let app = fixture.router(true);
    let token = fixture
        .token_with_mode(TokenScope::Instance, TokenMode::ReadWrite)
        .await;
    let secret = &token.secret;

    let created = call(&app, secret, "create_team", json!({"name": "Test team"})).await;
    let team_id = data(&created)["id"].as_str().unwrap();
    let (status, rest) = get(&app, &format!("/api/v1/teams/{team_id}"), secret).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(*data(&created), rest);

    let created = call(
        &app,
        secret,
        "create_project",
        json!({"team_id": team_id, "name": "New project", "slug": "My project"}),
    )
    .await;
    let project_id = data(&created)["id"].as_str().unwrap();
    let project_path = format!("/api/v1/projects/{project_id}");
    let (status, rest) = get(&app, &project_path, secret).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(*data(&created), rest);
    assert_eq!(rest["slug"], "my-project");

    let renamed = call(
        &app,
        secret,
        "rename_project",
        json!({"project_id": project_id, "name": "Renamed"}),
    )
    .await;
    let (_, rest) = get(&app, &project_path, secret).await;
    assert_eq!(*data(&renamed), rest);
    assert_eq!(rest["name"], "Renamed");
    assert_eq!(rest["slug"], "my-project");

    let issue_id = fixture.issue(project_id.parse().unwrap(), "Issue", 0).await;
    let issue_path = format!("{project_path}/issues/{issue_id}");
    for (operation, expected) in [
        ("resolve_issue", "resolved"),
        ("unresolve_issue", "unresolved"),
        ("mute_issue", "muted"),
    ] {
        let result = call(
            &app,
            secret,
            operation,
            json!({"project_id": project_id, "issue_id": issue_id}),
        )
        .await;
        let (status, rest) = get(&app, &issue_path, secret).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(rest["status"], expected);
        assert_eq!(*data(&result), rest);
    }

    let created = call(
        &app,
        secret,
        "create_user",
        json!({
            "email": "new-member@example.com",
            "display_name": "New member",
            "password": "temporary-test-password"
        }),
    )
    .await;
    let user_id = data(&created)["id"].as_str().unwrap();
    let (_, users) = get(&app, "/api/v1/users", secret).await;
    assert!(users["items"].as_array().unwrap().contains(data(&created)));
    assert_eq!(
        *data(&created),
        json!({"id": user_id, "email": "new-member@example.com", "display_name": "New member"})
    );
    let stored_user = fixture
        .state
        .users
        .find_by_id(user_id.parse().unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored_user.instance_role, InstanceRole::Member);

    let ids = json!({"team_id": team_id, "user_id": user_id});
    let added = call(&app, secret, "add_contributor", ids.clone()).await;
    let members_path = format!("/api/v1/teams/{team_id}/members");
    let (_, rest) = get(&app, &members_path, secret).await;
    assert_eq!(rest["items"], json!([data(&added)]));
    assert_eq!(data(&added)["role"], "contributor");
    let removed = call(&app, secret, "remove_contributor", ids).await;
    assert_eq!(*data(&removed), json!({}));
    let (_, rest) = get(&app, &members_path, secret).await;
    assert_eq!(rest["items"], json!([]));
}

#[tokio::test]
async fn writes_reject_read_only_and_apply_the_current_project_state() {
    let fixture = Fixture::new().await;
    let original = fixture.team("original").await;
    let destination = fixture.team("destination").await;
    let project = fixture.project(original, "target").await;
    let issue = fixture.issue(project.id, "issue", 0).await;
    let api_path = format!("/api/v1/projects/{}/issues/{issue}/resolve", project.id);
    let args = json!({"project_id": project.id, "issue_id": issue});
    let app = fixture.router(true);
    let read_only = fixture.token(TokenScope::Team(original)).await;
    let team_token = fixture
        .token_with_mode(TokenScope::Team(original), TokenMode::ReadWrite)
        .await;
    let project_token = fixture
        .token_with_mode(TokenScope::Project(project.id), TokenMode::ReadWrite)
        .await;

    let result = call(&app, &read_only.secret, "resolve_issue", args.clone()).await;
    let (status, _) = request(&app, Method::POST, &api_path, &read_only.secret, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    error(&result);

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
    let result = call(&app, &team_token.secret, "resolve_issue", args.clone()).await;
    let (status, rest) = request(&app, Method::POST, &api_path, &team_token.secret, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(error(&result), rest["error"]);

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
    let result = call(&app, &project_token.secret, "resolve_issue", args).await;
    let (status, rest) = request(&app, Method::POST, &api_path, &project_token.secret, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(error(&result), rest["error"]);
    assert_eq!(
        fixture
            .state
            .issues
            .find_by_id(issue)
            .await
            .unwrap()
            .unwrap()
            .status,
        IssueStatus::Unresolved,
    );
}

#[tokio::test]
async fn writes_share_yaml_management_and_privilege_checks() {
    let mut fixture = Fixture::new().await;
    let state = &mut fixture.state;
    Arc::make_mut(&mut state.config).admin_users =
        AdminUsers::parse("protected@example.com").unwrap();
    let team = fixture.team("team").await;
    let project = fixture.project(team, "project").await;
    let admin = user(
        &fixture.state,
        "team-admin@example.com",
        InstanceRole::Member,
    )
    .await;
    fixture
        .state
        .teams
        .add_member(team, admin, TeamRole::Admin)
        .await
        .unwrap();
    let token = fixture
        .token_with_mode(TokenScope::Instance, TokenMode::ReadWrite)
        .await;
    let secret = &token.secret;
    let app = fixture.router(true);

    let args = json!({"team_id": team, "user_id": admin});
    for (method, tool, path, body) in [
        (
            Method::POST,
            "add_contributor",
            format!("/api/v1/teams/{team}/members"),
            Some(json!({"user_id": admin})),
        ),
        (
            Method::DELETE,
            "remove_contributor",
            format!("/api/v1/teams/{team}/members/{admin}"),
            None,
        ),
    ] {
        let result = call(&app, secret, tool, args.clone()).await;
        let (status, rest) = request(&app, method, &path, secret, body).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(error(&result), rest["error"]);
    }
    assert_eq!(
        fixture.state.teams.member_role(team, admin).await.unwrap(),
        Some(TeamRole::Admin)
    );

    let body = json!({"email": "protected@example.com", "display_name": "Protected", "password": "temporary-test-password"});
    let result = call(&app, secret, "create_user", body.clone()).await;
    let (status, rest) = request(&app, Method::POST, "/api/v1/users", secret, Some(body)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(error(&result), rest["error"]);

    let mut state = fixture.state.clone();
    let settings = &mut Arc::make_mut(&mut state.config).management;
    settings.project_source = ManagementSource::Yaml;
    settings.team_source = ManagementSource::Yaml;
    let yaml_app = router::build(state);

    let result = call(
        &yaml_app,
        secret,
        "rename_project",
        json!({"project_id": project.id, "name": "Changed"}),
    )
    .await;
    let (status, rest) = request(
        &yaml_app,
        Method::PATCH,
        &format!("/api/v1/projects/{}", project.id),
        secret,
        Some(json!({"name": "Changed"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(error(&result), rest["error"]);
    let (_, rest) = get(&app, &format!("/api/v1/projects/{}", project.id), secret).await;
    assert_eq!(rest["name"], "project");

    let body = json!({"name": "Another team"});
    let result = call(&yaml_app, secret, "create_team", body.clone()).await;
    let (status, rest) =
        request(&yaml_app, Method::POST, "/api/v1/teams", secret, Some(body)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(error(&result), rest["error"]);
    let (_, rest) = get(&app, "/api/v1/teams", secret).await;
    assert_eq!(rest["items"].as_array().unwrap().len(), 1);
}
