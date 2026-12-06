use chrono::{TimeDelta, TimeZone, Utc};
use soika::adapters::{postgres::PgApiTokenRepository, sqlite::SqliteApiTokenRepository};
use soika::{DbPool, build_state};
use std::cell::Cell;

use crate::fixtures::*;

#[tokio::test]
async fn issuance_persists_only_salted_argon2id_hashes() {
    let pool = crate::common::test_db().await;
    let db = build_state(pool.clone(), test_config()).unwrap();
    let repo: Box<dyn ApiTokenRepository> = match pool {
        DbPool::Sqlite(pool) => Box::new(SqliteApiTokenRepository::new(pool)),
        DbPool::Postgres(pool) => Box::new(PgApiTokenRepository::new(pool)),
    };
    let issuer = insert_user(&db, "issuer@example.com").await;
    let now = Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap();
    let mut salts = Vec::new();
    for name in ["First", "Second"] {
        let issued = db
            .public_api_tokens
            .issue(
                TokenScope::Instance,
                TokenMode::ReadOnly,
                issuer,
                name,
                TokenLifetime::Never,
                now,
            )
            .await
            .unwrap();
        let stored = repo
            .active_credential(issued.token.id, now)
            .await
            .unwrap()
            .unwrap();
        let (_, secret) = issued.secret.split_once('.').unwrap();
        let hash = argon2::password_hash::PasswordHash::new(&stored.secret_hash).unwrap();
        assert_eq!(hash.algorithm.as_str(), "argon2id");
        assert!(!stored.secret_hash.contains(secret));
        assert!(soika::auth::verify_password(secret, &stored.secret_hash).unwrap());
        salts.push(hash.salt.unwrap().as_str().to_owned());

        let invalid_secret = format!("soika_{}.{}", issued.token.id.simple(), "A".repeat(43));
        assert!(
            db.public_api_tokens
                .authenticate(&invalid_secret, || now)
                .await
                .unwrap()
                .is_none()
        );
    }
    assert_ne!(salts[0], salts[1]);
}

#[tokio::test]
async fn expires_at_the_ttl_boundary_and_never_tokens_require_revocation() {
    let db = test_db().await;
    let issuer = insert_user(&db, "issuer@example.com").await;
    let now = Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap();
    let tokens = &db.public_api_tokens;
    let finite = tokens
        .issue(
            TokenScope::Instance,
            TokenMode::ReadOnly,
            issuer,
            "Temporary",
            TokenLifetime::Seconds(7 * 86_400),
            now,
        )
        .await
        .unwrap();
    let never = tokens
        .issue(
            TokenScope::Instance,
            TokenMode::ReadWrite,
            issuer,
            "Permanent",
            TokenLifetime::Never,
            now,
        )
        .await
        .unwrap();

    let expiry = now + TimeDelta::days(7);
    assert_eq!(finite.token.expires_at, Some(expiry));
    assert_eq!(never.token.expires_at, None);
    let before_expiry = expiry - TimeDelta::microseconds(1);
    let current = Cell::new(before_expiry);
    assert!(
        tokens
            .authenticate(&finite.secret, || current.replace(expiry))
            .await
            .unwrap()
            .is_none()
    );
    current.set(before_expiry);
    assert!(matches!(
        tokens
            .rotate(&finite.token, || current.replace(expiry))
            .await,
        Err(Error::Conflict(_))
    ));
    assert!(
        tokens
            .authenticate(&finite.secret, || expiry - TimeDelta::microseconds(1))
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        tokens
            .authenticate(&finite.secret, || expiry)
            .await
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        tokens.rotate(&finite.token, || expiry).await,
        Err(Error::Conflict(_))
    ));
    assert!(
        tokens
            .authenticate(&never.secret, || expiry)
            .await
            .unwrap()
            .is_some()
    );
    assert!(tokens.revoke(never.token.id, expiry).await.unwrap());
    assert!(!tokens.revoke(never.token.id, expiry).await.unwrap());
    assert!(
        tokens
            .authenticate(&never.secret, || expiry)
            .await
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        tokens.rotate(&never.token, || expiry).await,
        Err(Error::Conflict(_))
    ));

    for invalid in [0, -1, i64::MAX] {
        assert!(matches!(
            tokens
                .issue(
                    TokenScope::Instance,
                    TokenMode::ReadOnly,
                    issuer,
                    "Invalid",
                    TokenLifetime::Seconds(invalid),
                    now
                )
                .await,
            Err(Error::Validation(_)),
        ));
    }
}

#[tokio::test]
async fn exactly_one_rotation_from_the_same_revision_succeeds() {
    let db = test_db().await;
    let issuer = insert_user(&db, "issuer@example.com").await;
    let now = Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap();
    let tokens = &db.public_api_tokens;
    let issued = tokens
        .issue(
            TokenScope::Instance,
            TokenMode::ReadWrite,
            issuer,
            "Rotated",
            TokenLifetime::Seconds(60),
            now,
        )
        .await
        .unwrap();

    let rotation_time = now + TimeDelta::seconds(30);
    let (left, right) = tokio::join!(
        tokens.rotate(&issued.token, || rotation_time),
        tokens.rotate(&issued.token, || rotation_time),
    );
    let winner = match (left, right) {
        (Ok(winner), Err(Error::Conflict(_))) | (Err(Error::Conflict(_)), Ok(winner)) => winner,
        _ => panic!("exactly one rotation must succeed"),
    };
    assert_ne!(winner.secret, issued.secret);
    assert_eq!(winner.token.id, issued.token.id);
    assert_eq!(winner.token.scope, issued.token.scope);
    assert_eq!(winner.token.mode, issued.token.mode);
    assert_eq!(winner.token.expires_at, issued.token.expires_at);
    assert_eq!(winner.token.revision, issued.token.revision + 1);
    assert!(
        tokens
            .authenticate(&issued.secret, || rotation_time)
            .await
            .unwrap()
            .is_none()
    );
    let principal = tokens
        .authenticate(&winner.secret, || rotation_time)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(principal.id, winner.token.id);

    let (rotation, revoked) = tokio::join!(
        tokens.rotate(&winner.token, || rotation_time),
        tokens.revoke(winner.token.id, rotation_time),
    );
    assert!(revoked.unwrap());
    match rotation {
        Ok(rotated) => assert!(
            tokens
                .authenticate(&rotated.secret, || rotation_time)
                .await
                .unwrap()
                .is_none()
        ),
        Err(Error::Conflict(_)) => {}
        Err(error) => panic!("unexpected rotation error: {error}"),
    }
    assert!(
        tokens
            .authenticate(&winner.secret, || rotation_time)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn deleting_scopes_removes_their_tokens_and_preserves_other_scopes() {
    let db = test_db().await;
    let issuer = insert_user(&db, "issuer@example.com").await;
    let team_id = insert_team(&db, "origin").await;
    let project_id = insert_project(&db, team_id, "project", "dsn").await;
    let now = Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap();
    let tokens = &db.public_api_tokens;
    let team_scope = TokenScope::Team(team_id);
    let project_scope = TokenScope::Project(project_id);
    let for_team = tokens
        .issue(
            team_scope,
            TokenMode::ReadOnly,
            issuer,
            "Team",
            TokenLifetime::Never,
            now,
        )
        .await
        .unwrap();
    let for_project = tokens
        .issue(
            project_scope,
            TokenMode::ReadOnly,
            issuer,
            "Project",
            TokenLifetime::Never,
            now,
        )
        .await
        .unwrap();
    let instance = tokens
        .issue(
            TokenScope::Instance,
            TokenMode::ReadOnly,
            issuer,
            "Instance",
            TokenLifetime::Never,
            now,
        )
        .await
        .unwrap();
    assert_eq!(tokens.list(team_scope).await.unwrap(), vec![for_team.token]);
    assert_eq!(
        tokens.list(project_scope).await.unwrap(),
        vec![for_project.token]
    );

    let destination = insert_team(&db, "destination").await;
    db.teams.delete(team_id, Some(destination)).await.unwrap();
    assert!(
        tokens
            .authenticate(&for_team.secret, || now)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        tokens
            .authenticate(&for_project.secret, || now)
            .await
            .unwrap()
            .is_some()
    );
    let recreated = insert_team(&db, "origin").await;
    assert_ne!(recreated, team_id);
    assert!(
        tokens
            .list(TokenScope::Team(recreated))
            .await
            .unwrap()
            .is_empty()
    );

    db.projects.delete(project_id).await.unwrap();
    assert!(
        tokens
            .authenticate(&for_project.secret, || now)
            .await
            .unwrap()
            .is_none()
    );
    let recreated_project = insert_project(&db, destination, "project", "dsn").await;
    assert_ne!(recreated_project, project_id);
    assert!(
        tokens
            .list(TokenScope::Project(recreated_project))
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        tokens
            .authenticate(&instance.secret, || now)
            .await
            .unwrap()
            .is_some()
    );
    db.users.delete(issuer).await.unwrap();
    assert_eq!(
        tokens
            .find(instance.token.id)
            .await
            .unwrap()
            .unwrap()
            .issuer_id,
        None
    );
    assert!(
        tokens
            .authenticate(&instance.secret, || now)
            .await
            .unwrap()
            .is_some()
    );
}
