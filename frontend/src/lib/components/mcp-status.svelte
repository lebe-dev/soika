<script lang="ts">
  import type { ServiceSettings } from '$lib/api';
  import * as Card from '$lib/components/ui/card';
  import { Badge } from '$lib/components/ui/badge';
  import { t } from '$lib/i18n';

  let { status }: { status: ServiceSettings['mcp'] } = $props();
</script>

<Card.Root>
  <Card.Header>
    <Card.Title><h2>MCP</h2></Card.Title>
    <Card.Action>
      <Badge variant={status.available ? 'enabled' : 'disabled'}>
        {$t(status.available ? 'enabled' : 'disabled')}
      </Badge>
    </Card.Action>
    <Card.Description>
      {#if status.available}
        <code class="block font-mono wrap-anywhere">{status.endpoint_url}</code>
        <span class="block">{$t('mcp_status_connect')}</span>
        <code class="block font-mono wrap-anywhere">{'Authorization: Bearer <token>'}</code>
      {:else}
        {#if !status.configured_enabled}
          <span class="block">{$t('mcp_status_disabled_by_config')}</span>
        {/if}
        {#if !status.public_api_enabled}
          <span class="block">{$t('mcp_status_public_api_disabled')}</span>
        {/if}
      {/if}
    </Card.Description>
  </Card.Header>
</Card.Root>
