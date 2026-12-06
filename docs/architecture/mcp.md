# MCP architecture

Soika exposes its public API v1 operations as MCP tools. The endpoint lives in
the same axum server and binary as the rest of the application. See
[MCP reference](../MCP.md) for the tool list and client setup, and
[operator guide](../OPERATIONS.md#connect-an-mcp-client) for tokens.

## Transport and lifecycle

`/api/mcp` is mounted before the SPA fallback and outside the session-cookie
and ingestion CORS layers. It uses the MCP Streamable HTTP transport with JSON
responses. Sessions are not kept: every request is handled independently, so a
client needs no session ID. The server advertises these protocol revisions:
`2025-03-26`, `2025-06-18`, `2025-11-25`, and `2026-07-28`.

`/api/mcp` requires both `MCP_ENABLED` and `PUBLIC_API_ENABLED`. `MCP_ENABLED`
defaults to `false`. If either flag is off, the route returns HTTP 404 before
authenticating the request. The admin settings response reports the effective
MCP availability and both flag values even when the public API is disabled.

When enabled, `/api/mcp` and `/api/v1` share bearer authentication middleware.

- The token is read from a single `Authorization: Bearer` header.
- `state.public_api_tokens.authenticate` resolves it to an
  `ApiTokenPrincipal` with scope and mode, rechecking expiry and revision.
- The middleware removes the `Authorization` and `Cookie` headers before the
  request reaches the tool layer and inserts the principal into the request
  extensions.
- Missing, invalid, expired, or revoked credentials answer `401`.

The streamable transport accepts only the host from `BASE_URL`. A request with
more than one `Host` header is rejected with `400`. When an `Origin` header is
present, it must be a single HTTP or HTTPS origin equal to `BASE_URL`, otherwise
the request is rejected with `403`. Requests without `Origin` are allowed for
non-browser clients.

## Tool catalog

`src/api/mcp/catalog.rs` is the source of truth. Each operation has a stable
tool name, an HTTP method and v1 path, a description, minimum scope, and a list
of conditions. Two operation sets exist:

- reads map to the shared public v1 read operations;
- writes map to the shared public v1 write operations.

`tools/list` returns every operation permitted by the token plus
`get_permissions`. Reads are available in both modes. Writes require
`read_write`. A minimum scope is also required:

| Scope | Available operations |
| --- | --- |
| Project | Project reads and issue triage, project rename |
| Team | Team, member, and project reads, plus project and membership writes |
| Instance | Every read and write, including team creation and user provisioning |

The list is static per token. A supplied cursor is rejected with JSON-RPC error
`-32602` because the catalog fits in one response.

## Shared operations

REST handlers and MCP tools do not duplicate business logic. The v1 read and
write operations live in `src/api/public_v1/read_operations.rs` and
`src/api/public_v1/writes.rs`. REST handlers decode HTTP extraction into typed
input; MCP tools decode named arguments into the same input. Both encode the
same response fields. No call loops back over HTTP.

Tool input schemas use the path and body field names of the corresponding v1
operation, with `additionalProperties: false`. Unknown argument names and
missing required fields are rejected as invalid arguments. Successful results
return the public response fields in `structuredContent`. A `remove_contributor`
call returns `{}`, matching HTTP 204. Expected operation failures become tool
results with `isError: true` and a safe message; unexpected faults are logged
and reported as an internal server error.

Authorization is not decided by the catalog alone. Each call checks the current
target and its parents, including project ownership, team membership, disabled
projects, YAML-managed resources, and protected privileges. A tool list fetched
earlier can therefore return a permission error at call time.

## Permission discovery

`get_permissions` is available to every active token and takes no arguments.
It returns `structuredContent` with:

| Field | Value |
| --- | --- |
| `scope` | `instance`, `team`, or `project` |
| `scope_id` | Team or project UUID; omitted for an instance token |
| `mode` | `read_only` or `read_write` |
| `operations` | Permitted operations, each with `tool`, `method`, `path`, and `conditions` |

Conditions describe checks that still apply at call time, such as the current
project or team, an issue parent check, or a protected privilege. The same
scope and mode rules drive `tools/list` and the permission report.

## Testing

Integration tests check that every public v1 operation has a matching MCP tool,
that scope and mode filtering matches the public API, and that authorization and
side effects agree across both interfaces. The transport tests cover protocol
discovery, disabled and missing authentication, token expiry and revocation,
and invalid `Host` and `Origin` headers.
