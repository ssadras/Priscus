<script lang="ts">
  import { invalidateAll } from '$app/navigation';
  import { send } from '#lib/api/client.ts';
  import { describe } from '#lib/accounts.ts';
  import type { Access, Host, Owner, RotatedToken } from '#lib/api/types.gen.ts';
  import CopyField from './CopyField.svelte';
  import Modal from './Modal.svelte';
  import OwnersEditor from './OwnersEditor.svelte';

  let { host }: { host: Host } = $props();

  let error = $state('');
  let rotated = $state<RotatedToken | null>(null);
  let confirmingRevoke = $state(false);

  async function change(action: () => Promise<unknown>) {
    error = '';
    try {
      await action();
      await invalidateAll();
    } catch (caught) {
      error = describe(caught);
    }
  }

  const setAccess = (event: Event) =>
    change(() =>
      send('PATCH', `/hosts/${host.id}`, {
        access: (event.currentTarget as HTMLSelectElement).value as Access,
      }),
    );

  const setOwners = (next: Owner[]) =>
    change(() => send('PUT', `/hosts/${host.id}/owners`, { owners: next.map(({ id }) => id) }));

  const rotate = () =>
    change(async () => {
      rotated = await send<RotatedToken>('POST', `/hosts/${host.id}/token`);
    });

  const revoke = () =>
    change(async () => {
      await send('DELETE', `/hosts/${host.id}/token`);
      confirmingRevoke = false;
    });
</script>

<section class="card">
  <header>
    <h2><a href="/hosts/{host.id}">{host.name}</a></h2>
    <span class="muted">{host.environment ?? 'no environment yet'}</span>
  </header>

  <div class="row">
    <label>
      Access
      <select value={host.access} onchange={setAccess}>
        <option value="owned">Owned: only its owners see it</option>
        <option value="public">Public: every user sees it</option>
      </select>
    </label>
  </div>

  <div class="row">
    <span>Owners</span>
    <OwnersEditor owners={host.owners} onchange={setOwners} />
  </div>

  <div class="row actions">
    <button type="button" onclick={rotate}>Rotate token</button>
    <button type="button" onclick={() => (confirmingRevoke = true)}>Revoke token</button>
  </div>
  {#if error}<p class="error" role="alert">{error}</p>{/if}
</section>

{#if rotated}
  <Modal title="New token for {host.name}" onclose={() => (rotated = null)}>
    <p>The previous token no longer works. This token is shown only once.</p>
    <CopyField label="Token" value={rotated.token} />
    <CopyField label="Install command" value={rotated.install_command} />
    <button class="primary" type="button" onclick={() => (rotated = null)}>Done</button>
  </Modal>
{/if}

{#if confirmingRevoke}
  <Modal title="Revoke the token of {host.name}?" onclose={() => (confirmingRevoke = false)}>
    <p>The agent stops reporting until you rotate the token and install it again.</p>
    <button type="button" onclick={() => (confirmingRevoke = false)}>Cancel</button>
    <button class="primary" type="button" onclick={revoke}>Revoke token</button>
  </Modal>
{/if}

<style>
  section {
    display: flex;
    flex-direction: column;
    gap: 0.8rem;
  }
  header {
    display: flex;
    align-items: baseline;
    gap: 0.8rem;
  }
  h2 {
    margin: 0;
  }
  .row {
    display: flex;
    flex-wrap: wrap;
    gap: 0.6rem 1rem;
    align-items: flex-start;
  }
  label {
    display: flex;
    align-items: center;
    gap: 0.5rem;
  }
  .error {
    padding: 0;
    text-align: left;
  }
</style>
