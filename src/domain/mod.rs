//! Domain entities — plain Rust types only.
//!
//! These types carry **no** persistence concerns (no `sqlx`); adapters map
//! to/from them. They are the currency of the port traits in [`crate::ports`].

mod api_token;
pub mod config_file;
mod event;
mod invite;
mod issue;
mod membership;
mod mute_rule;
mod mute_schedule;
pub mod notifications;
mod passkey;
mod project;
mod settings;
pub mod stacktrace;
mod team;
mod user;

pub use api_token::{
    ApiToken, ApiTokenPrincipal, TokenLifetime, TokenMode, TokenPermission, TokenPermissions,
    TokenScope,
};
pub use event::{Event, EventSummary};
pub use invite::Invite;
pub use issue::{Issue, IssueStatus, MuteSpec};
pub use membership::{Role, TeamRole};
pub use mute_rule::{TagMatch, TagMuteRule};
pub use mute_schedule::MuteSchedule;
pub use passkey::{MAX_PASSKEY_NAME_LEN, Passkey, normalize_passkey_name};
pub use project::{Project, SLUG_MAX_LEN, SlugError, is_valid_webhook_url, slugify, validate_slug};
pub use settings::ServiceSettings;
pub use stacktrace::{ExceptionValue, Frame, NormalizedEvent, Stacktrace};
pub use team::{Team, TeamMember};
pub use user::{
    AuthProvider, InstanceRole, Locale, MIN_DISPLAY_NAME_LEN, Session, User, UserStatus,
    normalize_display_name, session_allowed_with_sso, should_convert_to_sso,
};

/// Common timestamp type used across the domain (UTC).
pub type Timestamp = chrono::DateTime<chrono::Utc>;

/// Common id type used across the domain (UUID v4).
pub type Id = uuid::Uuid;
