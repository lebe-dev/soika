use async_trait::async_trait;

use crate::domain::{ApiToken, Id, Timestamp, TokenPermissions, TokenScope};
use crate::error::Result;

pub struct NewApiToken {
    pub id: Id,
    pub scope: TokenScope,
    pub permissions: TokenPermissions,
    pub name: String,
    pub issuer_id: Id,
    pub created_at: Timestamp,
    pub expires_at: Option<Timestamp>,
    pub secret_hash: String,
}

pub struct StoredApiTokenCredential {
    pub secret_hash: String,
    pub revision: i64,
}

#[async_trait]
pub trait ApiTokenRepository: Send + Sync {
    async fn create(&self, new: NewApiToken) -> Result<ApiToken>;
    async fn find(&self, id: Id) -> Result<Option<ApiToken>>;
    async fn list(&self, scope: TokenScope) -> Result<Vec<ApiToken>>;

    async fn active_credential(
        &self,
        id: Id,
        now: Timestamp,
    ) -> Result<Option<StoredApiTokenCredential>>;

    /// Replace the credential only if the observed revision is still active.
    async fn rotate(
        &self,
        id: Id,
        revision: i64,
        secret_hash: &str,
        now: Timestamp,
    ) -> Result<Option<ApiToken>>;

    /// Mark the token revoked and remove its credential in the same statement.
    async fn revoke(&self, id: Id, now: Timestamp) -> Result<bool>;
}
