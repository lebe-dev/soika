# Design

## Context

See the [proposal](proposal.md) for the use cases and the [public API specification](specs/public-api/spec.md) for the behavior contract.

The SPA uses session-authenticated routes. A project's owning team determines its membership. Projects and teams have independent management sources, and YAML synchronization runs at startup. Soika supports SQLite and PostgreSQL in the same single-binary deployment.

## Goals and boundaries

Give integrations a stable v1 contract and enforce authorization for every requested resource. Keep token management available through the existing session and CSRF protections. Keep project access team-based.

## Decisions

### Route and authorize requests

Mount a distinct public router under `/api/v1` before the SPA fallback. Gate public routes and the session-authenticated token endpoints on `PUBLIC_API_ENABLED`. Return an API 404 while disabled. Exclude the public router from the permissive ingestion CORS layer.

Use a dedicated token principal with a stable token ID, resource scope, and a set of permission IDs. The SPA continues to use its user principal. Each public operation declares one required permission and a minimum scope. Apply those checks in the operations shared by REST and MCP. Resolve resource identifiers to stored IDs and authorize the issue's or event's actual project. Scope list queries before pagination. Resolve team ownership from current project data.

| Minimum scope | Permission | Operations |
| --- | --- | --- |
| Project | `projects:read` | List or get projects. Listing projects through a team route requires team scope or higher. |
| Project | `issues:read` | List or get issues. |
| Project | `events:read` | List event summaries or get an event payload. |
| Project | `issues:resolve` | Resolve an issue. |
| Project | `issues:unresolve` | Unresolve an issue. |
| Project | `issues:mute` | Mute an issue. |
| Project | `projects:rename` | Rename a project. |
| Team | `teams:read` | List or get teams. |
| Team | `team_members:read` | List team members. |
| Team | `projects:create` | Create a project within a team. |
| Team | `team_members:add` | Add a Contributor. |
| Team | `team_members:remove` | Remove a Contributor. |
| Instance | `users:read` | List users in the public directory. |
| Instance | `teams:create` | Create a team. |
| Instance | `users:create` | Create an ordinary user. |

Use the same operation requirements for MCP `tools/list`, `tools/call`, and `get_permissions`. Tool discovery and permission inspection use the token's scope and grants. Calls also check the target and the current resource state. Keep `get_permissions` available to every active token and return the exact grants and applicable operation conditions. Retain the existing MCP `mode` field as a derived summary for clients that read it. Derive `read_write` if any write permission is granted and `read_only` otherwise.

Use dedicated response fields for the public API. Include only directory fields needed for provisioning. Treat the table as an allowlist. Keep credential operations, project transfers, destructive resource deletion, and user or team role changes in the session UI.

### Protect administrative identities

Preserve the management-source checks and disabled-project guards used by the session API. Apply checks to every resource a write affects.

Make the Contributor add operation idempotent for an existing Contributor. Reject an existing Admin membership in the same write transaction. Protect effective instance Owner and Manager accounts, including addresses covered by `ADMIN_USERS`. Check YAML email grants before provisioning a user because a new account can acquire a team Admin grant indirectly. Use the existing identity normalization and onboarding rules. Keep privileged SSO grants tied to verified SSO login.

### Resolve the issuance policy

Use an API policy source of `ui` or `yaml`, independent of the project and team management sources. Use `PUBLIC_API_POLICY_SOURCE` to choose the source and default to `ui`. Store UI policy in the database. Load YAML policy from a `public_api` section in the deployment file, including when both resource types are UI-managed. Validate the YAML policy at startup and resolve team and project references against synchronized resources.

Use the instance policy as the upper limit for issuance. A team policy can restrict token issuance for the team and its projects. A project policy can restrict issuance for that project. Resolve role and resource access from current membership on issuance and rotation. Allow instance Owner and Manager users to issue instance tokens. Allow administrators with access to the scope to issue team and project tokens within policy. Apply the existing read-only issuance policy to grants containing only read permissions. Apply the existing write-capable issuance policy to any grant containing a write permission. Allow Contributors to issue only team or project tokens with read permissions after explicit delegation. A narrower policy cannot override an explicit restriction at a broader level.

Require a nonempty set of known permissions valid for the scope and effective policy at issuance. Recheck eligibility for the stored permissions on rotation and preserve the exact set. Policy edits affect future issuance and rotation. Resource administrators can revoke tokens in scopes they manage regardless of issuance policy, and issuers can revoke their own tokens while they retain access to the scope. A token authenticates with its stored scope and permissions until expiry or revocation. Teams and projects use stable stored IDs as token targets. Deletion invalidates the related tokens and recreation receives new IDs.

### Issue and verify secrets

Generate a random public lookup identifier and a high-entropy secret on the server. Store the identifier and an Argon2id hash with a fresh random salt. Store the token metadata, issuing user ID, scope, permission IDs, and expiry separately from the credential. Save permissions in the same transaction as issuance. Parse the bearer value before lookup and verify one candidate hash. Bound verification concurrency to control the cost of password hashing on API traffic.

Use 7, 30, and 90 days as TTL presets. A custom TTL is a positive duration. Never stores no expiry. Keep the expiry on rotation so that rotating a secret does not extend its lifetime. Use an atomic conditional update for rotation and revocation to handle concurrent requests. Show the new secret after commit and send responses that contain secrets with `Cache-Control: no-store`. Keep credentials, hashes, and authorization headers out of logs and telemetry.

### Display permissions and configuration state

Expose the permissions available for issuance through session-authenticated settings metadata. In each **API Tokens** section, group the selectable permissions by resource and show the granted permissions on existing tokens. Use the existing page-level configuration notice and `data-managed-readonly` behavior for configuration-disabled controls. Keep pointer hit testing and reduced-motion support. Use the existing configuration-managed UI treatment for YAML-owned policy fields.

## Risks and trade-offs

- **Privilege changes during membership updates.** Enforce protection in the same write transaction as the membership change. Test concurrent role and membership operations against both database adapters.
- **Interrupted rotation.** A lost response can lose the only copy of the new secret. The old secret stays invalid. An authorized user can rotate again or issue a replacement.
- **Accidental credential logging.** Audit issuance, rotation, revocation, and public writes using token and resource IDs. Use regression tests to verify that credentials never appear in metadata or errors.

## Migration plan

Add permission storage and backfill existing grants in SQLite and PostgreSQL. Map Read Only to the explicit read permissions for the stored scope. Map Read-Write to those reads plus the explicit write permissions for the scope. Use a fixed mapping of the operations available before conversion so a later route cannot expand existing grants. Preserve the lookup ID, secret hash, scope, expiry, and revocation state. Preserve the deployment's configured API availability and existing UI and YAML issuance policies.
