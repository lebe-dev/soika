# Design

## Context

See the [proposal](proposal.md) for the use cases and the [public API specification](specs/public-api/spec.md) for the behavior contract.

The SPA uses session-authenticated routes. A project's owning team determines its membership. Projects and teams have independent management sources, and YAML synchronization runs at startup. Soika supports SQLite and PostgreSQL in the same single-binary deployment.

## Goals and boundaries

Give integrations a stable v1 contract and enforce authorization for every requested resource. Keep token management available through the existing session and CSRF protections. Keep project access team-based.

## Decisions

### Route and authorize requests

Mount a distinct public router under `/api/v1` before the SPA fallback. Gate public routes and the session-authenticated token endpoints on `PUBLIC_API_ENABLED`. Return an API 404 while disabled. Exclude the public router from the permissive ingestion CORS layer.

Use a dedicated token principal with a stable token ID, resource scope, and mode. The SPA continues to use its user principal. Reuse domain and repository operations with explicit authorization at each entry point. Resolve resource identifiers to stored IDs and authorize the issue's or event's actual project. Scope list queries before pagination. Resolve team ownership from current project data.

| Token scope | Public reads | Additional Read-Write operations |
| --- | --- | --- |
| Project | The project, its issues, and its events | Resolve, unresolve, or mute issues. Update the project name. |
| Team | The team, its membership, and its current project data | Project operations, project creation within the team, and Contributor membership changes. |
| Instance | Teams, project data, and a limited user directory | Team and project operations, team creation, and ordinary user provisioning. |

Use dedicated response fields for the public API. Include only directory fields needed for provisioning. Treat the table as an allowlist. Keep credential operations, project transfers, destructive resource deletion, and user or team role changes in the session UI.

### Protect administrative identities

Preserve the management-source checks and disabled-project guards used by the session API. Apply checks to every resource a write affects.

Make the Contributor add operation idempotent for an existing Contributor. Reject an existing Admin membership in the same write transaction. Protect effective instance Owner and Manager accounts, including addresses covered by `ADMIN_USERS`. Check YAML email grants before provisioning a user because a new account can acquire a team Admin grant indirectly. Use the existing identity normalization and onboarding rules. Keep privileged SSO grants tied to verified SSO login.

### Resolve the issuance policy

Use an API policy source of `ui` or `yaml`, independent of the project and team management sources. Use `PUBLIC_API_POLICY_SOURCE` to choose the source and default to `ui`. Store UI policy in the database. Load YAML policy from a `public_api` section in the deployment file, including when both resource types are UI-managed. Validate the YAML policy at startup and resolve team and project references against synchronized resources.

Use the instance policy as the upper limit for issuance. A team policy can restrict token issuance for the team and its projects. A project policy can restrict issuance for that project. Resolve role and resource access from current membership on issuance and rotation. Allow instance Owner and Manager users to issue instance tokens. Allow administrators with access to the scope to issue team and project tokens within policy. Allow Contributor Read Only issuance only after explicit delegation. A narrower policy cannot override an explicit restriction at a broader level.

Recheck the full issuance policy on rotation. Policy edits affect future issuance and rotation. Resource administrators can revoke tokens in scopes they manage regardless of issuance policy, and issuers can revoke their own tokens while they retain access to the scope. A token authenticates as its resource scope until expiry or revocation. Teams and projects use stable stored IDs as token targets. Deletion invalidates the related tokens and recreation receives new IDs.

### Issue and verify secrets

Generate a random public lookup identifier and a high-entropy secret on the server. Store the identifier and an Argon2id hash with a fresh random salt. Store token metadata, the issuing user ID, the scope, the mode, and the expiry separately from the credential. Parse the bearer value before lookup and verify one candidate hash. Bound verification concurrency to control the cost of password hashing on API traffic.

Use 7, 30, and 90 days as TTL presets. A custom TTL is a positive duration. Never stores no expiry. Keep the expiry on rotation so that rotating a secret does not extend its lifetime. Use an atomic conditional update for rotation and revocation to handle concurrent requests. Show the new secret after commit and send responses that contain secrets with `Cache-Control: no-store`. Keep credentials, hashes, and authorization headers out of logs and telemetry.

### Display configuration state

Expose the API availability and the policy source through session-authenticated settings metadata. Keep one **API Tokens** section on each relevant settings page. Use the existing page-level configuration notice and `data-managed-readonly` behavior for configuration-disabled controls. Keep pointer hit testing and reduced-motion support. Use the existing configuration-managed UI treatment for YAML-owned policy fields.

## Risks and trade-offs

- **Privilege changes during membership updates.** Enforce protection in the same write transaction as the membership change. Test concurrent role and membership operations against both database adapters.
- **Interrupted rotation.** A lost response can lose the only copy of the new secret. The old secret stays invalid. An authorized user can rotate again or issue a replacement.
- **Accidental credential logging.** Audit issuance, rotation, revocation, and public writes using token and resource IDs. Use regression tests to verify that credentials never appear in metadata or errors.

## Migration plan

Apply additive migrations for tokens and UI policy in both databases. Upgrading leaves the public API disabled. Enable the feature through deployment configuration once the desired policy is in place. To suspend public API access, disable the flag. The database retains the token records and expiry times.
