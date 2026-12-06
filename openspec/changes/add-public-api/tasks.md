# Tasks

## 1. Deployment controls and issuance policy

- [x] 1.1 Add the instance feature flag and policy source to deployment configuration. Verify the default disabled state, independent policy source selection, and rejection of invalid YAML policies and supplied secrets. Document the options and YAML policy examples in the operator guide and existing configuration examples.
- [x] 1.2 Add persisted UI policy and YAML policy resolution at instance, team, and project levels. Verify administrator eligibility, default Contributor denial, explicit Read Only delegation, and restrictions inherited from broader policy.

## 2. Token persistence and lifecycle

- [x] 2.1 Add token persistence for SQLite and PostgreSQL. Verify salted secret hashing, TTL and Never expiry behavior, invalidation when a scope is deleted, and atomic rotation under concurrent requests.
- [x] 2.2 Add session-authenticated token endpoints and protect them with the feature flag and CSRF checks. Verify issuance policy, metadata access, one-time disclosure, confirmation on rotation, revocation, and HTTP 404 for lifecycle operations while disabled. Document token lifetime and recovery after a lost secret.

## 3. Public API v1

- [x] 3.1 Add the bearer-authenticated router and read operations. Verify the feature flag, rejected session-only requests, expired and revoked tokens, filtered pagination, nested issue and event access, and team ownership changes.
- [x] 3.2 Add the allowed triage, project, team, provisioning, and Contributor membership operations. Verify mode and scope checks, all four project and team management source combinations, disabled projects, privileged account protection, and concurrent Admin membership protection. Document and verify the v1 routes, request fields, response fields, and errors.

## 4. Token settings UI

- [x] 4.1 Add token settings at instance, team, and project level. Verify the permitted scope and mode, TTL presets and custom input, one-time secret display, rotation confirmation, and revocation.
- [x] 4.2 Show effective issuance policy and deployment availability. Verify YAML-locked policy controls and disabled token controls, including the configuration notice, hover highlight, and reduced-motion behavior.

## 5. Integration verification

- [ ] 5.1 Verify the embedded UI can issue, use, rotate, and revoke a token against the running service. Disable and re-enable the API with an existing token and verify the disabled notice, HTTP 404, and original expiry. Run the backend and frontend tests and lint, then build the embedded frontend.
