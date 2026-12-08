<script lang="ts">
  import { untrack } from 'svelte';
  import { invalidateAll } from '$app/navigation';
  import { send } from '#lib/api/client.ts';
  import { describe } from '#lib/accounts.ts';
  import type { Access, Enrolled, NewHost, Owner } from '#lib/api/types.gen.ts';
  import CopyField from './CopyField.svelte';
  import Modal from './Modal.svelte';
  import OwnersEditor from './OwnersEditor.svelte';

  let { self, onclose }: { self: Owner; onclose: () => void } = $props();

  let name = $state('');
  let environment = $state('default');
  let owners = $state<Owner[]>(untrack(() => [self]));
  let access = $state<Access>('owned');
  let error = $state('');
  let enrolled = $state<Enrolled | null>(null);

  async function enroll(event: SubmitEvent) {
    event.preventDefault();
    error = '';
    const request: NewHost = {
      name,
      environment,
      access,
      owners: owners.map(({ id }) => id),
    };
    try {
      enrolled = await send<Enrolled>('POST', '/hosts', request);
      await invalidateAll();
    } catch (caught) {
      error = describe(caught);
    }
  }
</script>

{#if enrolled}
  <Modal title="Host {enrolled.host.name} enrolled" {onclose}>
    <p>Run this on the host as root. The token is shown only once.</p>
    <CopyField label="Install command" value={enrolled.install_command} />
    <button class="primary" type="button" onclick={onclose}>Done</button>
  </Modal>
{:else}
  <Modal title="Enroll host" {onclose}>
    <form onsubmit={enroll}>
      <label>
        Name
        <input type="text" bind:value={name} required />
      </label>
      <label>
        Environment
        <input type="text" bind:value={environment} required pattern="[A-Za-z0-9._\-]+" />
      </label>
      <label>
        Access
        <select bind:value={access}>
          <option value="owned">Owned: only its owners see it</option>
          <option value="public">Public: every user sees it</option>
        </select>
      </label>
      <div class="owners">
        <span>Owners</span>
        <OwnersEditor {owners} onchange={(next) => (owners = next)} />
      </div>
      {#if error}<p class="error" role="alert">{error}</p>{/if}
      <div class="actions">
        <button type="button" onclick={onclose}>Cancel</button>
        <button class="primary">Enroll</button>
      </div>
    </form>
  </Modal>
{/if}

<style>
  form {
    display: flex;
    flex-direction: column;
    gap: 0.9rem;
  }
  label,
  .owners {
    display: flex;
    flex-direction: column;
    gap: 0.25rem;
  }
  .actions {
    display: flex;
    gap: 0.5rem;
    justify-content: flex-end;
  }
  .error {
    padding: 0;
    text-align: left;
  }
</style>
