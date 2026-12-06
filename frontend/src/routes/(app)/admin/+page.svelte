<script lang="ts">
  import { t, locale } from '$lib/i18n';
  import { untrack } from 'svelte';
  import { version } from '$app/env';
  import { invalidateAll } from '$app/navigation';
  import { api, errorMessage, type InstanceRole, type UpdateSettingsRequest } from '$lib/api';
  import { reportUnexpected } from '$lib/report';
  import { formatDate } from '$lib/format';
  import { authStore } from '$lib/stores/auth.svelte';
  import * as Card from '$lib/components/ui/card';
  import * as Tabs from '$lib/components/ui/tabs';
  import * as DropdownMenu from '$lib/components/ui/dropdown-menu';
  import { NativeSelect } from '$lib/components/ui/native-select';
  import { Badge } from '$lib/components/ui/badge';
  import { Button } from '$lib/components/ui/button';
  import { Input } from '$lib/components/ui/input';
  import { toast } from '$lib/components/ui/sonner';
  import ExternalLink from '@lucide/svelte/icons/external-link';
  import Check from '@lucide/svelte/icons/check';
  import Clock from '@lucide/svelte/icons/clock';
  import UserCheck from '@lucide/svelte/icons/user-check';
  import Trash2 from '@lucide/svelte/icons/trash-2';
  import Mail from '@lucide/svelte/icons/mail';
  import MailX from '@lucide/svelte/icons/mail-x';
  import PageTitle from '$lib/components/page-title.svelte';
  import RoleHint from '$lib/components/role-hint.svelte';
  import PageHeader from '$lib/components/page-header.svelte';
  import Avatar from '$lib/components/avatar.svelte';
  import TeamList from '$lib/components/team-list.svelte';
  import NotificationsPanel from '$lib/components/notifications-panel.svelte';
  import AuthenticationPanel from '$lib/components/authentication-panel.svelte';
  import ManagementCard from '$lib/components/management-card.svelte';
  import ManagedConfigBanner from '$lib/components/managed-config-banner.svelte';
  import ApiTokens from '$lib/components/api-tokens.svelte';
  import DefaultTeams from '$lib/components/default-teams.svelte';
  import Info from '@lucide/svelte/icons/info';
  import InfoTip from '$lib/components/info-tip.svelte';
  import type { PageData } from './$types';
  import { page } from '$app/state';

  // Admin — service settings, users, and teams overview.
  // Visible to instance managers (Owner | Manager); guarded in +page.ts.
  let { data }: { data: PageData } = $props();
  const activeTab = $derived.by(() => {
    const routeTab = page.url.pathname.split('/')[2];
    return routeTab === 'auth' ? 'authentication' : (routeTab ?? 'settings');
  });

  // Whether the current user is the instance Owner. Only an Owner may grant or
  // revoke the Owner role (the backend enforces this; the UI mirrors it).
  const isOwner = $derived(authStore.isOwner);

  // Number of Owners on the instance — used for last-Owner protection: the only
  // remaining Owner cannot be demoted (which would lock everyone out of
  // Owner-only operations).
  const ownerCount = $derived(data.users.filter((u) => u.stored_instance_role === 'owner').length);

  // Editable service-settings form state, seeded once from the loaded settings.
  // These are mutated locally before save, so they stay `$state` (not a derived
  // mirror); `untrack` makes the seed an explicit one-time read of `data` (not a
  // reactive dependency). After a successful save we `invalidateAll()` and
  // `reset()` re-syncs the form to the freshly persisted `data.settings` values.
  let orgName = $state(untrack(() => data.settings.org_name));
  let allowSignup = $state(untrack(() => data.settings.allow_signup));
  let saving = $state(false);

  const serviceEnv = $derived(data.settings.management?.settings.service_source === 'env');

  const smtp = $derived(data.settings.smtp);

  // Test-email state: an optional recipient (blank → the current admin) and an
  // in-flight flag so the button can show progress and avoid double-sends.
  let testRecipient = $state('');
  let sendingTest = $state(false);

  async function sendTestEmail() {
    sendingTest = true;
    try {
      const to = testRecipient.trim();
      const result = await api.settings.testEmail(to ? { to } : {});
      toast.success($t('test_email_sent', { values: { email: result.sent_to } }));
    } catch (err) {
      toast.error(errorMessage(err, $t('failed_to_send_test_email')));
      reportUnexpected(err);
    } finally {
      sendingTest = false;
    }
  }

  // Dirty only when an editable field differs from the persisted value.
  const dirty = $derived(
    orgName.trim() !== data.settings.org_name || allowSignup !== data.settings.allow_signup
  );

  async function save() {
    const name = orgName.trim();
    if (!name) {
      toast.error($t('organization_name_cannot_be_empty'));
      return;
    }

    const body: UpdateSettingsRequest = {};
    if (!serviceEnv && name !== data.settings.org_name) body.org_name = name;
    if (allowSignup !== data.settings.allow_signup) body.allow_signup = allowSignup;

    saving = true;
    try {
      await api.settings.update(body);
      toast.success($t('service_settings_saved'));
      await invalidateAll();
    } catch (err) {
      toast.error(errorMessage(err, $t('failed_to_save_settings')));
      reportUnexpected(err);
    } finally {
      saving = false;
    }
  }

  function reset() {
    orgName = data.settings.org_name;
    allowSignup = data.settings.allow_signup;
  }

  // Per-user in-flight flag so approve/reject buttons disable while the request
  // runs and we avoid double-submits.
  let busyUserId = $state<string | null>(null);

  // Count of accounts awaiting approval — surfaced on the Users tab label.

  async function approveUser(id: string) {
    busyUserId = id;
    try {
      await api.admin.approve(id);
      toast.success($t('account_approved'));
      await invalidateAll();
    } catch (err) {
      toast.error(errorMessage(err, $t('failed_to_approve_account')));
      reportUnexpected(err);
    } finally {
      busyUserId = null;
    }
  }

  // Whether the current user may change `role` for the user `u`. An Owner may
  // change anyone; a Manager may not touch an Owner nor grant Owner. The last
  // remaining Owner cannot be demoted away from Owner.
  function canEditRole(u: {
    id: string;
    instance_role: InstanceRole;
    role_locked: boolean;
  }): boolean {
    if (u.role_locked) return false;
    if (!isOwner && u.instance_role === 'owner') return false;
    return true;
  }

  // Whether `target` may be assigned `role` given the current actor and the
  // last-Owner rule. Disables individual <option>s in the selector.
  function roleOptionDisabled(u: { instance_role: InstanceRole }, role: InstanceRole): boolean {
    // Only an Owner can grant the Owner role.
    if (role === 'owner' && !isOwner) return true;
    // The last Owner cannot be demoted away from Owner.
    if (u.instance_role === 'owner' && role !== 'owner' && ownerCount <= 1) return true;
    return false;
  }

  async function changeRole(id: string, role: InstanceRole) {
    busyUserId = id;
    try {
      await api.admin.setRole(id, { instance_role: role });
      toast.success($t('role_updated'));
      await invalidateAll();
    } catch (err) {
      toast.error(errorMessage(err, $t('failed_to_update_role')));
      reportUnexpected(err);
      // Re-run the load so the (optimistically-changed) <select> snaps back to
      // the server's authoritative value on failure.
      await invalidateAll();
    } finally {
      busyUserId = null;
    }
  }

  async function rejectUser(id: string, email: string) {
    if (!confirm($t('reject_account_confirm', { values: { email } }))) return;
    busyUserId = id;
    try {
      await api.admin.remove(id);
      toast.success($t('account_rejected'));
      await invalidateAll();
    } catch (err) {
      toast.error(errorMessage(err, $t('failed_to_reject_account')));
      reportUnexpected(err);
    } finally {
      busyUserId = null;
    }
  }

  // Whether the current manager may delete `u`. Deleting an Owner is Owner-only
  // and the last Owner can never be deleted (matches the backend rules). Never
  // offer deletion of one's own account.
  function canDelete(
    u: { id: string; instance_role: InstanceRole; stored_instance_role: InstanceRole },
    isSelf: boolean
  ): boolean {
    if (isSelf) return false;
    if (u.instance_role === 'owner')
      return isOwner && (u.stored_instance_role !== 'owner' || ownerCount > 1);
    return true;
  }

  async function deleteUser(id: string, email: string) {
    if (!confirm($t('delete_account_confirm', { values: { email } }))) return;
    busyUserId = id;
    try {
      await api.admin.remove(id);
      toast.success($t('account_deleted'));
      await invalidateAll();
    } catch (err) {
      toast.error(errorMessage(err, $t('failed_to_delete_account')));
      reportUnexpected(err);
    } finally {
      busyUserId = null;
    }
  }
</script>

<PageTitle title={$t('admin')} />

<div class="space-y-6">
  <PageHeader title={$t('admin')}>
    {#snippet description()}
      {$t('instance_wide_settings_users_and_teams')}
    {/snippet}
  </PageHeader>

  <div class="admin-tabs">
    <Tabs.Root value={activeTab} class="gap-6">
      <Tabs.List>
        <Tabs.Trigger value="settings"><a href="/admin">{$t('service_settings')}</a></Tabs.Trigger>
        <span aria-hidden="true" class="bg-border h-4 w-px self-center"></span>
        <Tabs.Trigger value="notifications"
          ><a href="/admin/notifications">{$t('notifications_tab')}</a></Tabs.Trigger
        >
        <span aria-hidden="true" class="bg-border h-4 w-px self-center"></span>
        <Tabs.Trigger value="authentication"
          ><a href="/admin/auth">{$t('authentication')}</a></Tabs.Trigger
        >
        <span aria-hidden="true" class="bg-border h-4 w-px self-center"></span>
        <Tabs.Trigger value="users"><a href="/admin/users">{$t('users')}</a></Tabs.Trigger>
        <span aria-hidden="true" class="bg-border h-4 w-px self-center"></span>
        <Tabs.Trigger value="teams"><a href="/admin/teams">{$t('teams_b2ba35')}</a></Tabs.Trigger>
      </Tabs.List>

      <ManagedConfigBanner
        projectSource={data.settings.management?.settings.project_source}
        teamSource={data.settings.management?.settings.team_source}
        serviceSource={data.settings.management?.settings.service_source}
        notificationSource={data.notifications?.source}
        deployUrl={data.settings.deploy_url}
      />

      <Tabs.Content value="authentication">
        <AuthenticationPanel authentication={data.settings.authentication} />
      </Tabs.Content>

      <Tabs.Content value="notifications" class="space-y-6">
        {#if data.notifications}<NotificationsPanel view={data.notifications} />{/if}
        <Card.Root>
          <Card.Header><Card.Title>{$t('notifications_webhooks')}</Card.Title></Card.Header>
          <Card.Content class="space-y-2">
            <Badge variant={data.telemetry?.webhooks_enabled ? 'enabled' : 'disabled'}
              >{data.telemetry?.webhooks_enabled ? $t('enabled') : $t('disabled')}</Badge
            >
            <p class="text-muted-foreground text-sm">{$t('notifications_webhooks_help')}</p>
          </Card.Content>
        </Card.Root>
        <Card.Root>
          <Card.Header>
            <Card.Title>{$t('notifications_email')}</Card.Title>
            <Card.Description>
              {$t(
                'email_delivery_is_configured_via_environment_variables_and_shown_here_read_only'
              )}
            </Card.Description>
          </Card.Header>
          <Card.Content class="space-y-3">
            <div class="flex items-center gap-2">
              {#if smtp.enabled && smtp.configured}
                <Badge variant="enabled">
                  <Mail class="size-3" />
                  {$t('configured')}
                </Badge>
              {:else if !smtp.enabled}
                <Badge variant="disabled">{$t('disabled')}</Badge>
              {:else}
                <Badge variant="outline">
                  <MailX class="size-3" />
                  {$t('not_configured')}
                </Badge>
              {/if}
            </div>
            {#if smtp.enabled && smtp.configured}
              <dl class="grid grid-cols-[auto_1fr] gap-x-6 gap-y-1 text-sm">
                <dt class="text-muted-foreground">{$t('host')}</dt>
                <dd class="font-mono">{smtp.host ?? '—'}</dd>
                <dt class="text-muted-foreground">{$t('port')}</dt>
                <dd class="font-mono">{smtp.port ?? '—'}</dd>
                <dt class="text-muted-foreground">{$t('from')}</dt>
                <dd class="font-mono">{smtp.from ?? '—'}</dd>
              </dl>
              <div class="space-y-2 border-t pt-3">
                <p class="text-sm font-medium">{$t('send_a_test_email')}</p>
                <p class="text-muted-foreground text-sm">
                  {$t(
                    'verify_delivery_end_to_end_leave_the_field_blank_to_send_to_your_own_address'
                  )}
                </p>
                <div class="flex flex-wrap items-center gap-2">
                  <Input
                    type="email"
                    placeholder={$t('email_recipient_optional')}
                    bind:value={testRecipient}
                    class="max-w-xs"
                    disabled={sendingTest}
                  />
                  <Button
                    variant="outline"
                    size="sm"
                    onclick={sendTestEmail}
                    disabled={sendingTest}
                  >
                    <Mail class="size-4" />
                    {sendingTest ? $t('sending') : $t('send_test_email')}
                  </Button>
                </div>
              </div>
            {:else if smtp.enabled}
              <p class="text-muted-foreground text-sm">
                {$t('set')} <code class="font-mono">SMTP_HOST</code>
                {$t(
                  'and_related_variables_to_enable_email_notifications_and_invite_delivery_invite_l'
                )}
              </p>
            {:else}
              <p class="text-muted-foreground text-sm">
                {$t('email_delivery_disabled_by_smtp_enabled')}
              </p>
            {/if}
          </Card.Content>
        </Card.Root>
      </Tabs.Content>

      <!-- Service settings -->
      <Tabs.Content value="settings" class="space-y-6">
        {#if data.settings.management}<ManagementCard
            management={data.settings.management}
            invitesEnabled={data.telemetry?.invites_enabled}
          />{/if}
        <Card.Root>
          <Card.Header>
            <Card.Title>{$t('organization')}</Card.Title>
            <Card.Description>{$t('the_display_name_shown_across_the_instance')}</Card.Description>
          </Card.Header>
          <Card.Content class="space-y-4">
            <div class="grid gap-2">
              <div class="flex items-center gap-1.5">
                <label for="org-name" class="text-sm font-medium">{$t('organization_name')}</label>
                <InfoTip text={$t('tip_org_name')} />
              </div>
              <Input
                id="org-name"
                bind:value={orgName}
                class="max-w-sm"
                data-managed-readonly={serviceEnv || undefined}
                disabled={saving || serviceEnv}
              />
            </div>
          </Card.Content>
        </Card.Root>

        <Card.Root>
          <Card.Header>
            <Card.Title>{$t('registration')}</Card.Title>
            <Card.Description>
              {$t('control_whether_new_users_can_register_without_an_invite')}
            </Card.Description>
          </Card.Header>
          <Card.Content>
            <div class="flex items-center justify-between gap-4 rounded-lg border p-4">
              <div class="space-y-0.5">
                <p class="flex items-center gap-1.5 text-sm font-medium">
                  {$t('allow_public_sign_up')}<InfoTip text={$t('tip_allow_signup')} />
                </p>
                <p class="text-muted-foreground text-sm">
                  {$t('when_off_accounts_are_created_only_via_invite')}
                </p>
              </div>
              <Button
                variant={allowSignup ? 'default' : 'outline'}
                size="sm"
                data-managed-readonly={serviceEnv ||
                  data.telemetry?.team_management_source === 'yaml' ||
                  undefined}
                disabled={saving || serviceEnv || data.telemetry?.team_management_source === 'yaml'}
                aria-pressed={allowSignup}
                onclick={() => (allowSignup = !allowSignup)}
              >
                {#if allowSignup}
                  <Check class="size-4" />
                  {$t('enabled')}
                {:else}
                  {$t('disabled')}
                {/if}
              </Button>
            </div>
          </Card.Content>
        </Card.Root>

        {#if data.settings.deploy_url}
          <Card.Root>
            <Card.Header>
              <Card.Title>{$t('deploy_config_title')}</Card.Title>
              <Card.Description>{$t('deploy_config_help')}</Card.Description>
            </Card.Header>
            <Card.Content>
              <Button
                href={data.settings.deploy_url}
                target="_blank"
                rel="noopener noreferrer"
                variant="outline"
              >
                {$t('deploy_config_view')}
                <ExternalLink class="size-4" />
              </Button>
            </Card.Content>
          </Card.Root>
        {/if}

        <div class="flex items-center gap-2">
          <Button
            onclick={save}
            data-managed-readonly={serviceEnv || undefined}
            disabled={serviceEnv || !dirty || saving}
          >
            {saving ? $t('saving') : $t('save_changes')}
          </Button>
          <Button variant="ghost" onclick={reset} disabled={!dirty || saving}>{$t('reset')}</Button>
        </div>
        <ApiTokens scope={{ kind: 'instance' }} admin />
      </Tabs.Content>

      <!-- Users overview: same roster layout as team members. -->
      <Tabs.Content value="users" class="space-y-6">
        {#if data.telemetry?.team_management_source !== 'yaml'}
          <DefaultTeams
            teams={data.teams}
            defaultTeamIds={data.settings.default_team_ids}
            readonly={serviceEnv}
          />
        {/if}
        <Card.Root class="shadow-sm">
          <Card.Header>
            <div class="flex items-center gap-1.5">
              <Card.Title>{$t('users_57f2b1')}</Card.Title>
              <DropdownMenu.Root>
                <DropdownMenu.Trigger>
                  <button
                    type="button"
                    class="text-muted-foreground hover:text-foreground transition-colors"
                    aria-label={$t('what_can_each_role_do')}
                  >
                    <Info class="size-4" />
                  </button>
                </DropdownMenu.Trigger>
                <DropdownMenu.Content align="start" class="w-80 p-3">
                  <RoleHint scope="instance" />
                </DropdownMenu.Content>
              </DropdownMenu.Root>
            </div>
            <Card.Description>{$t('all_accounts_on_this_instance')}</Card.Description>
          </Card.Header>
          <Card.Content>
            {#if data.users.length === 0}
              <p class="text-muted-foreground text-sm">{$t('no_users_yet')}</p>
            {:else}
              <div class="divide-border/60 divide-y">
                {#each data.users as u (u.id)}
                  {@const isSelf = authStore.user != null && u.id === authStore.user.id}
                  <div class="flex flex-wrap items-center gap-3 py-3 first:pt-0 last:pb-0">
                    <Avatar name={u.display_name} id={u.id} />
                    <div class="min-w-0 flex-1">
                      <p class="flex items-center gap-2 font-medium">
                        <span class="truncate">{u.display_name}</span>
                        {#if isSelf}
                          <span class="text-muted-foreground text-xs font-normal">{$t('you')}</span>
                        {/if}
                        {#if u.status === 'pending'}
                          <Badge variant="secondary">
                            <Clock class="size-3" />
                            {$t('pending_96f608')}
                          </Badge>
                        {/if}
                      </p>
                      <p class="text-muted-foreground truncate text-sm">
                        {u.email}
                        {$t('joined')}
                        {formatDate(u.created_at, $locale)}
                        {#if !u.notifications_enabled}
                          {$t('notifications_off')}
                        {/if}
                      </p>
                    </div>
                    {#if canEditRole(u)}
                      <NativeSelect
                        aria-label={$t('instance_role_for', { values: { name: u.display_name } })}
                        value={u.instance_role}
                        disabled={busyUserId === u.id}
                        onchange={(e) => changeRole(u.id, e.currentTarget.value as InstanceRole)}
                        class="shrink-0"
                      >
                        <option value="owner" disabled={roleOptionDisabled(u, 'owner')}
                          >{$t('owner')}</option
                        >
                        <option value="manager" disabled={roleOptionDisabled(u, 'manager')}
                          >{$t('manager')}</option
                        >
                        <option value="member" disabled={roleOptionDisabled(u, 'member')}
                          >{$t('member')}</option
                        >
                      </NativeSelect>
                    {:else}
                      <Badge
                        variant="outline"
                        class={u.instance_role === 'owner'
                          ? 'text-primary shrink-0 capitalize'
                          : 'shrink-0 capitalize'}
                      >
                        {$t(u.instance_role)}
                      </Badge>
                    {/if}
                    {#if u.status === 'pending'}
                      <div class="flex shrink-0 items-center gap-2">
                        <Button
                          variant="default"
                          size="sm"
                          disabled={busyUserId === u.id}
                          onclick={() => approveUser(u.id)}
                        >
                          <UserCheck class="size-4" />
                          {$t('approve')}
                        </Button>
                        <Button
                          variant="outline"
                          size="sm"
                          disabled={busyUserId === u.id || isSelf}
                          onclick={() => rejectUser(u.id, u.email)}
                        >
                          <Trash2 class="size-4" />
                          {$t('reject')}
                        </Button>
                      </div>
                    {:else if canDelete(u, isSelf)}
                      <Button
                        variant="ghost"
                        size="icon"
                        class="text-destructive hover:text-destructive size-8 shrink-0"
                        title={$t('delete_account')}
                        aria-label={`Delete account ${u.email}`}
                        disabled={busyUserId === u.id}
                        onclick={() => deleteUser(u.id, u.email)}
                      >
                        <Trash2 class="size-4" />
                      </Button>
                    {:else}
                      <span class="size-8 shrink-0" aria-hidden="true"></span>
                    {/if}
                  </div>
                {/each}
              </div>
            {/if}
          </Card.Content>
        </Card.Root>
      </Tabs.Content>

      <!-- Teams overview -->
      <Tabs.Content value="teams">
        {#if data.teams.length === 0}
          <p class="text-muted-foreground text-sm">{$t('no_teams_yet')}</p>
        {:else}
          <TeamList teams={data.teams} />
        {/if}
      </Tabs.Content>
    </Tabs.Root>
  </div>

  <div class="flex items-center justify-center gap-2 border-t pt-4 select-none">
    <span class="text-muted-foreground/75 text-xs"
      >v{version}{__GIT_COMMIT__ ? ` (${__GIT_COMMIT__})` : ''}</span
    >
    <span class="text-muted-foreground/50 text-xs">|</span>
    <a
      href="https://github.com/lebe-dev/soika"
      target="_blank"
      rel="noopener noreferrer"
      class="text-muted-foreground/75 hover:text-foreground flex items-center gap-1 text-xs underline transition-colors"
    >
      GitHub
      <ExternalLink class="size-2.5" />
    </a>
  </div>
</div>

<style>
  .admin-tabs :global([data-managed-config-banner]) {
    transition: border-color 250ms ease;
  }

  /* Disabled buttons normally suppress pointer hit testing. Keep managed controls
     hoverable so their configuration notice can explain the disabled state. */
  .admin-tabs :global([data-managed-readonly]:disabled),
  .admin-tabs :global([data-managed-readonly] :disabled) {
    pointer-events: auto;
  }

  .admin-tabs:has(:global([data-managed-readonly]:disabled:hover)),
  .admin-tabs:has(:global([data-managed-readonly] :disabled:hover)),
  .admin-tabs:has(:global([data-managed-readonly] label:hover)),
  .admin-tabs:has(:global([data-slot='badge'][data-variant='disabled']:hover)),
  .admin-tabs:has(:global([data-slot='badge'][data-variant='enabled']:hover)) {
    & :global([data-managed-config-banner]) {
      border-color: var(--primary);
      animation: managed-border 2s ease-in-out infinite;
    }
  }

  @keyframes managed-border {
    0%,
    100% {
      border-color: var(--primary);
    }
    50% {
      border-color: color-mix(in oklab, var(--primary) 35%, #b36cff);
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .admin-tabs :global([data-managed-config-banner]) {
      transition: none;
      animation: none !important;
    }
  }
</style>
