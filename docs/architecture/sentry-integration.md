# Sentry integration

Soika integrates with Sentry in both directions. It accepts events from
Sentry-compatible SDKs, and it can report its own errors to a Sentry or
Sentry-compatible instance. See the [Android guide](../ANDROID.md) for SDK
setup and the [operator guide](../OPERATIONS.md#error-reporting-sentry) for
self-reporting configuration.

## Inbound event ingestion

### Endpoints and DSN

Each project has a DSN of the form:

```text
https://<public_key>@<host>/<project_id>
```

The DSN is built from `BASE_URL` and the project's public key. It carries no
secret that grants API access; possession only allows sending events to that
project.

SDKs post to one of two routes:

| Route | Wire format |
| --- | --- |
| `POST /api/{project_id}/envelope/` | Newline-delimited Sentry envelope |
| `POST /api/{project_id}/store/` | Legacy bare JSON event |

The path `{project_id}` is advisory. The DSN key is authoritative, so a mismatch
is logged at debug level and the event is still accepted.

The public key is read from the first available source: the `X-Sentry-Auth`
header (`Sentry sentry_version=7, sentry_key=...`), the `sentry_key` query
parameter, then the `X-Sentry-Key` header. The raw key is never logged.

### Request handling

- The body may be gzip, deflate, or zlib compressed. `Content-Encoding` is
  honored; without it, the leading magic bytes are sniffed.
- The wire body is bounded by the default axum request body limit. Inflated
  bodies are capped at 20 MiB, because a small compressed stream can expand
  enormously.
- Browser SDKs post cross-origin, so only the ingestion routes carry a CORS
  layer that allows any origin and the `POST` and `OPTIONS` methods.
- An envelope is parsed item by item. Only `type=event` items are processed;
  transactions, sessions, attachments, and other item types are acknowledged
  and discarded. A malformed event payload is also acknowledged and discarded
  so the SDK does not retry it.
- An accepted request answers `200` with `{ "id": "<event_id>" }`. The id is the
  first accepted event, then the envelope header id, then a generated UUID.

Failures use a small set of statuses:

| Status | Meaning |
| --- | --- |
| `400` | Malformed envelope or payload |
| `401` | Missing or unknown DSN key |
| `403` | Project is read-only because its team was deleted |
| `413` | Decompressed body exceeds the cap |
| `429` with `Retry-After` | Per-project rate limit or a busy database |
| `500` | Genuine processing fault |

The per-project rate limiter is an in-memory fixed-window counter (300 events
per 60 seconds by default). A busy SQLite writer also answers `429`, because
Sentry SDKs hold and resend on that status instead of dropping the event.

### Processing pipeline

The handler runs the same pipeline for both wire formats:

1. Resolve the project from the DSN and check the read-only and rate-limit
   gates.
2. Enrich the payload from the request. Client IP, browser and OS parsed from
   `User-Agent`, `Referer`, `Accept-Language`, and `REMOTE_ADDR` fill fields the
   SDK cannot know. Enrichment is additive and never overwrites an SDK value,
   except for the Sentry `{{auto}}` IP sentinel.
3. Deobfuscate Android frames when the event references an uploaded ProGuard
   mapping.
4. Normalize the event and compute its fingerprint.
5. Deduplicate the event ID within the project, upsert the issue, reopening it on
   a regression, insert the event, and update counters. Duplicate requests are
   accepted without another occurrence, count, or schedule state change while
   the original event remains stored. Retention or deletion permits the ID to
   be accepted again.
6. Decide whether a notification is due and deliver it asynchronously.

The stored event keeps the received payload, including the enrichment and any
deobfuscation. Normalization affects only grouping and the issue title.

### Grouping

A custom SDK `fingerprint` overrides the default. Any `{{ default }}` entry
expands to the default grouping material, so a lone placeholder reproduces the
default fingerprint exactly. The default material is the exception type plus
the normalized signatures of in-app frames, falling back to all frames when none
are marked in-app, and finally to the message or exception value.

Normalization strips line numbers, columns, addresses, query strings,
cache-busting hashes, Rust monomorphization suffixes, and anonymous-closure
noise. Message text replaces integers, UUIDs, and random identifiers with typed
placeholders (`<int>`, `<uuid>`, `<id>`). The fingerprint is a stable 64-bit
FNV-1a hash rendered as hex, so it stays identical across builds and platforms.

### Notifications after ingestion

A new fingerprint produces a new-issue notification; an event on a resolved
issue produces a regression notification. A daily issue mute schedule suppresses
firing notifications while retaining occurrences and counts. A stored occurrence
in the window arms a pending recurrence; the first eligible new occurrence after
the window atomically claims it and uses the regression dispatch. The schedule
uses an explicit IANA time zone and server receipt time. A schedule edit or
delete invalidates pending state and concurrent claims use the saved version.

Project, issue and event tag mutes still apply before a pending recurrence is
claimed. Email opt-out and channel configuration apply to delivery. The channels
are email, project webhook, and Alertmanager. Alertmanager reconciliation closes
tracked alerts while the window is active; a boundary alone does not create a
new alert. Delivery runs asynchronously and can be lost if the process stops
after a pending recurrence is claimed.

## Android mapping uploads

The Android Gradle plugin and `sentry-cli` use separate build-time endpoints
under `/api/0`:

| Route | Purpose |
| --- | --- |
| `POST /api/0/projects/{org}/{project}/files/dsyms/` | Legacy multipart ZIP upload |
| `GET /api/0/organizations/{org}/chunk-upload/` | Chunk upload options |
| `POST /api/0/organizations/{org}/chunk-upload/` | Upload one chunk |
| `POST /api/0/projects/{org}/{project}/files/difs/assemble/` | Assemble chunks into a mapping |

These routes authenticate with `Authorization: Bearer <session token>`, which
the handler treats as the session cookie. The caller must be an instance manager
or the Admin of the owning team. `{org}` is the team short ID and `{project}` is
the project slug. Bodies are capped at 32 MiB.

Chunks are stored by SHA-1 key through the debug file repository. Assembly
verifies the SHA-1 checksum, ProGuard mapping validity, and UTF-8 encoding, then
stores the mapping under its UUID for the project.

At ingest time, `debug_meta.images` entries of type `proguard` select the mapping
by UUID. The handler remaps exception types and stack frames in exception
values, the top-level stacktrace, and thread stacktraces. A missing mapping
leaves the event unchanged.

## Outbound self-reporting

Soika can report its own backend and frontend errors to a Sentry or
Sentry-compatible instance. The feature is disabled by default and enabled by a
single DSN shared by both halves:

```sh
SENTRY_DSN=https://<key>@sentry.example.com/<project>
SENTRY_ENVIRONMENT=production
```

The backend client is initialized before the first log line, and its guard lives
for the whole process. A `tracing` layer turns `error!` events into Sentry
events and lower levels into breadcrumbs. Panics are captured by the SDK hook.
The release build uses `panic = "abort"`, so panic delivery is best effort;
`tracing::error!` events are reliable. The `tower-http` generic 5xx log line is
demoted to a breadcrumb because the real cause is logged by the API error
boundary. Stack traces are not attached to message events, since a stripped
release binary cannot symbolize the async poll stack. Transport uses rustls.

Failed Alertmanager deliveries also produce backend error events, with a
redacted diagnosis that omits the endpoint URL, credentials, and response body.
The DSN itself is redacted from `Debug` output and is never logged.

The frontend DSN is not embedded in public assets. It is returned only to an
authenticated session through the bootstrap `GET /auth/config` response (and
the equivalent authenticated client config endpoint), and the browser SDK
initializes after sign-in. Errors on the login and setup pages are therefore not
captured. Performance tracing is disabled on both halves; only errors are sent.
