use super::*;

#[tokio::test]
async fn mcp_rejects_unknown_read_arguments() {
    let fixture = Fixture::new().await;
    let team = fixture.team("own").await;
    let project = fixture.project(team, "target").await.id;
    let token = fixture.token(TokenScope::Project(project)).await.secret;
    let app = fixture.router(true);

    for (tool, arguments) in [
        ("list_projects", json!({"limt": 1})),
        (
            "list_issues",
            json!({"project_id": project, "enviroment": "production"}),
        ),
        ("get_project", json!({"project_id": project, "limit": 1})),
    ] {
        let result = mcp_read(&app, &token, tool, arguments).await;
        assert_eq!(result["isError"], true, "{tool}: {result}");
        assert!(result["structuredContent"].is_null());
    }
}

async fn mcp_read(app: &Router, token: &str, name: &str, arguments: Value) -> Value {
    let (status, _, value) = mcp_request(
        app,
        Some(token),
        "tools/call",
        json!({"name": name, "arguments": arguments}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{value}");
    assert!(value["result"].is_object(), "{value}");
    value["result"].clone()
}

#[tokio::test]
async fn mcp_reads_match_v1_fields_filters_pages_and_scope() {
    let fixture = Fixture::new().await;
    let team = fixture.team("own").await;
    let other_team = fixture.team("another").await;
    fixture.project(other_team, "a-outside").await;
    let project = fixture.project(team, "b-target").await.id;
    fixture.project(team, "c-second").await;
    let first = fixture.issue(project, "matching newest", 1).await;
    let second = fixture.issue(project, "matching oldest", 2).await;
    fixture.issue(project, "excluded", 0).await;
    let resolved = fixture.issue(project, "matching resolved", 0).await;
    fixture
        .state
        .issues
        .set_status(resolved, IssueStatus::Resolved)
        .await
        .unwrap();
    let event = fixture.event(project, first, 1).await;
    let sibling_event = fixture.event(project, second, 0).await;
    fixture
        .state
        .teams
        .add_member(team, fixture.user, TeamRole::Admin)
        .await
        .unwrap();
    let team_token = fixture.token(TokenScope::Team(team)).await.secret;
    let instance = fixture.token(TokenScope::Instance).await.secret;
    let project_token = fixture.token(TokenScope::Project(project)).await.secret;
    let app = fixture.router(true);

    let issue_path = format!("/projects/{project}/issues/{first}");
    let team_path = format!("/teams/{team}");
    for (token, path, tool, arguments) in [
        (
            &team_token,
            "/projects?limit=1".into(),
            "list_projects",
            json!({"limit": 1}),
        ),
        (
            &team_token,
            "/projects?limit=1&offset=1".into(),
            "list_projects",
            json!({"limit": 1, "offset": 1}),
        ),
        (
            &project_token,
            format!("/projects/{project}"),
            "get_project",
            json!({"project_id": project}),
        ),
        (
            &project_token,
            format!("/projects/{project}/issues?query=matching&status=unresolved&limit=1"),
            "list_issues",
            json!({"project_id": project, "query": "matching", "status": "unresolved", "limit": 1}),
        ),
        (
            &project_token,
            format!("/projects/{project}/issues?query=matching&status=unresolved&limit=1&offset=1"),
            "list_issues",
            json!({"project_id": project, "query": "matching", "status": "unresolved", "limit": 1, "offset": 1}),
        ),
        (
            &project_token,
            issue_path.clone(),
            "get_issue",
            json!({"project_id": project, "issue_id": first}),
        ),
        (
            &project_token,
            format!("{issue_path}/events?limit=1"),
            "list_events",
            json!({"project_id": project, "issue_id": first, "limit": 1}),
        ),
        (
            &project_token,
            format!("{issue_path}/events/{event}"),
            "get_event",
            json!({"project_id": project, "issue_id": first, "event_id": event}),
        ),
        (&team_token, "/teams".into(), "list_teams", json!({})),
        (
            &team_token,
            team_path.clone(),
            "get_team",
            json!({"team_id": team}),
        ),
        (
            &team_token,
            format!("{team_path}/members"),
            "list_team_members",
            json!({"team_id": team}),
        ),
        (
            &team_token,
            format!("{team_path}/projects"),
            "list_team_projects",
            json!({"team_id": team}),
        ),
        (&instance, "/users".into(), "list_users", json!({})),
    ] {
        let (status, expected) = get(&app, &format!("/api/v1{path}"), token).await;
        assert_eq!(status, StatusCode::OK, "{path}");
        let actual = mcp_read(&app, token, tool, arguments).await;
        assert_eq!(actual["structuredContent"], expected, "{tool}");
    }

    for (path, tool, arguments, expected_status) in [
        (
            format!("{issue_path}/events/{sibling_event}"),
            "get_event",
            json!({"project_id": project, "issue_id": first, "event_id": sibling_event}),
            StatusCode::NOT_FOUND,
        ),
        (
            "/projects?limit=101".into(),
            "list_projects",
            json!({"limit": 101}),
            StatusCode::BAD_REQUEST,
        ),
    ] {
        let (status, expected) = get(&app, &format!("/api/v1{path}"), &project_token).await;
        assert_eq!(status, expected_status);
        let actual = mcp_read(&app, &project_token, tool, arguments).await;
        assert_eq!(actual["isError"], true);
        assert!(actual["structuredContent"].is_null());
        assert_eq!(actual["content"][0]["text"], expected["error"]);
    }

    fixture
        .state
        .projects
        .update(
            project,
            ProjectUpdate {
                team_id: Some(other_team),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let status = get(&app, &format!("/api/v1/projects/{project}"), &team_token)
        .await
        .0;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let actual = mcp_read(
        &app,
        &team_token,
        "get_project",
        json!({"project_id": project}),
    )
    .await;
    assert_eq!(actual["isError"], true);
    assert!(actual["structuredContent"].is_null());
}
