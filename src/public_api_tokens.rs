//! Issue and authenticate scoped credentials through the token repository.

use std::sync::Arc;

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use rand::Rng;
use tokio::sync::Semaphore;

use crate::auth::password::{hash_password, verify_password};
use crate::domain::{
    ApiToken, ApiTokenPrincipal, Id, Timestamp, TokenLifetime, TokenMode, TokenScope,
};
use crate::error::{Error, Result};
use crate::ports::{ApiTokenRepository, NewApiToken, StoredApiTokenCredential};

const PREFIX: &str = "soika_";
const SECRET_BYTES: usize = 32;
const ENCODED_SECRET_LEN: usize = 43;
const MAX_TOKEN_NAME_LEN: usize = 64;
const CONCURRENT_HASHES: usize = 4;

pub struct IssuedApiToken {
    pub token: ApiToken,
    pub secret: String,
}

#[derive(Clone)]
pub struct PublicApiTokens {
    repo: Arc<dyn ApiTokenRepository>,
    hashing: Arc<Semaphore>,
}

impl PublicApiTokens {
    pub fn new(repo: Arc<dyn ApiTokenRepository>) -> Self {
        Self {
            repo,
            hashing: Arc::new(Semaphore::new(CONCURRENT_HASHES)),
        }
    }

    pub async fn issue(
        &self,
        scope: TokenScope,
        mode: TokenMode,
        issuer_id: Id,
        name: &str,
        lifetime: TokenLifetime,
        now: Timestamp,
    ) -> Result<IssuedApiToken> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > MAX_TOKEN_NAME_LEN {
            return Err(Error::validation(format!(
                "token name must contain 1 to {MAX_TOKEN_NAME_LEN} characters"
            )));
        }
        let expires_at = lifetime.expiry(now).map_err(Error::validation)?;
        let id = Id::new_v4();
        let (secret, secret_hash) = self.generate_secret(id).await?;
        let token = self
            .repo
            .create(NewApiToken {
                id,
                scope,
                mode,
                name: name.to_owned(),
                issuer_id,
                created_at: now,
                expires_at,
                secret_hash,
            })
            .await?;
        Ok(IssuedApiToken { token, secret })
    }

    pub async fn find(&self, id: Id) -> Result<Option<ApiToken>> {
        self.repo.find(id).await
    }

    pub async fn list(&self, scope: TokenScope) -> Result<Vec<ApiToken>> {
        self.repo.list(scope).await
    }

    pub async fn rotate(&self, token: &ApiToken, now: Timestamp) -> Result<IssuedApiToken> {
        let conflict =
            || Error::Conflict("API token is inactive or has already been rotated".into());
        if !token.is_active_at(now) {
            return Err(conflict());
        }
        let (secret, secret_hash) = self.generate_secret(token.id).await?;
        let token = self
            .repo
            .rotate(token.id, token.revision, &secret_hash, now)
            .await?
            .ok_or_else(conflict)?;
        Ok(IssuedApiToken { token, secret })
    }

    pub async fn revoke(&self, id: Id, now: Timestamp) -> Result<bool> {
        self.repo.revoke(id, now).await
    }

    pub async fn authenticate(
        &self,
        bearer: &str,
        now: Timestamp,
    ) -> Result<Option<ApiTokenPrincipal>> {
        let Some((id, secret)) = parse_bearer(bearer) else {
            return Ok(None);
        };
        let Some(credential) = self.repo.active_credential(id, now).await? else {
            return Ok(None);
        };

        let permit = self.hashing_permit().await?;
        let secret = secret.to_owned();
        let StoredApiTokenCredential {
            secret_hash,
            revision,
        } = credential;
        let verified = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            verify_password(&secret, &secret_hash)
        })
        .await
        .map_err(|_| Error::internal("API token verification worker unavailable"))??;
        if !verified {
            return Ok(None);
        }

        // The credential can change while Argon2 is running.
        let current = self.repo.find(id).await?;
        Ok(current
            .filter(|token| token.revision == revision && token.is_active_at(now))
            .map(|token| ApiTokenPrincipal {
                id: token.id,
                scope: token.scope,
                mode: token.mode,
            }))
    }

    async fn generate_secret(&self, id: Id) -> Result<(String, String)> {
        let permit = self.hashing_permit().await?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let mut random = [0u8; SECRET_BYTES];
            rand::rng().fill_bytes(&mut random);
            let secret = URL_SAFE_NO_PAD.encode(random);
            let secret_hash = hash_password(&secret)?;
            Ok((format!("{PREFIX}{}.{secret}", id.simple()), secret_hash))
        })
        .await
        .map_err(|_| Error::internal("API token hashing worker unavailable"))?
    }

    async fn hashing_permit(&self) -> Result<tokio::sync::OwnedSemaphorePermit> {
        self.hashing
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| Error::internal("API token hashing worker unavailable"))
    }
}

fn parse_bearer(bearer: &str) -> Option<(Id, &str)> {
    let (id, secret) = bearer.strip_prefix(PREFIX)?.split_once('.')?;
    if id.len() != 32 || secret.len() != ENCODED_SECRET_LEN {
        return None;
    }
    let mut decoded = [0u8; SECRET_BYTES];
    URL_SAFE_NO_PAD.decode_slice(secret, &mut decoded).ok()?;
    Some((Id::parse_str(id).ok()?, secret))
}
