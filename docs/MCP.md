# MCP reference

Soika exposes public API v1 operations as MCP tools at `/api/mcp`. See the
[operator guide](OPERATIONS.md#connect-an-mcp-client) for token and client setup.

## Permission discovery

`tools/list` returns the tools available for the token's scope and mode.
`get_permissions` is available to every active token and takes no arguments.
Its `structuredContent` has the following fields.

| Field | Value |
| --- | --- |
| `scope` | `instance`, `team`, or `project` |
| `scope_id` | The team or project UUID. Omitted for an instance token. |
| `mode` | `read_only` or `read_write` |
| `operations` | Permitted public API operations. Each entry has a `tool` name, HTTP `method`, v1 `path` template, and array of `conditions`. |

The list reflects token access. Each call checks the current target and its
parents, including project ownership. Writes also check deployment settings,
project availability, and protected privileges where applicable.
