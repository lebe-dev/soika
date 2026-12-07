// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import { setLocale } from '$lib/i18n';
import type { PublicApiScope, PublicApiTokenSettings, PublicApiToken } from '$lib/api/public-api';
import ApiTokens from './api-tokens.svelte';

vi.mock('$lib/components/ui/sonner', () => ({ toast: { success: vi.fn(), error: vi.fn() } }));

const settings: PublicApiTokenSettings = {
  enabled: true,
  policy_source: 'ui',
  can_edit_policy: true,
  can_issue_read_only: true,
  can_issue_read_write: true,
  available_permissions: [
    'projects:read',
    'projects:rename',
    'issues:read',
    'issues:resolve',
    'issues:unresolve',
    'issues:mute'
  ],
  local_policy: {
    admin_read_only: null,
    admin_read_write: null,
    contributor_read_only: null
  },
  effective_policy: {
    admin_read_only: true,
    admin_read_write: true,
    contributor_read_only: false
  },
  inherited_restrictions: {
    admin_read_only: false,
    admin_read_write: false,
    contributor_read_only: false
  }
};

const token: PublicApiToken = {
  id: 'token-1',
  scope: 'team',
  scope_id: 'team-id',
  mode: 'read_only',
  permissions: ['projects:read'],
  name: 'Reporter',
  issuer_id: 'user-1',
  created_at: '2026-12-06T00:00:00Z',
  expires_at: null,
  revoked_at: null,
  can_rotate: true,
  can_revoke: true
};

const request = vi.fn<typeof fetch>();
let target: HTMLDivElement;
let component: ReturnType<typeof mount> | undefined;

beforeEach(() => {
  request.mockReset();
  vi.stubGlobal('fetch', request);
  setLocale('en');
  target = document.createElement('div');
  document.body.append(target);
});

afterEach(async () => {
  if (component) await unmount(component);
  component = undefined;
  target.remove();
  vi.unstubAllGlobals();
});

function button(label: string): HTMLButtonElement {
  const match = Array.from(target.querySelectorAll('button')).find(
    (candidate) => candidate.textContent.trim() === label
  );
  if (!match) throw new Error(`Button not found: ${label}`);
  return match;
}

function input(name: string, value: string) {
  const element = target.querySelector(`input[name="${name}"]`);
  if (!(element instanceof HTMLInputElement)) throw new Error(`Input not found: ${name}`);
  flushSync(() => {
    element.value = value;
    element.dispatchEvent(new Event('input', { bubbles: true }));
  });
}

function select(name: string, value: string) {
  const element = target.querySelector(`select[name="${name}"]`);
  if (!(element instanceof HTMLSelectElement)) throw new Error(`Select not found: ${name}`);
  flushSync(() => {
    element.value = value;
    element.dispatchEvent(new Event('change', { bubbles: true }));
  });
}

function permission(value: string) {
  const control = target.querySelector<HTMLInputElement>(
    `input[name="token_permissions"][value="${value}"]`
  );
  if (!control) throw new Error(`Permission checkbox not found: ${value}`);
  return control;
}

async function render(
  scope: PublicApiScope,
  {
    permissions = settings,
    tokens = [],
    admin = true,
    onSettingsChange
  }: {
    permissions?: PublicApiTokenSettings;
    tokens?: PublicApiToken[];
    admin?: boolean;
    onSettingsChange?: (settings: PublicApiTokenSettings | null) => void;
  } = {}
) {
  request.mockImplementationOnce(async () => Response.json(permissions));
  if (permissions.enabled) request.mockImplementationOnce(async () => Response.json(tokens));
  flushSync(() => {
    component = mount(ApiTokens, { target, props: { scope, admin, onSettingsChange } });
  });
  await vi.waitFor(() => {
    expect(target.querySelector('#api-tokens')).not.toBeNull();
    expect(target.querySelector('[role="status"]')).toBeNull();
  });
}

function expectRule(field: string, label: string, description: string, status: string) {
  const control = target.querySelector<HTMLSelectElement>(`select[name="${field}"]`);
  expect(control?.labels?.[0]?.textContent?.trim()).toBe(label);
  const ids = control?.getAttribute('aria-describedby')?.split(/\s+/);
  expect(ids?.map((id) => document.getElementById(id)?.textContent?.trim())).toEqual([
    description,
    status
  ]);
  expect(control?.closest('li')?.textContent).toContain(description);
  expect(control?.closest('li')?.textContent).toContain(status);
}

it('explains instance token issuance and describes each select', async () => {
  await render({ kind: 'instance' });
  const policy = target.querySelector('[data-token-policy]');
  expect(policy?.querySelector('h3')?.textContent?.trim()).toBe('API token issuance');
  expect(policy?.textContent).toContain(
    'These rules control who can issue or rotate tokens for the public API and MCP. Active tokens keep working when the rules change.'
  );
  expectRule(
    'admin_read_only',
    'Read Only tokens for administrators',
    'Choose whether administrators can issue tokens that let integrations view data.',
    'Allowed'
  );
  expectRule(
    'admin_read_write',
    'Tokens with write permissions for administrators',
    'Choose whether administrators can issue tokens with any permission to make changes, such as resolving issues.',
    'Allowed'
  );
  expectRule(
    'contributor_read_only',
    'Read Only tokens for contributors',
    'Choose whether teams and projects can let contributors issue Read Only tokens. Blocking this here blocks it for all teams and projects.',
    'Team or project policy applies'
  );
});

it('shows Russian issuance explanations and effective status in a read-only project view', async () => {
  setLocale('ru');
  await render(
    { kind: 'project', slug: 'project-slug' },
    {
      admin: false,
      permissions: {
        ...settings,
        can_edit_policy: false,
        can_issue_read_only: false,
        can_issue_read_write: false,
        inherited_restrictions: { ...settings.inherited_restrictions, contributor_read_only: true }
      },
      tokens: [{ ...token, scope: 'project', scope_id: 'project-id', can_rotate: false }]
    }
  );
  const policy = target.querySelector('[data-token-policy]');
  expect(policy?.querySelector('h3')?.textContent?.trim()).toBe('Выдача токенов API');
  expect(policy?.textContent).toContain('Действующие токены продолжат работать');
  const contributorRule = Array.from(policy?.querySelectorAll('li') ?? []).find((row) =>
    row.textContent.includes('Токены участников только для чтения')
  );
  expect(contributorRule?.textContent).toContain(
    'Укажите, могут ли участники выдавать для этого проекта токены только для чтения.'
  );
  expect(contributorRule?.textContent).toContain('Запрещено политикой более высокого уровня');
  expect(policy?.querySelectorAll('select')).toHaveLength(0);
});

const instanceCases = [
  ['7', { kind: 'seconds', seconds: 604800 }],
  ['30', { kind: 'seconds', seconds: 2592000 }],
  ['90', { kind: 'seconds', seconds: 7776000 }],
  ['never', { kind: 'never' }]
] satisfies [string, object][];

it('offers Contributors a retry when token settings fail to load', async () => {
  request.mockImplementationOnce(async () =>
    Response.json({ error: 'Unavailable' }, { status: 503 })
  );
  flushSync(() => {
    component = mount(ApiTokens, {
      target,
      props: { scope: { kind: 'team', id: 'team-id' }, admin: false }
    });
  });
  await vi.waitFor(() =>
    expect(target.querySelector('[role="alert"]')?.textContent).toContain('Unavailable')
  );

  request.mockImplementationOnce(async () => Response.json(settings));
  request.mockImplementationOnce(async () => Response.json([]));
  button('Retry').click();
  await vi.waitFor(() => expect(button('Issue token')).toBeDefined());
});

it.each(instanceCases)(
  'issues an instance token with the %s lifetime',
  async (preset, lifetime) => {
    await render({ kind: 'instance' });
    request.mockImplementationOnce(async () =>
      Response.json(
        {
          token: {
            ...token,
            scope: 'instance',
            scope_id: null,
            mode: 'read_write',
            permissions: ['projects:rename']
          },
          secret: 'instance-secret'
        },
        { status: 201 }
      )
    );
    input('token_name', 'Reporter');
    permission('projects:rename').click();
    select('token_lifetime', preset);
    button('Issue token').click();
    await vi.waitFor(() => expect(target.textContent).toContain('instance-secret'));
    expect(request).toHaveBeenNthCalledWith(
      3,
      '/api/public-api/tokens/instance',
      expect.objectContaining({
        method: 'POST',
        body: JSON.stringify({ name: 'Reporter', permissions: ['projects:rename'], lifetime })
      })
    );
    button('Done').click();
    await vi.waitFor(() => expect(target.textContent).not.toContain('instance-secret'));
    expect(target.textContent).toContain('Reporter');
  }
);

it('shows only the project Contributor permissions and accepts a positive custom lifetime', async () => {
  await render(
    { kind: 'project', slug: 'project-slug' },
    {
      admin: false,
      permissions: {
        ...settings,
        can_edit_policy: false,
        can_issue_read_write: false,
        available_permissions: ['issues:read']
      }
    }
  );
  expect(
    Array.from(
      target.querySelectorAll<HTMLInputElement>('input[type="checkbox"]'),
      (control) => control.value
    )
  ).toEqual(['issues:read']);
  expect(request).toHaveBeenNthCalledWith(
    1,
    '/api/public-api/settings/project?scope_id=project-slug',
    expect.anything()
  );
  input('token_name', 'Monitor');
  permission('issues:read').click();
  select('token_lifetime', 'custom');
  input('token_custom_lifetime', '0');
  expect(button('Issue token').disabled).toBe(true);
  input('token_custom_lifetime', '61');
  request.mockImplementationOnce(async () =>
    Response.json({
      token: { ...token, scope: 'project', scope_id: 'project-id', permissions: ['issues:read'] },
      secret: 'project-secret'
    })
  );
  button('Issue token').click();
  await vi.waitFor(() => expect(target.textContent).toContain('project-secret'));
  expect(request).toHaveBeenNthCalledWith(
    3,
    '/api/public-api/tokens/project?scope_id=project-slug',
    expect.objectContaining({
      method: 'POST',
      body: JSON.stringify({
        name: 'Monitor',
        permissions: ['issues:read'],
        lifetime: { kind: 'seconds', seconds: 61 }
      })
    })
  );
});

it('issues only the selected triage permissions and shows them on the token', async () => {
  await render({ kind: 'project', slug: 'project-slug' });
  input('token_name', 'Triage');
  expect(button('Issue token').disabled).toBe(true);
  const permissions = ['issues:resolve', 'issues:unresolve', 'issues:mute'];
  flushSync(() => {
    for (const grant of permissions) permission(grant).click();
  });
  expect(permission('issues:read').checked).toBe(false);
  expect(permission('projects:rename').checked).toBe(false);

  request.mockImplementationOnce(async () =>
    Response.json({
      token: { ...token, scope: 'project', name: 'Triage', mode: 'read_write', permissions },
      secret: 'triage-secret'
    })
  );
  button('Issue token').click();
  await vi.waitFor(() => expect(target.textContent).toContain('triage-secret'));
  expect(request).toHaveBeenNthCalledWith(
    3,
    '/api/public-api/tokens/project?scope_id=project-slug',
    expect.objectContaining({
      method: 'POST',
      body: JSON.stringify({
        name: 'Triage',
        permissions,
        lifetime: { kind: 'seconds', seconds: 2592000 }
      })
    })
  );
  const row = button('Rotate').closest('li');
  expect(row?.textContent).toContain('Resolve issues, Unresolve issues, and Mute issues');
  expect(row?.textContent).not.toContain('Read issues');
});

it('requires at least one write grant when policy blocks read-only issuance', async () => {
  await render(
    { kind: 'project', slug: 'project-slug' },
    { permissions: { ...settings, can_issue_read_only: false } }
  );
  input('token_name', 'Triage');
  flushSync(() => permission('issues:read').click());
  expect(button('Issue token').disabled).toBe(true);
  expect(target.textContent).toContain('Select at least one write permission.');
  flushSync(() => permission('projects:rename').click());
  expect(permission('issues:read').checked).toBe(true);
  expect(button('Issue token').disabled).toBe(false);
});

it('hides issuance for a Contributor without permission and keeps their revocation action', async () => {
  await render(
    { kind: 'team', id: 'team-id' },
    {
      admin: false,
      permissions: {
        ...settings,
        can_edit_policy: false,
        can_issue_read_only: false,
        can_issue_read_write: false,
        available_permissions: []
      },
      tokens: [{ ...token, can_rotate: false }]
    }
  );
  expect(target.querySelector('form:not([data-token-policy])')).toBeNull();
  expect(button('Rotate').disabled).toBe(true);
  expect(button('Revoke').disabled).toBe(false);
});

it('shows the exact grants on rotation, clears the new secret, then revokes the token', async () => {
  const triageToken = {
    ...token,
    mode: 'read_write',
    permissions: ['issues:resolve', 'issues:mute']
  } satisfies PublicApiToken;
  await render({ kind: 'team', id: 'team-id' }, { tokens: [triageToken] });
  const confirm = vi.fn().mockReturnValueOnce(false).mockReturnValue(true);
  vi.stubGlobal('confirm', confirm);
  button('Rotate').click();
  expect(confirm).toHaveBeenCalledOnce();
  expect(confirm).toHaveBeenCalledWith(expect.stringContaining('Resolve issues and Mute issues'));
  expect(confirm).not.toHaveBeenCalledWith(expect.stringContaining('Unresolve issues'));
  expect(request).toHaveBeenCalledTimes(2);

  request.mockImplementationOnce(async () =>
    Response.json({ token: triageToken, secret: 'replacement-secret' })
  );
  button('Rotate').click();
  await vi.waitFor(() => expect(target.textContent).toContain('replacement-secret'));
  expect(request).toHaveBeenNthCalledWith(
    3,
    '/api/public-api/tokens/team/token-1/rotate?scope_id=team-id',
    expect.objectContaining({ method: 'POST', body: '{"confirmed":true}' })
  );
  button('Done').click();
  await vi.waitFor(() => expect(target.textContent).not.toContain('replacement-secret'));

  request.mockImplementationOnce(async () => new Response(null, { status: 204 }));
  request.mockImplementationOnce(async () =>
    Response.json([
      { ...triageToken, revoked_at: '2026-12-06T01:00:00Z', can_revoke: false, can_rotate: false }
    ])
  );
  button('Revoke').click();
  await vi.waitFor(() => expect(target.textContent).toContain('Revoked'));
  expect(request).toHaveBeenNthCalledWith(
    4,
    '/api/public-api/tokens/team/token-1?scope_id=team-id',
    expect.objectContaining({ method: 'DELETE' })
  );
  expect(target.textContent).not.toContain('replacement-secret');
});

it('leaves the issue controls disabled and skips token lifecycle requests when unavailable', async () => {
  const onSettingsChange = vi.fn();
  await render(
    { kind: 'instance' },
    { permissions: { ...settings, enabled: false }, onSettingsChange }
  );
  expect(target.textContent).toContain('API Tokens');
  expect(button('Issue token').disabled).toBe(true);
  const lifecycle = [
    target.querySelector<HTMLInputElement>('input[name="token_name"]'),
    permission('issues:resolve'),
    target.querySelector<HTMLSelectElement>('select[name="token_lifetime"]'),
    button('Issue token')
  ];
  for (const control of lifecycle) {
    expect(control?.disabled).toBe(true);
    expect(control?.closest('[data-managed-readonly]')).toBeTruthy();
  }
  const policy = target.querySelector<HTMLSelectElement>('select[name="admin_read_only"]');
  expect(policy?.disabled).toBe(false);
  expect(policy?.closest('[data-managed-readonly]')).toBeNull();
  expect(onSettingsChange).toHaveBeenCalledWith(expect.objectContaining({ enabled: false }));
  expect(request).toHaveBeenCalledTimes(1);
});

it('shows effective YAML policy and marks only the policy controls as configuration-managed', async () => {
  await render(
    { kind: 'team', id: 'team-id' },
    { permissions: { ...settings, policy_source: 'yaml', can_edit_policy: false } }
  );
  const policy = target.querySelector('form[data-token-policy]');
  expect(policy?.textContent).toContain('API token issuance');
  expect(policy?.textContent).toContain('Allowed');
  expect(policy?.textContent).toContain('Blocked');
  expect(policy?.querySelectorAll('select:disabled')).toHaveLength(3);
  expectRule(
    'contributor_read_only',
    'Read Only tokens for contributors',
    'Choose whether contributors can issue Read Only tokens for this team.',
    'Blocked'
  );
  expect(policy?.closest('[data-managed-readonly]')).toBeTruthy();
  expect(button('Save policy').disabled).toBe(true);
  expect(button('Save policy').closest('[data-managed-readonly]')).toBeTruthy();

  input('token_name', 'Reporter');
  flushSync(() => permission('projects:read').click());
  expect(button('Issue token').disabled).toBe(false);
  expect(button('Issue token').closest('[data-managed-readonly]')).toBeNull();
});

it('shows inherited restrictions, saves allowed local changes, and refreshes token permissions', async () => {
  const permissions = {
    ...settings,
    can_issue_read_write: false,
    available_permissions: [
      'projects:read'
    ] satisfies PublicApiTokenSettings['available_permissions'],
    effective_policy: { ...settings.effective_policy, admin_read_write: false },
    inherited_restrictions: { ...settings.inherited_restrictions, admin_read_write: true }
  };
  const projectToken = {
    ...token,
    scope: 'project',
    scope_id: 'project-id'
  } satisfies PublicApiToken;
  await render({ kind: 'project', slug: 'project-slug' }, { permissions, tokens: [projectToken] });
  const inherited = target.querySelector<HTMLSelectElement>('select[name="admin_read_write"]');
  expect(inherited?.disabled).toBe(true);
  expect(inherited?.closest('[data-managed-readonly]')).toBeNull();
  expectRule(
    'admin_read_write',
    'Tokens with write permissions for administrators',
    'Choose whether administrators can issue tokens with any permission to make changes, such as resolving issues.',
    'Blocked by a broader policy'
  );
  expectRule(
    'contributor_read_only',
    'Read Only tokens for contributors',
    'Choose whether contributors can issue Read Only tokens for this project.',
    'Blocked'
  );
  expect(button('Save policy').disabled).toBe(true);
  expect(button('Save policy').closest('[data-managed-readonly]')).toBeNull();

  request.mockImplementationOnce(async () =>
    Response.json({
      ...permissions,
      can_issue_read_only: false,
      available_permissions: [],
      local_policy: { ...permissions.local_policy, admin_read_only: false },
      effective_policy: { ...permissions.effective_policy, admin_read_only: false }
    })
  );
  request.mockImplementationOnce(async () =>
    Response.json([{ ...projectToken, can_rotate: false }])
  );
  select('admin_read_only', 'false');
  button('Save policy').click();
  await vi.waitFor(() => expect(target.textContent).toContain('Issuance policy saved.'));
  expect(request).toHaveBeenNthCalledWith(
    3,
    '/api/public-api/settings/project?scope_id=project-slug',
    expect.objectContaining({
      method: 'PUT',
      body: JSON.stringify({
        admin_read_only: false,
        admin_read_write: null,
        contributor_read_only: null
      })
    })
  );
  expect(button('Rotate').disabled).toBe(true);
  expect(button('Revoke').disabled).toBe(false);
  expect(button('Rotate').closest('[data-managed-readonly]')).toBeNull();
});

it('shows expired status for past expiry and keeps a revoked token visible if refresh fails', async () => {
  await render(
    { kind: 'team', id: 'team-id' },
    {
      tokens: [{ ...token, expires_at: '2020-01-01T00:00:00Z', can_rotate: false }]
    }
  );
  expect(target.textContent).toContain('Expired');
  expect(target.textContent).not.toContain('Expires');

  vi.stubGlobal('confirm', vi.fn().mockReturnValue(true));
  request.mockImplementationOnce(async () => new Response(null, { status: 204 }));
  request.mockImplementationOnce(async () => new Response('boom', { status: 500 }));
  button('Revoke').click();
  await vi.waitFor(() => expect(target.textContent).toContain('request failed with status 500'));
  expect(target.textContent).toContain('Reporter');
  expect(target.textContent).toContain('Revoked');
});
