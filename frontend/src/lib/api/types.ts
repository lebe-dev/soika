// Wire types mirroring the Rust JSON API DTOs.
//
// Conventions from the backend:
//   * `Id`        -> opaque string id. Project and issue ids are short public
//                    codes (6-char `a-z0-9`); other ids (user, team, event) are
//                    UUID strings. Treat all as opaque.
//   * `Timestamp` -> RFC 3339 / ISO-8601 string (chrono DateTime<Utc>)
//   * `Role`        serializes lowercase: "admin" | "member"
//   * `InstanceRole` serializes lowercase: "owner" | "manager" | "member"
//   * `TeamRole`    serializes lowercase: "admin" | "contributor"
//   * `IssueStatus` serializes lowercase: "unresolved" | "resolved" | "muted"

/**
 * Computed *effective* access level to a project. Not stored: it is the result
 * of resolving the caller's {@link InstanceRole} against their {@link TeamRole}
 * in the project's owning team. `admin` ⇒ full project control; `member` ⇒ view
 * + triage. See {@link TeamRole} for the per-team membership role.
 */
export type Role = 'admin' | 'member';

/**
 * Instance-wide role, stored on the user (replaces the former `is_admin: bool`).
 * `owner` and `manager` can see and administer every team/project; `member`
 * only what their team memberships grant. `owner` additionally controls
 * granting Owner and destructive instance operations.
 */
export type InstanceRole = 'owner' | 'manager' | 'member';

/**
 * Role of a user **within a team**, stored on the `team_members` membership.
 * `admin` manages team membership/roles, projects and project settings (⇒
 * effective project `Role.admin`); `contributor` has project access only (⇒
 * effective project `Role.member`).
 */
export type TeamRole = 'admin' | 'contributor';
export type IssueStatus = 'unresolved' | 'resolved' | 'muted';
/** Account origin (`UserView.auth_provider`); `oidc` accounts have no local password. */
export type AuthProvider = 'local' | 'oidc';
/** Account activation status; `pending` accounts await admin approval and hold no session. */
export type UserStatus = 'active' | 'pending';

/** Error body shape returned by every failing endpoint: `{ "error": "..." }`. */
export interface ApiErrorBody {
  error: string;
}

// --- Auth & profile (src/auth/handlers.rs, src/api/profile.rs) ---

/** `UserView` from the auth handlers; also the login/register response body. */
export interface User {
  id: string;
  email: string;
  display_name: string;
  /** Instance-wide role (`owner | manager | member`). */
  instance_role: InstanceRole;
  notifications_enabled: boolean;
  locale: import('$lib/locale').Locale | null;
  /** Account origin; `oidc` users sign in via SSO and have no local password. */
  auth_provider: AuthProvider;
}

/**
 * Bootstrap config (`GET /api/config`), fetched once per page load.
 *
 * The first block is public (read before rendering the login page). `user` and
 * `telemetry` are the session slice: populated for a signed-in caller, `null`
 * for an anonymous one — so the layout can boot the whole app from one request
 * instead of also hitting `/profile` (and fetching the telemetry config
 * separately).
 */
export interface AuthConfig {
  admin?: { settings: ServiceSettings; users: AdminUser[]; notifications?: NotificationView };
  passkeys?: Passkey[];
  oauth_enabled: boolean;
  admin_enabled: boolean;
  oauth_provider_name: string;
  /** Whether email/password sign-in is enabled (`EMAIL_LOGIN_ENABLED`). */
  password_login_enabled: boolean;
  sso_allow_display_name_change: boolean;
  /**
   * Whether passkey (WebAuthn) sign-in is configured on this instance
   * (`PASSKEY_ENABLED`). Drives the passkey button on the login page and the
   * passkey section of the profile.
   */
  passkey_enabled: boolean;
  allow_signup: boolean;
  /**
   * Whether the instance Owner has been provisioned. When `false` the SPA
   * routes the operator to `/setup`; when `true`, `/setup` bounces to `/login`.
   */
  initialized: boolean;
  /** Current user when the session is valid; `null` when unauthenticated. */
  user: User | null;
  /** Frontend telemetry; only present for an authenticated session. */
  telemetry: ClientConfig | null;
  /**
   * Dashboard bootstrap: the signed-in user's projects, each with its
   * unresolved-issue count. `null` when unauthenticated. Lets the dashboard
   * render from this single request instead of fetching `/projects` plus one
   * `/issues` call per project.
   */
  projects: ProjectOverview[] | null;
  /** Dashboard bootstrap: team summaries (create-project picker); `null` when unauthenticated. */
  teams: TeamSummary[] | null;
}

/** A project plus its unresolved-issue count (the `/api/config` dashboard slice). */
export interface ProjectOverview extends Project {
  unresolved_count: number;
  favorited: boolean;
  /** RFC 3339 timestamp of the most recent unresolved issue; null when no unresolved issues. */
  last_issue_at: string | null;
}

/**
 * Client telemetry config, delivered as the `telemetry` field of the
 * authenticated `GET /api/config` bootstrap (not a standalone endpoint). The
 * Sentry DSN is only served to a logged-in session, so the SPA initializes
 * error reporting after sign-in. Sentry fields are `null` when disabled.
 */
export interface ClientConfig {
  project_management_source?: 'ui' | 'yaml';
  team_management_source?: 'ui' | 'yaml';
  sentry_dsn: string | null;
  sentry_environment: string | null;
  /** Release identifier, matching the backend (`soika@<version>`). */
  release: string;
  /** IANA timezone name for displaying timestamps (e.g. `Europe/Moscow`). */
  timezone: string;
  webhooks_enabled: boolean;
  /** Whether team invites are enabled (`ALLOW_INVITES`). */
  invites_enabled: boolean;
}

/** `ProfileView` (GET/PATCH /profile). Identical shape to `User`. */
export type Profile = User;

export interface LoginRequest {
  email: string;
  password: string;
}

// --- Passkeys (src/auth/passkey_handlers.rs) ---

/** `PasskeyView` — a registered WebAuthn credential; never carries key material. */
export interface Passkey {
  id: string;
  name: string;
  created_at: string;
  /** Last successful sign-in with this key; `null` until first used. */
  last_used_at: string | null;
}

/** `POST /passkeys` body: the browser's attestation response plus a label. */
export interface RegisterPasskeyRequest {
  name?: string;
  credential: unknown;
}

export interface RenamePasskeyRequest {
  name: string;
}

export interface RegisterRequest {
  email: string;
  password: string;
  display_name: string;
}

/** `POST /auth/setup` body — first-run provisioning of the built-in admin. */
export interface SetupRequest {
  email: string;
  password: string;
  display_name: string;
  org_name: string;
}

export interface UpdateProfileRequest {
  display_name?: string;
  notifications_enabled?: boolean;
  locale?: import('$lib/locale').Locale;
  initial_locale?: import('$lib/locale').Locale;
  current_password?: string;
  new_password?: string;
}

// --- Invites: accept flow (src/auth/handlers.rs) ---

/** `InviteView` returned by `GET /invite/{token}` (the accept page). */
export interface InvitePreview {
  token: string;
  /** Target team id. */
  team_id: string;
  /** Target team's short id; the accept flow redirects to `/teams/{team_short_id}`. */
  team_short_id: string;
  /** Team name, for display on the accept page. */
  team_name: string;
  /** Team role the invite grants on accept. */
  role: TeamRole;
  email: string | null;
  requires_registration: boolean;
}

export interface AcceptInviteRequest {
  email?: string;
  password?: string;
  display_name?: string;
}

// --- Projects (src/api/projects.rs) ---

export interface Project {
  orphaned_at?: string | null;
  /** Public id: the project slug, used in URLs and API paths (not a UUID). */
  id: string;
  team_id: string;
  name: string;
  slug: string;
  dsn_public_key: string;
  dsn: string;
  retention_events: number;
  /** Age-based retention in days; 0 disables age-based pruning. */
  retention_days: number;
  muted: boolean;
  /** Per-project webhook URL for notifications; null when unset. */
  webhook_url: string | null;
  created_at: string;
  updated_at: string;
}

/**
 * Project detail (`GET /projects/{id}`): the project plus its default
 * (unresolved) issue list, embedded so the project page renders its initial
 * view without a follow-up `/projects/{id}/issues` request.
 */
export interface ProjectDetail extends Project {
  issues: Issue[];
}

export interface CreateProjectRequest {
  name: string;
  team_id: string;
  slug?: string;
  retention_events?: number;
  retention_days?: number;
  webhook_url?: string;
}

export interface UpdateProjectRequest {
  name?: string;
  retention_events?: number;
  retention_days?: number;
  muted?: boolean;
  webhook_url?: string;
}

/** Move a project to a different owning team (instance Owner/Manager only). */
export interface ChangeProjectTeamRequest {
  team_id: string;
}

export interface Dsn {
  dsn: string;
  public_key: string;
  project_id: string;
}

export interface SdkSnippet {
  language: string;
  label: string;
  code: string;
}

export interface SdkSetup {
  dsn: string;
  snippets: SdkSnippet[];
}

// --- Team invites (src/api/invites.rs) ---
//
// Invites are team-scoped: they grant a {@link TeamRole} on the target team
// (access to a project comes from team membership, not a per-project grant).

export interface Invite {
  token: string;
  team_id: string;
  role: TeamRole;
  email: string | null;
  link: string;
  created_at: string;
  expires_at: string;
  accepted_at: string | null;
  email_sent: boolean;
}

export interface CreateInviteRequest {
  /** Team role to grant. Defaults to `contributor` when omitted. */
  role?: TeamRole;
  email?: string;
}

// --- Issues & events (src/api/issues.rs, src/api/events.rs) ---

export interface Issue {
  /** Public id: the project slug, used in URLs and API paths (not a UUID). */
  id: string;
  /** Parent project's short public id (used to build the back-link), not a UUID. */
  project_id: string;
  fingerprint: string;
  title: string;
  culprit: string | null;
  level: string | null;
  environment: string | null;
  release: string | null;
  status: IssueStatus;
  /** Time-based mute expiry (RFC3339), if muted until a fixed time. */
  muted_until: string | null;
  /** Event-rate mute threshold, if muted under a rate condition. */
  mute_threshold: number | null;
  /** Rolling window (seconds) paired with `mute_threshold`. */
  mute_window_seconds: number | null;
  first_seen: string;
  last_seen: string;
  event_count: number;
}

/** Body for `POST /issues/{id}/mute`. Empty object mutes forever. */
export interface MuteRequest {
  /** Time-based mute: auto-unmutes after this many seconds. */
  duration_seconds?: number;
  /** Event-rate mute: event count that auto-resurfaces the issue. */
  events?: number;
  /** Rolling window (seconds) paired with `events`. */
  window_seconds?: number;
}

export interface SoikaEvent {
  id: string;
  event_id: string;
  issue_id: string;
  project_id: string;
  payload: unknown;
  received_at: string;
}

/** A single `key=value` tag condition within a tag-mute rule. */
export interface TagMatch {
  key: string;
  value: string;
}

/**
 * A project-level "mute by tags" rule. An event matches when ALL of `tags` are
 * present with the same value (AND); a match suppresses the project's
 * notification for that event (the event is still ingested and counted).
 */
export interface TagMuteRule {
  id: string;
  name: string | null;
  tags: TagMatch[];
  created_at: string;
}

export interface CreateTagMuteRuleRequest {
  name?: string;
  tags: TagMatch[];
}

/** `IssueDetail`: an `Issue` flattened with its latest event (GET /issues/{id}). */
export interface MuteScheduleRequest {
  start_minute: number;
  end_minute: number;
  timezone: string;
}

export interface MuteSchedule extends MuteScheduleRequest {
  active: boolean;
}

export type IssueDetail = Issue & {
  mute_schedule: MuteSchedule | null;
  latest_event: SoikaEvent | null;
};

export interface IssueListQuery {
  status?: IssueStatus;
  /** Exact-match severity level (`error`, `warning`, ...); free-form per Sentry. */
  level?: string;
  /** Exact-match environment (`production`, `staging`, ...). */
  environment?: string;
  /** Exact-match release (version/build identifier). */
  release?: string;
  query?: string;
  limit?: number;
  offset?: number;
  /** Result ordering: `last_seen` (recency, default) or `event_count` (frequency). */
  sort?: 'last_seen' | 'event_count';
}

// --- Teams (src/api/teams.rs) ---

export interface TeamSummary {
  role?: TeamRole | null;
  id: string;
  /** Short public id used in web URLs (`/teams/{short_id}`). */
  short_id: string;
  name: string;
  member_count: number;
  project_count: number;
}

export interface TeamMember {
  id: string;
  email: string;
  display_name: string;
  /** Role of this user within the team (`admin | contributor`). */
  role: TeamRole;
}

export interface TeamProject {
  id: string;
  name: string;
  slug: string;
}

export interface Team {
  grants?: {
    members: { email: string; role: TeamRole; user_id: string | null; local_account: boolean }[];
    groups: { group: string; role: TeamRole }[];
    sources: { user_id: string; source: string }[];
  } | null;
  orphaned_at?: string | null;
  id: string;
  /** Short public id used in web URLs (`/teams/{short_id}`). */
  short_id: string;
  name: string;
  created_at: string;
  updated_at: string;
  members: TeamMember[];
  projects: TeamProject[];
}

export interface CreateTeamRequest {
  name: string;
}

export interface UpdateTeamRequest {
  name: string;
}

export interface AddTeamMemberRequest {
  user_id: string;
  /** Team role to grant. Defaults to `contributor` when omitted. */
  role?: TeamRole;
}

/** `PATCH /teams/{id}/members/{user_id}` body — change a member's team role. */
export interface SetTeamMemberRoleRequest {
  role: TeamRole;
}

// --- Service settings & admin (src/api/settings.rs) ---

export interface SmtpStatus {
  enabled: boolean;
  configured: boolean;
  host: string | null;
  port: number | null;
  from: string | null;
}

export interface ManagementStatus {
  settings: {
    path: string;
    project_source: 'ui' | 'yaml';
    team_source: 'ui' | 'yaml';
    service_source: 'ui' | 'env';
    notification_source: 'ui' | 'yaml';
    project_orphan_policy: 'readonly' | 'delete';
    team_orphan_policy: 'readonly' | 'delete';
  };
  report: {
    loaded: boolean;
    default_file: boolean;
    synced_at: string | null;
    created: number;
    updated: number;
    unchanged: number;
    restored: number;
    orphaned: number;
    deleted: number;
    projects_in_file: number;
    teams_in_file: number;
    pending_grants: number;
    local_grants: number;
    local_accounts?: {
      email: string;
      role: TeamRole;
      user_id: string | null;
      local_account: boolean;
    }[];
    orphaned_projects?: number;
    orphaned_teams?: number;
  };
  oauth_enabled: boolean;
}
export interface AuthenticationStatus {
  password_login: 'disabled' | 'owners' | 'all';
  sso: { provider_name: string; allowed_email_domains: string[]; require_approval: boolean } | null;
  passkeys: { rp_id: string; rp_origin: string; max_per_user: number } | null;
  public_signup: boolean;
  yaml_teams: boolean;
  invites_enabled: boolean;
  admin_setup_enabled: boolean;
  login_protection_enabled: boolean;
}
export interface ServiceSettings {
  authentication: AuthenticationStatus;
  management?: ManagementStatus;
  mcp: {
    available: boolean;
    configured_enabled: boolean;
    public_api_enabled: boolean;
    endpoint_url: string | null;
  };
  default_team_ids: string[];
  allow_signup: boolean;
  org_name: string;
  updated_at: string;
  smtp: SmtpStatus;
  /** Link to the deployment configuration (`SERVICE_DEPLOY_URL`); null when unset. */
  deploy_url: string | null;
}

export interface UpdateSettingsRequest {
  default_team_ids?: string[];
  allow_signup?: boolean;
  org_name?: string;
}

/** `POST /settings/test-email` body. Omit `to` to send to the current admin. */
export interface TestEmailRequest {
  to?: string;
}

/** `POST /settings/test-email` response: the address the test was sent to. */
export interface TestEmailResult {
  sent_to: string;
}

export interface AdminUser {
  id: string;
  email: string;
  display_name: string;
  /** Instance-wide role (`owner | manager | member`). */
  instance_role: InstanceRole;
  stored_instance_role: InstanceRole;
  /** Role is fixed by ADMIN_USERS. */
  role_locked: boolean;
  notifications_enabled: boolean;
  /** Activation status: `active` or `pending` (awaiting admin approval). */
  status: UserStatus;
  created_at: string;
}

/** `PATCH /admin/users/{id}` body — change a user's instance role. */
export interface SetUserRoleRequest {
  instance_role: InstanceRole;
}

/** `DELETE /admin/users/{id}` response: the id of the removed account. */
export interface DeletedUser {
  id: string;
}

export interface AlertmanagerConfig {
  enabled: boolean;
  url: string;
  labels: Record<string, string>;
  annotations: Record<string, string>;
}
export interface NotificationConfig {
  alertmanager: AlertmanagerConfig;
}
export type SeverityMode = 'fixed' | 'event';
export type AlertSeverity = 'critical' | 'warning' | 'info';
export interface ProjectAlertSeverity {
  mode?: SeverityMode | null;
  severity: AlertSeverity | null;
}
export interface AlertmanagerInterval {
  interval_seconds: number | null;
  effective_interval_seconds: number;
}
export interface AlertmanagerNames {
  critical: string;
  warning: string;
  info: string;
  project_test: string;
}
export interface NotificationView {
  names: AlertmanagerNames;
  interval_source: 'ui' | 'env';
  severity_mode?: SeverityMode;
  default_severity: AlertSeverity | null;
  interval: AlertmanagerInterval;
  alertmanager_skip_tls: boolean;
  feature_enabled: boolean;
  default_url?: string | null;
  source: 'ui' | 'env' | 'yaml';
  config: NotificationConfig;
  variables: string[];
}
export interface AlertmanagerAlert {
  labels: Record<string, string>;
  annotations: Record<string, string>;
  startsAt: string;
  endsAt: string;
  generatorURL: string;
}
