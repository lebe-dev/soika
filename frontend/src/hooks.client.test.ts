// Tests for the client `handleError` hook: expected navigation failures
// (`error(…)` from a load, and 4xx `ApiError`s such as an expired session)
// drive the error page but are NOT reported to Sentry. Only 5xx responses and
// genuine JS failures are captured.

import { beforeEach, describe, expect, it, vi } from 'vitest';

const captureException = vi.fn();
vi.mock('@sentry/svelte', () => ({
  captureException: (...args: unknown[]) => captureException(...args)
}));
vi.mock('$lib/i18n', () => ({
  translate: (key: string) => key,
  currentLocale: () => 'en'
}));

import type { HandleClientError } from '@sveltejs/kit/hooks';
import { ApiError } from '$lib/api/client';
import { handleError } from './hooks.client';

function call(kind: 'app' | 'framework' | 'unknown', error: unknown) {
  return handleError({ kind, error, event: {} } as unknown as Parameters<HandleClientError>[0]);
}

beforeEach(() => {
  captureException.mockClear();
});

describe('handleError', () => {
  it('keeps an expired-session 401 out of Sentry and shows the API message', () => {
    const err = new ApiError(401, 'authentication error: missing or invalid session', null);

    expect(call('unknown', err)).toEqual({
      message: 'authentication error: missing or invalid session'
    });
    expect(captureException).not.toHaveBeenCalled();
  });

  it('keeps other 4xx ApiErrors out of Sentry', () => {
    expect(call('unknown', new ApiError(403, 'No access', null))).toEqual({ message: 'No access' });
    expect(call('unknown', new ApiError(404, 'Project not found', null))).toEqual({
      message: 'Project not found'
    });
    expect(captureException).not.toHaveBeenCalled();
  });

  it('keeps `error(…)` results out of Sentry and preserves their message', () => {
    expect(call('app', { status: 404, message: 'Project not found' })).toEqual({});
    expect(captureException).not.toHaveBeenCalled();
  });

  it('keeps framework 4xx errors out of Sentry and preserves their message', () => {
    expect(call('framework', { status: 404, message: 'Not found' })).toEqual({});
    expect(captureException).not.toHaveBeenCalled();
  });

  it('reports a 5xx ApiError', () => {
    const err = new ApiError(500, 'server error', null);

    expect(call('unknown', err)).toEqual({ message: 'unexpected_error' });
    expect(captureException).toHaveBeenCalledWith(err);
  });

  it('reports an unexpected failure', () => {
    const err = new TypeError('boom');

    expect(call('unknown', err)).toEqual({ message: 'unexpected_error' });
    expect(captureException).toHaveBeenCalledWith(err);
  });
});
