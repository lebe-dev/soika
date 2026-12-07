//! Streamable HTTP transport for the public API tools.

mod catalog;
mod permissions;
mod read_tools;
mod tools;
mod write_tools;

use std::borrow::Cow;
use std::sync::Arc;

use axum::Router;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode, header, request::Parts, uri::Authority};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::Response;
use axum::routing::any;
use openidconnect::url::{Origin, Url};
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, Implementation, ListToolsResult,
    PaginatedRequestParams, ProtocolVersion, ServerCapabilities, ServerConfig,
};
use rmcp::service::RequestContext;
use rmcp::transport::streamable_http_server::session::never::NeverSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{ErrorData, RoleServer, ServerHandler};

use crate::api::{projects::json_error, public_v1};
use crate::domain::ApiTokenPrincipal;
use crate::state::AppState;

pub(crate) fn router(state: AppState) -> Router<AppState> {
    if !state.config.mcp_available() {
        return Router::new().route(
            "/mcp",
            any(|| async { json_error(StatusCode::NOT_FOUND, "MCP endpoint not found") }),
        );
    }

    let public_url = Url::parse(&state.config.base_url)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"));
    let public_origin = public_url.as_ref().map(Url::origin);
    let mut config = StreamableHttpServerConfig::default()
        .with_legacy_session_mode(false)
        .with_json_response(true);
    if let Some(host) = public_url.as_ref().and_then(Url::host_str) {
        config = config.with_allowed_hosts([host]);
    }

    let server = McpServer {
        state: state.clone(),
    };
    let service = StreamableHttpService::new(
        move || Ok(server.clone()),
        Arc::new(NeverSessionManager::default()),
        config,
    );
    Router::new()
        .route_service("/mcp", service)
        .layer(from_fn_with_state(state, public_v1::authenticate))
        .layer(from_fn_with_state(public_origin, verify_request_headers))
}

async fn verify_request_headers(
    State(public_origin): State<Option<Origin>>,
    request: Request,
    next: Next,
) -> Response {
    if request
        .headers()
        .get_all(header::HOST)
        .iter()
        .nth(1)
        .is_some()
    {
        return json_error(StatusCode::BAD_REQUEST, "multiple MCP Host headers");
    }
    if !origin_allowed(request.headers(), public_origin.as_ref()) {
        return json_error(StatusCode::FORBIDDEN, "invalid MCP request origin");
    }
    next.run(request).await
}

fn origin_allowed(headers: &HeaderMap, expected: Option<&Origin>) -> bool {
    let mut origins = headers.get_all(header::ORIGIN).iter();
    let Some(origin) = origins.next() else {
        return true;
    };
    if origins.next().is_some() {
        return false;
    }
    origin
        .to_str()
        .ok()
        .and_then(|raw| {
            let (_, authority) = raw.split_once("://")?;
            if authority.contains(['/', '?', '#', '@', '\\']) || authority.ends_with(':') {
                return None;
            }
            authority.parse::<Authority>().ok()?;
            Url::parse(raw).ok()
        })
        .is_some_and(|url| {
            let origin = url.origin();
            origin.is_tuple() && Some(&origin) == expected
        })
}

#[derive(Clone)]
struct McpServer {
    state: AppState,
}

impl ServerHandler for McpServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build()).with_server_info(
            Implementation::new("soika", env!("CARGO_PKG_VERSION"))
                .with_title(self.state.config.organization_name.clone()),
        )
    }

    fn supported_protocol_versions(&self) -> Cow<'static, [ProtocolVersion]> {
        Cow::Borrowed(&[
            ProtocolVersion::V_2025_03_26,
            ProtocolVersion::V_2025_06_18,
            ProtocolVersion::V_2025_11_25,
            ProtocolVersion::V_2026_07_28,
        ])
    }

    async fn list_tools(
        &self,
        request: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        if request.is_some_and(|params| params.cursor.is_some()) {
            return Err(ErrorData::invalid_params("invalid tools cursor", None));
        }
        Ok(tools::list(principal(&context)?))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        tools::call(&self.state, principal(&context)?, request).await
    }
}

fn principal(context: &RequestContext<RoleServer>) -> Result<ApiTokenPrincipal, ErrorData> {
    context
        .extensions
        .get::<Parts>()
        .and_then(|parts| parts.extensions.get::<ApiTokenPrincipal>())
        .copied()
        .ok_or_else(|| ErrorData::internal_error("authenticated API token required", None))
}
