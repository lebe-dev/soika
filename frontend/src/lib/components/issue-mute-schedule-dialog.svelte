<script lang="ts">
  import { invalidateAll } from '$app/navigation';
  import { t } from '$lib/i18n';
  import { issues, errorMessage, type MuteSchedule } from '$lib/api';
  import { completeClockTime, maskClockTime, parseClockTime } from '$lib/time-input';
  import { Button } from '$lib/components/ui/button';
  import { Input } from '$lib/components/ui/input';
  import * as Dialog from '$lib/components/ui/dialog';
  import { toast } from '$lib/components/ui/sonner';

  let {
    open = $bindable(),
    issueId,
    schedule,
    displayTimezone
  }: {
    open: boolean;
    issueId: string;
    schedule: MuteSchedule | null;
    displayTimezone: string | null;
  } = $props();

  let start = $state('22:00');
  let end = $state('09:00');
  let timezone = $state('UTC');
  let error = $state('');
  let saving = $state(false);

  function validTimezone(value: string): boolean {
    try {
      new Intl.DateTimeFormat('en', { timeZone: value });
      return value.length > 0;
    } catch {
      return false;
    }
  }

  function formatMinute(value: number): string {
    return `${String(Math.floor(value / 60)).padStart(2, '0')}:${String(value % 60).padStart(2, '0')}`;
  }

  const startMinute = $derived(parseClockTime(start));
  const endMinute = $derived(parseClockTime(end));
  const timesValid = $derived(
    startMinute !== null && endMinute !== null && startMinute !== endMinute
  );

  const zones =
    typeof Intl.supportedValuesOf === 'function' ? Intl.supportedValuesOf('timeZone') : [];

  $effect(() => {
    if (open) {
      start = schedule ? formatMinute(schedule.start_minute) : '22:00';
      end = schedule ? formatMinute(schedule.end_minute) : '09:00';
      timezone =
        schedule?.timezone ??
        (displayTimezone && validTimezone(displayTimezone) ? displayTimezone : 'UTC');
      error = '';
    }
  });

  async function save(event: SubmitEvent) {
    event.preventDefault();
    if (startMinute === null || endMinute === null || startMinute === endMinute) {
      error = $t('schedule_invalid_times');
      return;
    }
    if (!validTimezone(timezone)) {
      error = $t('schedule_invalid_timezone');
      return;
    }
    saving = true;
    error = '';
    try {
      await issues.saveMuteSchedule(issueId, {
        start_minute: startMinute,
        end_minute: endMinute,
        timezone
      });
      toast.success($t('schedule_saved'));
      open = false;
      await invalidateAll();
    } catch (err) {
      error = errorMessage(err, $t('schedule_save_failed'));
    } finally {
      saving = false;
    }
  }

  async function remove() {
    saving = true;
    error = '';
    try {
      await issues.removeMuteSchedule(issueId);
      toast.success($t('schedule_removed'));
      open = false;
      await invalidateAll();
    } catch (err) {
      error = errorMessage(err, $t('schedule_remove_failed'));
    } finally {
      saving = false;
    }
  }
</script>

<Dialog.Root bind:open>
  <Dialog.Content>
    <Dialog.Header>
      <Dialog.Title>{$t('schedule_mute')}</Dialog.Title>
      <Dialog.Description>{$t('schedule_mute_description')}</Dialog.Description>
    </Dialog.Header>
    <form onsubmit={save} class="space-y-4">
      <div class="grid grid-cols-2 gap-3">
        <div class="space-y-1">
          <label for="schedule-start" class="text-sm font-medium">{$t('schedule_start')}</label>
          <Input
            id="schedule-start"
            type="text"
            inputmode="numeric"
            autocomplete="off"
            spellcheck={false}
            placeholder="HH:MM"
            maxlength={5}
            bind:value={start}
            oninput={(event) => (start = maskClockTime(event.currentTarget.value))}
            onblur={() => (start = completeClockTime(start))}
            aria-invalid={startMinute === null}
            required
            disabled={saving}
          />
        </div>
        <div class="space-y-1">
          <label for="schedule-end" class="text-sm font-medium">{$t('schedule_end')}</label>
          <Input
            id="schedule-end"
            type="text"
            inputmode="numeric"
            autocomplete="off"
            spellcheck={false}
            placeholder="HH:MM"
            maxlength={5}
            bind:value={end}
            oninput={(event) => (end = maskClockTime(event.currentTarget.value))}
            onblur={() => (end = completeClockTime(end))}
            aria-invalid={endMinute === null}
            required
            disabled={saving}
          />
        </div>
      </div>
      <div class="space-y-1">
        <label for="schedule-zone" class="text-sm font-medium">{$t('schedule_timezone')}</label>
        <Input
          id="schedule-zone"
          bind:value={timezone}
          list="schedule-zones"
          required
          disabled={saving}
        />
        <datalist id="schedule-zones">
          <option value="UTC"></option>
          {#each zones as zone (zone)}<option value={zone}></option>{/each}
        </datalist>
        <p class="text-muted-foreground text-xs">{$t('schedule_timezone_hint')}</p>
      </div>
      {#if !timesValid}
        <p class="text-destructive text-sm" role="alert">{$t('schedule_invalid_times')}</p>
      {:else if error}
        <p class="text-destructive text-sm" role="alert">{error}</p>
      {/if}
      <Dialog.Footer>
        {#if schedule}<Button type="button" variant="destructive" disabled={saving} onclick={remove}
            >{$t('schedule_remove')}</Button
          >{/if}
        <Button type="button" variant="outline" disabled={saving} onclick={() => (open = false)}
          >{$t('cancel')}</Button
        >
        <Button type="submit" disabled={saving || !timesValid}>{$t('save')}</Button>
      </Dialog.Footer>
    </form>
  </Dialog.Content>
</Dialog.Root>
