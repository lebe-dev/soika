# System overview

Soika is one binary: a Rust library with all application logic and a small
binary that loads configuration, opens the database, and serves axum. The
SvelteKit frontend is built ahead of time and embedded into the binary, so a
deployment needs no separate web server or worker process.

## Layers

Dependencies point inward. Handlers and transports depend on ports; adapters
implement them.

- `domain/` holds pure data types and rules: users and teams, projects, issues,
  events, stacktraces, settings, API tokens, and the YAML configuration model.
- `ports/` defines repository traits (`UserRepository`, `IssueRepository`,
  `EventRepository`, `ApiTokenRepository`, ...) and service traits (`Mailer`,
  `Clock`, `OidcProvider`, `AlertmanagerClient`, `ConfigSync`).
- `adapters/` implements the ports: `sqlite/` and `postgres/` repositories, the
  SMTP-or-noop mailer, the system clock, the HTTP Alertmanager client, and the
  SQL issuance policy store.
- `api/` is the session-authenticated JSON API consumed by the SPA. It also
  contains the bearer-authenticated public v1 API and the MCP endpoint.
- `ingest/` accepts Sentry envelopes and legacy store payloads.
- `grouping/` normalizes stacktraces, computes fingerprints, and runs the
  persistence tail of ingestion.
- `auth/` covers sessions, password login, OIDC and GitHub OAuth, invites,
  passkeys, CSRF, and login lockout.
- `mail/`, `notify/`, `alertmanager/`, and `scheduler/` handle outbound email,
  webhooks, and Alertmanager alerts, plus retention and alert refresh.

`src/router.rs` is the only place routes are wired.

## Application state

`AppState` (`src/state.rs`) holds one `Arc<dyn ...Repository>` per repository
port, the resolved `Config`, the mailer, templates, the clock, the ingest rate
limiter, the login guard, and optional OIDC and WebAuthn objects. It is cheap to
clone, so every handler receives its own copy.

`soika::build_state` wires the adapters for the selected database backend. The
write policy is passed only to the repositories on the ingest and retention
paths. Adding a port requires four steps: define the trait in `ports/`,
implement it for SQLite and PostgreSQL, add the field to `AppState`, and wire it
in `build_state`.

## Startup and shutdown

`src/main.rs` performs startup in this order:

1. Load `Config` from the environment.
2. Initialize Sentry before the first log line, then initialize `tracing`.
3. Detect the database backend from `DATABASE_URL`, open the pool, run
   migrations, and backfill missing short IDs on SQLite.
4. Run OIDC discovery when SSO is enabled, so a bad issuer fails startup.
5. Build `AppState`.
6. Synchronize the YAML configuration file, when that file is the management
   source.
7. Start the background scheduler and the HTTP server.

The server shuts down on Ctrl-C or SIGTERM. The scheduler task is aborted after
axum stops.

## Routing

All routes except `/auth/*`, `/healthz`, and the SPA fallback live under `/api`.
This keeps the root namespace free for client-side routes.

| Prefix | Purpose | Authentication |
| --- | --- | --- |
| `/auth/*` | Login, setup, OIDC, passkeys, session bootstrap | Session or signed flow cookies |
| `/api/*` | SPA JSON API | Session cookie plus CSRF |
| `/api/{project_id}/envelope/`, `/api/{project_id}/store/` | Sentry ingestion | DSN public key |
| `/api/0/...` | Android mapping upload | Session token as Bearer |
| `/api/public-api/*` | Token and issuance policy management | Session cookie plus CSRF |
| `/api/v1/*` | Public API, when enabled | Bearer token |
| `/api/mcp` | MCP endpoint, when enabled | Bearer token |
| `/healthz` | Liveness | None |

Ingestion routes carry a permissive CORS layer because browser SDKs post
cross-origin. Authentication is by DSN key, not origin. The cookie API and the
public API do not use wildcard CORS.

Every response receives security headers: `nosniff`, `DENY` framing, and a
`no-referrer` policy. Private paths also receive `cache-control: private,
no-store`. A tracing layer opens one span per request with a generated
`request_id`, the method, and the matched route template. Raw paths are not
logged because invite and client URLs can contain credentials.

The SPA fallback serves embedded assets and returns `index.html` for unknown
paths, so a direct hit on a client route loads the application.

## Persistence

`src/db.rs` selects SQLite or PostgreSQL from the `DATABASE_URL` scheme. Both
drivers are always compiled in. Migrations live in `migrations/sqlite` and
`migrations/postgres`; applied files are never edited.

SQLite uses one writer. Every adapter write starts with `begin_write` (an
immediate transaction) and runs inside `retry_write` with a bounded budget.
Bulk deletes use batches so a retention sweep cannot starve ingestion. An
exhausted retry budget returns `429` on ingestion so SDKs resend, and `503` on
the JSON API.

## Background work

The scheduler is a detached tokio task. It runs retention sweeps on the
`RETENTION_CRON` schedule and refreshes Alertmanager state every ten seconds.
Retention prunes events by count and by age per project; issue counters are
preserved.

Notifications are not sent from the scheduler. The ingest handler spawns them
after the event is stored, behind a concurrency limit, so a slow SMTP session or
webhook cannot delay the SDK response.

## Configuration

Environment variables are documented in `.env.example` and `docs/OPERATIONS.md`.
An optional YAML file can manage projects, teams, notifications, and public API
issuance policy. `config_sync` resolves it at startup, and YAML-managed values
are read-only in the UI. The frontend learns which values are managed through
the authenticated bootstrap response.
