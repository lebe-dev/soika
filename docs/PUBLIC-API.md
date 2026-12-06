# Public API v1

Send requests to `/api/v1` with `Authorization: Bearer <token>`. Send
`Content-Type: application/json` when a request has a JSON body. A session
cookie does not authenticate integration requests. For setup and token
lifetime settings, see the [operator guide](OPERATIONS.md#public-api-deployment).

```sh
curl --header "Authorization: Bearer $SOIKA_API_TOKEN" \
	'https://errors.example.com/api/v1/projects?limit=10'
```

Use the resource UUIDs in response `id` fields for path parameters. The
`slug`, `short_id`, and SDK `event_id` fields provide other identifiers for
display and correlation. Timestamps use RFC 3339 in UTC.

## Token access

Each token has one scope and one mode. Read Only tokens can call the read
routes. Read-Write tokens can call the read routes and the writes allowed for
their scope.

| Scope | Reads | Read-Write access |
| --- | --- | --- |
| Project | One project and its issues and events | Triage issues and rename the project |
| Team | One team, its members, and its current projects | Project writes, project creation in the team, and Contributor membership changes |
| Instance | All teams and projects, and the user directory | Team and project writes, team creation, and ordinary user provisioning |

When a project moves teams, the former team's tokens lose access. Tokens for
the new team gain access.

## Read routes

Paths in the tables are relative to `/api/v1`. Every read route returns HTTP
200 on success.

| Method and path | Response |
| --- | --- |
| `GET /projects` | Page of projects in scope |
| `GET /projects/{project_id}` | Project |
| `GET /projects/{project_id}/issues` | Page of issues in the project |
| `GET /projects/{project_id}/issues/{issue_id}` | Issue |
| `GET /projects/{project_id}/issues/{issue_id}/events` | Page of event summaries for the issue |
| `GET /projects/{project_id}/issues/{issue_id}/events/{event_id}` | Event with its full payload |
| `GET /teams` | Page of teams in scope |
| `GET /teams/{team_id}` | Team |
| `GET /teams/{team_id}/members` | Page of team members |
| `GET /teams/{team_id}/projects` | Page of projects owned by the team |
| `GET /users` | Page of directory users. Requires an instance token. |

### Pagination and issue filters

Page requests accept an integer `limit` from 1 to 100 and a non-negative
integer `offset`. The defaults are 50 and 0. The response has `items`, `limit`,
`offset`, and `next_offset`. Use `next_offset` for the next page. It is `null`
on the last page. Scope and nested resource checks apply before pagination.

Projects are ordered by name, then ID. Teams are ordered by name. Members are
ordered by display name, then user ID. Directory users are ordered by email.
Events are ordered by newest receipt time, then descending ID.

The issue list accepts these query fields. All are optional.

| Field | Value |
| --- | --- |
| `status` | `unresolved`, `resolved`, or `muted` |
| `level`, `environment`, `release` | Exact match for each field |
| `query` | Case-insensitive match against the title or culprit |
| `sort` | `last_seen` for newest first. `event_count` for highest count first, then newest. Both orders break ties by descending ID. |

The default sort is `last_seen`.

### Response fields

| Object | Fields |
| --- | --- |
| Project | `id`, `team_id`, `name`, `slug`, `disabled`, `created_at`, `updated_at` |
| Team | `id`, `name`, `created_at`, `updated_at` |
| Team member | `user_id`, `display_name`, `role` (`admin` or `contributor`) |
| Directory user | `id`, `email`, `display_name` |
| Issue | `id`, `short_id`, `project_id`, `title`, `culprit`, `level`, `environment`, `release`, `status`, `muted_until`, `mute_threshold`, `mute_window_seconds`, `first_seen`, `last_seen`, `event_count` |
| Event summary | `id`, `event_id`, `issue_id`, `project_id`, `received_at` |
| Event detail | Event summary fields and the full JSON `payload` |

An issue can have `null` in `culprit`, `level`, `environment`, and `release`.
`muted_until` is set for a timed mute. `mute_threshold` and
`mute_window_seconds` are set for an event-rate mute. The fields are `null`
when the corresponding mute mode is inactive.

## Write routes

| Method and path | Request body | Success |
| --- | --- | --- |
| `PATCH /projects/{project_id}` | `name` | `200` project |
| `POST /projects/{project_id}/issues/{issue_id}/resolve` | None | `200` resolved issue |
| `POST /projects/{project_id}/issues/{issue_id}/unresolve` | None | `200` unresolved issue |
| `POST /projects/{project_id}/issues/{issue_id}/mute` | See mute options below | `200` muted issue |
| `POST /teams` | `name` | `201` team |
| `POST /teams/{team_id}/projects` | `name`, optional `slug` | `201` project |
| `POST /teams/{team_id}/members` | `user_id` | `200` Contributor membership |
| `DELETE /teams/{team_id}/members/{user_id}` | None | `204`, empty body |
| `POST /users` | `email`, `display_name`, and `password` for a local account | `201` directory user |

Names are strings. Soika trims whitespace and requires a nonempty result.
Soika normalizes the optional project slug to lowercase ASCII words joined
by hyphens. When you omit the slug or pass a blank value, Soika derives it
from the name. Renaming a project keeps its slug.

Project creation and renaming require UI-managed projects. Team creation
and membership changes require UI-managed teams. These settings apply
independently. For example, you can create a UI-managed project in a
YAML-managed team. Triage is available for enabled projects in either mode.
Disabled projects reject renaming and triage.

Adding an existing Contributor returns that membership. Removing an absent
membership for an existing eligible user also succeeds. Both operations reject
Admin memberships and instance administrators, including `ADMIN_USERS`.

### User provisioning

Use an instance Read-Write token to create a user with the Member role.
Soika normalizes the email address and display name using the sign-up rules.
Creation returns HTTP 409 for an existing email and preserves that account.
Emails covered by `ADMIN_USERS` or a YAML team Admin grant return HTTP 403.

For local accounts, enable email sign-in and supply an initial password that
meets the sign-up rules. With SSO enabled, supply an email in an allowed
domain and omit `password`. An SSO user must sign in with a verified identity
and may need approval, depending on `OAUTH_REQUIRE_APPROVAL`.

### Mute options

Send one of these bodies to the mute route.

| Mode | Request body |
| --- | --- |
| Until explicitly cleared | Omit the body or send `{}` |
| Timed | `{"duration_seconds": 600}` |
| Event rate | `{"events": 10, "window_seconds": 60}` |

All numbers must be positive integers. A timed mute ends when its duration
elapses. An event-rate mute ends when the event count reaches the threshold
within the given rolling window after the mute starts. Resolving or
unresolving an issue clears its mute. Reopening an issue can restart
Alertmanager delivery when notifications are enabled.

## Errors

API errors use a JSON object with a string `error` field. A body rejected
before JSON parsing can return a plain HTTP error.

| Status | Meaning |
| --- | --- |
| `400 Bad Request` | Invalid ID, query, or body, or a field failed validation |
| `401 Unauthorized` | Missing, invalid, expired, or revoked token. The response includes `WWW-Authenticate: Bearer`. |
| `403 Forbidden` | The operation requires a different scope or mode, configuration blocks the write, or the account or membership is protected |
| `404 Not Found` | The API is disabled, the route or resource is missing, or the resource is outside scope or belongs to another parent |
| `405 Method Not Allowed` | The route does not support the HTTP method |
| `409 Conflict` | A name, slug, or email conflicts with an existing resource |
| `413 Payload Too Large` | The request body exceeds the server's limit |
| `415 Unsupported Media Type` | A route that requires a JSON body received a different content type |
| `429 Too Many Requests` | Credential verification or password hashing is busy. Retry the request. |
| `500 Internal Server Error` | The server could not complete the request |
| `503 Service Unavailable` | The database stayed busy after the write retry budget was exhausted |
