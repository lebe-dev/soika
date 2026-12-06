# Developer guide

This guide covers the minimum needed to work on soika. The project is a Rust
workspace with a SvelteKit frontend; `just` is the task runner and yarn manages
frontend dependencies.

## Local setup

Install the Rust toolchain from `rust-toolchain.toml`, `just`, Node.js >=22.17, and yarn.
Copy `.env.example` to `.env` and set a local `SECRET_KEY`. The Justfile loads
`.env` automatically.

Useful commands:

```sh
just run             # backend on the configured BIND_ADDR
just run-frontend    # frontend dev server on port 4200
just init-env        # seed the local database with demo data
just build           # build the Rust workspace
just dist            # build frontend assets embedded in the binary
```

The frontend embeds the current short Git commit alongside the version in the
admin page. The image build recipes pass it as the `GIT_COMMIT` Docker build
argument; direct Docker builds can supply the same argument. Builds without Git
metadata or this argument omit the hash.

The backend defaults to `sqlite://soika.db`. On first run, open `/setup` to
create the initial Owner account. For the frontend-only dev server, configure
its API proxy in `frontend/vite.config.ts` as needed for your local backend.
Set `BASE_URL` to the browser origin (including the Vite port when accessed directly), because browser writes are checked against it. Configuration variables and their defaults are documented in `.env.example`.

## Project structure

- `src/domain/` contains data types and rules without IO.
- `src/ports/` defines repository and service traits.
- `src/adapters/` implements those traits; repositories exist once per
  database backend, in `src/adapters/sqlite/` and `src/adapters/postgres/`.
- `src/db.rs` picks the backend from `DATABASE_URL`, opens the pool and holds
  the migrators.
- `src/api/` contains the session-authenticated JSON API.
- `src/ingest/` handles Sentry-compatible event ingestion.
- `src/auth/`, `src/grouping/`, `src/mail.rs`, `src/notify.rs`, and
  `src/scheduler.rs` contain feature logic.
- `frontend/` is the SvelteKit SPA. Its static build is written to `web/dist`
  and embedded by `src/web.rs`.
- `migrations/sqlite/` and `migrations/postgres/` contain the schema
  migrations of each backend.

`AppState` in `src/state.rs` is wired in `soika::build_state`. When adding a
repository-backed feature, add its port, both adapters (SQLite and PostgreSQL),
the state field, the wiring for both backends, and contract tests in
`tests/repositories/`.
`src/router.rs` is the single source of route wiring. Keep cookie-authenticated
API CORS separate from the permissive DSN-authenticated ingestion routes.

System, Sentry, public API, and MCP architecture are described in
[docs/architecture](docs/architecture/README.md).

## Database changes

The backends, data model, migrations and write-concurrency rules are described
in [Database architecture](docs/DATABASE.md).

Every schema change is a new numbered SQL file in **both** `migrations/sqlite/`
and `migrations/postgres/`; never edit a migration that has already been
applied. The histories are numbered independently (PostgreSQL starts from one
consolidated schema). `soika::MIGRATOR` (SQLite) and `soika::PG_MIGRATOR`
(PostgreSQL) run at startup. PostgreSQL uses native types: `UUID` ids,
`TIMESTAMPTZ` timestamps, `BOOLEAN` flags, `BIGINT` counters.

SQLite has one writer. Every adapter write transaction must use
`begin_write(&db)` from `src/adapters/sqlite/write.rs`, which starts
`BEGIN IMMEDIATE`; do not use deferred `db.begin()`. Wrap one transaction or
one statement in `retry_write(&policy, "operation", || ...)`. Keep retries
self-contained so a retry cannot repeat already-committed work. Bulk deletes
must use bounded batches so retention does not hold the write lock for too
long. See existing issue and event repositories for examples.

PostgreSQL runs writers concurrently under `READ COMMITTED`, so a
read-then-write must not rely on a database-wide lock: decide "insert or
update" with `INSERT … ON CONFLICT`, lock rows you are about to change with
`SELECT … FOR UPDATE`, and keep using `retry_write` (shared from
`src/adapters/retry.rs`) — deadlocks and serialization failures count as busy.
`TIMESTAMPTZ` keeps microseconds, so PostgreSQL adapters truncate timestamps
before writing them (`ts` / `now` in `src/adapters/postgres/convert.rs`).

## Change conventions

- Keep dependencies pointed inward: domain rules depend on ports, and adapters
  implement ports.
- Prefer early returns and named exports. The library uses `soika::Error` /
  `soika::Result`; the binary uses `anyhow`.
- Update the relevant document when user-facing or operator behavior changes.
- After frontend changes, run `just dist` before building or releasing the
  binary so it embeds the current SPA.
- Before pushing, run `just lint` and `just lint-frontend` as relevant. The
  repository may not be consistently rustfmt-clean; `just lint` is the backend
  gate.

Integration tests build their database through `tests/common`: an in-memory
SQLite database by default, or PostgreSQL when `SOIKA_TEST_DB=postgres` (what
`just test-postgres` sets). The PostgreSQL run starts one shared
`postgres:15-alpine` container through testcontainers and creates a fresh
database per test. Repository behaviour is covered once, backend-neutrally,
in `tests/repositories/`.

Common checks:

```sh
just test-backend              # all backend tests (SQLite)
just test-backend <name>       # focused backend test
just test-postgres [name]      # backend tests on PostgreSQL 15 (Docker)
just test                      # everything: SQLite, frontend, PostgreSQL
just test-frontend             # all frontend tests
just lint                      # backend lint (also formats)
just lint-frontend             # Prettier and Svelte checks
```

SvelteKit 3 configuration lives in `frontend/sveltekit.config.js`, passed to
`sveltekit(...)` in `frontend/vite.config.ts`. After dependency installation,
`yarn run check` synchronizes generated types. The frontend uses a Yarn resolution
to `frontend/vendor/deepmerge`: the upstream 4.3.1 build dependency is locally
patched for CVE-2026-93753. Keep the patch and its prototype-poisoning regression
test until an upstream fix can replace it; see [the audit](docs/SECURITY_AUDIT.md).

The production SPA loads all route code and styles in a single JS/CSS bundle
at startup. This increases the first download but avoids route chunk requests
during navigation. Fingerprinted assets use an immutable browser cache; the
HTML shell is revalidated to pick up deployments. Link data and code preloading
are disabled globally, so hovering or touching a link does not make requests.
Shared session, dashboard and settings data come from `/api/config` once per
page load and refresh after explicit invalidation (for example, after a mutation
or sign-in). Detail pages and filters fetch their data when opened or changed.
Keep resource details out of the bootstrap so startup cost does not grow with
the number of events, issues or team members. The Vite dev server still serves
individual modules; use `just dist` to check production request counts.

SonarQube analysis runs with `just sonar-scan`; it regenerates both coverage
reports before scanning; backend coverage combines SQLite and PostgreSQL
test runs and requires Docker. The scanner also mounts Git metadata read-only so
linked worktrees can be analyzed. Helm charts (`helm-chart/**`) are excluded from
SonarQube and checked separately with `just test-chart`. Frontend test helpers
under `frontend/src/test/` are classified as test code.

Configuration synchronization shares its SQL workflow in
`src/adapters/config_sync.rs`. The SQLite and PostgreSQL modules supply only
database representations, bind placeholders and transaction locking; keep
SQLite's `BEGIN IMMEDIATE` and PostgreSQL's transaction advisory lock intact.
