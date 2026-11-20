import * as Sentry from '@sentry/svelte';
import { ApiError } from '$lib/api/client';

/**
 * Whether a failure is an expected client-side outcome rather than a fault:
 * a 4xx `ApiError` from the JSON API (expired session, missing or forbidden
 * resource), or a SvelteKit error carrying a 4xx `status` — `error(status, …)`
 * thrown by a load, or a framework error such as a 404 route.
 *
 * These are shown to the user (toast or error page) and intentionally kept out
 * of Sentry, which is reserved for 5xx responses and genuine failures.
 */
export function isExpectedClientError(err: unknown): boolean {
  if (err instanceof ApiError) return err.status < 500;
  const status = (err as { status?: unknown } | null | undefined)?.status;
  return typeof status === 'number' && status >= 400 && status < 500;
}

/**
 * Report an unexpected error to Sentry.
 *
 * Expected client errors (see {@link isExpectedClientError}) are toast-only and
 * intentionally NOT reported, to avoid noise. Everything else — non-`ApiError`
 * failures and 5xx server errors — is captured. Safe to call when Sentry is
 * uninitialized: `captureException` is a no-op in that case.
 */
export function reportUnexpected(err: unknown): void {
  if (isExpectedClientError(err)) return;
  Sentry.captureException(err);
}
