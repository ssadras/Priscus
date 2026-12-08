<script lang="ts">
  import { invalidateAll } from '$app/navigation';
  import { send } from '#lib/api/client.ts';
  import { describe } from '#lib/accounts.ts';
  import type { ApiToken, CreatedApiToken, NewApiToken } from '#lib/api/types.gen.ts';
  import CopyField from './CopyField.svelte';
  import Modal from './Modal.svelte';
  import RelativeTime from './RelativeTime.svelte';

  let { tokens }: { tokens: ApiToken[] } = $props();

  let name = $state('');
  let error = $state('');
  let created = $state<CreatedApiToken | null>(null);

  async function create(event: SubmitEvent) {
    event.preventDefault();
    error = '';
    try {
      const request: NewApiToken = { name };
      created = await send<CreatedApiToken>('POST', '/me/tokens', request);
      name = '';
      await invalidateAll();
    } catch (caught) {
      error = describe(caught);
    }
  }

  async function remove(token: ApiToken) {
    error = '';
    try {
      await send('DELETE', `/me/tokens/${token.id}`);
      await invalidateAll();
    } catch (caught) {
      error = describe(caught);
    }
  }
</script>

<section class="card">
  <h2>Personal API tokens</h2>
  <p class="muted">
    A token reads your hosts through the API as you. It cannot enroll hosts, change owners or manage
    tokens.
  </p>
  <form onsubmit={create}>
    <input
      type="text"
      bind:value={name}
      placeholder="Token name"
      aria-label="Token name"
      required
    />
    <button class="primary">Create token</button>
  </form>
  {#if error}<p class="error" role="alert">{error}</p>{/if}

  {#if tokens.length > 0}
    <table>
      <thead>
        <tr><th>Name</th><th>Created</th><th>Last used</th><th></th></tr>
      </thead>
      <tbody>
        {#each tokens as token (token.id)}
          <tr>
            <td>{token.name ?? 'unnamed'}</td>
            <td><RelativeTime at={token.created_at} /></td>
            <td><RelativeTime at={token.last_used_at} /></td>
            <td class="num">
              <button type="button" onclick={() => remove(token)}>Delete</button>
            </td>
          </tr>
        {/each}
      </tbody>
    </table>
  {/if}
</section>

{#if created}
  <Modal title="Token {created.name} created" onclose={() => (created = null)}>
    <p>Copy the token now. It is shown only once.</p>
    <CopyField label="Token" value={created.token} />
    <button class="primary" type="button" onclick={() => (created = null)}>Done</button>
  </Modal>
{/if}

<style>
  form {
    display: flex;
    gap: 0.5rem;
    margin-bottom: 0.8rem;
  }
  .error {
    padding: 0;
    text-align: left;
  }
</style>
