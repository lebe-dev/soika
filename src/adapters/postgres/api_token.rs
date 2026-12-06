use async_trait::async_trait;
use sqlx::types::Json;
use sqlx::{AssertSqlSafe, FromRow};

use super::{Db, ts};
use crate::adapters::retry::retry_write;
use crate::config::WritePolicy;
use crate::domain::{ApiToken, Id, Timestamp, TokenPermissions, TokenScope};
use crate::error::{Error, Result};
use crate::ports::{ApiTokenRepository, NewApiToken, StoredApiTokenCredential};

pub struct PgApiTokenRepository {
    db: Db,
    write: WritePolicy,
}

impl PgApiTokenRepository {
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
    id: Id,
    team_id: Option<Id>,
    project_id: Option<Id>,
    permissions: Json<TokenPermissions>,
    name: String,
    issuer_id: Option<Id>,
    created_at: Timestamp,
    expires_at: Option<Timestamp>,
    revoked_at: Option<Timestamp>,
    revision: i64,
}

impl TryFrom<TokenRow> for ApiToken {
    type Error = Error;

    fn try_from(row: TokenRow) -> Result<Self> {
        let scope = TokenScope::from_ids(row.team_id, row.project_id)
            .ok_or_else(|| Error::internal("invalid API token scope"))?;
        let permissions = row.permissions.0;
        if permissions.is_empty() || !permissions.valid_for_scope(scope) {
            return Err(Error::internal("invalid API token permissions"));
        }
        Ok(Self {
            id: row.id,
            scope,
            permissions,
            name: row.name,
            issuer_id: row.issuer_id,
            created_at: row.created_at,
            expires_at: row.expires_at,
            revoked_at: row.revoked_at,
            revision: row.revision,
        })
    }
}

#[async_trait]
impl ApiTokenRepository for PgApiTokenRepository {
    async fn create(&self, new: NewApiToken) -> Result<ApiToken> {
        let (team_id, project_id) = new.scope.ids();
        retry_write(&self.write, "insert API token", || async {
            let mut tx = self.db.begin().await?;
            let row = sqlx::query_as::<_, TokenRow>(AssertSqlSafe(format!(
                "INSERT INTO public_api_tokens
                    (id, team_id, project_id, permissions, name, issuer_id, created_at,
                     expires_at, secret_hash)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) RETURNING {COLUMNS}"
            )))
            .bind(new.id)
            .bind(team_id)
            .bind(project_id)
            .bind(Json(new.permissions))
            .bind(&new.name)
            .bind(new.issuer_id)
            .bind(ts(new.created_at))
            .bind(new.expires_at.map(ts))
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
            "SELECT {COLUMNS} FROM public_api_tokens WHERE id = $1"
        )))
        .bind(id)
        .fetch_optional(&self.db)
        .await?;
        row.map(TryInto::try_into).transpose()
    }

    async fn list(&self, scope: TokenScope) -> Result<Vec<ApiToken>> {
        let (team_id, project_id) = scope.ids();
        let rows = sqlx::query_as::<_, TokenRow>(AssertSqlSafe(format!(
            "SELECT {COLUMNS} FROM public_api_tokens
             WHERE team_id IS NOT DISTINCT FROM $1 AND project_id IS NOT DISTINCT FROM $2
             ORDER BY created_at DESC, id"
        )))
        .bind(team_id)
        .bind(project_id)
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
             WHERE id = $1 AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at > $2)",
        )
        .bind(id)
        .bind(ts(now))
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
            let mut tx = self.db.begin().await?;
            let row = sqlx::query_as::<_, TokenRow>(AssertSqlSafe(format!(
                "UPDATE public_api_tokens SET secret_hash = $1, revision = revision + 1
                 WHERE id = $2 AND revision = $3 AND revoked_at IS NULL
                    AND (expires_at IS NULL OR expires_at > $4) RETURNING {COLUMNS}"
            )))
            .bind(secret_hash)
            .bind(id)
            .bind(revision)
            .bind(ts(now))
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
                "UPDATE public_api_tokens SET revoked_at = $1, secret_hash = NULL
                 WHERE id = $2 AND revoked_at IS NULL",
            )
            .bind(ts(now))
            .bind(id)
            .execute(&self.db)
            .await?;
            Ok(result.rows_affected() != 0)
        })
        .await
    }
}
