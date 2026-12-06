use std::iter::once;

use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, ErrorData,
    ListToolsResult, Tool, ToolAnnotations,
};

use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;

use super::catalog::{OPERATIONS, Operation, OperationId};
use super::{permissions, read_tools, write_tools};
use crate::domain::{ApiTokenPrincipal, TokenScope};
use crate::error::{Error, Result as OperationResult};
use crate::state::AppState;

pub(super) fn list(principal: ApiTokenPrincipal) -> ListToolsResult {
    let tools = permitted_operations(principal)
        .map(|operation| tool(operation, principal.scope))
        .chain(once(permissions::tool()))
        .collect();
    ListToolsResult::with_all_items(tools)
}

fn permitted_operations(principal: ApiTokenPrincipal) -> impl Iterator<Item = &'static Operation> {
    OPERATIONS
        .iter()
        .filter(move |operation| operation.permits(principal))
}

fn tool(operation: &Operation, scope: TokenScope) -> Tool {
    let (schema, read_only) = match operation.id {
        OperationId::Read(read) => (read_tools::input_schema(read), true),
        OperationId::Write(write) => (write_tools::input_schema(write), false),
    };
    let description = format!(
        "{} Equivalent to {} /api/v1{}. {}",
        operation.description,
        operation.method,
        operation.path,
        operation.conditions(scope).collect::<Vec<_>>().join(" ")
    );
    Tool::new(operation.name, description.trim_end().to_owned(), schema)
        .with_annotations(ToolAnnotations::new().read_only(read_only))
}

pub(super) async fn call(
    state: &AppState,
    principal: ApiTokenPrincipal,
    request: CallToolRequestParams,
) -> Result<CallToolResponse, ErrorData> {
    let args = request.arguments.unwrap_or_default();
    if request.name == permissions::NAME {
        return Ok(tool_result(permissions::call(
            principal,
            permitted_operations(principal),
            args,
        )));
    }
    let Some(operation) = OPERATIONS
        .iter()
        .find(|operation| operation.name == request.name)
    else {
        return Err(unknown_tool());
    };
    let result = if operation.permits(principal) {
        match operation.id {
            OperationId::Read(read) => read_tools::call(read, state, principal, args).await,
            OperationId::Write(write) => write_tools::call(write, state, principal, args).await,
        }
    } else {
        Err(Error::Forbidden(
            "token scope or permissions do not permit this operation".into(),
        ))
    };
    Ok(tool_result(result))
}

fn tool_result(result: OperationResult<Value>) -> CallToolResponse {
    match result {
        Ok(value) => CallToolResult::structured(value).into(),
        Err(error) => CallToolResult::error(vec![ContentBlock::text(safe_message(error))]).into(),
    }
}

fn unknown_tool() -> ErrorData {
    ErrorData::invalid_params("unknown tool", None)
}

fn safe_message(error: Error) -> String {
    match error {
        Error::Validation(_) | Error::NotFound(_) | Error::Forbidden(_) | Error::Conflict(_) => {
            error.to_string()
        }
        Error::RateLimited => "API hashing is busy. Retry the request.".into(),
        Error::DbBusy { .. } => {
            tracing::warn!(%error, "MCP operation failed: database is busy");
            "database is busy".into()
        }
        _ => {
            tracing::error!(%error, "MCP operation failed");
            "internal server error".into()
        }
    }
}

pub(super) fn decode<T: DeserializeOwned>(arguments: Value) -> OperationResult<T> {
    serde_json::from_value(arguments).map_err(|_| invalid_arguments())
}

pub(super) fn invalid_arguments() -> Error {
    Error::validation("invalid tool arguments")
}

pub(super) fn encode(value: impl Serialize) -> OperationResult<Value> {
    Ok(serde_json::to_value(value)?)
}
