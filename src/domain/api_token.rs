use chrono::{Datelike, TimeDelta};
use serde::{Deserialize, Serialize};

use super::{Id, Timestamp};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenScope {
    Instance,
    Team(Id),
    Project(Id),
}

impl TokenScope {
    pub(crate) fn ids(self) -> (Option<Id>, Option<Id>) {
        match self {
            Self::Instance => (None, None),
            Self::Team(id) => (Some(id), None),
            Self::Project(id) => (None, Some(id)),
        }
    }

    pub(crate) fn from_ids(team_id: Option<Id>, project_id: Option<Id>) -> Option<Self> {
        match (team_id, project_id) {
            (None, None) => Some(Self::Instance),
            (Some(id), None) => Some(Self::Team(id)),
            (None, Some(id)) => Some(Self::Project(id)),
            (Some(_), Some(_)) => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TokenMode {
    ReadOnly,
    ReadWrite,
}

macro_rules! token_permissions {
    ($($permission:ident => $id:literal),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
        pub enum TokenPermission {
            $(#[serde(rename = $id)] $permission),+
        }

        impl TokenPermission {
            pub const ALL: [Self; [$($id),+].len()] = [$(Self::$permission),+];
        }
    };
}

token_permissions! {
    ProjectsRead => "projects:read",
    IssuesRead => "issues:read",
    EventsRead => "events:read",
    IssuesResolve => "issues:resolve",
    IssuesUnresolve => "issues:unresolve",
    IssuesMute => "issues:mute",
    ProjectsRename => "projects:rename",
    TeamsRead => "teams:read",
    TeamMembersRead => "team_members:read",
    ProjectsCreate => "projects:create",
    TeamMembersAdd => "team_members:add",
    TeamMembersRemove => "team_members:remove",
    UsersRead => "users:read",
    TeamsCreate => "teams:create",
    UsersCreate => "users:create",
}

impl TokenPermission {
    pub fn is_write(self) -> bool {
        match self {
            Self::ProjectsRead
            | Self::IssuesRead
            | Self::EventsRead
            | Self::TeamsRead
            | Self::TeamMembersRead
            | Self::UsersRead => false,
            Self::IssuesResolve
            | Self::IssuesUnresolve
            | Self::IssuesMute
            | Self::ProjectsRename
            | Self::ProjectsCreate
            | Self::TeamMembersAdd
            | Self::TeamMembersRemove
            | Self::TeamsCreate
            | Self::UsersCreate => true,
        }
    }

    pub fn supports_scope(self, scope: TokenScope) -> bool {
        match self {
            Self::ProjectsRead
            | Self::IssuesRead
            | Self::EventsRead
            | Self::IssuesResolve
            | Self::IssuesUnresolve
            | Self::IssuesMute
            | Self::ProjectsRename => true,
            Self::TeamsRead
            | Self::TeamMembersRead
            | Self::ProjectsCreate
            | Self::TeamMembersAdd
            | Self::TeamMembersRemove => !matches!(scope, TokenScope::Project(_)),
            Self::UsersRead | Self::TeamsCreate | Self::UsersCreate => {
                scope == TokenScope::Instance
            }
        }
    }
}

const _: () = assert!(TokenPermission::ALL.len() <= u32::BITS as usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Vec<TokenPermission>", into = "Vec<TokenPermission>")]
pub struct TokenPermissions(u32);

impl TokenPermissions {
    pub fn contains(self, permission: TokenPermission) -> bool {
        self.0 & (1 << permission as u32) != 0
    }

    pub fn iter(self) -> impl Iterator<Item = TokenPermission> {
        TokenPermission::ALL
            .into_iter()
            .filter(move |permission| self.contains(*permission))
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub fn valid_for_scope(self, scope: TokenScope) -> bool {
        self.iter()
            .all(|permission| permission.supports_scope(scope))
    }

    pub fn mode(self) -> TokenMode {
        if self.iter().any(TokenPermission::is_write) {
            TokenMode::ReadWrite
        } else {
            TokenMode::ReadOnly
        }
    }

    pub(crate) fn from_mode(scope: TokenScope, mode: TokenMode) -> Self {
        use TokenPermission::*;

        [
            ProjectsRead,
            IssuesRead,
            EventsRead,
            IssuesResolve,
            IssuesUnresolve,
            IssuesMute,
            ProjectsRename,
            TeamsRead,
            TeamMembersRead,
            ProjectsCreate,
            TeamMembersAdd,
            TeamMembersRemove,
            UsersRead,
            TeamsCreate,
            UsersCreate,
        ]
        .into_iter()
        .filter(|permission| {
            permission.supports_scope(scope)
                && (mode == TokenMode::ReadWrite || !permission.is_write())
        })
        .collect()
    }
}

impl FromIterator<TokenPermission> for TokenPermissions {
    fn from_iter<T: IntoIterator<Item = TokenPermission>>(permissions: T) -> Self {
        Self(
            permissions
                .into_iter()
                .fold(0, |set, permission| set | (1 << permission as u32)),
        )
    }
}

impl From<Vec<TokenPermission>> for TokenPermissions {
    fn from(permissions: Vec<TokenPermission>) -> Self {
        permissions.into_iter().collect()
    }
}

impl From<TokenPermissions> for Vec<TokenPermission> {
    fn from(permissions: TokenPermissions) -> Self {
        permissions.iter().collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenLifetime {
    Seconds(i64),
    Never,
}

impl TokenLifetime {
    pub fn expiry(self, now: Timestamp) -> Result<Option<Timestamp>, &'static str> {
        match self {
            Self::Never => Ok(None),
            Self::Seconds(seconds) if seconds > 0 => TimeDelta::try_seconds(seconds)
                .and_then(|duration| now.checked_add_signed(duration))
                .filter(|expiry| expiry.year() <= 9999)
                .map(Some)
                .ok_or("token TTL is out of range"),
            Self::Seconds(_) => Err("token TTL must be positive"),
        }
    }
}

/// Token metadata without the bearer secret or its hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiToken {
    pub id: Id,
    pub scope: TokenScope,
    pub permissions: TokenPermissions,
    pub name: String,
    pub issuer_id: Option<Id>,
    pub created_at: Timestamp,
    pub expires_at: Option<Timestamp>,
    pub revoked_at: Option<Timestamp>,
    pub revision: i64,
}

impl ApiToken {
    pub fn is_active_at(&self, now: Timestamp) -> bool {
        self.revoked_at.is_none() && self.expires_at.is_none_or(|expiry| expiry > now)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApiTokenPrincipal {
    pub id: Id,
    pub scope: TokenScope,
    pub permissions: TokenPermissions,
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn lifetime_rejects_non_rfc3339_years() {
        let now = chrono::Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap();
        assert!(
            TokenLifetime::Seconds(6_000_000_000_000)
                .expiry(now)
                .is_err()
        );
        assert!(TokenLifetime::Seconds(3600).expiry(now).is_ok());
        assert!(TokenLifetime::Never.expiry(now).unwrap().is_none());
    }
}
