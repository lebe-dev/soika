// @vitest-environment jsdom
// Regression coverage for deleting a project from its settings page: the
// success flow must navigate away without re-running the loads of the route it
// just deleted. Re-running them (`invalidateAll()` before `goto`) makes the
// project layout fetch `/api/projects/{id}`, receive 404 "Project not found"
// and surface that as an error toast plus a Sentry event.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import { goto, invalidateAll } from '$app/navigation';
import { projects } from '$lib/api';
import { setLocale } from '$lib/i18n';
import { reportUnexpected } from '$lib/report';
import { toast } from '$lib/components/ui/sonner';
import type { PageData } from './$types';
import Page from './+page.svelte';

vi.mock('$app/navigation', () => ({ goto: vi.fn(), invalidateAll: vi.fn() }));
vi.mock('$lib/api', async () => {
  const actual = await vi.importActual<typeof import('$lib/api')>('$lib/api');
  return {
    ...actual,
    projects: { ...actual.projects, remove: vi.fn() }
  };
});
vi.mock('$lib/report', () => ({ reportUnexpected: vi.fn() }));
vi.mock('$lib/components/ui/sonner', () => ({
  toast: { success: vi.fn(), error: vi.fn() }
}));

const remove = vi.mocked(projects.remove);

const data = {
  project: {
    id: 'appfactory-dev',
    team_id: 't1',
    name: 'appfactory-dev',
    slug: 'appfactory-dev',
    dsn_public_key: 'key',
    dsn: 'https://key@example.test/1',
    retention_events: 1000,
    retention_days: 0,
    muted: false,
    webhook_url: null,
    created_at: '2026-11-01T00:00:00Z',
    updated_at: '2026-11-01T00:00:00Z',
    issues: []
  },
  issues: [],
  effectiveRole: 'admin',
  telemetry: { project_management_source: 'ui', webhooks_enabled: true },
  alertmanagerTest: { enabled: false },
  alertmanagerSeverity: { mode: 'fixed', severity: null },
  alertmanagerInterval: { interval_seconds: null, effective_interval_seconds: 60 },
  muteRules: [],
  teamOptions: [],
  config: { teams: [] },
  user: null
} as unknown as PageData;

let component: ReturnType<typeof mount>;
let target: HTMLDivElement;

function render() {
  flushSync(() => {
    component = mount(Page, { target, props: { data } });
  });
}

function deleteButton(): HTMLButtonElement {
  const button = [...target.querySelectorAll('button')].find((candidate) =>
    candidate.textContent?.includes('Delete project')
  );
  if (!button) throw new Error('delete project button not rendered');
  return button;
}

beforeEach(() => {
  vi.clearAllMocks();
  setLocale('en');
  vi.stubGlobal('confirm', () => true);
  target = document.createElement('div');
  document.body.appendChild(target);
});

afterEach(async () => {
  await unmount(component);
  target.remove();
  vi.unstubAllGlobals();
  setLocale('en');
});

describe('deleting a project', () => {
  it('navigates to the dashboard without re-running the deleted project load', async () => {
    remove.mockResolvedValue(undefined);
    render();

    deleteButton().click();

    await vi.waitFor(() => expect(goto).toHaveBeenCalledWith('/', { refreshAll: true }));
    expect(invalidateAll).not.toHaveBeenCalled();
    expect(reportUnexpected).not.toHaveBeenCalled();
    expect(toast.error).not.toHaveBeenCalled();
  });

  it('keeps the page and reports a failure when the delete request fails', async () => {
    const failure = new Error('boom');
    remove.mockRejectedValue(failure);
    render();

    deleteButton().click();

    await vi.waitFor(() => expect(reportUnexpected).toHaveBeenCalledWith(failure));
    expect(goto).not.toHaveBeenCalled();
    expect(toast.error).toHaveBeenCalled();
  });
});
