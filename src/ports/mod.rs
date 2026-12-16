//! Ports — async repository & service traits (hexagonal architecture).
//!
//! Domain/service logic depends on these TRAITS; infra (`crate::adapters`)
//! implements them. All methods return domain types and `crate::error::Result`.
//!
//! These traits are THE contract between foundation and feature agents.

mod config_sync;
pub use config_sync::ConfigSync;
mod clock;
mod event;
mod favorite;
mod invite;
mod issuance_policy;
mod issue;
mod mailer;
mod mute_rule;
mod passkey;
mod project;
mod session;
mod settings;
mod team;
mod user;

pub use clock::Clock;
pub use event::{EventRepository, NewEvent};
pub use favorite::FavoriteRepository;
pub use invite::{InviteRepository, NewInvite};
pub use issuance_policy::{IssuancePolicyChain, IssuancePolicyRepository};
pub use issue::{
    IssueFilter, IssueRepository, IssueSort, IssueTriage, IssueUpsert, StoredMuteSchedule,
    TriageOutcome, UpsertOutcome,
};
pub use mailer::{Mailer, OutboundEmail};
pub use mute_rule::{NewTagMuteRule, TagMuteRuleRepository};
pub use passkey::{NewPasskey, PasskeyRepository};
pub use project::{NewProject, ProjectRepository, ProjectUpdate};
pub use session::SessionRepository;
pub use settings::SettingsRepository;
pub use team::{MemberSummary, TeamRepository};
pub(crate) use user::AccountCreation;
pub use user::{DirectoryUser, NewUser, UserRepository, UserUpdate};

mod auth_challenge;
pub use auth_challenge::AuthChallengeRepository;

mod api_token;
pub use api_token::{ApiTokenRepository, NewApiToken, StoredApiTokenCredential};

mod notifications;
pub use notifications::NotificationRepository;

mod alertmanager;
pub use alertmanager::AlertmanagerClient;

mod debug_file;
pub use debug_file::DebugFileRepository;
