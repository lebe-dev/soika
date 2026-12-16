// Typed, per-resource helpers over the low-level `http` client.
//
// Every helper accepts an optional request-scoped `fetch` so it can be called
// from a SvelteKit `load` (forward the `fetch` SvelteKit provides there).

import { http, type Fetch } from './client';
import type {
  AlertmanagerNames,
  AlertmanagerInterval,
  ProjectAlertSeverity,
  AlertSeverity,
  SeverityMode,
  NotificationConfig,
  NotificationView,
  AlertmanagerAlert,
  AcceptInviteRequest,
  AddTeamMemberRequest,
  AdminUser,
  AuthConfig,
  ChangeProjectTeamRequest,
  CreateInviteRequest,
  CreateProjectRequest,
  CreateTagMuteRuleRequest,
  CreateTeamRequest,
  DeletedUser,
  Dsn,
  Invite,
  InvitePreview,
  Issue,
  IssueDetail,
  IssueListQuery,
  LoginRequest,
  MuteRequest,
  MuteScheduleRequest,
  Passkey,
  Profile,
  Project,
  ProjectDetail,
  RegisterPasskeyRequest,
  RegisterRequest,
  RenamePasskeyRequest,
  SdkSetup,
  ServiceSettings,
  SetupRequest,
  SetTeamMemberRoleRequest,
  SetUserRoleRequest,
  SoikaEvent,
  TagMuteRule,
  Team,
  TeamSummary,
  TestEmailRequest,
  TestEmailResult,
  UpdateProfileRequest,
  UpdateProjectRequest,
  UpdateSettingsRequest,
  UpdateTeamRequest,
  User
} from './types';

export { ApiError, errorMessage } from './client';
export type { Fetch };
export * from './types';

/** Options passed through to the underlying request (request-scoped fetch). */
interface Ctx {
  fetch?: Fetch;
}

export const auth = {
  /** Public auth config (SSO state, password-login + signup flags). */
  config: (ctx?: Ctx) => http.get<AuthConfig>('/config', { fetch: ctx?.fetch }),
  login: (body: LoginRequest, ctx?: Ctx) =>
    http.post<User>('/auth/login', { body, fetch: ctx?.fetch }),
  logout: (ctx?: Ctx) => http.post<void>('/auth/logout', { fetch: ctx?.fetch }),
  register: (body: RegisterRequest, ctx?: Ctx) =>
    http.post<User>('/auth/register', { body, fetch: ctx?.fetch }),
  /** First-run admin provisioning; only succeeds while uninitialized. */
  setup: (body: SetupRequest, ctx?: Ctx) =>
    http.post<User>('/auth/setup', { body, fetch: ctx?.fetch }),
  /**
   * Start a usernameless passkey sign-in: returns the WebAuthn request options
   * and sets the signed challenge cookie the verification step consumes.
   */
  passkeyLoginOptions: (ctx?: Ctx) =>
    http.post<{ publicKey: unknown }>('/auth/passkey/login/options', { fetch: ctx?.fetch }),
  /** Finish a passkey sign-in with the browser's assertion; starts the session. */
  passkeyLogin: (credential: unknown, ctx?: Ctx) =>
    http.post<User>('/auth/passkey/login', { body: credential, fetch: ctx?.fetch })
};

export const passkeys = {
  list: (ctx?: Ctx) => http.get<Passkey[]>('/passkeys', { fetch: ctx?.fetch }),
  /** Start registering a new credential for the signed-in user. */
  registerOptions: (ctx?: Ctx) =>
    http.post<{ publicKey: unknown }>('/passkeys/options', { fetch: ctx?.fetch }),
  register: (body: RegisterPasskeyRequest, ctx?: Ctx) =>
    http.post<Passkey>('/passkeys', { body, fetch: ctx?.fetch }),
  rename: (id: string, body: RenamePasskeyRequest, ctx?: Ctx) =>
    http.patch<Passkey>(`/passkeys/${id}`, { body, fetch: ctx?.fetch }),
  remove: (id: string, ctx?: Ctx) => http.delete<void>(`/passkeys/${id}`, { fetch: ctx?.fetch })
};

export const invites = {
  preview: (token: string, ctx?: Ctx) =>
    http.get<InvitePreview>(`/invite/${encodeURIComponent(token)}`, { fetch: ctx?.fetch }),
  accept: (token: string, body: AcceptInviteRequest, ctx?: Ctx) =>
    http.post<User>(`/invite/${encodeURIComponent(token)}`, { body, fetch: ctx?.fetch })
};

export const profile = {
  update: (body: UpdateProfileRequest, ctx?: Ctx) =>
    http.patch<Profile>('/profile', { body, fetch: ctx?.fetch })
};

export const projects = {
  list: (ctx?: Ctx) => http.get<Project[]>('/projects', { fetch: ctx?.fetch }),
  create: (body: CreateProjectRequest, ctx?: Ctx) =>
    http.post<Project>('/projects', { body, fetch: ctx?.fetch }),
  /** Project detail with its default (unresolved) issue list embedded. */
  get: (id: string, ctx?: Ctx) => http.get<ProjectDetail>(`/projects/${id}`, { fetch: ctx?.fetch }),
  update: (id: string, body: UpdateProjectRequest, ctx?: Ctx) =>
    http.patch<Project>(`/projects/${id}`, { body, fetch: ctx?.fetch }),
  /** Move a project to a different owning team (instance Owner/Manager only). */
  changeTeam: (id: string, body: ChangeProjectTeamRequest, ctx?: Ctx) =>
    http.patch<Project>(`/projects/${id}/team`, { body, fetch: ctx?.fetch }),
  remove: (id: string, ctx?: Ctx) => http.delete<void>(`/projects/${id}`, { fetch: ctx?.fetch }),
  issues: (id: string, query?: IssueListQuery, ctx?: Ctx) =>
    http.get<Issue[]>(`/projects/${id}/issues`, { query, fetch: ctx?.fetch }),
  dsn: (id: string, ctx?: Ctx) => http.get<Dsn>(`/projects/${id}/dsn`, { fetch: ctx?.fetch }),
  sdkSetup: (id: string, ctx?: Ctx) =>
    http.get<SdkSetup>(`/projects/${id}/sdk-setup`, { fetch: ctx?.fetch }),
  mute: (id: string, muted?: boolean, ctx?: Ctx) =>
    http.post<Project>(`/projects/${id}/mute`, { body: { muted }, fetch: ctx?.fetch }),
  /** Project-level tag-mute rules (notification suppression by matching tags). */
  muteRules: (id: string, ctx?: Ctx) =>
    http.get<TagMuteRule[]>(`/projects/${id}/mute-rules`, { fetch: ctx?.fetch }),
  createMuteRule: (id: string, body: CreateTagMuteRuleRequest, ctx?: Ctx) =>
    http.post<TagMuteRule>(`/projects/${id}/mute-rules`, { body, fetch: ctx?.fetch }),
  deleteMuteRule: (id: string, ruleId: string, ctx?: Ctx) =>
    http.delete<void>(`/projects/${id}/mute-rules/${ruleId}`, { fetch: ctx?.fetch }),
  favorite: (id: string, favorited: boolean, ctx?: Ctx) =>
    http.post<{ favorited: boolean }>(`/projects/${id}/favorite`, {
      body: { favorited },
      fetch: ctx?.fetch
    }),
  regenerateDsn: (id: string, ctx?: Ctx) =>
    http.post<Dsn>(`/projects/${id}/regenerate-dsn`, { fetch: ctx?.fetch })
};

export const issues = {
  get: (id: string, ctx?: Ctx) => http.get<IssueDetail>(`/issues/${id}`, { fetch: ctx?.fetch }),
  events: (id: string, limit?: number, ctx?: Ctx) =>
    http.get<SoikaEvent[]>(`/issues/${id}/events`, { query: { limit }, fetch: ctx?.fetch }),
  resolve: (id: string, ctx?: Ctx) =>
    http.post<Issue>(`/issues/${id}/resolve`, { fetch: ctx?.fetch }),
  /** Mute an issue. Omit `body` to mute forever; pass a period/rate to auto-unmute. */
  mute: (id: string, body?: MuteRequest, ctx?: Ctx) =>
    http.post<Issue>(`/issues/${id}/mute`, { body, fetch: ctx?.fetch }),
  saveMuteSchedule: (id: string, body: MuteScheduleRequest, ctx?: Ctx) =>
    http.put<void>(`/issues/${id}/mute-schedule`, { body, fetch: ctx?.fetch }),
  removeMuteSchedule: (id: string, ctx?: Ctx) =>
    http.delete<void>(`/issues/${id}/mute-schedule`, { fetch: ctx?.fetch }),
  unresolve: (id: string, ctx?: Ctx) =>
    http.post<Issue>(`/issues/${id}/unresolve`, { fetch: ctx?.fetch }),
  /** Override an issue's fingerprint (merge / split). Returns the surviving issue. */
  setFingerprint: (id: string, fingerprint: string, ctx?: Ctx) =>
    http.patch<Issue>(`/issues/${id}/fingerprint`, { body: { fingerprint }, fetch: ctx?.fetch })
};

export const events = {
  get: (id: string, ctx?: Ctx) => http.get<SoikaEvent>(`/events/${id}`, { fetch: ctx?.fetch })
};

export const teams = {
  list: (ctx?: Ctx) => http.get<TeamSummary[]>('/teams', { fetch: ctx?.fetch }),
  create: (body: CreateTeamRequest, ctx?: Ctx) =>
    http.post<Team>('/teams', { body, fetch: ctx?.fetch }),
  get: (id: string, ctx?: Ctx) => http.get<Team>(`/teams/${id}`, { fetch: ctx?.fetch }),
  update: (id: string, body: UpdateTeamRequest, ctx?: Ctx) =>
    http.patch<Team>(`/teams/${id}`, { body, fetch: ctx?.fetch }),
  remove: (id: string, target?: string, ctx?: Ctx) =>
    http.delete<void>(`/teams/${id}`, {
      query: { move_projects_to: target },
      fetch: ctx?.fetch
    }),
  addMember: (id: string, body: AddTeamMemberRequest, ctx?: Ctx) =>
    http.post<Team>(`/teams/${id}/members`, { body, fetch: ctx?.fetch }),
  setMemberRole: (id: string, userId: string, body: SetTeamMemberRoleRequest, ctx?: Ctx) =>
    http.patch<Team>(`/teams/${id}/members/${userId}`, { body, fetch: ctx?.fetch }),
  removeMember: (id: string, userId: string, ctx?: Ctx) =>
    http.delete<void>(`/teams/${id}/members/${userId}`, { fetch: ctx?.fetch }),
  /** Team-scoped invites: grant a {@link TeamRole} on the team. */
  invites: (id: string, ctx?: Ctx) =>
    http.get<Invite[]>(`/teams/${id}/invites`, { fetch: ctx?.fetch }),
  createInvite: (id: string, body: CreateInviteRequest, ctx?: Ctx) =>
    http.post<Invite>(`/teams/${id}/invites`, { body, fetch: ctx?.fetch }),
  revokeInvite: (id: string, token: string, ctx?: Ctx) =>
    http.delete<void>(`/teams/${id}/invites/${encodeURIComponent(token)}`, {
      fetch: ctx?.fetch
    })
};

export const notifications = {
  setNames: (body: AlertmanagerNames) =>
    http.put<AlertmanagerNames>('/settings/notifications/names', { body }),
  projectTestStatus: (id: string, ctx?: Ctx) =>
    http.get<{ enabled: boolean }>(`/projects/${id}/alertmanager-test`, { fetch: ctx?.fetch }),
  projectTest: (id: string, locale: 'en' | 'ru') =>
    http.post<{ ok: boolean }>(`/projects/${id}/alertmanager-test`, { body: { locale } }),
  setDefaultSeverity: (severity: AlertSeverity | null, mode?: SeverityMode | null) =>
    http.put<ProjectAlertSeverity>('/settings/notifications/severity', {
      body: { severity, mode }
    }),
  projectSeverity: (id: string, ctx?: Ctx) =>
    http.get<ProjectAlertSeverity>(`/projects/${id}/alertmanager-severity`, { fetch: ctx?.fetch }),
  setProjectSeverity: (id: string, severity: AlertSeverity | null, mode?: SeverityMode | null) =>
    http.put<ProjectAlertSeverity>(`/projects/${id}/alertmanager-severity`, {
      body: { severity, mode }
    }),
  projectInterval: (id: string, ctx?: Ctx) =>
    http.get<AlertmanagerInterval>(`/projects/${id}/alertmanager-interval`, { fetch: ctx?.fetch }),
  setProjectInterval: (id: string, seconds: number | null) =>
    http.put<AlertmanagerInterval>(`/projects/${id}/alertmanager-interval`, {
      body: { interval_seconds: seconds }
    }),
  setInterval: (seconds: number) =>
    http.put<AlertmanagerInterval>('/settings/notifications/interval', {
      body: { interval_seconds: seconds }
    }),
  test: (locale: 'en' | 'ru', ctx?: Ctx) =>
    http.post<{ ok: boolean }>('/settings/notifications/test', {
      body: { locale },
      fetch: ctx?.fetch
    }),
  get: (ctx?: Ctx) => http.get<NotificationView>('/settings/notifications', { fetch: ctx?.fetch }),
  update: (body: NotificationConfig, ctx?: Ctx) =>
    http.put<NotificationView>('/settings/notifications', { body, fetch: ctx?.fetch }),
  preview: (body: NotificationConfig, ctx?: Ctx) =>
    http.post<AlertmanagerAlert>('/settings/notifications/preview', { body, fetch: ctx?.fetch })
};

export const settings = {
  get: (ctx?: Ctx) => http.get<ServiceSettings>('/settings', { fetch: ctx?.fetch }),
  update: (body: UpdateSettingsRequest, ctx?: Ctx) =>
    http.patch<ServiceSettings>('/settings', { body, fetch: ctx?.fetch }),
  /** Send a test email to verify SMTP. Omit `to` to send to the current admin. */
  testEmail: (body: TestEmailRequest = {}, ctx?: Ctx) =>
    http.post<TestEmailResult>('/settings/test-email', { body, fetch: ctx?.fetch })
};

export const admin = {
  users: (ctx?: Ctx) => http.get<AdminUser[]>('/admin/users', { fetch: ctx?.fetch }),
  /** Approve a pending account so it can sign in. Returns the updated row. */
  approve: (id: string, ctx?: Ctx) =>
    http.post<AdminUser>(`/admin/users/${id}/approve`, { fetch: ctx?.fetch }),
  /**
   * Change a user's instance role. Granting/revoking `owner` is Owner-only and
   * the last Owner cannot be demoted (the backend enforces both).
   */
  setRole: (id: string, body: SetUserRoleRequest, ctx?: Ctx) =>
    http.patch<AdminUser>(`/admin/users/${id}`, { body, fetch: ctx?.fetch }),
  /** Reject/delete an account (used for pending sign-ups). */
  remove: (id: string, ctx?: Ctx) =>
    http.delete<DeletedUser>(`/admin/users/${id}`, { fetch: ctx?.fetch })
};

/** Aggregate namespace so callers can `import { api } from '$lib/api'`. */
export const api = {
  notifications,
  auth,
  invites,
  passkeys,
  profile,
  projects,
  issues,
  events,
  teams,
  settings,
  admin
};
