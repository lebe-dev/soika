# MCP reference

Soika exposes public API v1 operations as MCP tools at `/api/mcp`. See the
[operator guide](OPERATIONS.md#connect-an-mcp-client) for token and client setup.

## Permission discovery

`tools/list` returns the tools available for the token's scope and permissions.
It returns the full catalog in one response. A supplied cursor returns
JSON-RPC error `-32602` (Invalid params).
`get_permissions` is available to every active token and takes no arguments.
Its `structuredContent` has the following fields.

| Field | Value |
| --- | --- |
| `scope` | `instance`, `team`, or `project` |
| `scope_id` | The team or project UUID. Omitted for an instance token. |
| `mode` | Summary of the grant. `read_write` means at least one write permission is present. `read_only` means the grant contains only read permissions. |
| `permissions` | Permission IDs granted to the token, such as `issues:resolve`. |
| `operations` | Permitted public API operations. Each entry has a `tool` name, HTTP `method`, v1 `path` template, and array of `conditions`. |

The list reflects token access. Each call checks the current target and its
parents, including project ownership. Writes also check deployment settings,
project availability, and protected privileges where applicable.

## Public API tools

Pass path parameters, query fields, and request body fields as named tool
arguments. Tools reject argument names absent from their input schemas.
Use the v1 reference for field values, defaults, and responses.
[Public API v1 reference](PUBLIC-API.md)

| Tool | Public API method and path |
| --- | --- |
| `list_projects` | `GET /api/v1/projects` |
| `get_project` | `GET /api/v1/projects/{project_id}` |
| `list_issues` | `GET /api/v1/projects/{project_id}/issues` |
| `get_issue` | `GET /api/v1/projects/{project_id}/issues/{issue_id}` |
| `list_events` | `GET /api/v1/projects/{project_id}/issues/{issue_id}/events` |
| `get_event` | `GET /api/v1/projects/{project_id}/issues/{issue_id}/events/{event_id}` |
| `list_teams` | `GET /api/v1/teams` |
| `get_team` | `GET /api/v1/teams/{team_id}` |
| `list_team_members` | `GET /api/v1/teams/{team_id}/members` |
| `list_team_projects` | `GET /api/v1/teams/{team_id}/projects` |
| `list_users` | `GET /api/v1/users` |
| `rename_project` | `PATCH /api/v1/projects/{project_id}` |
| `resolve_issue` | `POST /api/v1/projects/{project_id}/issues/{issue_id}/resolve` |
| `unresolve_issue` | `POST /api/v1/projects/{project_id}/issues/{issue_id}/unresolve` |
| `mute_issue` | `POST /api/v1/projects/{project_id}/issues/{issue_id}/mute` |
| `create_team` | `POST /api/v1/teams` |
| `create_project` | `POST /api/v1/teams/{team_id}/projects` |
| `add_contributor` | `POST /api/v1/teams/{team_id}/members` |
| `remove_contributor` | `DELETE /api/v1/teams/{team_id}/members/{user_id}` |
| `create_user` | `POST /api/v1/users` |

Tool results include the public response fields in `structuredContent`.
A successful `remove_contributor` returns `{}`, corresponding to HTTP 204.
Operation failures appear in tool results with `isError: true`.
