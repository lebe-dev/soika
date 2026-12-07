use serde_json::{Map, Value, json};

use super::tools::{decode, encode, invalid_arguments};
use crate::api::public_v1::access::WriteOperation;
use crate::api::public_v1::writes;
use crate::domain::{ApiTokenPrincipal, Id};
use crate::error::Result;
use crate::ports::IssueTriage;
use crate::state::AppState;

pub(super) fn input_schema(operation: WriteOperation) -> Map<String, Value> {
    use WriteOperation::*;

    let required_ids: &[&str] = match operation {
        RenameProject => &["project_id"],
        ResolveIssue | UnresolveIssue | MuteIssue => &["project_id", "issue_id"],
        CreateProject => &["team_id"],
        AddContributor | RemoveContributor => &["team_id", "user_id"],
        CreateTeam | CreateUser => &[],
    };
    let mut required = required_ids.to_vec();
    let mut properties: Map<_, _> = required_ids
        .iter()
        .map(|id| (id.to_string(), json!({"type": "string", "format": "uuid"})))
        .collect();

    if matches!(operation, RenameProject | CreateTeam | CreateProject) {
        required.push("name");
        properties.insert("name".into(), json!({"type": "string"}));
    }
    if operation == CreateProject {
        properties.insert("slug".into(), json!({"type": ["string", "null"]}));
    }
    if operation == CreateUser {
        required.extend(["email", "display_name"]);
        properties.insert("email".into(), json!({"type": "string", "format": "email"}));
        properties.insert("display_name".into(), json!({"type": "string"}));
        properties.insert("password".into(), json!({"type": ["string", "null"]}));
    }
    if operation == MuteIssue {
        for name in ["duration_seconds", "events", "window_seconds"] {
            properties.insert(
                name.into(),
                json!({"type": ["integer", "null"], "minimum": 1}),
            );
        }
    }

    Map::from_iter([
        ("type".into(), json!("object")),
        ("properties".into(), Value::Object(properties)),
        ("required".into(), json!(required)),
        ("additionalProperties".into(), json!(false)),
    ])
}

pub(super) async fn call(
    operation: WriteOperation,
    state: &AppState,
    principal: ApiTokenPrincipal,
    mut args: Map<String, Value>,
) -> Result<Value> {
    use WriteOperation::*;

    match operation {
        RenameProject => {
            let project_id = take_id(&mut args, "project_id")?;
            encode(
                writes::rename_project_operation(
                    state,
                    principal,
                    project_id,
                    decode(Value::Object(args))?,
                )
                .await?,
            )
        }
        ResolveIssue | UnresolveIssue => {
            let project_id = take_id(&mut args, "project_id")?;
            let issue_id = take_id(&mut args, "issue_id")?;
            require_empty(&args)?;
            let change = if operation == ResolveIssue {
                IssueTriage::Resolve
            } else {
                IssueTriage::Unresolve
            };
            encode(writes::triage(state, principal, project_id, issue_id, change).await?)
        }
        MuteIssue => {
            let project_id = take_id(&mut args, "project_id")?;
            let issue_id = take_id(&mut args, "issue_id")?;
            encode(
                writes::mute_operation(
                    state,
                    principal,
                    project_id,
                    issue_id,
                    decode(Value::Object(args))?,
                )
                .await?,
            )
        }
        CreateTeam => encode(
            writes::create_team_operation(state, principal, decode(Value::Object(args))?).await?,
        ),
        CreateProject => {
            let team_id = take_id(&mut args, "team_id")?;
            encode(
                writes::create_project_operation(
                    state,
                    principal,
                    team_id,
                    decode(Value::Object(args))?,
                )
                .await?,
            )
        }
        AddContributor => {
            let team_id = take_id(&mut args, "team_id")?;
            encode(
                writes::add_contributor_operation(
                    state,
                    principal,
                    team_id,
                    decode(Value::Object(args))?,
                )
                .await?,
            )
        }
        RemoveContributor => {
            let team_id = take_id(&mut args, "team_id")?;
            let user_id = take_id(&mut args, "user_id")?;
            require_empty(&args)?;
            writes::remove_contributor_operation(state, principal, team_id, user_id).await?;
            Ok(json!({}))
        }
        CreateUser => encode(
            writes::create_user_operation(state, principal, decode(Value::Object(args))?).await?,
        ),
    }
}

fn take_id(args: &mut Map<String, Value>, name: &str) -> Result<Id> {
    let value = args.remove(name).ok_or_else(invalid_arguments)?;
    decode(value)
}

fn require_empty(args: &Map<String, Value>) -> Result<()> {
    if !args.is_empty() {
        return Err(invalid_arguments());
    }
    Ok(())
}
