# Design

## Context

The public API router authenticates bearer tokens through the public API token service. REST handlers combine Axum request handling with resource checks and repository calls. The `add-public-api` change defines the v1 operations and their access rules. The [MCP specification](specs/mcp/spec.md) defines observable MCP behavior.

## Goals and boundaries

Keep MCP in the existing Axum server and binary. Reuse the public API's token store and operation rules across SQLite and PostgreSQL. The endpoint uses existing tokens through a client-configured Bearer header. Token lifecycle stays in the session-authenticated settings UI.

## Decisions

### Use one endpoint on the existing router

Mount `/api/mcp` before the SPA fallback. Keep it outside the session-cookie and ingestion CORS layers. Check both deployment flags before authenticating the request. Reuse public API bearer authentication to resolve the same token principal on each request. Validate the HTTP Origin when present against the configured public origin.

Use Streamable HTTP with JSON responses for ordinary tool calls. The operations require neither server-initiated updates nor a separate process. Choose the protocol revisions supported by the Rust SDK and verify compatibility with a client that accepts a configured Bearer header. Document the verified client setup and supported revisions. [Streamable HTTP](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports) · [Bearer header configuration](https://ruby.sdk.modelcontextprotocol.io/client/authorization/)

### Share operations across the two interfaces

Extract public API operations where the Axum handlers currently mix HTTP extraction and operation logic. Pass typed inputs and the authenticated token principal to the shared operation. REST and MCP decode arguments and encode responses for their own transports. Direct calls to shared operations avoid forwarding bearer credentials or making an HTTP request back into Soika.

Keep tool discovery and permission descriptions tied to the same operation definitions. Use stable tool names and explicit argument schemas. Preserve public response fields and collection limits. Translate expected operation failures into MCP tool errors with safe messages. Keep transport authentication failures as HTTP responses.

### Describe token permissions separately from target checks

Return the token scope, mode, and scoped resource ID in `get_permissions`. List public API operations eligible under the token's scope and mode and describe conditions that still apply. The public API checks current project ownership, deployment management, disabled project state, and protected identities when it executes an operation. Those conditions can change between discovery and a call.

Use the same scope and mode rules for `tools/list` and `get_permissions`. Include `get_permissions` in discovery for every valid token. Apply current resource checks to direct calls and calls from stale tool lists.

### Explain who can issue API tokens

In the shared API Tokens panel, title the policy section **API token issuance**. Introduce it with "These rules control who can issue or rotate tokens for the public API and MCP. Active tokens keep working when the rules change."

| Setting | Scope | Description |
| --- | --- | --- |
| Read Only tokens for administrators | All | Choose whether administrators can issue tokens that let integrations view data. |
| Read-Write tokens for administrators | All | Choose whether administrators can issue tokens that let integrations view data and make changes, such as updating issue status. |
| Read Only tokens for contributors | Instance | Choose whether teams and projects can let contributors issue Read Only tokens. Blocking this here blocks it for all teams and projects. |
| Read Only tokens for contributors | Team | Choose whether contributors can issue Read Only tokens for this team. |
| Read Only tokens for contributors | Project | Choose whether contributors can issue Read Only tokens for this project. |

Show the description under the label and keep the effective status visible. Include both the description and the status in `aria-describedby` when a select is present. Keep the text visible in read-only views and preserve the existing managed-configuration banner behavior. Use matching terms in the English and Russian token issuance controls.

## Risks and trade-offs

- REST and MCP can diverge as v1 grows. Maintain an explicit route-to-tool inventory and test that each v1 operation has an MCP tool.
- A tool catalog can become stale after discovery. Reauthenticate each request and check the target again when the tool runs.
- Some MCP clients expect OAuth discovery for protected HTTP endpoints. Verify and document a setup with a client-configured API token.

## Deployment

Set `PUBLIC_API_ENABLED=true` and `MCP_ENABLED=true` and restart Soika to enable MCP. `MCP_ENABLED` defaults to `false` and controls `/api/mcp` only. Disabling `PUBLIC_API_ENABLED` suspends both interfaces. Both flags preserve existing tokens and their expiry. The change requires no database migration.

The admin settings report MCP availability from the same deployment settings as the endpoint. Keep the status visible when either flag is off. Show which prerequisites the deployment configuration disables.

Place the MCP card immediately after API Tokens in the instance admin's Service settings. When MCP is available, display the absolute `/api/mcp` endpoint URL using the configured `BASE_URL`. Tell administrators to select Streamable HTTP and send `Authorization: Bearer <token>` with an active API token from API Tokens on each request.
