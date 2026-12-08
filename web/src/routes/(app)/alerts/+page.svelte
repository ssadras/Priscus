<script lang="ts">
  import { invalidateAll } from '$app/navigation';
  import { send } from '#lib/api/client.ts';
  import { describeRule } from '#lib/alerts.ts';
  import type { AlertRuleDetail } from '#lib/api/types.gen.ts';
  import AlertRuleDialog from '#lib/components/AlertRuleDialog.svelte';
  import RelativeTime from '#lib/components/RelativeTime.svelte';

  let { data } = $props();

  /** `'new'`, the rule being edited, or nothing. */
  let editing = $state<AlertRuleDetail | 'new' | null>(null);
  let failure = $state('');

  async function remove(rule: AlertRuleDetail) {
    failure = '';
    try {
      await send('DELETE', `/alert-rules/${rule.id}`);
      await invalidateAll();
    } catch (caught) {
      failure = caught instanceof Error ? caught.message : 'Could not delete the alert rule.';
    }
  }
</script>

<svelte:head><title>My alerts · Priscus</title></svelte:head>

<h1>My alerts</h1>

<div class="toolbar">
  <button class="primary" onclick={() => (editing = 'new')}>New alert rule</button>
</div>

{#if failure}<p class="error" role="alert">{failure}</p>{/if}

{#if data.rules.length === 0}
  <p class="empty card">You have no alert rules, so you get no email.</p>
{:else}
  <div class="table-wrap">
    <table>
      <thead>
        <tr>
          <th>Name</th>
          <th>Alerts me about</th>
          <th>Next digest</th>
          <th></th>
        </tr>
      </thead>
      <tbody>
        {#each data.rules as rule (rule.id)}
          <tr>
            <td>{rule.settings.name}</td>
            <td>
              {describeRule(rule.settings)}
              {#if rule.settings.muted_until}
                <span class="tag">muted until <RelativeTime at={rule.settings.muted_until} /></span>
              {/if}
            </td>
            <td><RelativeTime at={rule.next_send_at} /></td>
            <td class="actions">
              <button
                class="small"
                aria-label="Edit alert rule {rule.settings.name}"
                onclick={() => (editing = rule)}
              >
                Edit
              </button>
              <button
                class="small"
                aria-label="Delete alert rule {rule.settings.name}"
                onclick={() => remove(rule)}
              >
                Delete
              </button>
            </td>
          </tr>
        {/each}
      </tbody>
    </table>
  </div>
{/if}

{#if editing}
  {#key editing}
    <AlertRuleDialog
      rule={editing === 'new' ? undefined : editing}
      hosts={data.hosts}
      environments={data.environments}
      ecosystems={data.ecosystems}
      onclose={() => (editing = null)}
    />
  {/key}
{/if}

<style>
  .toolbar {
    margin-bottom: 1rem;
  }
  .actions {
    display: flex;
    gap: 0.4rem;
  }
  .small {
    padding: 0 0.5rem;
    font-size: 0.8rem;
  }
</style>
