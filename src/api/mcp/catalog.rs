use crate::domain::{ApiTokenPrincipal, TokenMode, TokenScope};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum OperationId {
    Read(ReadOperation),
    Write(WriteOperation),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ReadOperation {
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WriteOperation {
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

#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum Scope {
    Project,
    Team,
    Instance,
}

pub(super) struct Operation {
    pub(super) id: OperationId,
    pub(super) name: &'static str,
    pub(super) method: &'static str,
    pub(super) path: &'static str,
    pub(super) description: &'static str,
    pub(super) conditions: &'static [&'static str],
    minimum_scope: Scope,
}

impl Operation {
    pub(super) fn permits(&self, principal: ApiTokenPrincipal) -> bool {
        let scope = match principal.scope {
            TokenScope::Project(_) => Scope::Project,
            TokenScope::Team(_) => Scope::Team,
            TokenScope::Instance => Scope::Instance,
        };
        scope >= self.minimum_scope
            && (matches!(self.id, OperationId::Read(_)) || principal.mode == TokenMode::ReadWrite)
    }
}

const CURRENT_PROJECT: &str =
    "Project tokens cover their project. Team tokens cover projects the team currently owns.";
const CURRENT_TEAM: &str = "Team tokens cover their team.";
const ISSUE_PARENT: &str = "The issue must belong to the requested project.";
const EVENT_PARENT: &str = "The event must belong to the requested project and issue.";
const ENABLED_PROJECT: &str = "The project must be enabled.";
const UI_PROJECTS: &str = "Project management must use the UI.";
const UI_TEAMS: &str = "Team management must use the UI.";
const CONTRIBUTORS: &str = "Instance administrators and team Admin memberships are protected.";

pub(super) const OPERATIONS: &[Operation] = &[
    Operation {
        id: OperationId::Read(ReadOperation::ListProjects),
        name: "list_projects",
        method: "GET",
        path: "/projects",
        description: "List projects in the token's scope.",
        conditions: &[CURRENT_PROJECT],
        minimum_scope: Scope::Project,
    },
    Operation {
        id: OperationId::Read(ReadOperation::GetProject),
        name: "get_project",
        method: "GET",
        path: "/projects/{project_id}",
        description: "Get a project by ID.",
        conditions: &[CURRENT_PROJECT],
        minimum_scope: Scope::Project,
    },
    Operation {
        id: OperationId::Read(ReadOperation::ListIssues),
        name: "list_issues",
        method: "GET",
        path: "/projects/{project_id}/issues",
        description: "List issues in a project with optional filters and sorting.",
        conditions: &[CURRENT_PROJECT],
        minimum_scope: Scope::Project,
    },
    Operation {
        id: OperationId::Read(ReadOperation::GetIssue),
        name: "get_issue",
        method: "GET",
        path: "/projects/{project_id}/issues/{issue_id}",
        description: "Get an issue by project and issue ID.",
        conditions: &[CURRENT_PROJECT, ISSUE_PARENT],
        minimum_scope: Scope::Project,
    },
    Operation {
        id: OperationId::Read(ReadOperation::ListEvents),
        name: "list_events",
        method: "GET",
        path: "/projects/{project_id}/issues/{issue_id}/events",
        description: "List event summaries for an issue.",
        conditions: &[CURRENT_PROJECT, ISSUE_PARENT],
        minimum_scope: Scope::Project,
    },
    Operation {
        id: OperationId::Read(ReadOperation::GetEvent),
        name: "get_event",
        method: "GET",
        path: "/projects/{project_id}/issues/{issue_id}/events/{event_id}",
        description: "Get an event and its payload by resource ID.",
        conditions: &[CURRENT_PROJECT, ISSUE_PARENT, EVENT_PARENT],
        minimum_scope: Scope::Project,
    },
    Operation {
        id: OperationId::Read(ReadOperation::ListTeams),
        name: "list_teams",
        method: "GET",
        path: "/teams",
        description: "List teams in the token's scope.",
        conditions: &[CURRENT_TEAM],
        minimum_scope: Scope::Team,
    },
    Operation {
        id: OperationId::Read(ReadOperation::GetTeam),
        name: "get_team",
        method: "GET",
        path: "/teams/{team_id}",
        description: "Get a team by ID.",
        conditions: &[CURRENT_TEAM],
        minimum_scope: Scope::Team,
    },
    Operation {
        id: OperationId::Read(ReadOperation::ListTeamMembers),
        name: "list_team_members",
        method: "GET",
        path: "/teams/{team_id}/members",
        description: "List the members of a team.",
        conditions: &[CURRENT_TEAM],
        minimum_scope: Scope::Team,
    },
    Operation {
        id: OperationId::Read(ReadOperation::ListTeamProjects),
        name: "list_team_projects",
        method: "GET",
        path: "/teams/{team_id}/projects",
        description: "List projects currently owned by a team.",
        conditions: &[CURRENT_TEAM],
        minimum_scope: Scope::Team,
    },
    Operation {
        id: OperationId::Read(ReadOperation::ListUsers),
        name: "list_users",
        method: "GET",
        path: "/users",
        description: "List users in the public directory.",
        conditions: &[],
        minimum_scope: Scope::Instance,
    },
    Operation {
        id: OperationId::Write(WriteOperation::RenameProject),
        name: "rename_project",
        method: "PATCH",
        path: "/projects/{project_id}",
        description: "Rename a project.",
        conditions: &[CURRENT_PROJECT, UI_PROJECTS, ENABLED_PROJECT],
        minimum_scope: Scope::Project,
    },
    Operation {
        id: OperationId::Write(WriteOperation::ResolveIssue),
        name: "resolve_issue",
        method: "POST",
        path: "/projects/{project_id}/issues/{issue_id}/resolve",
        description: "Resolve an issue and clear any mute.",
        conditions: &[CURRENT_PROJECT, ISSUE_PARENT, ENABLED_PROJECT],
        minimum_scope: Scope::Project,
    },
    Operation {
        id: OperationId::Write(WriteOperation::UnresolveIssue),
        name: "unresolve_issue",
        method: "POST",
        path: "/projects/{project_id}/issues/{issue_id}/unresolve",
        description: "Set an issue to unresolved and clear any mute.",
        conditions: &[CURRENT_PROJECT, ISSUE_PARENT, ENABLED_PROJECT],
        minimum_scope: Scope::Project,
    },
    Operation {
        id: OperationId::Write(WriteOperation::MuteIssue),
        name: "mute_issue",
        method: "POST",
        path: "/projects/{project_id}/issues/{issue_id}/mute",
        description: "Mute an issue indefinitely, for a duration, or until an event rate is reached.",
        conditions: &[CURRENT_PROJECT, ISSUE_PARENT, ENABLED_PROJECT],
        minimum_scope: Scope::Project,
    },
    Operation {
        id: OperationId::Write(WriteOperation::CreateTeam),
        name: "create_team",
        method: "POST",
        path: "/teams",
        description: "Create a team.",
        conditions: &[UI_TEAMS],
        minimum_scope: Scope::Instance,
    },
    Operation {
        id: OperationId::Write(WriteOperation::CreateProject),
        name: "create_project",
        method: "POST",
        path: "/teams/{team_id}/projects",
        description: "Create a project within a team.",
        conditions: &[CURRENT_TEAM, UI_PROJECTS],
        minimum_scope: Scope::Team,
    },
    Operation {
        id: OperationId::Write(WriteOperation::AddContributor),
        name: "add_contributor",
        method: "POST",
        path: "/teams/{team_id}/members",
        description: "Add an existing user to a team as a Contributor.",
        conditions: &[CURRENT_TEAM, UI_TEAMS, CONTRIBUTORS],
        minimum_scope: Scope::Team,
    },
    Operation {
        id: OperationId::Write(WriteOperation::RemoveContributor),
        name: "remove_contributor",
        method: "DELETE",
        path: "/teams/{team_id}/members/{user_id}",
        description: "Remove a Contributor from a team.",
        conditions: &[CURRENT_TEAM, UI_TEAMS, CONTRIBUTORS],
        minimum_scope: Scope::Team,
    },
    Operation {
        id: OperationId::Write(WriteOperation::CreateUser),
        name: "create_user",
        method: "POST",
        path: "/users",
        description: "Create an ordinary instance Member.",
        conditions: &[
            "The address must be eligible for provisioning and must not grant administrative privileges.",
        ],
        minimum_scope: Scope::Instance,
    },
];
