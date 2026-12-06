<script lang="ts">
  import { untrack } from 'svelte';
  import { errorMessage } from '$lib/api/client';
  import type { IssuancePolicy, PublicApiScope, PublicApiTokenSettings } from '$lib/api/public-api';
  import { Button } from '$lib/components/ui/button';
  import { NativeSelect } from '$lib/components/ui/native-select';
  import { t } from '$lib/i18n';

  let {
    settings,
    scope,
    admin,
    disabled,
    onsave
  }: {
    settings: PublicApiTokenSettings;
    scope: PublicApiScope['kind'];
    admin: boolean;
    disabled: boolean;
    onsave: (policy: IssuancePolicy) => Promise<PublicApiTokenSettings | null>;
  } = $props();

  const fieldId = $props.id();
  const fields: (keyof IssuancePolicy)[] = [
    'admin_read_only',
    'admin_read_write',
    'contributor_read_only'
  ];
  const labels = {
    admin_read_only: 'api_token_policy_admin_read_only',
    admin_read_write: 'api_token_policy_admin_read_write',
    contributor_read_only: 'api_token_policy_contributor_read_only'
  } satisfies Record<keyof IssuancePolicy, string>;
  const adminDescriptions = {
    admin_read_only: 'api_token_policy_admin_read_only_description',
    admin_read_write: 'api_token_policy_admin_read_write_description'
  };
  const contributorDescriptions = {
    instance: 'api_token_policy_instance_contributors_description',
    team: 'api_token_policy_team_contributors_description',
    project: 'api_token_policy_project_contributors_description'
  } satisfies Record<PublicApiScope['kind'], string>;
  const instance = $derived(scope === 'instance');
  const managed = $derived(settings.policy_source === 'yaml');

  let draft = $state(untrack(() => ({ ...settings.local_policy })));
  let error = $state('');
  let saved = $state(false);
  const dirty = $derived(fields.some((field) => draft[field] !== settings.local_policy[field]));

  async function save(event: SubmitEvent) {
    event.preventDefault();
    if (disabled || !settings.can_edit_policy || !dirty) return;
    error = '';
    saved = false;
    try {
      const updated = await onsave({ ...draft });
      if (updated === null) return;
      draft = { ...updated.local_policy };
      saved = true;
    } catch (err) {
      error = errorMessage(err, $t('api_token_policy_save_failed'));
    }
  }
</script>

<form
  class="border-hairline space-y-3 border-t pt-4"
  aria-labelledby={`${fieldId}-heading`}
  data-managed-readonly={managed && admin ? true : undefined}
  data-token-policy
  onsubmit={save}
>
  <div class="grid gap-1">
    <h3 id={`${fieldId}-heading`} class="text-sm font-semibold">
      {$t('api_token_policy_heading')}
    </h3>
    <p class="text-muted-foreground text-sm">{$t('api_token_policy_intro')}</p>
  </div>
  <ul class="divide-hairline divide-y">
    {#each fields as field (field)}
      {@const instanceDelegation = instance && field === 'contributor_read_only'}
      {@const inherited = settings.inherited_restrictions[field]}
      {@const selectId = `${fieldId}-${field}`}
      {@const descriptionId = `${selectId}-description`}
      {@const effectiveId = `${selectId}-effective`}
      {@const description =
        field === 'contributor_read_only'
          ? contributorDescriptions[scope]
          : adminDescriptions[field]}
      <li class="grid gap-x-4 gap-y-1 py-2 sm:grid-cols-[minmax(0,1fr)_minmax(8rem,auto)]">
        <div class="grid gap-1">
          {#if admin}
            <label for={selectId} class="text-sm font-medium">{$t(labels[field])}</label>
          {:else}
            <p class="text-sm font-medium">{$t(labels[field])}</p>
          {/if}
          <p id={descriptionId} class="text-muted-foreground text-sm">{$t(description)}</p>
          <p id={effectiveId} class="text-muted-foreground text-sm font-medium">
            {#if inherited}
              {$t('api_token_policy_inherited_block')}
            {:else if instanceDelegation && settings.local_policy[field] !== false}
              {$t('api_token_policy_scoped_delegation')}
            {:else}
              {$t(
                settings.effective_policy[field]
                  ? 'api_token_policy_allowed'
                  : 'api_token_policy_blocked'
              )}
            {/if}
          </p>
        </div>
        {#if admin}
          <NativeSelect
            id={selectId}
            name={field}
            class="self-center"
            aria-describedby={`${descriptionId} ${effectiveId}`}
            bind:value={draft[field]}
            disabled={disabled || !settings.can_edit_policy || inherited}
            onchange={() => (saved = false)}
          >
            <option value={null}
              >{$t(instance ? 'api_token_policy_default' : 'api_token_policy_inherit')}</option
            >
            <option value={true}
              >{$t(
                instanceDelegation ? 'api_token_policy_permit_delegation' : 'api_token_policy_allow'
              )}</option
            >
            <option value={false}>{$t('api_token_policy_block')}</option>
          </NativeSelect>
        {/if}
      </li>
    {/each}
  </ul>
  {#if error}<p role="alert" class="text-destructive text-sm">{error}</p>{/if}
  {#if saved}<p role="status" class="text-muted-foreground text-sm">
      {$t('api_token_policy_saved')}
    </p>{/if}
  {#if admin}
    <Button
      type="submit"
      variant="outline"
      disabled={disabled || !settings.can_edit_policy || !dirty}
    >
      {$t('api_token_policy_save')}
    </Button>
  {/if}
</form>
