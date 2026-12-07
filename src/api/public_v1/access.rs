use crate::domain::{ApiTokenPrincipal, TokenPermission, TokenScope};
use crate::error::{Error, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::api) enum ReadOperation {
    ListProjects,
    GetProject,
    ListIssues,
    GetIssue,
    ListEvents,
    GetEvent,
    ListTeams,
    GetTeam,
    ListTeamMembers,
    ListTeamProjects,
    ListUsers,
}

impl ReadOperation {
    pub(in crate::api) fn access(self) -> OperationAccess {
        let permission = match self {
            Self::ListProjects | Self::GetProject | Self::ListTeamProjects => {
                TokenPermission::ProjectsRead
            }
            Self::ListIssues | Self::GetIssue => TokenPermission::IssuesRead,
            Self::ListEvents | Self::GetEvent => TokenPermission::EventsRead,
            Self::ListTeams | Self::GetTeam => TokenPermission::TeamsRead,
            Self::ListTeamMembers => TokenPermission::TeamMembersRead,
            Self::ListUsers => TokenPermission::UsersRead,
        };
        OperationAccess {
            permission,
            requires_team_for_project_read: self == Self::ListTeamProjects,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::api) enum WriteOperation {
    RenameProject,
    ResolveIssue,
    UnresolveIssue,
    MuteIssue,
    CreateTeam,
    CreateProject,
    AddContributor,
    RemoveContributor,
    CreateUser,
}

impl WriteOperation {
    pub(in crate::api) fn access(self) -> OperationAccess {
        let permission = match self {
            Self::RenameProject => TokenPermission::ProjectsRename,
            Self::ResolveIssue => TokenPermission::IssuesResolve,
            Self::UnresolveIssue => TokenPermission::IssuesUnresolve,
            Self::MuteIssue => TokenPermission::IssuesMute,
            Self::CreateTeam => TokenPermission::TeamsCreate,
            Self::CreateProject => TokenPermission::ProjectsCreate,
            Self::AddContributor => TokenPermission::TeamMembersAdd,
            Self::RemoveContributor => TokenPermission::TeamMembersRemove,
            Self::CreateUser => TokenPermission::UsersCreate,
        };
        OperationAccess {
            permission,
            requires_team_for_project_read: false,
        }
    }
}

pub(in crate::api) struct OperationAccess {
    permission: TokenPermission,
    requires_team_for_project_read: bool,
}

impl OperationAccess {
    pub(in crate::api) fn permits(self, principal: ApiTokenPrincipal) -> bool {
        self.permission.supports_scope(principal.scope)
            && principal.permissions.contains(self.permission)
            && !(self.requires_team_for_project_read
                && matches!(principal.scope, TokenScope::Project(_)))
    }

    pub(super) fn require(self, principal: ApiTokenPrincipal) -> Result<()> {
        if !self.permits(principal) {
            return Err(Error::Forbidden(
                "token scope or permissions do not permit this operation".into(),
            ));
        }
        Ok(())
    }
}
