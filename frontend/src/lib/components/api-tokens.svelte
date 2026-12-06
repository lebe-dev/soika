<script lang="ts">
  import { onMount } from 'svelte';
  import { errorMessage } from '$lib/api/client';
  import {
    publicApiTokens,
    type IssuancePolicy,
    type PublicApiScope,
    type PublicApiToken,
    type PublicApiTokenLifetime,
    type PublicApiTokenPermission,
    type PublicApiTokenSettings
  } from '$lib/api/public-api';
  import { formatDateTime } from '$lib/format';
  import { locale, t } from '$lib/i18n';
  import ApiTokenPolicy from '$lib/components/api-token-policy.svelte';
  import CopyField from '$lib/components/copy-field.svelte';
  import { Button } from '$lib/components/ui/button';
  import * as Card from '$lib/components/ui/card';
  import { Input } from '$lib/components/ui/input';
  import { NativeSelect } from '$lib/components/ui/native-select';

  let {
    scope,
    admin,
    onSettingsChange
  }: {
    scope: PublicApiScope;
    admin: boolean;
    onSettingsChange?: (settings: PublicApiTokenSettings | null) => void;
  } = $props();
  const fieldId = $props.id();
  const controller = new AbortController();
  const signal = controller.signal;
  const secondsPerDay = 86_400;
  const permissionGroups = [
    { resource: 'projects', permissions: ['projects:read', 'projects:rename', 'projects:create'] },
    {
      resource: 'issues',
      permissions: ['issues:read', 'issues:resolve', 'issues:unresolve', 'issues:mute']
    },
    { resource: 'events', permissions: ['events:read'] },
    { resource: 'teams', permissions: ['teams:read', 'teams:create'] },
    {
      resource: 'team_members',
      permissions: ['team_members:read', 'team_members:add', 'team_members:remove']
    },
    { resource: 'users', permissions: ['users:read', 'users:create'] }
  ] satisfies { resource: string; permissions: PublicApiTokenPermission[] }[];

  type TokenView =
    | { kind: 'loading' }
    | { kind: 'error'; message: string }
    | { kind: 'ready'; settings: PublicApiTokenSettings; tokens: PublicApiToken[] };

  let view = $state<TokenView>({ kind: 'loading' });
  let busy = $state(false);
  let actionError = $state('');
  let secret = $state('');
  let name = $state('');
  let selectedPermissions = $state<PublicApiTokenPermission[]>([]);
  let lifetimeOption = $state<'7' | '30' | '90' | 'never' | 'custom'>('30');
  let customSeconds = $state<number | undefined>(undefined);

  const lifetime = $derived.by((): PublicApiTokenLifetime | null => {
    if (lifetimeOption === 'never') return { kind: 'never' };
    const seconds =
      lifetimeOption === 'custom' ? customSeconds : Number(lifetimeOption) * secondsPerDay;
    if (seconds === undefined || !Number.isSafeInteger(seconds) || seconds <= 0) return null;
    return { kind: 'seconds', seconds };
  });
  const availablePermissions = $derived(
    view.kind === 'ready' ? view.settings.available_permissions : []
  );
  const availableGroups = $derived(
    permissionGroups
      .map(({ resource, permissions }) => ({
        resource,
        permissions: permissions.filter((permission) => availablePermissions.includes(permission))
      }))
      .filter(({ permissions }) => permissions.length > 0)
  );
  const canIssue = $derived(availablePermissions.length > 0);
  const visible = $derived(
    admin ||
      view.kind === 'error' ||
      (view.kind === 'ready' && (canIssue || view.tokens.length > 0))
  );
  const actionsDisabled = $derived(
    view.kind !== 'ready' || !view.settings.enabled || busy || secret !== ''
  );

  async function load() {
    view = { kind: 'loading' };
    try {
      const settings = await publicApiTokens.settings(scope, signal);
      const tokens = settings.enabled ? await publicApiTokens.list(scope, signal) : [];
      view = { kind: 'ready', settings, tokens };
    } catch (err) {
      if (!signal.aborted)
        view = { kind: 'error', message: errorMessage(err, $t('api_tokens_load_failed')) };
    }
  }

  onMount(() => {
    void load();
    return () => {
      controller.abort();
      onSettingsChange?.(null);
    };
  });

  $effect(() => {
    onSettingsChange?.(view.kind === 'ready' && visible ? view.settings : null);
  });

  function hasWritePermission(permissions: PublicApiTokenPermission[]) {
    return permissions.some((permission) => !permission.endsWith(':read'));
  }

  function mayIssue(settings: PublicApiTokenSettings, permissions: PublicApiTokenPermission[]) {
    return (
      permissions.length > 0 &&
      permissions.every((permission) => settings.available_permissions.includes(permission)) &&
      (hasWritePermission(permissions)
        ? settings.can_issue_read_write
        : settings.can_issue_read_only)
    );
  }

  function permissionLabel(permission: PublicApiTokenPermission) {
    return $t(`api_token_permission_${permission.replace(':', '_')}`);
  }

  function formatPermissions(permissions: PublicApiTokenPermission[]) {
    return new Intl.ListFormat($locale).format(permissions.map(permissionLabel));
  }

  async function savePolicy(policy: IssuancePolicy) {
    if (view.kind !== 'ready' || busy || secret || !view.settings.can_edit_policy) return null;
    const current = view;
    busy = true;
    actionError = '';
    try {
      const settings = await publicApiTokens.setPolicy(scope, policy, signal);
      if (signal.aborted) return null;
      current.settings = settings;
      selectedPermissions = selectedPermissions.filter((permission) =>
        settings.available_permissions.includes(permission)
      );
      try {
        current.tokens = settings.enabled ? await publicApiTokens.list(scope, signal) : [];
      } catch (err) {
        if (!signal.aborted) actionError = errorMessage(err, $t('api_tokens_load_failed'));
      }
      return signal.aborted ? null : settings;
    } finally {
      busy = false;
    }
  }

  function canSubmit() {
    const length = Array.from(name.trim()).length;
    return (
      view.kind === 'ready' &&
      !actionsDisabled &&
      mayIssue(view.settings, selectedPermissions) &&
      lifetime !== null &&
      length > 0 &&
      length <= 64
    );
  }

  async function issue(event: SubmitEvent) {
    event.preventDefault();
    if (view.kind !== 'ready' || !canSubmit() || lifetime === null) return;
    const current = view;
    busy = true;
    actionError = '';
    try {
      const issued = await publicApiTokens.issue(
        scope,
        { name: name.trim(), permissions: selectedPermissions, lifetime },
        signal
      );
      if (signal.aborted) return;
      current.tokens = [issued.token, ...current.tokens];
      secret = issued.secret;
      name = '';
      selectedPermissions = [];
    } catch (err) {
      if (!signal.aborted) actionError = errorMessage(err, $t('api_token_issue_failed'));
    } finally {
      busy = false;
    }
  }

  async function rotate(token: PublicApiToken) {
    if (
      view.kind !== 'ready' ||
      actionsDisabled ||
      !token.can_rotate ||
      !mayIssue(view.settings, token.permissions)
    )
      return;
    if (
      !confirm(
        $t('api_token_rotate_confirm', {
          values: { name: token.name, permissions: formatPermissions(token.permissions) }
        })
      )
    )
      return;
    const current = view;
    busy = true;
    actionError = '';
    try {
      const issued = await publicApiTokens.rotate(scope, token.id, signal);
      if (signal.aborted) return;
      current.tokens = current.tokens.map((existing) =>
        existing.id === token.id ? issued.token : existing
      );
      secret = issued.secret;
    } catch (err) {
      if (!signal.aborted) actionError = errorMessage(err, $t('api_token_rotate_failed'));
    } finally {
      busy = false;
    }
  }

  function isExpired(expiresAt: string) {
    const time = Date.parse(expiresAt);
    return !Number.isNaN(time) && time <= Date.now();
  }

  async function revoke(token: PublicApiToken) {
    if (view.kind !== 'ready' || actionsDisabled || !token.can_revoke) return;
    if (!confirm($t('api_token_revoke_confirm', { values: { name: token.name } }))) return;
    const current = view;
    busy = true;
    actionError = '';
    try {
      await publicApiTokens.revoke(scope, token.id, signal);
      if (signal.aborted) return;
      current.tokens = current.tokens.map((existing) =>
        existing.id === token.id
          ? {
              ...existing,
              revoked_at: new Date().toISOString(),
              can_rotate: false,
              can_revoke: false
            }
          : existing
      );
    } catch (err) {
      if (!signal.aborted) actionError = errorMessage(err, $t('api_token_revoke_failed'));
      busy = false;
      return;
    }
    try {
      current.tokens = await publicApiTokens.list(scope, signal);
    } catch (err) {
      if (!signal.aborted) actionError = errorMessage(err, $t('api_tokens_load_failed'));
    } finally {
      busy = false;
    }
  }
</script>

{#if visible}
  <Card.Root id="api-tokens">
    <Card.Header>
      <Card.Title>{$t('api_tokens')}</Card.Title>
    </Card.Header>
    <Card.Content class="space-y-4">
      {#if view.kind === 'loading'}
        <p role="status" class="text-muted-foreground text-sm">{$t('loading')}</p>
      {:else if view.kind === 'error'}
        <p role="alert" class="text-destructive text-sm">{view.message}</p>
        <Button variant="outline" onclick={load}>{$t('api_tokens_retry')}</Button>
      {:else}
        {@const managed = !view.settings.enabled}
        {#if secret}
          <div class="space-y-2">
            <p class="text-sm">{$t('api_token_save_secret')}</p>
            <CopyField block value={secret} label={$t('api_token_secret')} />
            <Button variant="outline" onclick={() => (secret = '')}>{$t('api_token_done')}</Button>
          </div>
        {/if}

        {#if actionError}
          <p role="alert" class="text-destructive text-sm">{actionError}</p>
        {/if}

        {#if canIssue || (managed && admin)}
          <form
            class="grid gap-3 sm:grid-cols-2"
            data-managed-readonly={managed || undefined}
            onsubmit={issue}
          >
            <div class="grid gap-1.5">
              <label for={`${fieldId}-name`} class="text-sm font-medium">{$t('name')}</label>
              <Input
                id={`${fieldId}-name`}
                name="token_name"
                bind:value={name}
                maxlength={64}
                required
                autocomplete="off"
                disabled={actionsDisabled}
              />
            </div>
            <div class="grid gap-1.5">
              <label for={`${fieldId}-lifetime`} class="text-sm font-medium"
                >{$t('api_token_lifetime')}</label
              >
              <NativeSelect
                id={`${fieldId}-lifetime`}
                name="token_lifetime"
                bind:value={lifetimeOption}
                disabled={actionsDisabled}
              >
                <option value="7">{$t('api_token_days', { values: { count: 7 } })}</option>
                <option value="30">{$t('api_token_days', { values: { count: 30 } })}</option>
                <option value="90">{$t('api_token_days', { values: { count: 90 } })}</option>
                <option value="custom">{$t('api_token_custom')}</option>
                <option value="never">{$t('api_token_never')}</option>
              </NativeSelect>
            </div>
            {#if lifetimeOption === 'custom'}
              <div class="grid gap-1.5">
                <label for={`${fieldId}-custom`} class="text-sm font-medium"
                  >{$t('api_token_custom_seconds')}</label
                >
                <Input
                  id={`${fieldId}-custom`}
                  name="token_custom_lifetime"
                  type="number"
                  min="1"
                  step="1"
                  required
                  bind:value={customSeconds}
                  disabled={actionsDisabled}
                />
              </div>
            {/if}
            {#if availableGroups.length}
              <fieldset class="grid gap-3 sm:col-span-2">
                <legend class="mb-2 text-sm font-medium">{$t('api_token_permissions')}</legend>
                <div class="border-hairline grid gap-3 border-y py-2 sm:grid-cols-2 lg:grid-cols-3">
                  {#each availableGroups as group (group.resource)}
                    <fieldset class="min-w-0">
                      <legend class="text-muted-foreground text-sm">
                        {$t(`api_token_resource_${group.resource}`)}
                      </legend>
                      {#each group.permissions as permission (permission)}
                        <label class="flex min-h-8 items-center gap-2 text-sm">
                          <input
                            type="checkbox"
                            name="token_permissions"
                            value={permission}
                            bind:group={selectedPermissions}
                            disabled={actionsDisabled}
                            class="accent-primary size-4 shrink-0"
                          />
                          {permissionLabel(permission)}
                        </label>
                      {/each}
                    </fieldset>
                  {/each}
                </div>
                {#if !managed && !view.settings.can_issue_read_only && selectedPermissions.length && !hasWritePermission(selectedPermissions)}
                  <p class="text-muted-foreground text-sm">
                    {$t('api_token_write_permission_required')}
                  </p>
                {/if}
              </fieldset>
            {/if}
            <div class="sm:col-span-2">
              <Button type="submit" disabled={!canSubmit()}>{$t('api_token_issue')}</Button>
            </div>
          </form>
        {/if}

        {#if view.tokens.length}
          <ul class="divide-hairline divide-y">
            {#each view.tokens as token (token.id)}
              <li class="flex flex-wrap items-start justify-between gap-3 py-3">
                <div class="min-w-0 grow basis-48">
                  <span class="font-medium wrap-anywhere">{token.name}</span>
                  <p class="text-sm">{formatPermissions(token.permissions)}</p>
                  <p class="text-muted-foreground text-sm">
                    {#if token.revoked_at}
                      {$t('api_token_revoked')}
                    {:else if token.expires_at}
                      {$t(isExpired(token.expires_at) ? 'api_token_expired' : 'api_token_expires', {
                        values: { date: formatDateTime(token.expires_at, undefined, $locale) }
                      })}
                    {:else}
                      {$t('api_token_no_expiry')}
                    {/if}
                  </p>
                </div>
                {#if !token.revoked_at}
                  <div class="flex gap-2" data-managed-readonly={managed || undefined}>
                    <Button
                      variant="outline"
                      size="sm"
                      disabled={actionsDisabled ||
                        !token.can_rotate ||
                        !mayIssue(view.settings, token.permissions)}
                      onclick={() => rotate(token)}
                    >
                      {$t('api_token_rotate')}
                    </Button>
                    <Button
                      variant="destructive"
                      size="sm"
                      disabled={actionsDisabled || !token.can_revoke}
                      onclick={() => revoke(token)}
                    >
                      {$t('api_token_revoke')}
                    </Button>
                  </div>
                {/if}
              </li>
            {/each}
          </ul>
        {:else if view.settings.enabled}
          <p class="text-muted-foreground text-sm">{$t('api_tokens_empty')}</p>
        {/if}
        <ApiTokenPolicy
          settings={view.settings}
          scope={scope.kind}
          {admin}
          disabled={busy || Boolean(secret)}
          onsave={savePolicy}
        />
      {/if}
    </Card.Content>
  </Card.Root>
{/if}
