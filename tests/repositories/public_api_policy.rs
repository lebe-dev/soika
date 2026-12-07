use crate::fixtures::*;
use soika::domain::config_file::IssuancePolicy;
use soika::public_api_policy::{issuance_settings, require_issuance, set_issuance_policy};

#[tokio::test]
async fn administrators_can_issue_at_the_scopes_they_manage() {
    let state = test_db().await;
    let team_id = insert_team(&state, "Platform").await;
    let project_id = insert_project(&state, team_id, "platform", "dsn").await;
    let actor_id = insert_user(&state, "actor@example.com").await;
    let instance = TokenScope::Instance;
    let team = TokenScope::Team(team_id);
    let project = TokenScope::Project(project_id);

    for role in [InstanceRole::Manager, InstanceRole::Owner] {
        let actor = state.users.set_instance_role(actor_id, role).await.unwrap();
        for scope in [instance, team, project] {
            let settings = issuance_settings(&state, &actor, scope).await.unwrap();
            assert!(settings.can_edit_policy);
            assert!(settings.can_issue_read_only);
            assert!(settings.can_issue_read_write);
        }
    }

    let actor_id = insert_user(&state, "team-admin@example.com").await;
    let actor = state.users.find_by_id(actor_id).await.unwrap().unwrap();
    assert!(issuance_settings(&state, &actor, instance).await.is_err());
    assert!(issuance_settings(&state, &actor, team).await.is_err());
    state
        .teams
        .add_member(team_id, actor_id, TeamRole::Admin)
        .await
        .unwrap();
    for scope in [team, project] {
        assert!(
            issuance_settings(&state, &actor, scope)
                .await
                .unwrap()
                .can_edit_policy
        );
        require_issuance(&state, &actor, scope, TokenMode::ReadWrite)
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn contributor_delegation_and_ancestor_restrictions_follow_current_access() {
    let state = test_db().await;
    let team_id = insert_team(&state, "Platform").await;
    let project_id = insert_project(&state, team_id, "platform", "dsn").await;
    let team = TokenScope::Team(team_id);
    let project = TokenScope::Project(project_id);

    let manager_id = insert_user(&state, "manager@example.com").await;
    let manager = state
        .users
        .set_instance_role(manager_id, InstanceRole::Manager)
        .await
        .unwrap();
    let actor_id = insert_user(&state, "contributor@example.com").await;
    let actor = state.users.find_by_id(actor_id).await.unwrap().unwrap();
    state
        .teams
        .add_member(team_id, actor_id, TeamRole::Contributor)
        .await
        .unwrap();

    for scope in [team, project] {
        let settings = issuance_settings(&state, &actor, scope).await.unwrap();
        assert!(!settings.can_edit_policy);
        assert!(!settings.can_issue_read_only);
        assert!(!settings.can_issue_read_write);
    }
    let delegate = IssuancePolicy {
        contributor_read_only: Some(true),
        ..Default::default()
    };
    assert!(matches!(
        set_issuance_policy(&state, &actor, team, delegate).await,
        Err(Error::Forbidden(_)),
    ));

    set_issuance_policy(&state, &manager, project, delegate)
        .await
        .unwrap();
    require_issuance(&state, &actor, project, TokenMode::ReadOnly)
        .await
        .unwrap();
    assert!(
        require_issuance(&state, &actor, team, TokenMode::ReadOnly)
            .await
            .is_err()
    );
    assert!(
        require_issuance(&state, &actor, project, TokenMode::ReadWrite)
            .await
            .is_err()
    );

    set_issuance_policy(&state, &manager, team, delegate)
        .await
        .unwrap();
    require_issuance(&state, &actor, team, TokenMode::ReadOnly)
        .await
        .unwrap();

    let restrict_team = IssuancePolicy {
        contributor_read_only: Some(false),
        ..Default::default()
    };
    set_issuance_policy(&state, &manager, team, restrict_team)
        .await
        .unwrap();
    assert!(
        require_issuance(&state, &actor, project, TokenMode::ReadOnly)
            .await
            .is_err()
    );
    set_issuance_policy(&state, &manager, team, delegate)
        .await
        .unwrap();

    let instance_rules = IssuancePolicy {
        admin_read_write: Some(false),
        contributor_read_only: Some(false),
        ..Default::default()
    };
    set_issuance_policy(&state, &manager, TokenScope::Instance, instance_rules)
        .await
        .unwrap();
    for scope in [team, project] {
        let settings = issuance_settings(&state, &manager, scope).await.unwrap();
        assert_eq!(settings.local_policy, delegate);
        assert!(!settings.can_issue_read_write);
        assert!(!settings.effective_policy.contributor_read_only);
        assert!(settings.inherited_restrictions.contributor_read_only);
        assert!(
            require_issuance(&state, &actor, scope, TokenMode::ReadOnly)
                .await
                .is_err()
        );
    }
    set_issuance_policy(
        &state,
        &manager,
        TokenScope::Instance,
        IssuancePolicy::default(),
    )
    .await
    .unwrap();
    state.teams.remove_member(team_id, actor_id).await.unwrap();
    assert!(
        require_issuance(&state, &actor, project, TokenMode::ReadOnly)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn project_policy_follows_the_project_and_uses_its_new_team_policy() {
    let state = test_db().await;
    let old_team = insert_team(&state, "Old").await;
    let new_team = insert_team(&state, "New").await;
    let project_id = insert_project(&state, old_team, "service", "dsn").await;
    let project = TokenScope::Project(project_id);
    let actor_id = insert_user(&state, "manager@example.com").await;
    let actor = state
        .users
        .set_instance_role(actor_id, InstanceRole::Manager)
        .await
        .unwrap();
    set_issuance_policy(
        &state,
        &actor,
        project,
        IssuancePolicy {
            admin_read_only: Some(false),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    set_issuance_policy(
        &state,
        &actor,
        TokenScope::Team(new_team),
        IssuancePolicy {
            admin_read_write: Some(false),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert!(
        issuance_settings(&state, &actor, project)
            .await
            .unwrap()
            .can_issue_read_write
    );

    state
        .projects
        .update(
            project_id,
            ProjectUpdate {
                team_id: Some(new_team),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let settings = issuance_settings(&state, &actor, project).await.unwrap();
    assert_eq!(settings.local_policy.admin_read_only, Some(false));
    assert!(!settings.can_issue_read_only);
    assert!(!settings.can_issue_read_write);

    state.projects.delete(project_id).await.unwrap();
    let recreated = insert_project(&state, old_team, "service", "dsn").await;
    let settings = issuance_settings(&state, &actor, TokenScope::Project(recreated))
        .await
        .unwrap();
    assert_eq!(settings.local_policy, IssuancePolicy::default());
    assert!(settings.can_issue_read_only);
    assert!(settings.can_issue_read_write);
}
