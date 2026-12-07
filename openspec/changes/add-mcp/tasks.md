# Tasks

## 1. Transport and authentication

- [x] 1.1 Mount the Streamable HTTP endpoint and reuse public API token authentication. Test protocol discovery, the disabled endpoint, valid bearer tokens, missing or invalid credentials, session-only requests, expiry, revocation, rotation, and invalid origins.
- [x] 1.2 Document the supported MCP protocol revisions and client Bearer header setup in the operator guide. Verify the setup by connecting a supported client to a running Soika instance.

## 2. Public API operations

- [x] 2.1 Define the route-to-tool inventory against the complete `add-public-api` v1 contract. Share public API read operations between REST and MCP. Test that the same inputs and data produce the same public fields, filters, page boundaries, and scope decisions.
- [x] 2.2 After the v1 writes land, expose every write through the shared operations. Test matching authorization and side effects across REST and MCP. Cover Read Only tokens, project moves, YAML-managed resources, disabled projects, and protected privileges.
- [x] 2.3 Verify one-to-one coverage with a test that compares v1 operations with MCP tool registrations. Document the available tools and their matching v1 operations.

## 3. Tool and permission discovery

- [x] 3.1 Filter `tools/list` by token scope and mode. Add the structured `get_permissions` result and document its fields and conditions. Test all scope and mode combinations, the absence of credentials, and direct calls with insufficient access.

## 4. Integration verification

- [x] 4.1 Use one token through REST and MCP against the running binary. Verify a read and an authorized write, rotate the token, verify rejection of the old secret in both interfaces, and verify that disabling the API suspends both interfaces.
- [x] 4.2 Run the backend suite and lint with `just test-backend` and `just lint`. Run the public API repository integration tests against SQLite and PostgreSQL.

## 5. MCP deployment flag

- [x] 5.1 Add `MCP_ENABLED` with a default of `false`. Require both flags for `/api/mcp` and return HTTP 404 when either flag is false. Add `MCP_ENABLED=false` to `.env.example` and document both flags in the operator guide and architecture documentation. Extend the configuration and transport tests to cover the unset flag, an explicit `false`, a disabled public API, and both flags enabled. Verify public API v1 access with MCP disabled.
- [x] 5.2 Show the read-only MCP status in admin settings for every combination of deployment flags. Identify any disabled prerequisites. Test that the admin settings report MCP availability while public API routes are disabled and that the UI displays the status and reasons.
- [x] 5.3 Move the MCP card immediately below API Tokens in Service settings. When MCP is available, show the full endpoint URL derived from `BASE_URL` and explain how to connect using Streamable HTTP and an API token in the Bearer header. Verify the card order, displayed URL, and connection instructions. Verify that the card still shows each disabled prerequisite when MCP is unavailable.

## 6. API token issuance copy

- [x] 6.1 Update the shared API Tokens policy section with the heading, introduction, and per-rule descriptions from the design. Add English and Russian copy. Verify the instance, team, and project views, including read-only and inherited-block states. Check that the descriptions and effective statuses are visible and associated with their selects.
