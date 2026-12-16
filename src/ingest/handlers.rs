//! Sentry-compatible ingestion HTTP handlers (envelope + legacy store).
//!
//! Pipeline: auth → decode → parse → normalize → fingerprint → upsert issue →
//! insert event → counters → notify.

use std::borrow::Cow;
use std::io::Read;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use tracing::Instrument;
use uuid::Uuid;

use super::enrich::{RequestMeta, enrich};
use super::envelope::{self, EnvelopeItem};
use super::ratelimit::Decision;
use super::tags;
use crate::auth::PeerAddr;
use crate::domain::stacktrace::NormalizedEvent;
use crate::domain::{Issue, Project, Timestamp};
use crate::grouping::{self, IngestInput, NotifyKind};
use crate::notify;
use crate::state::AppState;

/// `POST /api/{project_id}/envelope/` — Sentry envelope ingestion.
///
/// Returns `{ "id": "<event_id>" }` on accept; honors `429` rate-limit
/// semantics.
pub async fn envelope(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    RawQuery(query): RawQuery,
    PeerAddr(peer): PeerAddr,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    // Shared preamble: DSN auth → project resolve → rate-limit → decode.
    let (project, decoded) =
        match authorize_and_decode(&state, &project_id, query.as_deref(), &headers, &body).await {
            Ok(ok) => ok,
            Err(response) => return response,
        };

    // --- Parse the Sentry envelope. ---
    let parsed = match envelope::parse(&decoded) {
        Ok(env) => env,
        Err(e) => {
            tracing::debug!(error = %e, project_id = %project.id, "ingest dropped malformed envelope");
            return bad_request("malformed envelope");
        }
    };

    // Request-derived enrichment (client IP, browser/OS) applied to every event.
    let meta = RequestMeta::from_request(&headers, peer);
    let header_event_id = parsed.header_event_id();
    let now = state.clock.now();

    // Process every event item; non-event items are acked + discarded.
    let mut accepted_event_id: Option<String> = None;
    for item in &parsed.items {
        if !is_ingestible_event(item) {
            // transactions / sessions / attachments / etc. → parse, ack, discard.
            continue;
        }

        let payload = match item.payload_json() {
            Ok(value) => value,
            // A malformed event payload is dropped (acked) so the SDK won't retry.
            Err(e) => {
                tracing::debug!(error = %e, project_id = %project.id, "ingest dropped malformed event payload");
                continue;
            }
        };

        // Captured before the payload moves, so a failure can name the event.
        let payload_event_id = event_id_from_payload(&payload);

        match process_event(&state, &project, payload, &meta, now).await {
            Ok(event_id) => {
                if accepted_event_id.is_none() {
                    accepted_event_id = Some(event_id);
                }
            }
            Err(e) => {
                return failed_response(&state, &project, "envelope", payload_event_id, &e);
            }
        }
    }

    // Sentry-style success response: echo an event id. Fall back to the
    // envelope header id, or synthesize one, so SDKs always receive an id.
    let id = accepted_event_id
        .or(header_event_id)
        .unwrap_or_else(new_event_id);

    (StatusCode::OK, Json(json!({ "id": id }))).into_response()
}

/// `POST /api/{project_id}/store/` — legacy Sentry store endpoint.
///
/// Unlike [`envelope`], the body is a single JSON event payload (the classic
/// pre-envelope wire format), optionally gzip/zlib-compressed. Auth,
/// rate-limiting, decoding, and the grouping pipeline are shared; only the wire
/// format differs. Returns `{ "id": "<event_id>" }` on accept.
pub async fn store(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    RawQuery(query): RawQuery,
    PeerAddr(peer): PeerAddr,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let (project, decoded) =
        match authorize_and_decode(&state, &project_id, query.as_deref(), &headers, &body).await {
            Ok(ok) => ok,
            Err(response) => return response,
        };

    // Legacy bodies are a bare event object, not a newline-delimited envelope.
    let payload: Value = match serde_json::from_slice(&decoded) {
        Ok(value) => value,
        Err(e) => {
            tracing::debug!(error = %e, project_id = %project.id, "ingest dropped malformed event payload");
            return bad_request("malformed event payload");
        }
    };

    let meta = RequestMeta::from_request(&headers, peer);
    let now = state.clock.now();
    let payload_event_id = event_id_from_payload(&payload);
    match process_event(&state, &project, payload, &meta, now).await {
        // `process_event` derives the id from the payload's `event_id` (or
        // synthesizes one), matching the envelope path's behavior.
        Ok(event_id) => (StatusCode::OK, Json(json!({ "id": event_id }))).into_response(),
        Err(e) => failed_response(&state, &project, "store", payload_event_id, &e),
    }
}

/// Log a failed [`process_event`] and pick the response the SDK should see.
///
/// A **locked database** (SQLite has a single writer; the bounded retry budget in
/// the adapter was spent) is transient and not this event's fault, so it answers
/// `429` with `Retry-After` — the status Sentry SDKs understand as backpressure,
/// which makes them hold the event and re-send it instead of dropping it as they
/// would on a `5xx`. It is logged at `warn`: contention is load, not a defect,
/// and an `error!` here would also mint a Sentry issue per dropped event on a
/// self-reporting instance.
///
/// Anything else is a genuine fault: `500`, logged at `error` with the full cause
/// chain.
fn failed_response(
    state: &AppState,
    project: &Project,
    endpoint: &'static str,
    payload_event_id: Option<String>,
    err: &crate::error::Error,
) -> Response {
    let event_id = payload_event_id.as_deref().unwrap_or("<none>");

    if err.is_busy() {
        let retry_after = state.config.db.busy_retry_after.as_secs().max(1);
        tracing::warn!(
            error = %error_chain(err),
            project_id = %project.id,
            project_slug = %project.slug,
            event_id,
            endpoint,
            retry_after,
            "ingest deferred an event: database is busy"
        );
        return busy(retry_after);
    }

    tracing::error!(
        error = %error_chain(err),
        project_id = %project.id,
        project_slug = %project.slug,
        event_id,
        endpoint,
        "ingest failed to process event"
    );
    internal_error()
}

/// Shared ingestion preamble for the `envelope` and `store` endpoints:
/// resolve the project from the DSN public key, apply the soft per-project rate
/// limit, then decode the (possibly compressed) body.
///
/// On success returns the resolved project and the decoded body. On failure
/// returns the Sentry-compatible early [`Response`] the handler should send.
// Like the API guards, this preamble returns a ready-to-send HTTP response.
#[allow(clippy::result_large_err)]
async fn authorize_and_decode<'a>(
    state: &AppState,
    project_id: &str,
    query: Option<&str>,
    headers: &HeaderMap,
    body: &'a Bytes,
) -> std::result::Result<(Project, Cow<'a, [u8]>), Response> {
    // --- Auth: resolve project from the DSN public key. ---
    let Some(dsn_key) = extract_dsn_key(headers, query) else {
        tracing::debug!("ingest rejected: missing sentry key");
        return Err(unauthorized("missing sentry key"));
    };

    // Never log the raw DSN key.
    let project = match state.projects.find_by_dsn(&dsn_key).await {
        Ok(Some(project)) => project,
        Ok(None) => {
            tracing::debug!("ingest rejected: unknown sentry key");
            return Err(unauthorized("unknown sentry key"));
        }
        Err(e) => {
            tracing::error!(error = %e, "ingest failed to resolve project from DSN");
            return Err(internal_error());
        }
    };

    // The path `{project_id}` is advisory; the DSN is authoritative. If the SDK
    // sends a numeric/uuid project id that disagrees with the resolved project,
    // we still accept (Sentry routes purely by key) but note the mismatch.
    if !project_id.is_empty() && project_id != project.id.to_string() {
        tracing::debug!(
            path_project_id = %project_id,
            resolved_project_id = %project.id,
            "ingest path project id differs from DSN-resolved project"
        );
    }

    // --- Soft per-project rate limit. ---
    let project_key = project.id.to_string();
    tracing::Span::current().record("project_id", tracing::field::display(project.id));
    if project.orphaned_at.is_some() {
        if matches!(state.rate_limiter.check(&project_key), Decision::Allow) {
            tracing::warn!(project_id = %project.id, "ingestion rejected: project is read-only");
        }
        return Err((
            StatusCode::FORBIDDEN,
            axum::Json(serde_json::json!({"error": "project is read-only"})),
        )
            .into_response());
    }
    if let Decision::Limited { retry_after_secs } = state.rate_limiter.check(&project_key) {
        tracing::debug!(project_id = %project.id, "ingest rate-limited");
        return Err(rate_limited(retry_after_secs));
    }

    // --- Decode the (possibly compressed) body. ---
    match decode_body(headers, body) {
        Ok(decoded) => Ok((project, decoded)),
        Err(DecodeError::TooLarge) => {
            tracing::debug!(project_id = %project.id, "ingest rejected a body that inflates past the size cap");
            Err(payload_too_large("decompressed body too large"))
        }
        Err(e) => {
            tracing::debug!(error = %e, project_id = %project.id, "ingest could not decode body");
            Err(bad_request("could not decode body"))
        }
    }
}

/// Persist a single parsed event through the grouping pipeline:
/// fingerprint → upsert issue → insert event → notify. Returns the stored
/// event id.
///
/// The grouping/persistence tail is the unit-tested [`grouping::ingest_normalized`]
/// (hexagonal core); this handler only parses the payload once, runs that
/// pipeline, decides whether a notification is due, and hands delivery to a
/// background task so the SDK's request never waits on SMTP or webhooks.
async fn process_event(
    state: &AppState,
    project: &Project,
    mut payload: Value,
    meta: &RequestMeta,
    now: Timestamp,
) -> crate::error::Result<String> {
    // Fill request-derived context (client IP, browser/OS) the SDK can't send,
    // before the payload is normalized for grouping and persisted.
    enrich(&mut payload, meta);
    super::android::deobfuscate(state, project.id, &mut payload).await?;

    let event_id = event_id_from_payload(&payload).unwrap_or_else(new_event_id);
    let normalized = NormalizedEvent::from_value(&payload);

    let outcome = grouping::ingest_unique_normalized(
        state.issues.as_ref(),
        state.events.as_ref(),
        IngestInput {
            project_id: project.id,
            event_id: event_id.clone(),
            normalized,
            payload,
        },
        now,
    )
    .await?;
    let Some(outcome) = outcome else {
        return Ok(event_id);
    };

    let schedule = state.issues.get_mute_schedule(outcome.issue.id).await?;
    if let Some(schedule) = &schedule
        && schedule.schedule.is_active(now)
    {
        if !schedule.pending {
            state
                .issues
                .arm_mute_schedule(outcome.issue.id, schedule.version)
                .await?;
        }
        return Ok(event_id);
    }

    if project.muted || outcome.issue.status == crate::domain::IssueStatus::Muted {
        return Ok(event_id);
    }
    if outcome.notify == NotifyKind::None && !schedule.as_ref().is_some_and(|s| s.pending) {
        return Ok(event_id);
    }
    let event_tags = tags::event_tags(&outcome.event.payload);
    if tag_muted(state, project.id, &event_tags).await {
        return Ok(event_id);
    }
    let pending = schedule.as_ref().filter(|s| s.pending);
    let claimed = if let Some(schedule) = pending {
        state
            .issues
            .claim_mute_schedule(outcome.issue.id, schedule.version)
            .await?
    } else {
        false
    };
    let notify = match pending {
        Some(_) if claimed => match outcome.notify {
            NotifyKind::None => NotifyKind::Regression,
            notify => notify,
        },
        Some(schedule) if !claimed => {
            // Another occurrence may have consumed the pending notification.
            // Only suppress the ordinary trigger if the same schedule version
            // is still present with pending cleared; an edit or delete is a
            // different policy and must not swallow a normal notification.
            let claimed_by_other = state
                .issues
                .get_mute_schedule(outcome.issue.id)
                .await?
                .is_some_and(|current| current.version == schedule.version && !current.pending);
            if claimed_by_other {
                NotifyKind::None
            } else {
                outcome.notify
            }
        }
        _ => outcome.notify,
    };
    if notify != NotifyKind::None {
        spawn_notification(state, project, outcome.issue, notify);
    }
    Ok(event_id)
}

/// How many notifications may be delivered at once. A burst of new issues
/// queues behind these slots instead of opening an unbounded number of SMTP
/// and webhook connections.
const NOTIFY_CONCURRENCY: usize = 8;

static NOTIFY_SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(NOTIFY_CONCURRENCY);

/// Deliver the notification in a background task. Delivery (Alertmanager,
/// webhook, one SMTP session per recipient) can take seconds; the SDK only
/// needs to know the event was stored, and a slow response would make it time
/// out and re-send the event.
fn spawn_notification(state: &AppState, project: &Project, issue: Issue, notify: NotifyKind) {
    let state = state.clone();
    let project = project.clone();
    let task = async move {
        // The semaphore is static and never closed, so acquiring cannot fail.
        let _slot = NOTIFY_SLOTS.acquire().await;
        notify_outcome(&state, &project, &issue, notify).await;
    };
    tokio::spawn(task.in_current_span());
}

/// True if any of the project's tag-mute rules matches this event's tags.
///
/// Fails open: a repository error logs and returns `false` (notify) rather than
/// silently swallowing an alert. Skips the DB call entirely when the event has
/// no tags, since an empty-tag event can never match a (non-empty) rule.
async fn tag_muted(
    state: &AppState,
    project_id: crate::domain::Id,
    event_tags: &std::collections::BTreeMap<String, String>,
) -> bool {
    if event_tags.is_empty() {
        return false;
    }
    match state.mute_rules.list_for_project(project_id).await {
        Ok(rules) => rules.iter().any(|rule| rule.matches(event_tags)),
        Err(err) => {
            tracing::warn!(error = %err, %project_id, "tag-mute lookup failed; not muting");
            false
        }
    }
}

/// Fire the notification the pipeline asked for. Notification failures must
/// never fail ingestion, so errors are swallowed (logged).
async fn notify_outcome(state: &AppState, project: &Project, issue: &Issue, notify: NotifyKind) {
    let result = match notify {
        NotifyKind::NewIssue => notify::notify_new_issue(state, project, issue).await,
        NotifyKind::Regression => notify::notify_regression(state, project, issue).await,
        NotifyKind::None => return,
    };

    if let Err(err) = result {
        tracing::warn!(error = %err, issue_id = %issue.id, "notification failed");
    }
}

/// True if an envelope item is an event we ingest: `type=event` whose payload is
/// an error/exception or message. Item-type screening only; payload
/// shape is validated when parsed.
fn is_ingestible_event(item: &EnvelopeItem) -> bool {
    matches!(item.item_type(), Some("event"))
}

/// Extract the DSN public key from `X-Sentry-Auth` (`sentry_key=…`), the
/// `?sentry_key=` query parameter, or the `X-Sentry-Key` header. The
/// header takes precedence, then the query, then the bare key header.
fn extract_dsn_key(headers: &HeaderMap, query: Option<&str>) -> Option<String> {
    if let Some(value) = headers
        .get("x-sentry-auth")
        .and_then(|v| v.to_str().ok())
        .and_then(parse_sentry_auth_key)
    {
        return Some(value);
    }

    if let Some(value) = query.and_then(sentry_key_from_query) {
        return Some(value);
    }

    headers
        .get("x-sentry-key")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
}

/// Pull `sentry_key` out of a raw query string (`a=b&sentry_key=abc&c=d`).
fn sentry_key_from_query(query: &str) -> Option<String> {
    query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .find(|(k, _)| *k == "sentry_key")
        .map(|(_, v)| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}

/// Parse the `sentry_key` token out of an `X-Sentry-Auth` header value such as
/// `Sentry sentry_version=7, sentry_key=abc123, sentry_client=...`.
///
/// The header is a `Sentry`-scheme credential whose tokens are separated by
/// commas and/or whitespace; the leading `Sentry` scheme word carries no `=`
/// and is skipped. Key matching is case-insensitive and values may be quoted.
fn parse_sentry_auth_key(value: &str) -> Option<String> {
    value
        .split([',', ' ', '\t'])
        .filter_map(|part| part.trim().split_once('='))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("sentry_key"))
        .map(|(_, v)| v.trim().trim_matches('"').to_owned())
        .filter(|v| !v.is_empty())
}

/// Upper bound on a decompressed request body. The wire body is already capped
/// by axum's default body limit, but a small gzip/zlib stream can inflate a
/// thousandfold; without this cap one request could make the server buffer
/// gigabytes.
const MAX_DECOMPRESSED_BODY: u64 = 20 * 1024 * 1024;

/// Why a request body could not be decoded.
#[derive(Debug)]
enum DecodeError {
    /// The body is not a valid stream in its declared or sniffed encoding.
    Corrupt(std::io::Error),
    /// The body inflates past [`MAX_DECOMPRESSED_BODY`].
    TooLarge,
}

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DecodeError::Corrupt(err) => write!(f, "corrupt body: {err}"),
            DecodeError::TooLarge => write!(f, "body inflates past {MAX_DECOMPRESSED_BODY} bytes"),
        }
    }
}

/// Decode the request body, honoring `Content-Encoding` and sniffing magic bytes
/// for gzip/zlib; uncompressed bodies are borrowed as-is (no copy).
fn decode_body<'a>(headers: &HeaderMap, body: &'a [u8]) -> Result<Cow<'a, [u8]>, DecodeError> {
    let encoding = headers
        .get("content-encoding")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_ascii_lowercase());

    match encoding.as_deref() {
        Some("gzip") | Some("x-gzip") => gunzip(body).map(Cow::Owned),
        Some("deflate") | Some("zlib") => inflate_zlib(body).map(Cow::Owned),
        Some("identity") | None => decode_sniffed(body),
        // Unknown encoding: best-effort sniff so we don't reject valid bodies.
        Some(_) => decode_sniffed(body),
    }
}

/// When no explicit encoding is set, sniff the leading magic bytes.
fn decode_sniffed(body: &[u8]) -> Result<Cow<'_, [u8]>, DecodeError> {
    if body.len() >= 2 && body[0] == 0x1f && body[1] == 0x8b {
        return gunzip(body).map(Cow::Owned);
    }
    // zlib header: CMF=0x78 with a valid FCHECK; accept the common variants.
    if body.len() >= 2 && body[0] == 0x78 && matches!(body[1], 0x01 | 0x9c | 0xda | 0x5e) {
        return inflate_zlib(body).map(Cow::Owned);
    }
    Ok(Cow::Borrowed(body))
}

fn gunzip(body: &[u8]) -> Result<Vec<u8>, DecodeError> {
    read_capped(flate2::read::GzDecoder::new(body))
}

fn inflate_zlib(body: &[u8]) -> Result<Vec<u8>, DecodeError> {
    read_capped(flate2::read::ZlibDecoder::new(body))
}

/// Read a decoder to the end, refusing to inflate past [`MAX_DECOMPRESSED_BODY`].
fn read_capped(decoder: impl Read) -> Result<Vec<u8>, DecodeError> {
    let mut out = Vec::new();
    decoder
        .take(MAX_DECOMPRESSED_BODY + 1)
        .read_to_end(&mut out)
        .map_err(DecodeError::Corrupt)?;
    if out.len() as u64 > MAX_DECOMPRESSED_BODY {
        return Err(DecodeError::TooLarge);
    }
    Ok(out)
}

/// Read a normalized 32-char hex `event_id` from an event payload.
fn event_id_from_payload(payload: &Value) -> Option<String> {
    payload
        .get("event_id")
        .and_then(Value::as_str)
        .map(normalize_event_id)
        .filter(|s| !s.is_empty())
}

/// Sentry `event_id` is hex32 without dashes; strip dashes the SDK may include.
fn normalize_event_id(raw: &str) -> String {
    raw.trim().replace('-', "").to_ascii_lowercase()
}

/// Generate a fresh hex32 event id (no dashes), matching Sentry's format.
fn new_event_id() -> String {
    Uuid::new_v4().simple().to_string()
}

// --- Response helpers (Sentry-compatible status codes). ---

fn unauthorized(msg: &str) -> Response {
    (StatusCode::UNAUTHORIZED, Json(json!({ "detail": msg }))).into_response()
}

fn bad_request(msg: &str) -> Response {
    (StatusCode::BAD_REQUEST, Json(json!({ "detail": msg }))).into_response()
}

fn payload_too_large(msg: &str) -> Response {
    (
        StatusCode::PAYLOAD_TOO_LARGE,
        Json(json!({ "detail": msg })),
    )
        .into_response()
}

/// Render an error together with its `source` chain.
///
/// `Display` on a `thiserror` variant only prints the outermost message, which
/// for a wrapped `sqlx::Error` hides the driver's own diagnosis — the part that
/// says which constraint or lock actually failed. Reported errors are only as
/// useful as their deepest cause, so flatten the chain into one line.
fn error_chain(error: &crate::error::Error) -> String {
    let mut out = error.to_string();
    let mut source = std::error::Error::source(error);
    while let Some(cause) = source {
        out.push_str(&format!(" | caused by: {cause}"));
        source = cause.source();
    }
    out
}

fn internal_error() -> Response {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "detail": "internal error" })),
    )
        .into_response()
}

fn rate_limited(retry_after_secs: u64) -> Response {
    (
        StatusCode::TOO_MANY_REQUESTS,
        [("retry-after", retry_after_secs.to_string())],
        Json(json!({ "detail": "rate limited" })),
    )
        .into_response()
}

/// Backpressure from the storage layer: same `429` + `Retry-After` contract as
/// the rate limiter (that is what SDKs act on), with a body that names the real
/// reason for anyone reading the response by hand.
fn busy(retry_after_secs: u64) -> Response {
    (
        StatusCode::TOO_MANY_REQUESTS,
        [("retry-after", retry_after_secs.to_string())],
        Json(json!({ "detail": "database busy" })),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::Error;
    use axum::http::HeaderValue;

    #[test]
    fn parses_sentry_key_from_auth_header() {
        let v = "Sentry sentry_version=7, sentry_key=abc123def, sentry_client=sentry.js/7.0";
        assert_eq!(parse_sentry_auth_key(v).as_deref(), Some("abc123def"));
    }

    #[test]
    fn parses_sentry_key_case_insensitive_and_quoted() {
        let v = "Sentry Sentry_Key=\"deadbeef\"";
        assert_eq!(parse_sentry_auth_key(v).as_deref(), Some("deadbeef"));
    }

    #[test]
    fn missing_sentry_key_returns_none() {
        let v = "Sentry sentry_version=7, sentry_client=x";
        assert_eq!(parse_sentry_auth_key(v), None);
    }

    #[test]
    fn extract_dsn_key_prefers_auth_header() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-sentry-auth",
            HeaderValue::from_static("Sentry sentry_key=fromauth"),
        );
        headers.insert("x-sentry-key", HeaderValue::from_static("fromkey"));
        assert_eq!(
            extract_dsn_key(&headers, Some("sentry_key=fromquery")).as_deref(),
            Some("fromauth")
        );
    }

    #[test]
    fn extract_dsn_key_uses_query_when_no_auth_header() {
        let headers = HeaderMap::new();
        assert_eq!(
            extract_dsn_key(&headers, Some("foo=bar&sentry_key=fromquery&x=1")).as_deref(),
            Some("fromquery")
        );
    }

    #[test]
    fn extract_dsn_key_falls_back_to_key_header() {
        let mut headers = HeaderMap::new();
        headers.insert("x-sentry-key", HeaderValue::from_static("fromkey"));
        assert_eq!(extract_dsn_key(&headers, None).as_deref(), Some("fromkey"));
    }

    #[test]
    fn extract_dsn_key_absent_returns_none() {
        let headers = HeaderMap::new();
        assert_eq!(extract_dsn_key(&headers, None), None);
    }

    #[test]
    fn sentry_key_from_query_parses_param() {
        assert_eq!(
            sentry_key_from_query("a=1&sentry_key=abc123&b=2").as_deref(),
            Some("abc123")
        );
        assert_eq!(sentry_key_from_query("a=1&b=2"), None);
        assert_eq!(sentry_key_from_query("sentry_key="), None);
    }

    #[test]
    fn decodes_plain_body() {
        let headers = HeaderMap::new();
        let out = decode_body(&headers, b"hello").expect("decode");
        assert_eq!(&*out, b"hello");
        assert!(
            matches!(out, Cow::Borrowed(_)),
            "plain bodies are not copied"
        );
    }

    #[test]
    fn decodes_gzip_body_via_content_encoding() {
        use flate2::Compression;
        use flate2::write::GzEncoder;
        use std::io::Write;

        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        enc.write_all(b"compressed payload").unwrap();
        let gz = enc.finish().unwrap();

        let mut headers = HeaderMap::new();
        headers.insert("content-encoding", HeaderValue::from_static("gzip"));
        let out = decode_body(&headers, &gz).expect("decode");
        assert_eq!(&*out, b"compressed payload");
    }

    #[test]
    fn decodes_gzip_body_via_sniffing() {
        use flate2::Compression;
        use flate2::write::GzEncoder;
        use std::io::Write;

        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        enc.write_all(b"sniffed gzip").unwrap();
        let gz = enc.finish().unwrap();

        // No content-encoding header → sniff magic bytes.
        let headers = HeaderMap::new();
        let out = decode_body(&headers, &gz).expect("decode");
        assert_eq!(&*out, b"sniffed gzip");
    }

    #[test]
    fn decodes_zlib_body() {
        use flate2::Compression;
        use flate2::write::ZlibEncoder;
        use std::io::Write;

        let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
        enc.write_all(b"zlib payload").unwrap();
        let z = enc.finish().unwrap();

        let mut headers = HeaderMap::new();
        headers.insert("content-encoding", HeaderValue::from_static("deflate"));
        let out = decode_body(&headers, &z).expect("decode");
        assert_eq!(&*out, b"zlib payload");
    }

    #[test]
    fn rejects_gzip_that_inflates_past_the_cap() {
        use flate2::Compression;
        use flate2::write::GzEncoder;
        use std::io::Write;

        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        enc.write_all(&vec![0u8; MAX_DECOMPRESSED_BODY as usize + 1])
            .unwrap();
        let gz = enc.finish().unwrap();

        let headers = HeaderMap::new();
        assert!(matches!(
            decode_body(&headers, &gz),
            Err(DecodeError::TooLarge)
        ));
    }

    #[test]
    fn accepts_gzip_exactly_at_the_cap() {
        use flate2::Compression;
        use flate2::write::GzEncoder;
        use std::io::Write;

        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        enc.write_all(&vec![0u8; MAX_DECOMPRESSED_BODY as usize])
            .unwrap();
        let gz = enc.finish().unwrap();

        let headers = HeaderMap::new();
        let out = decode_body(&headers, &gz).expect("decode");
        assert_eq!(out.len() as u64, MAX_DECOMPRESSED_BODY);
    }

    #[test]
    fn normalizes_event_id() {
        assert_eq!(
            normalize_event_id("9EC79C33-EC99-42AB-8353-589FCB2E04C0"),
            "9ec79c33ec9942ab8353589fcb2e04c0"
        );
    }

    #[test]
    fn event_id_from_payload_reads_field() {
        let payload = json!({ "event_id": "fc6d8c0c43fc4630ad850ee518f1b9d0" });
        assert_eq!(
            event_id_from_payload(&payload).as_deref(),
            Some("fc6d8c0c43fc4630ad850ee518f1b9d0")
        );
    }

    #[test]
    fn event_id_from_payload_absent_is_none() {
        assert_eq!(event_id_from_payload(&json!({})), None);
    }

    #[test]
    fn error_chain_appends_sources() {
        let chain = error_chain(&Error::Db(sqlx::Error::PoolTimedOut));
        assert!(chain.starts_with("database error:"), "got {chain}");
        assert!(chain.contains("caused by:"), "got {chain}");
    }

    #[test]
    fn error_chain_without_source_is_the_message() {
        let e = Error::Validation("bad input".to_string());
        assert_eq!(error_chain(&e), e.to_string());
    }

    #[test]
    fn new_event_id_is_hex32_no_dashes() {
        let id = new_event_id();
        assert_eq!(id.len(), 32);
        assert!(id.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn ingestible_only_for_event_type() {
        let event = EnvelopeItem {
            header: json!({ "type": "event" }),
            payload: b"{}".to_vec(),
        };
        let session = EnvelopeItem {
            header: json!({ "type": "session" }),
            payload: b"{}".to_vec(),
        };
        let transaction = EnvelopeItem {
            header: json!({ "type": "transaction" }),
            payload: b"{}".to_vec(),
        };
        assert!(is_ingestible_event(&event));
        assert!(!is_ingestible_event(&session));
        assert!(!is_ingestible_event(&transaction));
    }
}
