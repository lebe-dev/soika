# Proposal

## Why

Soika needs a supported API for integrations that read and triage issues or provision teams, projects, and users. Operators need to limit each integration to the resources and operations it requires.

## What Changes

- Add a versioned public API with bearer tokens scoped to one project, one team, or the instance. Choose the permissions for each token at issuance. Each issue action has its own permission, so a triage token can resolve, unresolve, or mute issues without granting reads or provisioning.
- Allow selected provisioning operations while protecting privileged accounts and team administrators. Enforce the existing UI and YAML ownership rules on public API writes.
- Add token issuance, rotation, and revocation in the UI. Show each secret once and support preset, custom, and unlimited lifetimes.
- Support issuance policies at the instance, team, and project levels through the applicable UI or YAML configuration.
- Add `PUBLIC_API_ENABLED`, disabled by default. Show a visible configuration notice in token settings when the API is disabled.

## Capabilities

### New Capabilities

- `public-api` defines token authorization, provisioning limits, issuance policies, the token lifecycle, and deployment controls.

### Modified Capabilities

## Impact

The change affects backend routing and authorization, configuration loading, token persistence for SQLite and PostgreSQL, and the embedded frontend. MCP uses the same permissions for tool discovery and calls. Existing tokens retain their effective access. Operator documentation covers deployment and issuance policy. Public API documentation covers the v1 operations, token scopes, and required permissions.
