# Public API architecture

The `/api/v1` router reserves the public API path before ingestion and SPA
routing. It checks `PUBLIC_API_ENABLED` and authenticates a bearer token for
each request. Token management uses session authentication and CSRF protection
through the embedded UI. Ingestion keeps its separate DSN authentication and
CORS rules.

Successful bearer authentication yields a token ID, a scope, and permission IDs.
Each operation checks its required permission and scope before accessing a
resource. A team scope follows current project ownership. The public handlers verify the
relationship between the project, issue, and event before returning a nested
resource. The database applies scope filters before selecting a page. Directory
and membership pages select only the fields in the response. Event lists select
metadata, and event details return the captured payload.

The MCP endpoint at `/api/mcp` also requires `MCP_ENABLED`. It shares bearer
authentication middleware, principals, and operations with `/api/v1`. See the
[MCP architecture](mcp.md) for its transport, catalog, and permission discovery.

Renaming and triage recheck ownership and availability under a PostgreSQL row
lock or a SQLite write lock. Contributor writes check the stored instance role
and team membership in the same transaction as the change. Public API
provisioning creates Members and rejects emails in `ADMIN_USERS`. When YAML
manages teams, the creation transaction checks for team Admin grants.
Deployment settings independently control project ownership and team ownership.

The token service uses repository ports with SQLite and PostgreSQL adapters.
Both backends record the scope, permissions, issuer, expiry, revision, and salted
Argon2id secret hash. The service authenticates by random lookup ID. It bounds
queued and concurrent hashing, and rechecks expiry and revision after
verification. Rotation checks the stored grants against the current issuance
policy. It updates the hash and revision atomically and preserves the permissions
and expiry. Revocation removes the stored hash, and resource deletion removes its
scoped tokens.

The instance, team, and project issuance rules constrain creation and rotation.
UI-managed rules live in the database. YAML-managed rules resolve resource
names and slugs at startup. Disabling the API preserves token records and their
expiry times.

See the [operator guide](../OPERATIONS.md#public-api-deployment) for deployment
options and the [public API v1 reference](../PUBLIC-API.md) for route contracts.
