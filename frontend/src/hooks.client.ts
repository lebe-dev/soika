// Client-side error hook. SvelteKit calls `handleError` for uncaught
// load/render errors; reporting them here routes those failures to Sentry with
// the active route attached. Sentry's `init` lives in `$lib/sentry` (gated on
// the authenticated client config) — we only capture, never initialize, so
// nothing is sent until the SDK has been initialized post sign-in.
//
// Not every error that reaches this hook is a bug. Errors raised deliberately
// by a load with `error(status, …)` (a deleted or unknown project, no access)
// and 4xx API responses (a session that expired while the tab was open) are
// ordinary navigation outcomes: they render the error page with their own
// message and are not reported. Only 5xx responses and genuine failures are.

import { translate } from '$lib/i18n';
import { ApiError, errorMessage } from '$lib/api/client';
import { isExpectedClientError } from '$lib/report';
import * as Sentry from '@sentry/svelte';
import type { HandleClientError } from '@sveltejs/kit/hooks';

export const handleError: HandleClientError = ({ kind, error }) => {
  if (kind === 'app') return {};

  if (isExpectedClientError(error)) {
    // Surface what actually happened ("Project not found", "No access", an
    // expired session) instead of the generic unexpected-error message.
    return error instanceof ApiError
      ? { message: errorMessage(error, translate('unexpected_error')) }
      : {};
  }

  Sentry.captureException(error);
  return { message: translate('unexpected_error') };
};
