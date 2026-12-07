use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::tools::{decode, encode, invalid_arguments};
use crate::api::public_v1::access::ReadOperation;
use crate::api::public_v1::read_operations::{
    self, DEFAULT_LIMIT, IssueQuery, MAX_LIMIT, PageQuery,
};
use crate::domain::{ApiTokenPrincipal, Id};
use crate::error::Result;
use crate::state::AppState;

pub(super) fn input_schema(operation: ReadOperation) -> Map<String, Value> {
    Map::from_iter([
        ("type".into(), json!("object")),
        (
            "properties".into(),
            Value::Object(argument_properties(operation)),
        ),
        ("required".into(), json!(required_ids(operation))),
        ("additionalProperties".into(), json!(false)),
    ])
}

fn required_ids(operation: ReadOperation) -> &'static [&'static str] {
    use ReadOperation::*;

    match operation {
        ListProjects | ListTeams | ListUsers => &[],
        GetProject | ListIssues => &["project_id"],
        GetIssue | ListEvents => &["project_id", "issue_id"],
        GetEvent => &["project_id", "issue_id", "event_id"],
        GetTeam | ListTeamMembers | ListTeamProjects => &["team_id"],
    }
}

fn argument_properties(operation: ReadOperation) -> Map<String, Value> {
    use ReadOperation::*;

    let mut properties: Map<_, _> = required_ids(operation)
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
            json!({"type": ["integer", "null"], "minimum": 1, "maximum": MAX_LIMIT, "default": DEFAULT_LIMIT}),
        );
        properties.insert(
            "offset".into(),
            json!({"type": ["integer", "null"], "minimum": 0, "default": 0}),
        );
    }

    if operation == ListIssues {
        for field in ["level", "environment", "release", "query"] {
            properties.insert(field.into(), json!({"type": ["string", "null"]}));
        }
        properties.insert(
            "status".into(),
            json!({"type": ["string", "null"], "enum": ["unresolved", "resolved", "muted", null]}),
        );
        properties.insert(
            "sort".into(),
            json!({"type": "string", "enum": ["last_seen", "event_count"], "default": "last_seen"}),
        );
    }

    properties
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

    if !args.is_empty() {
        let properties = argument_properties(operation);
        if args.keys().any(|name| !properties.contains_key(name)) {
            return Err(invalid_arguments());
        }
    }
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
