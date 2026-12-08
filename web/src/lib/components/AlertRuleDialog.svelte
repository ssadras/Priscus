<script lang="ts">
  import { invalidateAll } from '$app/navigation';
  import { send } from '#lib/api/client.ts';
  import {
    blankForm,
    canSave,
    formOf,
    layouts,
    minDrifts,
    settingsOf,
    timings,
    type AlertForm,
  } from '#lib/alerts.ts';
  import type { AlertRuleDetail, Ecosystem, Host } from '#lib/api/types.gen.ts';
  import Modal from './Modal.svelte';

  let {
    rule,
    hosts,
    environments,
    ecosystems,
    onclose,
  }: {
    /** The rule to edit; a new rule when absent. */
    rule?: AlertRuleDetail;
    hosts: Host[];
    environments: string[];
    ecosystems: Ecosystem[];
    onclose: () => void;
  } = $props();

  // The dialog is mounted per rule, so the initial value is all it needs.
  // svelte-ignore state_referenced_locally
  let form = $state<AlertForm>(rule ? formOf(rule.settings) : blankForm());
  let saving = $state(false);
  let error = $state('');

  async function submit(event: SubmitEvent) {
    event.preventDefault();
    saving = true;
    error = '';
    try {
      const body = settingsOf(form);
      if (rule) await send('PATCH', `/alert-rules/${rule.id}`, body);
      else await send('POST', '/alert-rules', body);
      await invalidateAll();
      onclose();
    } catch (caught) {
      error = caught instanceof Error ? caught.message : 'Could not save the alert rule.';
    } finally {
      saving = false;
    }
  }
</script>

<Modal title={rule ? 'Edit alert rule' : 'New alert rule'} {onclose}>
  <form onsubmit={submit}>
    <label>
      Name
      <input type="text" bind:value={form.name} maxlength="80" />
    </label>

    <fieldset>
      <legend>Hosts</legend>
      <label><input type="radio" bind:group={form.hosts} value="mine" /> Hosts I own</label>
      <label>
        <input type="radio" bind:group={form.hosts} value="visible" /> All visible hosts
      </label>
      <label><input type="radio" bind:group={form.hosts} value="chosen" /> Chosen hosts</label>
    </fieldset>
    {#if form.hosts === 'chosen'}
      <fieldset>
        <legend>Hosts and environments</legend>
        {#each hosts as host (host.id)}
          <label>
            <input type="checkbox" bind:group={form.chosenHosts} value={host.id} />
            {host.name}
          </label>
        {/each}
        {#each environments as name (name)}
          <label>
            <input type="checkbox" bind:group={form.chosenEnvironments} value={name} />
            Environment {name}
          </label>
        {/each}
      </fieldset>
    {/if}

    <fieldset>
      <legend>Ecosystems (none checked: all)</legend>
      {#each ecosystems as { id, label } (id)}
        <label><input type="checkbox" bind:group={form.ecosystems} value={id} /> {label}</label>
      {/each}
    </fieldset>
    <label>
      Packages, one <code>ecosystem:name</code> per line (empty: all)
      <textarea rows="2" bind:value={form.packages} placeholder="deb:openssl"></textarea>
    </label>

    <div class="row">
      <label>
        Minimum drift
        <select bind:value={form.minDrift}>
          {#each minDrifts as name (name)}<option value={name}>{name}</option>{/each}
        </select>
      </label>
      <label>
        Send
        <select bind:value={form.timing}>
          {#each timings as name (name)}<option value={name}>{name}</option>{/each}
        </select>
      </label>
      <label>
        Group by
        <select bind:value={form.layout}>
          {#each layouts as name (name)}<option value={name}>{name}</option>{/each}
        </select>
      </label>
    </div>
    <label class="inline">
      <input type="checkbox" bind:checked={form.includeStale} /> Include stale hosts
    </label>
    <label>
      Mute until (optional)
      <input type="date" bind:value={form.mutedUntil} />
    </label>

    {#if error}<p class="error" role="alert">{error}</p>{/if}
    <div class="actions">
      <button type="button" onclick={onclose}>Cancel</button>
      <button type="submit" class="primary" disabled={saving || !canSave(form)}>Save rule</button>
    </div>
  </form>
</Modal>

<style>
  form {
    display: flex;
    flex-direction: column;
    gap: 0.9rem;
  }
  fieldset {
    display: flex;
    flex-wrap: wrap;
    gap: 0.4rem 1.2rem;
    margin: 0;
    border: 1px solid var(--border);
    border-radius: 6px;
  }
  legend {
    padding: 0 0.3rem;
    font-size: 0.78rem;
    color: var(--muted);
  }
  label.inline,
  fieldset label {
    display: flex;
    align-items: center;
    gap: 0.4rem;
  }
  form > label {
    display: flex;
    flex-direction: column;
    align-items: stretch;
  }
  label.inline {
    flex-direction: row;
  }
  .row {
    display: flex;
    flex-wrap: wrap;
    gap: 1rem;
  }
  .row label {
    display: flex;
    flex-direction: column;
  }
  p {
    margin: 0;
  }
  .error {
    padding: 0;
    text-align: left;
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: 0.6rem;
  }
</style>
