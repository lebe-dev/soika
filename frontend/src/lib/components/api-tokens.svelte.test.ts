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
          token: { ...token, scope: 'instance', scope_id: null, mode: 'read_write' },
          secret: 'instance-secret'
        },
        { status: 201 }
      )
    );
    input('token_name', 'Reporter');
    select('token_mode', 'read_write');
    select('token_lifetime', preset);
    button('Issue token').click();
    await vi.waitFor(() => expect(target.textContent).toContain('instance-secret'));
    expect(request).toHaveBeenNthCalledWith(
      3,
      '/api/public-api/tokens/instance',
      expect.objectContaining({
        method: 'POST',
        body: JSON.stringify({ name: 'Reporter', mode: 'read_write', lifetime })
      })
    );
    button('Done').click();
    await vi.waitFor(() => expect(target.textContent).not.toContain('instance-secret'));
    expect(target.textContent).toContain('Reporter');
  }
);

it('limits a project Contributor to Read Only and accepts a positive custom lifetime', async () => {
  await render(
    { kind: 'project', slug: 'project-slug' },
    {
      admin: false,
      permissions: { ...settings, can_edit_policy: false, can_issue_read_write: false }
    }
  );
  expect(target.querySelector<HTMLOptionElement>('option[value="read_write"]')?.disabled).toBe(
    true
  );
  expect(request).toHaveBeenNthCalledWith(
    1,
    '/api/public-api/settings/project?scope_id=project-slug',
    expect.anything()
  );
  input('token_name', 'Monitor');
  select('token_lifetime', 'custom');
  input('token_custom_lifetime', '0');
  expect(button('Issue token').disabled).toBe(true);
  input('token_custom_lifetime', '61');
  request.mockImplementationOnce(async () =>
    Response.json({
      token: { ...token, scope: 'project', scope_id: 'project-id' },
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
        mode: 'read_only',
        lifetime: { kind: 'seconds', seconds: 61 }
      })
    })
  );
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
        can_issue_read_write: false
      },
      tokens: [{ ...token, can_rotate: false }]
    }
  );
  expect(target.querySelector('form:not([data-token-policy])')).toBeNull();
  expect(button('Rotate').disabled).toBe(true);
  expect(button('Revoke').disabled).toBe(false);
});

it('confirms rotation, clears the new secret on dismissal, then revokes the token', async () => {
  await render({ kind: 'team', id: 'team-id' }, { tokens: [token] });
  const confirm = vi.fn().mockReturnValueOnce(false).mockReturnValue(true);
  vi.stubGlobal('confirm', confirm);
  button('Rotate').click();
  expect(confirm).toHaveBeenCalledOnce();
  expect(request).toHaveBeenCalledTimes(2);

  request.mockImplementationOnce(async () =>
    Response.json({ token, secret: 'replacement-secret' })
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
      { ...token, revoked_at: '2026-12-06T01:00:00Z', can_revoke: false, can_rotate: false }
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
    target.querySelector<HTMLSelectElement>('select[name="token_mode"]'),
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
  expect(policy?.textContent).toContain('Effective policy');
  expect(policy?.textContent).toContain('Allowed');
  expect(policy?.textContent).toContain('Blocked');
  expect(policy?.querySelectorAll('select:disabled')).toHaveLength(3);
  expect(policy?.closest('[data-managed-readonly]')).toBeTruthy();
  expect(button('Save policy').disabled).toBe(true);
  expect(button('Save policy').closest('[data-managed-readonly]')).toBeTruthy();

  input('token_name', 'Reporter');
  expect(button('Issue token').disabled).toBe(false);
  expect(button('Issue token').closest('[data-managed-readonly]')).toBeNull();
});

it('shows inherited restrictions, saves allowed local changes, and refreshes token permissions', async () => {
  const permissions = {
    ...settings,
    can_issue_read_write: false,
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
  expect(inherited?.getAttribute('aria-describedby')).toBeTruthy();
  expect(target.textContent).toContain('Blocked by a broader policy');
  expect(button('Save policy').disabled).toBe(true);
  expect(button('Save policy').closest('[data-managed-readonly]')).toBeNull();

  request.mockImplementationOnce(async () =>
    Response.json({
      ...permissions,
      can_issue_read_only: false,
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
