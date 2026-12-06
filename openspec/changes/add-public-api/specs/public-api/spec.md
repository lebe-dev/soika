# Public API

## Purpose

Integrations use scoped tokens to read and triage issues or provision selected resources in Soika. Operators control token issuance and can disable the API for the whole instance.

## ADDED Requirements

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

### Requirement: Public API access follows token scope and mode
Each token SHALL have exactly one scope and one mode. A project token covers one project. A team token covers one team and its current projects. An instance token covers all teams and projects and the public user directory. Read Only SHALL permit only reads. Read-Write SHALL permit only the documented writes for its scope.

#### Scenario: An issue is outside the project scope
- **WHEN** a project token requests an issue or event belonging to another project by ID
- **THEN** Soika denies access
- **AND** collections omit records outside the token scope

#### Scenario: A project moves to a different team
- **WHEN** a project moves from team A to team B
- **THEN** a token scoped to team A loses access to that project
- **AND** a token scoped to team B gains access within its mode

#### Scenario: A Read Only client requests a write
- **WHEN** a Read Only token requests a write operation within its scope
- **THEN** Soika returns HTTP 403 without applying the write

### Requirement: Read-Write operations by scope
The public API SHALL expose issue triage and selected project settings writes to in-scope Read-Write tokens. Team and instance Read-Write tokens SHALL also support project creation and Contributor membership changes within scope. Only instance Read-Write tokens SHALL create teams and ordinary users.

#### Scenario: A team provisions a project and adds a Contributor
- **WHEN** a team Read-Write token creates a project in its team and adds an eligible user to the team in UI management mode
- **THEN** Soika creates the project and grants the user Contributor membership in the team
- **AND** project access follows team membership

#### Scenario: A team token requests an instance operation
- **WHEN** a team Read-Write token attempts to create a team or a user
- **THEN** Soika returns HTTP 403

### Requirement: Protected administrative roles and accounts
Public API user creation SHALL grant only the instance Member role. Public API membership writes SHALL grant or remove only Contributor membership. Public API writes SHALL preserve instance and team administrative privileges and SHALL reject changes to privileged accounts, credentials, or roles, including privileges granted by deployment configuration.

#### Scenario: A membership write targets a team administrator
- **WHEN** a Read-Write token tries to add an existing team Admin as a Contributor or remove the Admin from the team
- **THEN** Soika rejects the write and preserves the Admin membership

#### Scenario: Creation would claim an administrative identity
- **WHEN** an instance Read-Write token attempts to create an account whose email would grant Owner or team Admin privileges through configuration
- **THEN** Soika rejects the request without creating the account

### Requirement: Declarative ownership applies to public API writes
Public API writes SHALL honor the independent ownership rules for teams and projects. Soika SHALL reject changes to YAML-owned management fields and memberships and SHALL enforce the existing write restrictions for disabled projects.

#### Scenario: Projects use UI management and teams use YAML
- **WHEN** a team Read-Write token creates a project in its YAML-managed team and requests a membership change
- **THEN** Soika allows creation of the UI-managed project
- **AND** Soika rejects the membership change with HTTP 403

#### Scenario: A disabled project receives an issue write
- **WHEN** a Read-Write token attempts to resolve an issue in a disabled project
- **THEN** Soika returns HTTP 403 without resolving the issue

### Requirement: Issuance policies control which users can issue tokens
Soika SHALL support token issuance policies at instance, team, and project level through UI or YAML. Policies SHALL restrict issuance to eligible users with current access to the scope. By default, Contributors SHALL have no issuance rights. Explicit policy SHALL allow delegation of project or team Read Only issuance to Contributors.

#### Scenario: A Contributor receives Read Only delegation
- **GIVEN** effective policy allows a Contributor to issue Read Only tokens for the requested team or project
- **WHEN** the Contributor issues a token through the UI
- **THEN** issuance succeeds only for the authorized scope and Read Only mode

#### Scenario: A Contributor requests Read-Write or instance access
- **WHEN** a Contributor requests a Read-Write or instance token
- **THEN** Soika rejects issuance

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
- **WHEN** an authorized user who can issue the token's scope and mode confirms rotation of an active token
- **THEN** Soika returns a new secret once, preserves scope and mode, and rejects the old secret on subsequent requests

#### Scenario: A Never token is revoked
- **WHEN** an authorized user revokes a token with a Never lifetime
- **THEN** Soika rejects the token on subsequent requests
