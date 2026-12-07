use rmcp::model::{Tool, ToolAnnotations};
use serde::Serialize;
use serde_json::{Map, Value, json};

use super::catalog::Operation;
use crate::domain::{ApiTokenPrincipal, Id, TokenMode, TokenPermission, TokenScope};
use crate::error::{Error, Result};

pub(super) const NAME: &str = "get_permissions";

pub(super) fn tool() -> Tool {
    let schema = Map::from_iter([
        ("type".into(), json!("object")),
        ("additionalProperties".into(), json!(false)),
    ]);
    Tool::new(
        NAME,
        "Describe the current token's access and operation conditions.",
        schema,
    )
    .with_annotations(ToolAnnotations::new().read_only(true))
}

pub(super) fn call(
    principal: ApiTokenPrincipal,
    operations: impl Iterator<Item = &'static Operation>,
    arguments: Map<String, Value>,
) -> Result<Value> {
    if !arguments.is_empty() {
        return Err(Error::validation("get_permissions takes no arguments"));
    }
    let (scope, scope_id) = match principal.scope {
        TokenScope::Instance => ("instance", None),
        TokenScope::Team(id) => ("team", Some(id)),
        TokenScope::Project(id) => ("project", Some(id)),
    };
    let operations = operations
        .map(|operation| OperationPermission {
            tool: operation.name,
            method: operation.method,
            path: format!("/api/v1{}", operation.path),
            conditions: operation.conditions(principal.scope).collect(),
        })
        .collect();
    Ok(serde_json::to_value(Permissions {
        scope,
        scope_id,
        mode: principal.permissions.mode(),
        permissions: principal.permissions.iter().collect(),
        operations,
    })?)
}

#[derive(Serialize)]
struct Permissions {
    scope: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    scope_id: Option<Id>,
    mode: TokenMode,
    permissions: Vec<TokenPermission>,
    operations: Vec<OperationPermission>,
}

#[derive(Serialize)]
struct OperationPermission {
    tool: &'static str,
    method: &'static str,
    path: String,
    conditions: Vec<&'static str>,
}
