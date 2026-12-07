//! Shared application state (`AppState`) wired into the axum router.
//!
//! Holds an `Arc<dyn ...Repository>` for each port plus `Config`, the `Mailer`
//! and the `Clock`. Owned by foundation; feature agents read it from handlers
//! but should not change its shape.

use std::sync::Arc;

use crate::auth::{LoginGuard, OidcProvider};
use crate::config::Config;
use crate::ingest::RateLimiter;
use crate::mail::Templates;
use crate::ports::{
    Clock, EventRepository, FavoriteRepository, InviteRepository, IssueRepository, Mailer,
    PasskeyRepository, ProjectRepository, SessionRepository, SettingsRepository,
    TagMuteRuleRepository, TeamRepository, UserRepository,
};
use webauthn_rs::Webauthn;

/// Application state shared across all handlers (cheaply cloneable).
#[derive(Clone)]
pub struct AppState {
    pub debug_files: Arc<dyn crate::ports::DebugFileRepository>,
    pub auth_challenges: Arc<dyn crate::ports::AuthChallengeRepository>,
    pub config: Arc<Config>,
    pub config_sync: Arc<dyn crate::ports::ConfigSync>,
    pub sync_report: Arc<crate::domain::config_file::SyncReport>,
    pub users: Arc<dyn UserRepository>,
    pub sessions: Arc<dyn SessionRepository>,
    pub teams: Arc<dyn TeamRepository>,
    pub projects: Arc<dyn ProjectRepository>,
    pub favorites: Arc<dyn FavoriteRepository>,
    pub issues: Arc<dyn IssueRepository>,
    pub events: Arc<dyn EventRepository>,
    /// Project-level "mute by tags" rules (notification suppression).
    pub mute_rules: Arc<dyn TagMuteRuleRepository>,
    pub invites: Arc<dyn InviteRepository>,
    /// WebAuthn credentials (passkeys) registered by users.
    pub passkeys: Arc<dyn PasskeyRepository>,
    pub public_api_tokens: crate::public_api_tokens::PublicApiTokens,
    pub notifications: Arc<dyn crate::ports::NotificationRepository>,
    pub settings: Arc<dyn SettingsRepository>,
    pub issuance_policies: Arc<dyn crate::ports::IssuancePolicyRepository>,
    pub(crate) yaml_issuance_policies: Option<Arc<crate::public_api_policy::ResolvedYamlPolicy>>,
    pub alertmanager: Arc<crate::alertmanager::Alertmanager>,
    /// Shared HTTP client for project webhooks. Built once so every delivery
    /// reuses its TLS configuration and connection pool.
    pub webhook_client: reqwest::Client,
    pub mailer: Arc<dyn Mailer>,
    /// Tera templates for outbound email (loaded once at startup).
    pub templates: Arc<Templates>,
    pub clock: Arc<dyn Clock>,
    /// Soft per-project ingestion rate limiter. Owned by the state so it
    /// is per-instance (and configurable in tests) rather than process-global.
    pub rate_limiter: Arc<RateLimiter>,
    /// Brute-force guard for password logins, keyed by (client IP, email).
    /// Per-instance like `rate_limiter`; configured from `Config::lockout`.
    pub login_guard: Arc<LoginGuard>,
    /// OIDC provider, present only when SSO is enabled. Built once at
    /// startup via discovery (fail-fast); `None` keeps password login unchanged.
    pub oidc: Option<Arc<dyn OidcProvider>>,
    /// WebAuthn relying party, present only when passkeys are enabled
    /// (`PASSKEY_ENABLED`). Built once at startup from `Config::passkey`;
    /// `None` makes every `/auth/passkey/*` and `/api/passkeys*` route a `404`.
    pub webauthn: Option<Arc<Webauthn>>,
}

impl AppState {
    /// Attach an OIDC provider (built at startup via discovery),
    /// returning the updated state. `None` leaves SSO disabled.
    pub fn with_oidc(mut self, oidc: Option<Arc<dyn OidcProvider>>) -> Self {
        self.oidc = oidc;
        self
    }
}
