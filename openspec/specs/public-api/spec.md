# public-api Specification

## Purpose

Integrations use scoped tokens to read and triage issues or provision selected resources in Soika. Operators control token issuance and can disable the API for the whole instance.

## Requirements

### Requirement: Instance-wide public API switch
Soika SHALL default `PUBLIC_API_ENABLED` to `false`. While disabled, Soika SHALL return HTTP 404 for public API requests and token lifecycle endpoints. The switch SHALL preserve stored tokens and their original expiry times.

#### Scenario: Disabled API rejects an existing token
- **GIVEN** an active token exists
- **WHEN** `PUBLIC_API_ENABLED=false` and the client presents that token
- **THEN** the public API returns HTTP 404
- **AND** requests to list, issue, rotate, or revoke tokens through the UI backend also return HTTP 404

#### Scenario: The API is enabled again
- **WHEN** the API is enabled after a period of downtime
- **THEN** unexpired, unrevoked tokens are eligible for authentication
- **AND** tokens that expired while the API was disabled remain expired

### Requirement: Disabled state in token settings
Token settings SHALL remain visible to authorized users at instance, team, and project level while the public API is disabled. The UI SHALL display "The public API is disabled by configuration." and disable token controls. The notice SHALL omit the deployment flag name.

#### Scenario: Hover over a configuration-disabled admin control
- **WHEN** an authorized administrator hovers over a token control disabled by configuration
- **THEN** the page-level configuration notice is highlighted
- **AND** the highlight respects reduced-motion preferences

### Requirement: Bearer authentication for the versioned API
Soika SHALL expose the public API under `/api/v1` and require an API bearer token. Soika SHALL return HTTP 401 for a missing, invalid, expired, or revoked token when the API is enabled. Public API tokens SHALL authorize only public API operations.

#### Scenario: Session cookies are insufficient
- **WHEN** a client sends only a Soika session cookie to an enabled public API endpoint
- **THEN** Soika returns HTTP 401

#### Scenario: A bearer token is sent to an internal endpoint
- **WHEN** a client sends only a public API token to a session-authenticated internal endpoint
- **THEN** the internal endpoint rejects the request

### Requirement: Public API access follows token scope and permissions
Each token SHALL have one resource scope and an explicit set of operation permissions. A project token covers one project. A team token covers one team and its current projects. An instance token covers all teams and projects and the public user directory. Soika SHALL check the required permission and the actual resource scope on every request. For an in-scope request without the required permission, Soika SHALL return HTTP 403.

#### Scenario: An issue is outside the project scope
- **WHEN** a project token requests an issue or event belonging to another project by ID
- **THEN** Soika denies access
- **AND** collections omit records outside the token scope

#### Scenario: A project moves to a different team
- **WHEN** a project moves from team A to team B
- **THEN** a token scoped to team A loses access to that project
- **AND** a token scoped to team B gains access for its granted permissions

#### Scenario: A token with only read permissions requests a write
- **WHEN** a token with only read permissions requests a write operation within its scope
- **THEN** Soika returns HTTP 403 without applying the write

### Requirement: Permissions are selectable by operation
Soika SHALL offer separate read permissions for projects, issues, events, teams, team membership, and the user directory. Soika SHALL offer separate write permissions for resolving, unresolving, and muting issues, renaming and creating projects, adding and removing Contributors, creating teams, and creating ordinary users. Granting a permission SHALL grant only the documented operations that require it.

#### Scenario: A token has only triage permissions
- **GIVEN** a project token has only `issues:resolve`, `issues:unresolve`, and `issues:mute`
- **WHEN** the client calls those operations on issues in the enabled project
- **THEN** Soika permits those operations
- **AND** Soika returns HTTP 403 for an issue read or a project rename using that token

#### Scenario: A token has only resolve permission
- **GIVEN** a token has only `issues:resolve`
- **WHEN** the client tries to unresolve or mute an in-scope issue
- **THEN** Soika returns HTTP 403 without changing the issue

### Requirement: MCP enforces the same permissions as REST
When MCP is enabled, Soika SHALL use the token's scope and permissions for tool discovery and calls. Soika SHALL expose the token's granted permissions and applicable operation conditions through `get_permissions`.

#### Scenario: A token with only resolve permission uses MCP
- **WHEN** a client with only `issues:resolve` lists tools or inspects its permissions
- **THEN** the client sees the resolve tool and can inspect its grant with `get_permissions`
- **AND** a direct call to the mute tool is denied without changing the issue

### Requirement: Provisioning permissions are limited by scope
Project creation and Contributor membership changes SHALL require team or instance scope and the corresponding permission. Team and ordinary user creation SHALL require instance scope and the corresponding permission.

#### Scenario: A team provisions a project and adds a Contributor
- **WHEN** a team token with project creation and Contributor addition permissions performs those operations in its UI-managed team
- **THEN** Soika creates the project and grants the user Contributor membership in the team
- **AND** project access follows team membership

#### Scenario: A team token requests an instance operation
- **WHEN** a team token attempts to create a team or a user
- **THEN** Soika returns HTTP 403

### Requirement: Protected administrative roles and accounts
Public API user creation SHALL grant only the instance Member role. Public API membership writes SHALL grant or remove only Contributor membership. Public API writes SHALL preserve instance and team administrative privileges and SHALL reject changes to privileged accounts, credentials, or roles, including privileges granted by deployment configuration.

#### Scenario: A membership write targets a team administrator
- **WHEN** a token with the corresponding permission tries to add an existing team Admin as a Contributor or remove the Admin from the team
- **THEN** Soika rejects the write and preserves the Admin membership

#### Scenario: Creation would claim an administrative identity
- **WHEN** an instance token with user creation permission attempts to create an account whose email would grant Owner or team Admin privileges through configuration
- **THEN** Soika rejects the request without creating the account

### Requirement: Declarative ownership applies to public API writes
Public API writes SHALL honor the independent ownership rules for teams and projects. Soika SHALL reject changes to YAML-owned management fields and memberships and SHALL enforce the existing write restrictions for disabled projects.

#### Scenario: Projects use UI management and teams use YAML
- **WHEN** a team token with project creation and Contributor addition permissions creates a project in its YAML-managed team and tries to add a Contributor
- **THEN** Soika allows creation of the UI-managed project
- **AND** Soika rejects the membership change with HTTP 403

#### Scenario: A disabled project receives an issue write
- **WHEN** a token with `issues:resolve` attempts to resolve an issue in a disabled project
- **THEN** Soika returns HTTP 403 without resolving the issue

### Requirement: Issuance policies control which users can issue tokens
Soika SHALL support token issuance policies at instance, team, and project level through UI or YAML. The effective policy SHALL allow issuance only to eligible users with current access to the scope. A token with any write permission SHALL require policy approval for write-capable issuance. Contributors SHALL require explicit delegation to issue team or project tokens, and their grants SHALL contain only read permissions.

#### Scenario: A Contributor receives read-only issuance delegation
- **GIVEN** effective policy allows a Contributor to issue tokens with read permissions for the requested team or project
- **WHEN** the Contributor issues a token through the UI with a subset of the available read permissions
- **THEN** issuance succeeds for that scope with the selected read permissions

#### Scenario: A Contributor requests a write permission or instance access
- **WHEN** a Contributor requests any write permission or an instance token
- **THEN** Soika rejects issuance

### Requirement: Token settings expose explicit grants
Soika SHALL let eligible users select individual permissions at issuance and show the token's granted permissions in its metadata. Soika SHALL reject issuance requests with an empty grant or a permission that is unknown, outside the scope, or blocked by policy.

#### Scenario: Issuance requests an ineligible permission
- **WHEN** a user requests a project token with user creation permission
- **THEN** Soika rejects the request without issuing a token

#### Scenario: YAML owns a policy
- **WHEN** an authorized administrator views a YAML-owned issuance policy
- **THEN** the UI shows the effective policy and disables editing it
- **AND** the UI still allows token lifecycle actions permitted by policy

### Requirement: Server-generated secrets are disclosed once
The backend SHALL generate token secrets for both UI and YAML deployments. Deployment configuration SHALL accept issuance policies only. The backend SHALL persist a salted, strong hash of each secret. Soika SHALL reveal the secret only in the successful issuance or rotation response and SHALL keep it out of logs and subsequent responses.

#### Scenario: A client fetches token metadata after issuance
- **WHEN** a user reloads token settings after viewing the secret
- **THEN** Soika returns token metadata without the secret or its hash

#### Scenario: YAML supplies a token secret
- **WHEN** deployment configuration supplies a token secret
- **THEN** Soika rejects the configuration

### Requirement: Token lifetime, rotation, and revocation
The UI SHALL support TTL presets, a positive custom TTL, and Never. Soika SHALL reject expired tokens. An authorized user SHALL be able to revoke a token or confirm its rotation in the UI. Successful rotation SHALL replace the secret atomically and invalidate the old secret immediately.

#### Scenario: Rotation is confirmed
- **WHEN** an authorized user who can issue the token's scope and full permission set confirms rotation of an active token
- **THEN** Soika returns a new secret once, preserves the scope, permissions, and expiry, and rejects the old secret on subsequent requests

#### Scenario: Issuance policy now blocks a granted permission
- **WHEN** a user tries to rotate an active token with a permission the user can no longer issue
- **THEN** Soika rejects rotation and the original secret and grants remain valid until expiry or revocation

#### Scenario: A Never token is revoked
- **WHEN** an authorized user revokes a token with a Never lifetime
- **THEN** Soika rejects the token on subsequent requests

### Requirement: Existing tokens retain effective permissions
Soika SHALL preserve the credentials, scope, expiry, revocation state, and access of existing tokens when it converts their modes to explicit grants. A grant SHALL cover only the operations selected at issuance or assigned during conversion.

#### Scenario: Existing tokens continue after upgrade
- **WHEN** Soika upgrades tokens issued with Read Only and Read-Write modes
- **THEN** both tokens authenticate with their existing secrets and retain the operations their previous modes allowed in scope
- **AND** neither grant includes operations introduced after the conversion
