//! User repository port.

use crate::domain::{AuthProvider, Id, InstanceRole, Locale, User, UserStatus};
use crate::error::Result;
use async_trait::async_trait;

pub struct DirectoryUser {
    pub id: Id,
    pub email: String,
    pub display_name: String,
}

/// Data required to create a new user.
#[derive(Debug, Clone)]
pub struct NewUser {
    pub email: String,
    pub display_name: String,
    /// Pre-hashed argon2 PHC string. Empty-string sentinel for OIDC accounts.
    pub password_hash: String,
    /// Instance-wide role (`Owner | Manager | Member`).
    pub instance_role: InstanceRole,
    /// Origin of the account: local password or OIDC.
    pub auth_provider: AuthProvider,
    /// Activation status. Local flows pass `Active`; the OIDC admin-approval
    /// flow passes `Pending`.
    pub status: UserStatus,
}

/// Mutable profile fields. `None` leaves the field unchanged.
#[derive(Debug, Clone, Default)]
pub struct UserUpdate {
    pub display_name: Option<String>,
    pub password_hash: Option<String>,
    pub notifications_enabled: Option<bool>,
    pub locale: Option<Locale>,
    /// Set only if no preference has been saved, atomically.
    pub initial_locale: Option<Locale>,
    /// Activation status; used to approve a pending account.
    pub status: Option<UserStatus>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum AccountCreation {
    Regular,
    InitialOwner,
    RejectTeamAdminGrant,
}

/// CRUD + lookups for users.
#[async_trait]
pub trait UserRepository: Send + Sync {
    /// Atomically create the account and Contributor memberships in the currently
    /// configured default teams. Defaults are never applied to existing users.
    async fn create(&self, new: NewUser) -> Result<User>;
    /// Create an account if its email has no configured team Admin grant.
    async fn create_without_team_admin_grant(&self, new: NewUser) -> Result<User>;
    /// Create the first stored Owner only; check and insert share a write lock.
    async fn create_initial_owner(&self, new: NewUser) -> Result<User>;
    async fn find_by_id(&self, id: Id) -> Result<Option<User>>;
    async fn find_by_email(&self, email: &str) -> Result<Option<User>>;
    async fn update(&self, id: Id, update: UserUpdate) -> Result<User>;
    /// Set the instance-wide role of a user.
    async fn set_instance_role(&self, id: Id, role: InstanceRole) -> Result<User>;
    async fn list(&self) -> Result<Vec<User>>;
    async fn directory_page(&self, limit: i64, offset: i64) -> Result<Vec<DirectoryUser>>;
    async fn delete(&self, id: Id) -> Result<()>;
    /// Count of all users (used to gate first-run / bootstrap).
    /// Atomically clear local credentials, passkeys and sessions on SSO conversion.
    async fn convert_to_sso(&self, id: Id) -> Result<User>;

    async fn count(&self) -> Result<i64>;
    /// Count of instance owners (`instance_role = 'owner'`). Drives first-run
    /// detection (the service is considered initialized once at least one Owner
    /// exists) and the last-Owner protection.
    async fn count_owners(&self) -> Result<i64>;
}
