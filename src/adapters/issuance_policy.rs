use async_trait::async_trait;
use sqlx::{Database, Executor, Row};

use crate::adapters::{
    config_sync::{ConfigDatabase, DbValue},
    retry::retry_write,
};
use crate::config::WritePolicy;
use crate::domain::{Id, TokenScope, config_file::IssuancePolicy};
use crate::ports::{IssuancePolicyChain, IssuancePolicyRepository};
use crate::{Error, Result};

pub(crate) struct SqlIssuancePolicyRepository<DB: Database> {
    db: sqlx::Pool<DB>,
}

impl<DB: Database> SqlIssuancePolicyRepository<DB> {
    pub(crate) fn new(db: sqlx::Pool<DB>) -> Self {
        Self { db }
    }
}

#[async_trait]
impl<DB> IssuancePolicyRepository for SqlIssuancePolicyRepository<DB>
where
    DB: ConfigDatabase,
    DB::Arguments: sqlx::IntoArguments<DB>,
    String: DbValue<DB>,
    Option<String>: DbValue<DB>,
    Option<DB::Id>: DbValue<DB>,
    for<'e> &'e sqlx::Pool<DB>: Executor<'e, Database = DB>,
    for<'s> &'s str: sqlx::ColumnIndex<DB::Row>,
{
    async fn read(
        &self,
        team_id: Option<Id>,
        project_id: Option<Id>,
    ) -> Result<IssuancePolicyChain> {
        let row = sqlx::query::<DB>(DB::sql(
            "SELECT s.public_api_policy AS instance_policy,
                    t.public_api_policy AS team_policy,
                    p.public_api_policy AS project_policy
             FROM service_settings s
             LEFT JOIN teams t ON t.id = ?
             LEFT JOIN projects p ON p.id = ?
             WHERE s.id = 1",
        ))
        .bind(team_id.map(DB::id))
        .bind(project_id.map(DB::id))
        .fetch_one(&self.db)
        .await?;

        let read = |column: &str| -> Result<IssuancePolicy> {
            let encoded: Option<String> = row.try_get(column)?;
            encoded
                .as_deref()
                .map_or(Ok(IssuancePolicy::default()), |value| {
                    serde_json::from_str(value)
                        .map_err(|_| Error::internal("invalid stored issuance policy"))
                })
        };
        Ok(IssuancePolicyChain {
            instance: read("instance_policy")?,
            team: read("team_policy")?,
            project: read("project_policy")?,
        })
    }

    async fn set(&self, scope: TokenScope, policy: IssuancePolicy) -> Result<()> {
        let encoded = serde_json::to_string(&policy)?;
        retry_write(
            &WritePolicy::default(),
            "set public API issuance policy",
            || async {
                let result = match scope {
                    TokenScope::Instance => {
                        sqlx::query::<DB>(DB::sql(
                            "UPDATE service_settings SET public_api_policy = ? WHERE id = 1",
                        ))
                        .bind(encoded.clone())
                        .execute(&self.db)
                        .await?
                    }
                    TokenScope::Team(id) => {
                        sqlx::query::<DB>(DB::sql(
                            "UPDATE teams SET public_api_policy = ? WHERE id = ?",
                        ))
                        .bind(encoded.clone())
                        .bind(DB::id(id))
                        .execute(&self.db)
                        .await?
                    }
                    TokenScope::Project(id) => {
                        sqlx::query::<DB>(DB::sql(
                            "UPDATE projects SET public_api_policy = ? WHERE id = ?",
                        ))
                        .bind(encoded.clone())
                        .bind(DB::id(id))
                        .execute(&self.db)
                        .await?
                    }
                };
                if DB::rows_affected(result) == 0 {
                    return Err(Error::not_found("issuance policy scope"));
                }
                Ok(())
            },
        )
        .await
    }
}
