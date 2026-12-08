<script lang="ts">
  import { get } from '#lib/api/client.ts';
  import { describe, withOwner, withoutOwner } from '#lib/accounts.ts';
  import type { Owner, UserSummary } from '#lib/api/types.gen.ts';

  let { owners, onchange }: { owners: Owner[]; onchange: (next: Owner[]) => void } = $props();

  let query = $state('');
  let matches = $state<UserSummary[]>([]);
  let error = $state('');

  async function search() {
    const asked = query.trim();
    if (asked === '') {
      matches = [];
      return;
    }
    try {
      const found = await get<UserSummary[]>('/users', { q: asked });
      if (asked === query.trim()) matches = found;
    } catch (caught) {
      error = describe(caught);
    }
  }

  function add({ id, name }: UserSummary) {
    onchange(withOwner(owners, { id, name }));
    query = '';
    matches = [];
  }
</script>

<div class="owners">
  <ul class="chips" aria-label="Owners">
    {#each owners as owner (owner.id)}
      <li class="tag">
        {owner.name}
        <button
          type="button"
          aria-label="Remove {owner.name}"
          disabled={owners.length <= 1}
          onclick={() => onchange(withoutOwner(owners, owner.id))}
        >
          ×
        </button>
      </li>
    {/each}
  </ul>
  <input
    type="search"
    placeholder="Add an owner by name or email"
    aria-label="Search users to add as owner"
    bind:value={query}
    oninput={search}
  />
  {#if matches.length > 0}
    <ul class="matches">
      {#each matches.filter((user) => !owners.some(({ id }) => id === user.id)) as user (user.id)}
        <li>
          <button type="button" onclick={() => add(user)}>
            {user.name} <span class="muted">{user.email}</span>
          </button>
        </li>
      {/each}
    </ul>
  {/if}
  {#if error}<p class="error" role="alert">{error}</p>{/if}
</div>

<style>
  .owners {
    display: flex;
    flex-direction: column;
    gap: 0.4rem;
    align-items: flex-start;
  }
  ul {
    display: flex;
    flex-wrap: wrap;
    gap: 0.35rem;
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .chips .tag {
    display: inline-flex;
    align-items: center;
    gap: 0.3rem;
    padding: 0.1rem 0.2rem 0.1rem 0.5rem;
  }
  .chips button {
    padding: 0 0.35rem;
    border: 0;
    background: none;
  }
  .matches {
    flex-direction: column;
  }
  .matches button {
    text-align: left;
  }
  .error {
    padding: 0;
    text-align: left;
  }
</style>
