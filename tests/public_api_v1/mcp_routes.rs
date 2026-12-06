use super::*;

// Probe the v1 contract with invalid inputs to verify route dispatch without
// changing fixture data.
const ROUTES: &[(&str, Method, &str)] = &[
    ("list_projects", Method::GET, "/api/v1/projects"),
    ("get_project", Method::GET, "/api/v1/projects/{project_id}"),
    (
        "list_issues",
        Method::GET,
        "/api/v1/projects/{project_id}/issues",
    ),
    (
        "get_issue",
        Method::GET,
        "/api/v1/projects/{project_id}/issues/{issue_id}",
    ),
    (
        "list_events",
        Method::GET,
        "/api/v1/projects/{project_id}/issues/{issue_id}/events",
    ),
    (
        "get_event",
        Method::GET,
        "/api/v1/projects/{project_id}/issues/{issue_id}/events/{event_id}",
    ),
    ("list_teams", Method::GET, "/api/v1/teams"),
    ("get_team", Method::GET, "/api/v1/teams/{team_id}"),
    (
        "list_team_members",
        Method::GET,
        "/api/v1/teams/{team_id}/members",
    ),
    (
        "list_team_projects",
        Method::GET,
        "/api/v1/teams/{team_id}/projects",
    ),
    ("list_users", Method::GET, "/api/v1/users"),
    (
        "rename_project",
        Method::PATCH,
        "/api/v1/projects/{project_id}",
    ),
    (
        "resolve_issue",
        Method::POST,
        "/api/v1/projects/{project_id}/issues/{issue_id}/resolve",
    ),
    (
        "unresolve_issue",
        Method::POST,
        "/api/v1/projects/{project_id}/issues/{issue_id}/unresolve",
    ),
    (
        "mute_issue",
        Method::POST,
        "/api/v1/projects/{project_id}/issues/{issue_id}/mute",
    ),
    ("create_team", Method::POST, "/api/v1/teams"),
    (
        "create_project",
        Method::POST,
        "/api/v1/teams/{team_id}/projects",
    ),
    (
        "add_contributor",
        Method::POST,
        "/api/v1/teams/{team_id}/members",
    ),
    (
        "remove_contributor",
        Method::DELETE,
        "/api/v1/teams/{team_id}/members/{user_id}",
    ),
    ("create_user", Method::POST, "/api/v1/users"),
];

#[tokio::test]
async fn mcp_registers_one_tool_for_every_public_v1_operation() {
    let fixture = Fixture::new().await;
    let token = fixture
        .token_with_mode(TokenScope::Instance, TokenMode::ReadWrite)
        .await
        .secret;
    let app = fixture.router(true);

    let (status, _, discovery) = mcp_request(&app, Some(&token), "tools/list", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{discovery}");
    let mut actual_tools: Vec<_> = discovery["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    let mut expected_tools: Vec<_> = ROUTES.iter().map(|(tool, _, _)| *tool).collect();
    expected_tools.push("get_permissions");
    actual_tools.sort_unstable();
    expected_tools.sort_unstable();
    assert_eq!(actual_tools, expected_tools);

    let (status, _, permissions) = mcp_request(
        &app,
        Some(&token),
        "tools/call",
        json!({"name": "get_permissions"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{permissions}");
    let actual = permissions["result"]["structuredContent"]["operations"]
        .as_array()
        .unwrap();
    assert_eq!(actual.len(), ROUTES.len());

    for (tool, method, template) in ROUTES {
        assert_eq!(
            actual
                .iter()
                .filter(|operation| {
                    operation["tool"] == *tool
                        && operation["method"] == method.as_str()
                        && operation["path"] == *template
                })
                .count(),
            1,
            "{tool} must match {method} {template}"
        );

        let path = if template.contains('{') {
            ["project_id", "issue_id", "event_id", "team_id", "user_id"]
                .into_iter()
                .fold(template.to_string(), |path, id| {
                    path.replace(&format!("{{{id}}}"), "invalid-id")
                })
        } else if method == Method::GET {
            format!("{template}?limit=0")
        } else {
            template.to_string()
        };
        let (status, _, body) = send(
            &app,
            Request::builder()
                .method(method)
                .uri(path)
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "{method} {template}, {body}"
        );
        assert!(body["error"].is_string(), "{method} {template}, {body}");
    }
}
