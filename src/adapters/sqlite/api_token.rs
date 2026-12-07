use async_trait::async_trait;
use sqlx::{AssertSqlSafe, FromRow};

use super::write::{begin_write, retry_write};
use super::{Db, id_from_db, id_to_db};
use crate::config::WritePolicy;
use crate::domain::{ApiToken, Id, Timestamp, TokenPermissions, TokenScope};
use crate::error::{Error, Result};
use crate::ports::{ApiTokenRepository, NewApiToken, StoredApiTokenCredential};

pub struct SqliteApiTokenRepository {
    db: Db,
    write: WritePolicy,
}

impl SqliteApiTokenRepository {
    pub fn new(db: Db) -> Self {
        Self {
            db,
            write: WritePolicy::default(),
        }
    }
}

const COLUMNS: &str = "id, team_id, project_id, permissions, name, issuer_id, created_at, expires_at, revoked_at, revision";

#[derive(FromRow)]
struct TokenRow {
    id: String,
    team_id: Option<String>,
    project_id: Option<String>,
    permissions: String,
    name: String,
    issuer_id: Option<String>,
    created_at: i64,
    expires_at: Option<i64>,
    revoked_at: Option<i64>,
    revision: i64,
}

fn timestamp(micros: i64) -> Result<Timestamp> {
    Timestamp::from_timestamp_micros(micros)
        .ok_or_else(|| Error::internal("invalid API token timestamp"))
}

impl TryFrom<TokenRow> for ApiToken {
    type Error = Error;

    fn try_from(row: TokenRow) -> Result<Self> {
        let team_id = row.team_id.as_deref().map(id_from_db).transpose()?;
        let project_id = row.project_id.as_deref().map(id_from_db).transpose()?;
        let scope = TokenScope::from_ids(team_id, project_id)
            .ok_or_else(|| Error::internal("invalid API token scope"))?;
        let permissions: TokenPermissions = serde_json::from_str(&row.permissions)?;
        if permissions.is_empty() || !permissions.valid_for_scope(scope) {
            return Err(Error::internal("invalid API token permissions"));
        }
        Ok(Self {
            id: id_from_db(&row.id)?,
            scope,
            permissions,
            name: row.name,
            issuer_id: row.issuer_id.as_deref().map(id_from_db).transpose()?,
            created_at: timestamp(row.created_at)?,
            expires_at: row.expires_at.map(timestamp).transpose()?,
            revoked_at: row.revoked_at.map(timestamp).transpose()?,
            revision: row.revision,
        })
    }
}

#[async_trait]
impl ApiTokenRepository for SqliteApiTokenRepository {
    async fn create(&self, new: NewApiToken) -> Result<ApiToken> {
        let (team_id, project_id) = new.scope.ids();
        let permissions = serde_json::to_string(&new.permissions)?;
        retry_write(&self.write, "insert API token", || async {
            let mut tx = begin_write(&self.db).await?;
            let row = sqlx::query_as::<_, TokenRow>(AssertSqlSafe(format!(
                "INSERT INTO public_api_tokens
                    (id, team_id, project_id, permissions, name, issuer_id, created_at,
                     expires_at, secret_hash)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?) RETURNING {COLUMNS}"
            )))
            .bind(id_to_db(new.id))
            .bind(team_id.map(id_to_db))
            .bind(project_id.map(id_to_db))
            .bind(&permissions)
            .bind(&new.name)
            .bind(id_to_db(new.issuer_id))
            .bind(new.created_at.timestamp_micros())
            .bind(new.expires_at.map(|expiry| expiry.timestamp_micros()))
            .bind(&new.secret_hash)
            .fetch_one(&mut *tx)
            .await?;
            let token = row.try_into()?;
            tx.commit().await?;
            Ok(token)
        })
        .await
    }

    async fn find(&self, id: Id) -> Result<Option<ApiToken>> {
        let row = sqlx::query_as::<_, TokenRow>(AssertSqlSafe(format!(
            "SELECT {COLUMNS} FROM public_api_tokens WHERE id = ?"
        )))
        .bind(id_to_db(id))
        .fetch_optional(&self.db)
        .await?;
        row.map(TryInto::try_into).transpose()
    }

    async fn list(&self, scope: TokenScope) -> Result<Vec<ApiToken>> {
        let (team_id, project_id) = scope.ids();
        let rows = sqlx::query_as::<_, TokenRow>(AssertSqlSafe(format!(
            "SELECT {COLUMNS} FROM public_api_tokens
             WHERE team_id IS ? AND project_id IS ? ORDER BY created_at DESC, id"
        )))
        .bind(team_id.map(id_to_db))
        .bind(project_id.map(id_to_db))
        .fetch_all(&self.db)
        .await?;
        rows.into_iter().map(TryInto::try_into).collect()
    }

    async fn active_credential(
        &self,
        id: Id,
        now: Timestamp,
    ) -> Result<Option<StoredApiTokenCredential>> {
        let row = sqlx::query_as::<_, (String, i64)>(
            "SELECT secret_hash, revision FROM public_api_tokens
             WHERE id = ? AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at > ?)",
        )
        .bind(id_to_db(id))
        .bind(now.timestamp_micros())
        .fetch_optional(&self.db)
        .await?;
        Ok(row.map(|(secret_hash, revision)| StoredApiTokenCredential {
            secret_hash,
            revision,
        }))
    }

    async fn rotate(
        &self,
        id: Id,
        revision: i64,
        secret_hash: &str,
        now: Timestamp,
    ) -> Result<Option<ApiToken>> {
        retry_write(&self.write, "rotate API token", || async {
            let mut tx = begin_write(&self.db).await?;
            let row = sqlx::query_as::<_, TokenRow>(AssertSqlSafe(format!(
                "UPDATE public_api_tokens SET secret_hash = ?, revision = revision + 1
                 WHERE id = ? AND revision = ? AND revoked_at IS NULL
                    AND (expires_at IS NULL OR expires_at > ?) RETURNING {COLUMNS}"
            )))
            .bind(secret_hash)
            .bind(id_to_db(id))
            .bind(revision)
            .bind(now.timestamp_micros())
            .fetch_optional(&mut *tx)
            .await?;
            let token = row.map(TryInto::try_into).transpose()?;
            tx.commit().await?;
            Ok(token)
        })
        .await
    }

    async fn revoke(&self, id: Id, now: Timestamp) -> Result<bool> {
        retry_write(&self.write, "revoke API token", || async {
            let result = sqlx::query(
                "UPDATE public_api_tokens SET revoked_at = ?, secret_hash = NULL
                 WHERE id = ? AND revoked_at IS NULL",
            )
            .bind(now.timestamp_micros())
            .bind(id_to_db(id))
            .execute(&self.db)
            .await?;
            Ok(result.rows_affected() != 0)
        })
        .await
    }
}
