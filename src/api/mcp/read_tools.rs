use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Map, Value, json};

use super::catalog::ReadOperation;
use crate::api::public_v1::read_operations::{
    self, DEFAULT_LIMIT, IssueQuery, MAX_LIMIT, PageQuery,
};
use crate::domain::{ApiTokenPrincipal, Id};
use crate::error::{Error, Result};
use crate::state::AppState;

pub(super) fn input_schema(operation: ReadOperation) -> Map<String, Value> {
    use ReadOperation::*;

    let required: &[&str] = match operation {
        ListProjects | ListTeams | ListUsers => &[],
        GetProject | ListIssues => &["project_id"],
        GetIssue | ListEvents => &["project_id", "issue_id"],
        GetEvent => &["project_id", "issue_id", "event_id"],
        GetTeam | ListTeamMembers | ListTeamProjects => &["team_id"],
    };
    let mut properties: Map<_, _> = required
        .iter()
        .map(|field| {
            (
                field.to_string(),
                json!({"type": "string", "format": "uuid"}),
            )
        })
        .collect();

    if matches!(
        operation,
        ListProjects
            | ListIssues
            | ListEvents
            | ListTeams
            | ListTeamMembers
            | ListTeamProjects
            | ListUsers
    ) {
        properties.insert(
            "limit".into(),
            json!({"type": "integer", "minimum": 1, "maximum": MAX_LIMIT, "default": DEFAULT_LIMIT}),
        );
        properties.insert(
            "offset".into(),
            json!({"type": "integer", "minimum": 0, "default": 0}),
        );
    }

    if operation == ListIssues {
        for field in ["level", "environment", "release", "query"] {
            properties.insert(field.into(), json!({"type": "string"}));
        }
        properties.insert(
            "status".into(),
            json!({"type": "string", "enum": ["unresolved", "resolved", "muted"]}),
        );
        properties.insert(
            "sort".into(),
            json!({"type": "string", "enum": ["last_seen", "event_count"], "default": "last_seen"}),
        );
    }

    Map::from_iter([
        ("type".into(), json!("object")),
        ("properties".into(), Value::Object(properties)),
        ("required".into(), json!(required)),
    ])
}

#[derive(Deserialize)]
struct ProjectArgs {
    project_id: Id,
}

#[derive(Deserialize)]
struct ListIssuesArgs {
    project_id: Id,
    #[serde(flatten)]
    query: IssueQuery,
}

#[derive(Deserialize)]
struct IssueArgs {
    project_id: Id,
    issue_id: Id,
}

#[derive(Deserialize)]
struct ListEventsArgs {
    project_id: Id,
    issue_id: Id,
    #[serde(flatten)]
    query: PageQuery,
}

#[derive(Deserialize)]
struct EventArgs {
    project_id: Id,
    issue_id: Id,
    event_id: Id,
}

#[derive(Deserialize)]
struct TeamArgs {
    team_id: Id,
}

#[derive(Deserialize)]
struct TeamPageArgs {
    team_id: Id,
    #[serde(flatten)]
    query: PageQuery,
}

pub(super) async fn call(
    operation: ReadOperation,
    state: &AppState,
    principal: ApiTokenPrincipal,
    args: Map<String, Value>,
) -> Result<Value> {
    use ReadOperation::*;

    let args = Value::Object(args);
    match operation {
        ListProjects => encode(read_operations::projects(state, principal, decode(args)?).await?),
        GetProject => {
            let ProjectArgs { project_id } = decode(args)?;
            encode(read_operations::project(state, principal, project_id).await?)
        }
        ListIssues => {
            let ListIssuesArgs { project_id, query } = decode(args)?;
            encode(read_operations::issues(state, principal, project_id, query).await?)
        }
        GetIssue => {
            let IssueArgs {
                project_id,
                issue_id,
            } = decode(args)?;
            encode(read_operations::issue(state, principal, project_id, issue_id).await?)
        }
        ListEvents => {
            let ListEventsArgs {
                project_id,
                issue_id,
                query,
            } = decode(args)?;
            encode(read_operations::events(state, principal, project_id, issue_id, query).await?)
        }
        GetEvent => {
            let EventArgs {
                project_id,
                issue_id,
                event_id,
            } = decode(args)?;
            encode(read_operations::event(state, principal, project_id, issue_id, event_id).await?)
        }
        ListTeams => encode(read_operations::teams(state, principal, decode(args)?).await?),
        GetTeam => {
            let TeamArgs { team_id } = decode(args)?;
            encode(read_operations::team(state, principal, team_id).await?)
        }
        ListTeamMembers => {
            let TeamPageArgs { team_id, query } = decode(args)?;
            encode(read_operations::members(state, principal, team_id, query).await?)
        }
        ListTeamProjects => {
            let TeamPageArgs { team_id, query } = decode(args)?;
            encode(read_operations::team_projects(state, principal, team_id, query).await?)
        }
        ListUsers => encode(read_operations::users(state, principal, decode(args)?).await?),
    }
}

fn decode<T: DeserializeOwned>(arguments: Value) -> Result<T> {
    serde_json::from_value(arguments).map_err(|_| Error::validation("invalid tool arguments"))
}

fn encode(value: impl Serialize) -> Result<Value> {
    Ok(serde_json::to_value(value)?)
}
