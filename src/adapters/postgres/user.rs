//! PostgreSQL [`UserRepository`] adapter.

use super::{Db, conflict_or_db, now};
use crate::adapters::retry::retry_write;
use crate::config::WritePolicy;
use crate::domain::{AuthProvider, Id, InstanceRole, Timestamp, User, UserStatus};
use crate::error::{Error, Result};
use crate::ports::{AccountCreation, DirectoryUser, NewUser, UserRepository, UserUpdate};
use async_trait::async_trait;
use sqlx::{FromRow, Postgres, QueryBuilder};

#[derive(Clone)]
pub struct PgUserRepository {
    db: Db,
    assign_default_teams: bool,
}

impl PgUserRepository {
    pub fn new(db: Db) -> Self {
        PgUserRepository {
            db,
            assign_default_teams: true,
        }
    }
    pub fn with_default_teams(mut self, enabled: bool) -> Self {
        self.assign_default_teams = enabled;
        self
    }
}

/// Raw row mirroring the `users` table; mapped to [`User`] via [`UserRow::into_domain`].
/// Also embedded (flattened) by the team adapter's member join.
#[derive(FromRow)]
pub(super) struct UserRow {
    id: Id,
    email: String,
    display_name: String,
    password_hash: String,
    instance_role: String,
    notifications_enabled: bool,
    locale: Option<String>,
    auth_provider: String,
    status: String,
    created_at: Timestamp,
    updated_at: Timestamp,
}

impl UserRow {
    pub(super) fn into_domain(self) -> Result<User> {
        Ok(User {
            id: self.id,
            email: self.email,
            display_name: self.display_name,
            password_hash: self.password_hash,
            instance_role: InstanceRole::from_db(&self.instance_role),
            notifications_enabled: self.notifications_enabled,
            locale: self.locale.as_deref().map(str::parse).transpose()?,
            auth_provider: AuthProvider::from_db(&self.auth_provider),
            status: UserStatus::from_db(&self.status),
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

const SELECT_USER: &str = "SELECT id, email, display_name, password_hash, instance_role, \
 notifications_enabled, locale, auth_provider, status, created_at, updated_at FROM users";

#[async_trait]
impl UserRepository for PgUserRepository {
    async fn create(&self, new: NewUser) -> Result<User> {
        self.create_account(new, AccountCreation::Regular).await
    }
    async fn create_without_team_admin_grant(&self, new: NewUser) -> Result<User> {
        self.create_account(new, AccountCreation::RejectTeamAdminGrant)
            .await
    }
    async fn create_initial_owner(&self, new: NewUser) -> Result<User> {
        if new.instance_role != InstanceRole::Owner {
            return Err(Error::validation("initial account must be an owner"));
        }
        self.create_account(new, AccountCreation::InitialOwner)
            .await
    }

    async fn find_by_id(&self, id: Id) -> Result<Option<User>> {
        let row = sqlx::query_as::<_, UserRow>(sqlx::AssertSqlSafe(format!(
            "{SELECT_USER} WHERE id = $1"
        )))
        .bind(id)
        .fetch_optional(&self.db)
        .await?;
        row.map(UserRow::into_domain).transpose()
    }

    async fn find_by_email(&self, email: &str) -> Result<Option<User>> {
        let row = sqlx::query_as::<_, UserRow>(sqlx::AssertSqlSafe(format!(
            "{SELECT_USER} WHERE email = $1"
        )))
        .bind(email)
        .fetch_optional(&self.db)
        .await?;
        row.map(UserRow::into_domain).transpose()
    }

    async fn update(&self, id: Id, update: UserUpdate) -> Result<User> {
        // Apply only the provided fields; always bump updated_at.
        let now = now();

        let result = retry_write(&WritePolicy::default(), "update user profile", || async {
            let mut query = QueryBuilder::<Postgres>::new("UPDATE users SET updated_at = ");
            query.push_bind(now);
            if let Some(name) = &update.display_name {
                query.push(", display_name = ").push_bind(name.as_str());
            }
            if let Some(hash) = &update.password_hash {
                query.push(", password_hash = ").push_bind(hash.as_str());
            }
            if let Some(enabled) = update.notifications_enabled {
                query.push(", notifications_enabled = ").push_bind(enabled);
            }
            if let Some(locale) = update.locale {
                query.push(", locale = ").push_bind(locale.as_str());
            } else if let Some(locale) = update.initial_locale {
                // Set only if no preference has been saved, atomically.
                query
                    .push(", locale = COALESCE(locale, ")
                    .push_bind(locale.as_str())
                    .push(")");
            }
            if let Some(status) = update.status {
                query.push(", status = ").push_bind(status.as_str());
            }
            query.push(" WHERE id = ").push_bind(id);

            Ok(query.build().execute(&self.db).await?)
        })
        .await?;
        if result.rows_affected() == 0 {
            return Err(Error::not_found(format!("user not found: {id}")));
        }

        self.find_by_id(id)
            .await?
            .ok_or_else(|| Error::not_found(format!("user not found: {id}")))
    }

    async fn set_instance_role(&self, id: Id, role: InstanceRole) -> Result<User> {
        retry_write(
            &WritePolicy::default(),
            "user set_instance_role",
            || async {
                let mut tx = self.db.begin().await?;
                sqlx::query("LOCK TABLE users IN SHARE ROW EXCLUSIVE MODE")
                    .execute(&mut *tx)
                    .await?;
                sqlx::query("LOCK TABLE team_members IN SHARE ROW EXCLUSIVE MODE")
                    .execute(&mut *tx)
                    .await?;
                if role != InstanceRole::Owner {
                    let last_owner: i64 = sqlx::query_scalar(
                        "SELECT COUNT(*) FROM users WHERE id = $1 AND instance_role = 'owner' AND \
                         (SELECT COUNT(*) FROM users WHERE instance_role = 'owner') <= 1",
                    )
                    .bind(id)
                    .fetch_one(&mut *tx)
                    .await?;
                    if last_owner > 0 {
                        return Err(Error::Conflict(
                            "cannot remove or demote the last owner".into(),
                        ));
                    }
                }
                let result = async {
                    let result = sqlx::query(
                        "UPDATE users SET instance_role = $1, updated_at = $2 WHERE id = $3",
                    )
                    .bind(role.as_str())
                    .bind(now())
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
                    if result.rows_affected() == 0 {
                        return Err(Error::not_found(format!("user not found: {id}")));
                    }

                    let row = sqlx::query_as::<_, UserRow>(sqlx::AssertSqlSafe(format!(
                        "{SELECT_USER} WHERE id = $1"
                    )))
                    .bind(id)
                    .fetch_one(&mut *tx)
                    .await?;
                    row.into_domain()
                }
                .await?;
                tx.commit().await?;
                Ok(result)
            },
        )
        .await
    }

    async fn list(&self) -> Result<Vec<User>> {
        let rows = sqlx::query_as::<_, UserRow>(sqlx::AssertSqlSafe(format!(
            "{SELECT_USER} ORDER BY created_at, id"
        )))
        .fetch_all(&self.db)
        .await?;
        rows.into_iter().map(UserRow::into_domain).collect()
    }

    async fn directory_page(&self, limit: i64, offset: i64) -> Result<Vec<DirectoryUser>> {
        let rows = sqlx::query_as::<_, (Id, String, String)>(
            "SELECT id, email, display_name FROM users ORDER BY email COLLATE \"C\" LIMIT $1 OFFSET $2",
        )
        .bind(limit)
        .bind(offset)
        .fetch_all(&self.db)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(id, email, display_name)| DirectoryUser {
                id,
                email,
                display_name,
            })
            .collect())
    }

    async fn delete(&self, id: Id) -> Result<()> {
        retry_write(&WritePolicy::default(), "user delete", || async {
            let mut tx = self.db.begin().await?;
            sqlx::query("LOCK TABLE users IN SHARE ROW EXCLUSIVE MODE")
                .execute(&mut *tx)
                .await?;
            sqlx::query("LOCK TABLE team_members IN SHARE ROW EXCLUSIVE MODE")
                .execute(&mut *tx)
                .await?;
            let last_owner: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM users WHERE id = $1 AND instance_role = 'owner' AND \
                 (SELECT COUNT(*) FROM users WHERE instance_role = 'owner') <= 1",
            )
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
            if last_owner > 0 {
                return Err(Error::Conflict(
                    "cannot remove or demote the last owner".into(),
                ));
            }
            let last_admin: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM team_members m WHERE m.user_id = $1 AND m.role = \
                 'admin' AND NOT EXISTS (SELECT 1 FROM team_members other WHERE other.team_id \
                 = m.team_id AND other.role = 'admin' AND other.user_id <> m.user_id)",
            )
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
            if last_admin > 0 {
                return Err(Error::Conflict(
                    "user is the last admin of a team; assign another admin first".into(),
                ));
            }
            let result = async {
                sqlx::query("DELETE FROM users WHERE id = $1")
                    .bind(id)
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

    async fn convert_to_sso(&self, id: Id) -> Result<User> {
        retry_write(
            &WritePolicy::default(),
            "convert account to SSO",
            || async {
                let mut tx = self.db.begin().await?;
                // Lock the account before replacing its authentication material.
                let role: Option<String> =
                    sqlx::query_scalar("SELECT instance_role FROM users WHERE id = $1 FOR UPDATE")
                        .bind(id)
                        .fetch_optional(&mut *tx)
                        .await?;
                match role.as_deref() {
                    None => return Err(Error::not_found("user not found")),
                    Some("owner") => {
                        return Err(Error::Forbidden(
                            "owner account cannot be converted to SSO-only".into(),
                        ));
                    }
                    _ => {}
                }
                sqlx::query(
                    "UPDATE users SET auth_provider = 'oidc', password_hash = '' WHERE id = $1",
                )
                .bind(id)
                .execute(&mut *tx)
                .await?;
                sqlx::query("DELETE FROM sessions WHERE user_id = $1")
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
                sqlx::query("DELETE FROM passkeys WHERE user_id = $1")
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
                tx.commit().await?;
                Ok(())
            },
        )
        .await?;
        self.find_by_id(id)
            .await?
            .ok_or_else(|| Error::not_found("user not found"))
    }

    async fn count(&self) -> Result<i64> {
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
            .fetch_one(&self.db)
            .await?;
        Ok(count)
    }

    async fn count_owners(&self) -> Result<i64> {
        let count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE instance_role = 'owner'")
                .fetch_one(&self.db)
                .await?;
        Ok(count)
    }
}

impl PgUserRepository {
    async fn create_account(&self, new: NewUser, creation: AccountCreation) -> Result<User> {
        let id = Id::new_v4();
        let now = now();

        retry_write(
            &WritePolicy::default(),
            "create user with default teams",
            || async {
                let mut tx = self.db.begin().await?;
                if creation == AccountCreation::RejectTeamAdminGrant {
                    sqlx::query("LOCK TABLE team_member_grants IN SHARE MODE")
                        .execute(&mut *tx)
                        .await?;
                    let granted: bool = sqlx::query_scalar(
                        "SELECT EXISTS(SELECT 1 FROM team_member_grants \
                         WHERE email = $1 AND role = 'admin')",
                    )
                    .bind(new.email.to_lowercase())
                    .fetch_one(&mut *tx)
                    .await?;
                    if granted {
                        return Err(Error::Forbidden("email grants team Admin access".into()));
                    }
                }
                if creation == AccountCreation::InitialOwner {
                    sqlx::query("SELECT id FROM service_settings WHERE id = 1 FOR UPDATE")
                        .execute(&mut *tx)
                        .await?;
                    let owners: i64 = sqlx::query_scalar(
                        "SELECT COUNT(*) FROM users WHERE instance_role = 'owner'",
                    )
                    .fetch_one(&mut *tx)
                    .await?;
                    if owners > 0 {
                        return Err(Error::Conflict("the service is already initialized".into()));
                    }
                }

                sqlx::query(
                    "INSERT INTO users (id, email, display_name, password_hash, instance_role, \
                     notifications_enabled, auth_provider, status, created_at, updated_at) \
                     VALUES ($1, $2, $3, $4, $5, TRUE, $6, $7, $8, $8)",
                )
                .bind(id)
                .bind(&new.email)
                .bind(&new.display_name)
                .bind(&new.password_hash)
                .bind(new.instance_role.as_str())
                .bind(new.auth_provider.as_str())
                .bind(new.status.as_str())
                .bind(now)
                .execute(&mut *tx)
                .await
                .map_err(|e| {
                    conflict_or_db(e, format!("user email already exists: {}", new.email))
                })?;
                if self.assign_default_teams {
                    sqlx::query(
                        "INSERT INTO team_members (team_id, user_id, role, created_at) \
                         SELECT team_id, $1, 'contributor', $2 FROM default_teams",
                    )
                    .bind(id)
                    .bind(now)
                    .execute(&mut *tx)
                    .await?;
                }
                tx.commit().await?;
                Ok(())
            },
        )
        .await?;

        Ok(User {
            id,
            email: new.email,
            display_name: new.display_name,
            password_hash: new.password_hash,
            instance_role: new.instance_role,
            notifications_enabled: true,
            locale: None,
            auth_provider: new.auth_provider,
            status: new.status,
            created_at: now,
            updated_at: now,
        })
    }
}
