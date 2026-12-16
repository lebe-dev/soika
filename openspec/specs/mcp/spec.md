# mcp Specification

## Purpose

MCP clients can use Soika's public API operations and discover what their current API token permits.

## Requirements

### Requirement: MCP endpoint requires both deployment flags
Soika SHALL expose Streamable HTTP at `/api/mcp` when both `PUBLIC_API_ENABLED` and `MCP_ENABLED` are true. `MCP_ENABLED` SHALL default to `false`. If either flag is false, the endpoint SHALL return HTTP 404.

#### Scenario: MCP is disabled by default
- **GIVEN** `PUBLIC_API_ENABLED=true` and the client has an active API token
- **WHEN** the client requests `/api/mcp` with `MCP_ENABLED` unset
- **THEN** Soika returns HTTP 404
- **AND** the token can still access eligible public API v1 operations

#### Scenario: MCP is explicitly disabled
- **GIVEN** `PUBLIC_API_ENABLED=true` and the client has an active API token
- **WHEN** the client requests `/api/mcp` with `MCP_ENABLED=false`
- **THEN** Soika returns HTTP 404

#### Scenario: The public API is disabled
- **GIVEN** `MCP_ENABLED=true` and the client has an active API token
- **WHEN** the client requests `/api/mcp` with `PUBLIC_API_ENABLED=false`
- **THEN** Soika returns HTTP 404

#### Scenario: A client connects over HTTP
- **GIVEN** both deployment flags are true and the client has an active API token
- **WHEN** the client connects to `/api/mcp` over Streamable HTTP
- **THEN** the client can discover and call tools using the supported MCP protocol

### Requirement: Admin settings show MCP availability and connection details
Soika SHALL place the MCP card immediately after API Tokens in the instance admin's Service settings. Soika SHALL show the read-only status regardless of the public API flag and identify every disabled prerequisite. When MCP is available, the card SHALL show the full endpoint URL derived from the configured `BASE_URL`. It SHALL tell administrators to use Streamable HTTP and send an active API token from API Tokens in `Authorization: Bearer <token>` on each request.

#### Scenario: The public API is disabled while MCP is configured to run
- **GIVEN** `MCP_ENABLED=true` and `PUBLIC_API_ENABLED=false`
- **WHEN** an instance administrator opens Settings
- **THEN** the MCP status is visible and shows that the public API is disabled

#### Scenario: Both deployment flags are disabled
- **GIVEN** both deployment flags are false
- **WHEN** an instance administrator opens Settings
- **THEN** the MCP status shows that MCP and the public API are disabled

#### Scenario: Both deployment flags are enabled
- **GIVEN** both deployment flags are true
- **AND** `BASE_URL` is `https://errors.example.com`
- **WHEN** an instance administrator opens Settings
- **THEN** the MCP card appears immediately after API Tokens and shows that the endpoint is available
- **AND** the card shows `https://errors.example.com/api/mcp` as the endpoint URL
- **AND** the card tells the administrator to use Streamable HTTP and send `Authorization: Bearer <token>` with an active API token from API Tokens on each request

### Requirement: API token issuance settings explain each rule
The shared API Tokens settings SHALL explain that issuance rules apply when users issue or rotate tokens for the public API and MCP. The settings SHALL explain that a rule change leaves active tokens valid. Each rule SHALL have a visible description of who can issue which tokens and SHALL show the effective status. Descriptions and statuses SHALL be available in English and Russian and associated with the corresponding control when present.

#### Scenario: An administrator reviews instance rules
- **WHEN** an instance administrator opens API Tokens in Service settings
- **THEN** the administrator rows explain the difference between Read Only and Read-Write tokens
- **AND** the contributor row explains that teams and projects can grant Contributors permission to issue Read Only tokens and that an instance block takes precedence

#### Scenario: A user reviews rules for a team or project
- **WHEN** a user opens API Tokens for a team or project
- **THEN** the contributor row describes issuance for that team or project
- **AND** any inherited block remains visible alongside the description

### Requirement: Every MCP request uses an API bearer token
Soika SHALL authenticate each MCP request with the public API token in the `Authorization` header. Soika SHALL return HTTP 401 for a missing, invalid, expired, revoked, or superseded token on the enabled endpoint.

#### Scenario: A client sends only a session cookie
- **WHEN** a client requests an enabled MCP endpoint with a session cookie and without a bearer token
- **THEN** Soika returns HTTP 401

#### Scenario: A token is rotated after the client connects
- **WHEN** a previously connected client sends a request with the old token secret after rotation
- **THEN** Soika returns HTTP 401

### Requirement: MCP tools cover the public API v1
Soika SHALL provide a tool for every public API v1 operation. Each tool SHALL apply the matching operation's authorization, validation, filters, pagination, response fields, and side effects.

#### Scenario: A client reads an issue page
- **WHEN** a client lists issues through MCP and the public API with the same token, resource, filters, and page
- **THEN** the two interfaces return the same issue fields and pagination metadata for the same data

#### Scenario: A client requests a write blocked by public API rules
- **WHEN** a client uses MCP to request a write that the public API would deny because of resource ownership, a disabled project, or protected privileges
- **THEN** MCP reports the denial and leaves the target data unchanged

### Requirement: Tool discovery follows token scope and mode
Soika SHALL include only tools permitted by the current token's scope and mode in `tools/list`. Soika SHALL check access to the actual target at each `tools/call`, including calls made without discovery.

#### Scenario: A read-only project token discovers tools
- **WHEN** a client lists tools with a Read Only project token
- **THEN** the list contains the applicable project read tools and `get_permissions`
- **AND** the list omits write tools and tools that require team or instance scope

#### Scenario: A cached tool call follows a change in project ownership
- **GIVEN** a client uses a token scoped to team A and a project has moved to team B
- **WHEN** the client calls a project tool for that project
- **THEN** Soika denies the call without returning or changing the project data

### Requirement: Clients can inspect current token permissions
Soika SHALL expose `get_permissions` to any active API token. The tool SHALL take no arguments. Its structured result SHALL include `scope`, `mode`, the scoped resource ID for team or project tokens, and the permitted public API operations with applicable conditions.

#### Scenario: A read-write team token inspects its permissions
- **WHEN** a client calls `get_permissions` with a Read-Write team token
- **THEN** the result identifies the team and the token mode
- **AND** the result lists the permitted operations at the token level and describes conditions such as current team ownership and configuration-managed fields
- **AND** the result omits instance-only operations and credentials
