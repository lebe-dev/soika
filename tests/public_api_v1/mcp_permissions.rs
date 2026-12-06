use super::*;

fn expected_operations(scope: TokenScope, mode: TokenMode) -> Vec<&'static str> {
    let mut names = vec![
        "list_projects",
        "get_project",
        "list_issues",
        "get_issue",
        "list_events",
        "get_event",
    ];
    if !matches!(scope, TokenScope::Project(_)) {
        names.extend([
            "list_teams",
            "get_team",
            "list_team_members",
            "list_team_projects",
        ]);
    }
    if scope == TokenScope::Instance {
        names.push("list_users");
    }
    if mode == TokenMode::ReadWrite {
        names.extend([
            "rename_project",
            "resolve_issue",
            "unresolve_issue",
            "mute_issue",
        ]);
        if !matches!(scope, TokenScope::Project(_)) {
            names.extend(["create_project", "add_contributor", "remove_contributor"]);
        }
        if scope == TokenScope::Instance {
            names.extend(["create_team", "create_user"]);
        }
    }
    names.sort_unstable();
    names
}

#[tokio::test]
async fn mcp_discovery_and_permissions_preserve_access_for_all_scope_and_mode_presets() {
    let fixture = Fixture::new().await;
    let team = fixture.team("team").await;
    let project = fixture.project(team, "project").await.id;
    let app = fixture.router(true);

    for (scope, scope_name, scope_id) in [
        (TokenScope::Project(project), "project", Some(project)),
        (TokenScope::Team(team), "team", Some(team)),
        (TokenScope::Instance, "instance", None),
    ] {
        for mode in [TokenMode::ReadOnly, TokenMode::ReadWrite] {
            let token = fixture.token_with_mode(scope, mode).await.secret;
            let (status, _, list) = mcp_request(&app, Some(&token), "tools/list", json!({})).await;
            assert_eq!(status, StatusCode::OK, "{list}");
            let mut names: Vec<_> = list["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .map(|tool| tool["name"].as_str().unwrap())
                .collect();
            names.sort_unstable();
            let expected_operations = expected_operations(scope, mode);
            let mut expected_tools = expected_operations.clone();
            expected_tools.push("get_permissions");
            expected_tools.sort_unstable();
            assert_eq!(names, expected_tools, "{scope_name} {mode:?}");

            let (status, _, result) = mcp_request(
                &app,
                Some(&token),
                "tools/call",
                json!({"name": "get_permissions"}),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{result}");
            let result = &result["result"]["structuredContent"];
            assert_eq!(result["scope"], scope_name);
            assert_eq!(result["mode"], json!(mode));
            assert_eq!(
                result.get("scope_id"),
                scope_id.map(|id| json!(id)).as_ref()
            );
            assert_eq!(
                result.as_object().unwrap().len(),
                if scope_id.is_some() { 5 } else { 4 }
            );
            assert!(
                result["permissions"]
                    .as_array()
                    .is_some_and(|grants| !grants.is_empty())
            );
            let operations = result["operations"].as_array().unwrap();
            let mut operation_names: Vec<_> = operations
                .iter()
                .map(|operation| {
                    assert_eq!(operation.as_object().unwrap().len(), 4);
                    assert!(operation["method"].is_string());
                    assert!(operation["path"].as_str().unwrap().starts_with("/api/v1/"));
                    assert!(operation["conditions"].is_array());
                    operation["tool"].as_str().unwrap()
                })
                .collect();
            operation_names.sort_unstable();
            assert_eq!(
                operation_names, expected_operations,
                "{scope_name} {mode:?}"
            );
            if scope == TokenScope::Team(team) && mode == TokenMode::ReadWrite {
                let rename = operations
                    .iter()
                    .find(|item| item["tool"] == "rename_project")
                    .unwrap();
                assert_eq!(rename["method"], "PATCH");
                assert_eq!(rename["path"], "/api/v1/projects/{project_id}");
                let conditions = rename["conditions"].as_array().unwrap();
                assert!(
                    conditions
                        .iter()
                        .any(|condition| condition.as_str().unwrap().contains("currently owns"))
                );
                assert!(conditions.iter().any(|condition| {
                    condition
                        .as_str()
                        .unwrap()
                        .contains("management must use the UI")
                }));
            }
        }
    }
}

#[tokio::test]
async fn mcp_rejects_unauthenticated_requests_and_direct_calls_outside_scope_or_permissions() {
    let fixture = Fixture::new().await;
    let team = fixture.team("team").await;
    let project = fixture.project(team, "project").await;
    let token = fixture.token(TokenScope::Project(project.id)).await.secret;
    let read_write = fixture
        .token_with_mode(TokenScope::Project(project.id), TokenMode::ReadWrite)
        .await
        .secret;
    let app = fixture.router(true);

    for (method, params) in [
        ("tools/list", json!({})),
        ("tools/call", json!({"name": "get_permissions"})),
    ] {
        let (status, headers, _) = mcp_request(&app, None, method, params).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(headers[header::WWW_AUTHENTICATE], "Bearer");
    }

    for (token, params) in [
        (&token, json!({"name": "list_users"})),
        (
            &token,
            json!({"name": "rename_project", "arguments": {"project_id": project.id, "name": "changed"}}),
        ),
        (
            &read_write,
            json!({"name": "create_team", "arguments": {"name": "unexpected"}}),
        ),
        (
            &token,
            json!({"name": "get_permissions", "arguments": {"scope": "instance"}}),
        ),
    ] {
        let (status, _, body) = mcp_request(&app, Some(token), "tools/call", params).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["result"]["isError"], true, "{body}");
        assert!(body["result"]["structuredContent"].is_null(), "{body}");
    }
    assert_eq!(
        fixture
            .state
            .projects
            .find_by_id(project.id)
            .await
            .unwrap()
            .unwrap()
            .name,
        project.name
    );
    assert_eq!(fixture.state.teams.list().await.unwrap().len(), 1);
}
