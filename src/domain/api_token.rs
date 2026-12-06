use chrono::TimeDelta;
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

impl TokenMode {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read_only",
            Self::ReadWrite => "read_write",
        }
    }

    pub(crate) fn parse(raw: &str) -> Option<Self> {
        match raw {
            "read_only" => Some(Self::ReadOnly),
            "read_write" => Some(Self::ReadWrite),
            _ => None,
        }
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
    pub mode: TokenMode,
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
    pub mode: TokenMode,
}
