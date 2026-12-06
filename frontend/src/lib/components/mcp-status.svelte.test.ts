// @vitest-environment jsdom
import { afterEach, expect, it } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import { setLocale } from '$lib/i18n';
import type { ServiceSettings } from '$lib/api';
import McpStatus from './mcp-status.svelte';

const target = document.createElement('div');
let component: ReturnType<typeof mount> | undefined;

afterEach(async () => {
  if (component) await unmount(component);
  component = undefined;
  target.replaceChildren();
  setLocale('en');
});

function render(status: ServiceSettings['mcp']) {
  flushSync(() => {
    component = mount(McpStatus, { target, props: { status } });
  });
  expect(target.querySelector('h2')?.textContent).toBe('MCP');
  expect(target.querySelector('button, input, select')).toBeNull();
}

it('shows the enabled MCP endpoint when both deployment settings are on', () => {
  render({ available: true, configured_enabled: true, public_api_enabled: true });

  expect(target.querySelector('[data-slot="badge"]')?.textContent).toBe('Enabled');
  expect(target.querySelector('code')?.textContent).toBe('/api/mcp');
});

it.each([
  {
    configured_enabled: false,
    public_api_enabled: true,
    reasons: ['MCP is disabled in the deployment configuration.']
  },
  {
    configured_enabled: true,
    public_api_enabled: false,
    reasons: ['MCP requires the Public API, which is disabled.']
  },
  {
    configured_enabled: false,
    public_api_enabled: false,
    reasons: [
      'MCP is disabled in the deployment configuration.',
      'MCP requires the Public API, which is disabled.'
    ]
  }
])('shows the MCP status and each blocker for %j', ({ reasons, ...status }) => {
  render({ ...status, available: false });

  expect(target.querySelector('[data-slot="badge"]')?.textContent).toBe('Disabled');
  expect(
    [...target.querySelectorAll('[data-slot="card-description"] span')].map(
      (reason) => reason.textContent
    )
  ).toEqual(reasons);
});

it('localizes the disabled Public API state in Russian', () => {
  setLocale('ru');
  render({ available: false, configured_enabled: true, public_api_enabled: false });

  expect(target.querySelector('[data-slot="badge"]')?.textContent).toBe('Отключено');
  expect(target.textContent).toContain('Для MCP требуется публичный API, который отключён.');
});
