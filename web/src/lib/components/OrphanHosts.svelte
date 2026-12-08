<script lang="ts">
  import { invalidateAll } from '$app/navigation';
  import { send } from '#lib/api/client.ts';
  import { describe } from '#lib/accounts.ts';
  import type { Owner, OrphanHost } from '#lib/api/types.gen.ts';
  import OwnersEditor from './OwnersEditor.svelte';

  let { hosts }: { hosts: OrphanHost[] } = $props();

  let chosen = $state<Record<number, Owner[]>>({});
  let error = $state('');

  async function assign(host: OrphanHost) {
    error = '';
    try {
      const owners = (chosen[host.id] ?? []).map(({ id }) => id);
      await send('PUT', `/admin/hosts/${host.id}/owners`, { owners });
      await invalidateAll();
    } catch (caught) {
      error = describe(caught);
    }
  }
</script>

<section class="card">
  <h2>Hosts without an owner</h2>
  <p class="muted">Nobody can see these hosts. Pick at least one owner for each.</p>
  {#if hosts.length === 0}
    <p class="muted">None.</p>
  {:else}
    <ul>
      {#each hosts as host (host.id)}
        <li>
          <strong>{host.name}</strong>
          <OwnersEditor
            owners={chosen[host.id] ?? []}
            onchange={(next) => (chosen[host.id] = next)}
          />
          <button
            type="button"
            disabled={(chosen[host.id] ?? []).length === 0}
            onclick={() => assign(host)}
          >
            Assign owners
          </button>
        </li>
      {/each}
    </ul>
  {/if}
  {#if error}<p class="error" role="alert">{error}</p>{/if}
</section>

<style>
  ul {
    display: flex;
    flex-direction: column;
    gap: 0.8rem;
    margin: 0;
    padding: 0;
    list-style: none;
  }
  li {
    display: flex;
    flex-wrap: wrap;
    gap: 0.6rem 1rem;
    align-items: flex-start;
  }
  .error {
    padding: 0;
    text-align: left;
  }
</style>
