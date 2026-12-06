import { http } from './client';

export type PublicApiScope =
  { kind: 'instance' } | { kind: 'team'; id: string } | { kind: 'project'; slug: string };
export type PublicApiTokenMode = 'read_only' | 'read_write';
export type PublicApiTokenLifetime = { kind: 'seconds'; seconds: number } | { kind: 'never' };
export type PublicApiTokenPermission =
  | 'projects:read'
  | 'projects:rename'
  | 'projects:create'
  | 'issues:read'
  | 'issues:resolve'
  | 'issues:unresolve'
  | 'issues:mute'
  | 'events:read'
  | 'teams:read'
  | 'teams:create'
  | 'team_members:read'
  | 'team_members:add'
  | 'team_members:remove'
  | 'users:read'
  | 'users:create';

export interface IssuancePolicy {
  admin_read_only: boolean | null;
  admin_read_write: boolean | null;
  contributor_read_only: boolean | null;
}

type EffectiveIssuancePolicy = Record<keyof IssuancePolicy, boolean>;

export interface PublicApiTokenSettings {
  enabled: boolean;
  policy_source: 'ui' | 'yaml';
  can_edit_policy: boolean;
  can_issue_read_only: boolean;
  can_issue_read_write: boolean;
  available_permissions: PublicApiTokenPermission[];
  local_policy: IssuancePolicy;
  effective_policy: EffectiveIssuancePolicy;
  inherited_restrictions: EffectiveIssuancePolicy;
}

export interface PublicApiToken {
  id: string;
  scope: PublicApiScope['kind'];
  scope_id: string | null;
  mode: PublicApiTokenMode;
  permissions: PublicApiTokenPermission[];
  name: string;
  issuer_id: string | null;
  created_at: string;
  expires_at: string | null;
  revoked_at: string | null;
  can_rotate: boolean;
  can_revoke: boolean;
}

interface IssueTokenRequest {
  name: string;
  permissions: PublicApiTokenPermission[];
  lifetime: PublicApiTokenLifetime;
}

interface IssuedToken {
  token: PublicApiToken;
  secret: string;
}

function scopeQuery(scope: PublicApiScope) {
  switch (scope.kind) {
    case 'instance':
      return undefined;
    case 'team':
      return { scope_id: scope.id };
    case 'project':
      return { scope_id: scope.slug };
  }
}

export const publicApiTokens = {
  settings: (scope: PublicApiScope, signal: AbortSignal) =>
    http.get<PublicApiTokenSettings>(`/public-api/settings/${scope.kind}`, {
      query: scopeQuery(scope),
      signal
    }),
  setPolicy: (scope: PublicApiScope, body: IssuancePolicy, signal: AbortSignal) =>
    http.put<PublicApiTokenSettings>(`/public-api/settings/${scope.kind}`, {
      body,
      query: scopeQuery(scope),
      signal
    }),
  list: (scope: PublicApiScope, signal: AbortSignal) =>
    http.get<PublicApiToken[]>(`/public-api/tokens/${scope.kind}`, {
      query: scopeQuery(scope),
      signal
    }),
  issue: (scope: PublicApiScope, body: IssueTokenRequest, signal: AbortSignal) =>
    http.post<IssuedToken>(`/public-api/tokens/${scope.kind}`, {
      body,
      query: scopeQuery(scope),
      signal
    }),
  rotate: (scope: PublicApiScope, tokenId: string, signal: AbortSignal) =>
    http.post<IssuedToken>(
      `/public-api/tokens/${scope.kind}/${encodeURIComponent(tokenId)}/rotate`,
      {
        body: { confirmed: true },
        query: scopeQuery(scope),
        signal
      }
    ),
  revoke: (scope: PublicApiScope, tokenId: string, signal: AbortSignal) =>
    http.delete<void>(`/public-api/tokens/${scope.kind}/${encodeURIComponent(tokenId)}`, {
      query: scopeQuery(scope),
      signal
    })
};
