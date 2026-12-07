//! soika — lightweight, Sentry-compatible error tracking (library crate).
//!
//! Hexagonal architecture: domain & service logic depend on the
//! repository TRAITS in [`ports`]; infrastructure in [`adapters`] implements
//! them. The lib crate uses `thiserror` (see [`error::Error`]); the bin crate
//! uses `anyhow`.

pub mod adapters;
pub mod alertmanager;
pub mod api;
pub mod auth;
pub mod config;
pub mod config_sync;
pub mod db;
pub mod domain;
pub mod error;
pub mod grouping;
pub mod ingest;
pub mod mail;
pub mod notify;
pub mod ports;
pub mod public_api_policy;
pub mod public_api_tokens;
pub mod router;
pub mod scheduler;
pub mod state;
pub mod web;

pub use config::Config;
pub use error::{Error, Result};
pub use state::AppState;

use std::sync::Arc;

pub use db::{
    DbBackend, DbPool, MIGRATOR, PG_MIGRATOR, connect_database, connect_pg_pool, connect_pool,
};

/// Build the [`AppState`] from a connected pool and resolved config, wiring the
/// repository adapters of the pool's backend (SQLite or PostgreSQL) and the
/// SMTP-or-noop mailer.
///
/// Loads the email templates (from [`mail::templates_dir`]) up front so a
/// missing or broken `templates/` directory fails fast at startup rather than
/// at the first notification.
pub fn build_state(pool: impl Into<DbPool>, config: Config) -> Result<AppState> {
    use adapters::clock::SystemClock;
    use adapters::mailer::{NoopMailer, SmtpMailer};
    use auth::LoginGuard;
    use ingest::{DEFAULT_LIMIT, DEFAULT_WINDOW, RateLimiter};
    use ports::Mailer;

    let mailer: Arc<dyn Mailer> = match (config.smtp_enabled, config.smtp.clone()) {
        (true, Some(smtp)) => Arc::new(SmtpMailer::new(smtp)),
        _ => Arc::new(NoopMailer),
    };

    let templates = Arc::new(mail::Templates::load(&mail::templates_dir())?);

    let login_guard = Arc::new(LoginGuard::new(config.lockout.clone()));

    // The WebAuthn relying party is built here (not lazily per request) so a
    // misconfigured `PASSKEY_RP_ID` / origin fails at startup instead of on a
    // user's first sign-in attempt.
    let webauthn = config
        .passkey
        .as_ref()
        .map(auth::passkey::build_webauthn)
        .transpose()?
        .map(Arc::new);

    // Read before `config` is moved into the state below. The write policy is
    // only wired into the repositories on the ingest / retention hot path —
    // everything else keeps the defaults.
    let write_policy = config.db.write.clone();

    let default_teams = config.management.team_source == domain::config_file::ManagementSource::Ui;
    let repos = match pool.into() {
        DbPool::Sqlite(pool) => sqlite_repositories(pool, write_policy, default_teams),
        DbPool::Postgres(pool) => postgres_repositories(pool, write_policy, default_teams),
    };

    let alertmanager_client =
        adapters::alertmanager::HttpAlertmanager::new(config.alertmanager_skip_tls)?;
    let webhook_client = notify::build_webhook_client()?;

    Ok(AppState {
        config: Arc::new(config),
        config_sync: repos.config_sync,
        debug_files: repos.debug_files,
        auth_challenges: repos.auth_challenges,
        sync_report: Arc::new(Default::default()),
        users: repos.users,
        sessions: repos.sessions,
        teams: repos.teams,
        projects: repos.projects,
        favorites: repos.favorites,
        issues: repos.issues,
        events: repos.events,
        mute_rules: repos.mute_rules,
        invites: repos.invites,
        passkeys: repos.passkeys,
        public_api_tokens: public_api_tokens::PublicApiTokens::new(repos.public_api_tokens),
        notifications: repos.notifications,
        settings: repos.settings,
        issuance_policies: repos.issuance_policies,
        yaml_issuance_policies: None,
        alertmanager: Arc::new(alertmanager::Alertmanager::new(Arc::new(
            alertmanager_client,
        ))),
        webhook_client,
        mailer,
        templates,
        clock: Arc::new(SystemClock),
        rate_limiter: Arc::new(RateLimiter::new(DEFAULT_LIMIT, DEFAULT_WINDOW)),
        login_guard,
        // The OIDC provider (if any) is wired separately after startup discovery
        // (fail-fast) via [`AppState::with_oidc`].
        oidc: None,
        webauthn,
    })
}

/// Every repository port, as wired into [`AppState`].
struct Repositories {
    debug_files: Arc<dyn ports::DebugFileRepository>,
    auth_challenges: Arc<dyn ports::AuthChallengeRepository>,
    config_sync: Arc<dyn ports::ConfigSync>,
    users: Arc<dyn ports::UserRepository>,
    sessions: Arc<dyn ports::SessionRepository>,
    teams: Arc<dyn ports::TeamRepository>,
    projects: Arc<dyn ports::ProjectRepository>,
    favorites: Arc<dyn ports::FavoriteRepository>,
    issues: Arc<dyn ports::IssueRepository>,
    events: Arc<dyn ports::EventRepository>,
    mute_rules: Arc<dyn ports::TagMuteRuleRepository>,
    invites: Arc<dyn ports::InviteRepository>,
    passkeys: Arc<dyn ports::PasskeyRepository>,
    public_api_tokens: Arc<dyn ports::ApiTokenRepository>,
    notifications: Arc<dyn ports::NotificationRepository>,
    settings: Arc<dyn ports::SettingsRepository>,
    issuance_policies: Arc<dyn ports::IssuancePolicyRepository>,
}

/// The SQLite adapters. The write policy is only wired into the repositories on
/// the ingest / retention hot path — everything else keeps the defaults.
fn sqlite_repositories(
    pool: sqlx::SqlitePool,
    write: config::WritePolicy,
    default_teams: bool,
) -> Repositories {
    use adapters::sqlite::{
        SqliteApiTokenRepository, SqliteEventRepository, SqliteFavoriteRepository,
        SqliteInviteRepository, SqliteIssueRepository, SqlitePasskeyRepository,
        SqliteProjectRepository, SqliteSessionRepository, SqliteSettingsRepository,
        SqliteTagMuteRuleRepository, SqliteTeamRepository, SqliteUserRepository,
    };

    Repositories {
        debug_files: Arc::new(adapters::sqlite::SqliteDebugFileRepository::new(
            pool.clone(),
        )),
        auth_challenges: Arc::new(adapters::sqlite::SqliteAuthChallengeRepository::new(
            pool.clone(),
        )),
        config_sync: Arc::new(adapters::sqlite::SqliteConfigSync::new(
            pool.clone(),
            write.clone(),
        )),
        users: Arc::new(SqliteUserRepository::new(pool.clone()).with_default_teams(default_teams)),
        sessions: Arc::new(SqliteSessionRepository::new(pool.clone())),
        teams: Arc::new(SqliteTeamRepository::new(pool.clone())),
        projects: Arc::new(SqliteProjectRepository::new(pool.clone())),
        favorites: Arc::new(SqliteFavoriteRepository::new(pool.clone())),
        issues: Arc::new(SqliteIssueRepository::new(pool.clone()).with_write_policy(write.clone())),
        events: Arc::new(SqliteEventRepository::new(pool.clone()).with_write_policy(write)),
        mute_rules: Arc::new(SqliteTagMuteRuleRepository::new(pool.clone())),
        invites: Arc::new(SqliteInviteRepository::new(pool.clone())),
        passkeys: Arc::new(SqlitePasskeyRepository::new(pool.clone())),
        public_api_tokens: Arc::new(SqliteApiTokenRepository::new(pool.clone())),
        notifications: Arc::new(adapters::sqlite::SqliteNotificationRepository::new(
            pool.clone(),
        )),
        issuance_policies: Arc::new(adapters::issuance_policy::SqlIssuancePolicyRepository::new(
            pool.clone(),
        )),
        settings: Arc::new(SqliteSettingsRepository::new(pool)),
    }
}

/// The PostgreSQL adapters, wired like [`sqlite_repositories`].
fn postgres_repositories(
    pool: sqlx::PgPool,
    write: config::WritePolicy,
    default_teams: bool,
) -> Repositories {
    use adapters::postgres::{
        PgApiTokenRepository, PgEventRepository, PgFavoriteRepository, PgInviteRepository,
        PgIssueRepository, PgPasskeyRepository, PgProjectRepository, PgSessionRepository,
        PgSettingsRepository, PgTagMuteRuleRepository, PgTeamRepository, PgUserRepository,
    };

    Repositories {
        debug_files: Arc::new(adapters::postgres::PgDebugFileRepository::new(pool.clone())),
        auth_challenges: Arc::new(adapters::postgres::PgAuthChallengeRepository::new(
            pool.clone(),
        )),
        config_sync: Arc::new(adapters::postgres::PgConfigSync::new(
            pool.clone(),
            write.clone(),
        )),
        users: Arc::new(PgUserRepository::new(pool.clone()).with_default_teams(default_teams)),
        sessions: Arc::new(PgSessionRepository::new(pool.clone())),
        teams: Arc::new(PgTeamRepository::new(pool.clone())),
        projects: Arc::new(PgProjectRepository::new(pool.clone())),
        favorites: Arc::new(PgFavoriteRepository::new(pool.clone())),
        issues: Arc::new(PgIssueRepository::new(pool.clone()).with_write_policy(write.clone())),
        events: Arc::new(PgEventRepository::new(pool.clone()).with_write_policy(write)),
        mute_rules: Arc::new(PgTagMuteRuleRepository::new(pool.clone())),
        invites: Arc::new(PgInviteRepository::new(pool.clone())),
        passkeys: Arc::new(PgPasskeyRepository::new(pool.clone())),
        public_api_tokens: Arc::new(PgApiTokenRepository::new(pool.clone())),
        notifications: Arc::new(adapters::postgres::PgNotificationRepository::new(
            pool.clone(),
        )),
        issuance_policies: Arc::new(adapters::issuance_policy::SqlIssuancePolicyRepository::new(
            pool.clone(),
        )),
        settings: Arc::new(PgSettingsRepository::new(pool)),
    }
}
