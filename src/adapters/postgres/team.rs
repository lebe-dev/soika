//! PostgreSQL [`TeamRepository`] adapter.

use super::user::UserRow;
use super::{Db, conflict_or_db, now};
use crate::adapters::retry::retry_write;
use crate::config::WritePolicy;
use crate::domain::{Id, Team, TeamMember, TeamRole, Timestamp, User};
use crate::error::{Error, Result};
use crate::ports::{MemberSummary, TeamRepository};
use async_trait::async_trait;
use sqlx::FromRow;

#[derive(Clone)]
pub struct PgTeamRepository {
    db: Db,
}

impl PgTeamRepository {
    pub fn new(db: Db) -> Self {
        PgTeamRepository { db }
    }
    /// Call only after acquiring the adapter's write/membership lock.
    async fn require_another_admin(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        team_id: Id,
        user_id: Id,
    ) -> Result<()> {
        let last_admin: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM team_members m WHERE m.team_id = $1 AND m.user_id = $2 \
             AND m.role = 'admin' AND NOT EXISTS (SELECT 1 FROM team_members other WHERE \
             other.team_id = m.team_id AND other.role = 'admin' AND other.user_id <> \
             m.user_id)",
        )
        .bind(team_id)
        .bind(user_id)
        .fetch_one(&mut **tx)
        .await?;
        if last_admin > 0 {
            return Err(Error::Conflict(
                "cannot remove or demote the last admin of the team".into(),
            ));
        }

        Ok(())
    }
}

#[derive(FromRow)]
struct TeamRow {
    id: Id,
    short_id: String,
    name: String,
    created_at: Timestamp,
    updated_at: Timestamp,
    orphaned_at: Option<Timestamp>,
}

impl From<TeamRow> for Team {
    fn from(row: TeamRow) -> Self {
        Team {
            orphaned_at: row.orphaned_at,
            id: row.id,
            short_id: row.short_id,
            name: row.name,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

/// Row used when joining `team_members` with `users` for [`TeamRepository::members`]:
/// the user columns plus the membership's `team_members.role`.
#[derive(FromRow)]
struct MemberUserRow {
    #[sqlx(flatten)]
    user: UserRow,
    role: String,
}

impl MemberUserRow {
    fn into_domain(self) -> Result<(User, TeamRole)> {
        Ok((self.user.into_domain()?, TeamRole::from_db(&self.role)))
    }
}

const SELECT_TEAM: &str =
    "SELECT id, short_id, name, created_at, updated_at, orphaned_at FROM teams";

#[async_trait]
impl TeamRepository for PgTeamRepository {
    async fn create(&self, name: String) -> Result<Team> {
        let id = Id::new_v4();
        let now = now();

        // The short id comes from the column default.
        let short_id: String = sqlx::query_scalar(
            "INSERT INTO teams (id, name, created_at, updated_at) VALUES ($1, $2, $3, $3) \
             RETURNING short_id",
        )
        .bind(id)
        .bind(&name)
        .bind(now)
        .fetch_one(&self.db)
        .await
        .map_err(|e| conflict_or_db(e, format!("team name already exists: {name}")))?;

        Ok(Team {
            orphaned_at: None,
            id,
            short_id,
            name,
            created_at: now,
            updated_at: now,
        })
    }

    async fn find_by_id(&self, id: Id) -> Result<Option<Team>> {
        let row = sqlx::query_as::<_, TeamRow>(sqlx::AssertSqlSafe(format!(
            "{SELECT_TEAM} WHERE id = $1"
        )))
        .bind(id)
        .fetch_optional(&self.db)
        .await?;
        Ok(row.map(Team::from))
    }

    async fn find_by_short_id(&self, short_id: &str) -> Result<Option<Team>> {
        let row = sqlx::query_as::<_, TeamRow>(sqlx::AssertSqlSafe(format!(
            "{SELECT_TEAM} WHERE short_id = $1"
        )))
        .bind(short_id)
        .fetch_optional(&self.db)
        .await?;
        Ok(row.map(Team::from))
    }

    async fn list(&self) -> Result<Vec<Team>> {
        let rows = sqlx::query_as::<_, TeamRow>(sqlx::AssertSqlSafe(format!(
            "{SELECT_TEAM} ORDER BY name"
        )))
        .fetch_all(&self.db)
        .await?;
        Ok(rows.into_iter().map(Team::from).collect())
    }

    async fn list_page(&self, limit: i64, offset: i64) -> Result<Vec<Team>> {
        let rows = sqlx::query_as::<_, TeamRow>(sqlx::AssertSqlSafe(format!(
            "{SELECT_TEAM} ORDER BY name COLLATE \"C\" LIMIT $1 OFFSET $2"
        )))
        .bind(limit)
        .bind(offset)
        .fetch_all(&self.db)
        .await?;
        Ok(rows.into_iter().map(Team::from).collect())
    }

    async fn rename(&self, id: Id, name: String) -> Result<Team> {
        let row = sqlx::query_as::<_, TeamRow>(
            "UPDATE teams SET name = $1, updated_at = $2 WHERE id = $3 \
             RETURNING id, short_id, name, created_at, updated_at, orphaned_at",
        )
        .bind(&name)
        .bind(now())
        .bind(id)
        .fetch_optional(&self.db)
        .await
        .map_err(|e| conflict_or_db(e, format!("team name already exists: {name}")))?;

        row.map(Team::from)
            .ok_or_else(|| Error::not_found(format!("team not found: {id}")))
    }

    async fn delete(&self, id: Id, move_projects_to: Option<Id>) -> Result<()> {
        if move_projects_to == Some(id) {
            return Err(Error::validation(
                "target team must differ from deleted team",
            ));
        }
        crate::adapters::retry::retry_write(
            &crate::config::WritePolicy::default(),
            "delete team",
            || async {
                let mut tx = self.db.begin().await?;
                // Serialize transfers with concurrent project creation and team deletion.
                sqlx::query("LOCK TABLE teams, projects IN SHARE ROW EXCLUSIVE MODE")
                    .execute(&mut *tx)
                    .await?;
                if let Some(target) = move_projects_to {
                    let exists: i64 =
                        sqlx::query_scalar("SELECT COUNT(*) FROM teams WHERE id = $1")
                            .bind(target)
                            .fetch_one(&mut *tx)
                            .await?;
                    if exists == 0 {
                        return Err(Error::not_found("target team not found"));
                    }
                    sqlx::query(
                        "UPDATE projects SET team_id = $1, updated_at = $2 WHERE team_id = $3",
                    )
                    .bind(target)
                    .bind(now())
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
                }
                let count: i64 =
                    sqlx::query_scalar("SELECT COUNT(*) FROM projects WHERE team_id = $1")
                        .bind(id)
                        .fetch_one(&mut *tx)
                        .await?;
                if count > 0 {
                    return Err(Error::Conflict(
                        "team still owns projects; move them to another team first".into(),
                    ));
                }
                sqlx::query("DELETE FROM teams WHERE id = $1")
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
                tx.commit().await?;
                Ok(())
            },
        )
        .await
    }

    async fn list_for_user(&self, user_id: Id) -> Result<Vec<Team>> {
        let rows = sqlx::query_as::<_, TeamRow>(
            "SELECT t.id, t.short_id, t.name, t.created_at, t.updated_at, t.orphaned_at FROM teams t \
             JOIN team_members m ON m.team_id = t.id \
             WHERE m.user_id = $1 ORDER BY t.name",
        )
        .bind(user_id)
        .fetch_all(&self.db)
        .await?;
        Ok(rows.into_iter().map(Team::from).collect())
    }

    async fn is_member(&self, team_id: Id, user_id: Id) -> Result<bool> {
        let row =
            sqlx::query("SELECT 1 FROM team_members WHERE team_id = $1 AND user_id = $2 LIMIT 1")
                .bind(team_id)
                .bind(user_id)
                .fetch_optional(&self.db)
                .await?;
        Ok(row.is_some())
    }

    async fn add_member(&self, team_id: Id, user_id: Id, role: TeamRole) -> Result<TeamMember> {
        retry_write(&WritePolicy::default(), "team add_member", || async {
            let mut tx = self.db.begin().await?;
            sqlx::query("LOCK TABLE team_members IN SHARE ROW EXCLUSIVE MODE")
                .execute(&mut *tx)
                .await?;
            if role != TeamRole::Admin {
                self.require_another_admin(&mut tx, team_id, user_id)
                    .await?;
            }
            let result = async {
                // Idempotent join: on a duplicate (team_id, user_id) update the role so a
                // re-add can also re-assign the team role.
                let created_at: Timestamp = sqlx::query_scalar(
                    "INSERT INTO team_members (team_id, user_id, role, created_at) \
                     VALUES ($1, $2, $3, $4) \
                     ON CONFLICT (team_id, user_id) DO UPDATE SET role = EXCLUDED.role \
                     RETURNING created_at",
                )
                .bind(team_id)
                .bind(user_id)
                .bind(role.as_str())
                .bind(now())
                .fetch_one(&mut *tx)
                .await?;

                Ok::<TeamMember, Error>(TeamMember {
                    team_id,
                    user_id,
                    role,
                    created_at,
                })
            }
            .await?;
            tx.commit().await?;
            Ok(result)
        })
        .await
    }

    async fn set_member_role(
        &self,
        team_id: Id,
        user_id: Id,
        role: TeamRole,
    ) -> Result<TeamMember> {
        retry_write(&WritePolicy::default(), "team set_member_role", || async {
            let mut tx = self.db.begin().await?;
            sqlx::query("LOCK TABLE team_members IN SHARE ROW EXCLUSIVE MODE")
                .execute(&mut *tx)
                .await?;
            if role != TeamRole::Admin {
                self.require_another_admin(&mut tx, team_id, user_id)
                    .await?;
            }
            let result = async {
                let created_at: Option<Timestamp> = sqlx::query_scalar(
                    "UPDATE team_members SET role = $1 WHERE team_id = $2 AND user_id = $3 \
                     RETURNING created_at",
                )
                .bind(role.as_str())
                .bind(team_id)
                .bind(user_id)
                .fetch_optional(&mut *tx)
                .await?;

                let Some(created_at) = created_at else {
                    return Err(Error::not_found(format!(
                        "team membership not found: team {team_id}, user {user_id}"
                    )));
                };
                Ok::<TeamMember, Error>(TeamMember {
                    team_id,
                    user_id,
                    role,
                    created_at,
                })
            }
            .await?;
            tx.commit().await?;
            Ok(result)
        })
        .await
    }

    async fn remove_member(&self, team_id: Id, user_id: Id) -> Result<()> {
        retry_write(&WritePolicy::default(), "team remove_member", || async {
            let mut tx = self.db.begin().await?;
            sqlx::query("LOCK TABLE team_members IN SHARE ROW EXCLUSIVE MODE")
                .execute(&mut *tx)
                .await?;
            self.require_another_admin(&mut tx, team_id, user_id)
                .await?;
            let result = async {
                sqlx::query("DELETE FROM team_members WHERE team_id = $1 AND user_id = $2")
                    .bind(team_id)
                    .bind(user_id)
                    .execute(&mut *tx)
                    .await?;
                Ok::<(), Error>(())
            }
            .await?;
            tx.commit().await?;
            Ok(result)
        })
        .await
    }

    async fn set_contributor(&self, team_id: Id, user_id: Id, present: bool) -> Result<()> {
        retry_write(&WritePolicy::default(), "set Contributor membership", || async {
            let mut tx = self.db.begin().await?;
            // Use the same lock order as instance role changes.
            sqlx::query("LOCK TABLE users, team_members IN SHARE ROW EXCLUSIVE MODE").execute(&mut *tx).await?;
            let instance_role: Option<String> = sqlx::query_scalar("SELECT instance_role FROM users WHERE id = $1")
                .bind(user_id).fetch_optional(&mut *tx).await?;
            match instance_role.as_deref() {
                Some("member") => {}
                Some(_) => return Err(Error::Forbidden("instance administrator cannot be modified".into())),
                None => return Err(Error::not_found("user")),
            }
            let role: Option<String> = sqlx::query_scalar("SELECT role FROM team_members WHERE team_id = $1 AND user_id = $2")
                .bind(team_id).bind(user_id).fetch_optional(&mut *tx).await?;
            if role.as_deref().is_some_and(|role| role != "contributor") {
                return Err(Error::Forbidden("team administrator cannot be modified".into()));
            }
            if present && role.is_none() {
                sqlx::query("INSERT INTO team_members (team_id, user_id, role, created_at) VALUES ($1, $2, 'contributor', $3)")
                    .bind(team_id).bind(user_id).bind(now()).execute(&mut *tx).await?;
            } else if !present && role.is_some() {
                sqlx::query("DELETE FROM team_members WHERE team_id = $1 AND user_id = $2 AND role = 'contributor'")
                    .bind(team_id).bind(user_id).execute(&mut *tx).await?;
            }
            tx.commit().await?;
            Ok(())
        }).await
    }

    async fn member_role(&self, team_id: Id, user_id: Id) -> Result<Option<TeamRole>> {
        let role: Option<String> =
            sqlx::query_scalar("SELECT role FROM team_members WHERE team_id = $1 AND user_id = $2")
                .bind(team_id)
                .bind(user_id)
                .fetch_optional(&self.db)
                .await?;
        Ok(role.map(|role| TeamRole::from_db(&role)))
    }

    async fn members(&self, team_id: Id) -> Result<Vec<(User, TeamRole)>> {
        let rows = sqlx::query_as::<_, MemberUserRow>(
            "SELECT u.id, u.email, u.display_name, u.password_hash, u.instance_role, \
             u.notifications_enabled, u.locale, u.auth_provider, u.status, u.created_at, \
             u.updated_at, m.role \
             FROM users u JOIN team_members m ON m.user_id = u.id \
             WHERE m.team_id = $1 ORDER BY u.display_name",
        )
        .bind(team_id)
        .fetch_all(&self.db)
        .await?;
        rows.into_iter().map(MemberUserRow::into_domain).collect()
    }

    async fn member_page(
        &self,
        team_id: Id,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<MemberSummary>> {
        let rows = sqlx::query_as::<_, (Id, String, String)>(
            "SELECT u.id, u.display_name, m.role
             FROM team_members m JOIN users u ON u.id = m.user_id
             WHERE m.team_id = $3
             ORDER BY u.display_name COLLATE \"C\", u.id LIMIT $1 OFFSET $2",
        )
        .bind(limit)
        .bind(offset)
        .bind(team_id)
        .fetch_all(&self.db)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(user_id, display_name, role)| MemberSummary {
                user_id,
                display_name,
                role: TeamRole::from_db(&role),
            })
            .collect())
    }
}
