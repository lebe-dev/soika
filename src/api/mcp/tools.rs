use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, ErrorData,
    ListToolsResult, Tool, ToolAnnotations,
};

use super::catalog::{OPERATIONS, Operation, OperationId};
use super::read_tools;
use crate::domain::ApiTokenPrincipal;
use crate::error::Error;
use crate::state::AppState;

pub(super) fn list(principal: ApiTokenPrincipal) -> ListToolsResult {
    let tools = OPERATIONS
        .iter()
        .filter(|operation| operation.permits(principal))
        .filter_map(tool)
        .collect();
    ListToolsResult::with_all_items(tools)
}

fn tool(operation: &Operation) -> Option<Tool> {
    let OperationId::Read(read) = operation.id else {
        return None;
    };
    let description = format!(
        "{} Equivalent to {} /api/v1{}. {}",
        operation.description,
        operation.method,
        operation.path,
        operation.conditions.join(" ")
    );
    Some(
        Tool::new(
            operation.name,
            description.trim_end().to_owned(),
            read_tools::input_schema(read),
        )
        .with_annotations(ToolAnnotations::new().read_only(true)),
    )
}

pub(super) async fn call(
    state: &AppState,
    principal: ApiTokenPrincipal,
    request: CallToolRequestParams,
) -> Result<CallToolResponse, ErrorData> {
    let Some(operation) = OPERATIONS
        .iter()
        .find(|operation| operation.name == request.name)
    else {
        return Err(unknown_tool());
    };
    let OperationId::Read(read) = operation.id else {
        return Err(unknown_tool());
    };
    let result = if operation.permits(principal) {
        read_tools::call(
            read,
            state,
            principal,
            request.arguments.unwrap_or_default(),
        )
        .await
    } else {
        Err(Error::Forbidden(
            "token scope does not permit this operation".into(),
        ))
    };
    Ok(match result {
        Ok(value) => CallToolResult::structured(value).into(),
        Err(error) => CallToolResult::error(vec![ContentBlock::text(safe_message(error))]).into(),
    })
}

fn unknown_tool() -> ErrorData {
    ErrorData::invalid_params("unknown tool", None)
}

fn safe_message(error: Error) -> String {
    match error {
        Error::Validation(_) | Error::NotFound(_) | Error::Forbidden(_) | Error::Conflict(_) => {
            error.to_string()
        }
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
