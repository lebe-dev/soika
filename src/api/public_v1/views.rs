use serde::Serialize;

use crate::domain::{
    Event, EventSummary, Id, Issue, IssueStatus, Project, Team, TeamRole, Timestamp, User,
};
use crate::ports::{DirectoryUser, MemberSummary};

#[derive(Serialize)]
pub(in crate::api) struct ProjectView {
    id: Id,
    team_id: Id,
    name: String,
    slug: String,
    disabled: bool,
    created_at: Timestamp,
    updated_at: Timestamp,
}

impl From<Project> for ProjectView {
    fn from(project: Project) -> Self {
        Self {
            id: project.id,
            team_id: project.team_id,
            name: project.name,
            slug: project.slug,
            disabled: project.orphaned_at.is_some(),
            created_at: project.created_at,
            updated_at: project.updated_at,
        }
    }
}

#[derive(Serialize)]
pub(in crate::api) struct TeamView {
    id: Id,
    name: String,
    created_at: Timestamp,
    updated_at: Timestamp,
}

impl From<Team> for TeamView {
    fn from(team: Team) -> Self {
        Self {
            id: team.id,
            name: team.name,
            created_at: team.created_at,
            updated_at: team.updated_at,
        }
    }
}

#[derive(Serialize)]
pub(in crate::api) struct MemberView {
    user_id: Id,
    display_name: String,
    role: TeamRole,
}

impl From<(User, TeamRole)> for MemberView {
    fn from((user, role): (User, TeamRole)) -> Self {
        Self {
            user_id: user.id,
            display_name: user.display_name,
            role,
        }
    }
}

impl From<MemberSummary> for MemberView {
    fn from(member: MemberSummary) -> Self {
        Self {
            user_id: member.user_id,
            display_name: member.display_name,
            role: member.role,
        }
    }
}

#[derive(Serialize)]
pub(in crate::api) struct UserView {
    id: Id,
    email: String,
    display_name: String,
}

impl From<User> for UserView {
    fn from(user: User) -> Self {
        Self {
            id: user.id,
            email: user.email,
            display_name: user.display_name,
        }
    }
}

impl From<DirectoryUser> for UserView {
    fn from(user: DirectoryUser) -> Self {
        Self {
            id: user.id,
            email: user.email,
            display_name: user.display_name,
        }
    }
}

#[derive(Serialize)]
pub(in crate::api) struct IssueView {
    id: Id,
    short_id: String,
    project_id: Id,
    title: String,
    culprit: Option<String>,
    level: Option<String>,
    environment: Option<String>,
    release: Option<String>,
    status: IssueStatus,
    muted_until: Option<Timestamp>,
    mute_threshold: Option<i64>,
    mute_window_seconds: Option<i64>,
    first_seen: Timestamp,
    last_seen: Timestamp,
    event_count: i64,
}

impl From<Issue> for IssueView {
    fn from(issue: Issue) -> Self {
        Self {
            id: issue.id,
            short_id: issue.short_id,
            project_id: issue.project_id,
            title: issue.title,
            culprit: issue.culprit,
            level: issue.level,
            environment: issue.environment,
            release: issue.release,
            status: issue.status,
            muted_until: issue.muted_until,
            mute_threshold: issue.mute_threshold,
            mute_window_seconds: issue.mute_window_seconds,
            first_seen: issue.first_seen,
            last_seen: issue.last_seen,
            event_count: issue.event_count,
        }
    }
}

#[derive(Serialize)]
pub(in crate::api) struct EventView {
    id: Id,
    event_id: String,
    issue_id: Id,
    project_id: Id,
    received_at: Timestamp,
}

impl From<EventSummary> for EventView {
    fn from(event: EventSummary) -> Self {
        Self {
            id: event.id,
            event_id: event.event_id,
            issue_id: event.issue_id,
            project_id: event.project_id,
            received_at: event.received_at,
        }
    }
}

#[derive(Serialize)]
pub(in crate::api) struct EventDetail {
    #[serde(flatten)]
    event: EventView,
    payload: serde_json::Value,
}

impl From<Event> for EventDetail {
    fn from(event: Event) -> Self {
        Self {
            event: EventView {
                id: event.id,
                event_id: event.event_id,
                issue_id: event.issue_id,
                project_id: event.project_id,
                received_at: event.received_at,
            },
            payload: event.payload,
        }
    }
}
