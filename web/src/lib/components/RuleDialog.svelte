<script lang="ts">
  import { untrack } from 'svelte';
  import { invalidateAll } from '$app/navigation';
  import { send } from '#lib/api/client.ts';
  import {
    defaultPinRange,
    ignorableClasses,
    newRule,
    ruleKinds,
    type RuleForm,
    type RuleTarget,
  } from '#lib/rules.ts';
  import Modal from './Modal.svelte';

  let { target, onclose }: { target: RuleTarget; onclose: () => void } = $props();

  let form = $state<RuleForm>({
    kind: 'ignore',
    classes: [],
    range: untrack(() => defaultPinRange(target.version)),
    until: '',
    untilNewer: false,
    scope: 'host',
    reason: '',
  });
  let saving = $state(false);
  let error = $state('');

  const scopes = $derived([
    { value: 'source', text: 'This source' },
    { value: 'host', text: `This host (${target.hostName})` },
    ...(target.environment
      ? [{ value: 'environment', text: `This environment (${target.environment})` }]
      : []),
    { value: 'owned', text: 'All my hosts' },
  ]);
  const complete = $derived(
    form.kind === 'pin'
      ? form.range.trim() !== ''
      : form.kind === 'snooze'
        ? form.until !== '' || form.untilNewer
        : true,
  );

  async function submit(event: SubmitEvent) {
    event.preventDefault();
    saving = true;
    error = '';
    try {
      await send('POST', '/rules', newRule(target, form));
      await invalidateAll();
      onclose();
    } catch (caught) {
      error = caught instanceof Error ? caught.message : 'Could not create the rule.';
    } finally {
      saving = false;
    }
  }
</script>

<Modal title="Rule for {target.name}" {onclose}>
  <form onsubmit={submit}>
    <fieldset>
      <legend>Rule</legend>
      {#each ruleKinds as kind (kind)}
        <label><input type="radio" bind:group={form.kind} value={kind} /> {kind}</label>
      {/each}
    </fieldset>

    {#if form.kind === 'ignore'}
      <fieldset>
        <legend>Ignore these drift classes (none checked: all)</legend>
        {#each ignorableClasses as name (name)}
          <label><input type="checkbox" bind:group={form.classes} value={name} /> {name}</label>
        {/each}
      </fieldset>
    {:else if form.kind === 'pin'}
      <label>
        Accept versions in range
        <input type="text" bind:value={form.range} placeholder="3.*" />
      </label>
      <p class="muted">Newer versions outside the range are shown but not counted.</p>
    {:else}
      <label>Snooze until <input type="date" bind:value={form.until} /></label>
      <label>
        <input type="checkbox" bind:checked={form.untilNewer} disabled={target.latest === null} />
        until a version newer than {target.latest ?? 'the latest'} appears
      </label>
    {/if}

    <fieldset>
      <legend>Applies to</legend>
      {#each scopes as { value, text } (value)}
        <label><input type="radio" bind:group={form.scope} {value} /> {text}</label>
      {/each}
    </fieldset>

    <label>
      Reason (optional)
      <input type="text" bind:value={form.reason} maxlength="500" />
    </label>

    {#if error}<p class="error" role="alert">{error}</p>{/if}
    <div class="actions">
      <button type="button" onclick={onclose}>Cancel</button>
      <button type="submit" class="primary" disabled={saving || !complete}>Create rule</button>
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
  label {
    display: flex;
    align-items: center;
    gap: 0.4rem;
  }
  form > label {
    flex-direction: column;
    align-items: stretch;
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
