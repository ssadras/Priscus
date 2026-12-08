<script lang="ts">
  import { invalidateAll } from '$app/navigation';
  import { ApiError, send } from '#lib/api/client.ts';
  import { describe } from '#lib/accounts.ts';
  import type {
    AdminUser,
    Invitation,
    NewUser,
    ResetLink,
    UserChanges,
  } from '#lib/api/types.gen.ts';
  import CopyField from './CopyField.svelte';
  import Modal from './Modal.svelte';

  let { users, selfId }: { users: AdminUser[]; selfId: number } = $props();

  let email = $state('');
  let name = $state('');
  let isAdmin = $state(false);
  let error = $state('');
  let link = $state<{ title: string; note: string; url: string } | null>(null);
  let deleting = $state<AdminUser | null>(null);
  let conflict = $state('');
  let successor = $state<number | null>(null);

  async function attempt(action: () => Promise<unknown>) {
    error = '';
    try {
      await action();
      await invalidateAll();
    } catch (caught) {
      error = describe(caught);
    }
  }

  const create = (event: SubmitEvent) => {
    event.preventDefault();
    return attempt(async () => {
      const request: NewUser = { email, name, is_admin: isAdmin };
      const invitation = await send<Invitation>('POST', '/admin/users', request);
      link = {
        title: `${invitation.user.name} invited`,
        note: 'Send this invite link to the user. It works once, for 72 hours.',
        url: invitation.link,
      };
      email = name = '';
      isAdmin = false;
    });
  };

  const change = (user: AdminUser, changes: UserChanges) =>
    attempt(() => send('PATCH', `/admin/users/${user.id}`, changes));

  const reset = (user: AdminUser) =>
    attempt(async () => {
      const { link: url } = await send<ResetLink>('POST', `/admin/users/${user.id}/reset`);
      link = {
        title: `Password reset for ${user.name}`,
        note: 'Send this link to the user. It works once, for one hour.',
        url,
      };
    });

  function startDelete(user: AdminUser) {
    deleting = user;
    conflict = '';
    successor = null;
  }

  async function confirmDelete() {
    if (!deleting) return;
    const path = `/admin/users/${deleting.id}`;
    try {
      await send('DELETE', successor === null ? path : `${path}?successor=${successor}`);
      deleting = null;
      await invalidateAll();
    } catch (caught) {
      if (caught instanceof ApiError && caught.code === 'conflict') conflict = caught.message;
      else error = describe(caught);
    }
  }
</script>

<section class="card">
  <h2>Users</h2>
  <form class="create" onsubmit={create}>
    <input type="email" bind:value={email} placeholder="Email" aria-label="Email" required />
    <input type="text" bind:value={name} placeholder="Name" aria-label="Name" required />
    <label><input type="checkbox" bind:checked={isAdmin} /> Administrator</label>
    <button class="primary">Create user</button>
  </form>
  {#if error}<p class="error" role="alert">{error}</p>{/if}

  <div class="table-wrap">
    <table>
      <thead>
        <tr><th>Name</th><th>Email</th><th>Status</th><th></th></tr>
      </thead>
      <tbody>
        {#each users as user (user.id)}
          {@const isSelf = user.id === selfId}
          <tr>
            <td>{user.name}</td>
            <td>{user.email}</td>
            <td>
              {#if user.is_admin}<span class="tag">admin</span>{/if}
              {#if user.disabled}<span class="tag warn">disabled</span>{/if}
              {#if user.invite_pending}<span class="tag">invited</span>{/if}
            </td>
            <td class="actions">
              <button
                type="button"
                disabled={isSelf}
                onclick={() => change(user, { disabled: !user.disabled })}
              >
                {user.disabled ? 'Enable' : 'Disable'}
              </button>
              <button
                type="button"
                disabled={isSelf}
                onclick={() => change(user, { is_admin: !user.is_admin })}
              >
                {user.is_admin ? 'Remove admin' : 'Make admin'}
              </button>
              <button type="button" onclick={() => reset(user)}>Reset link</button>
              <button type="button" disabled={isSelf} onclick={() => startDelete(user)}>
                Delete
              </button>
            </td>
          </tr>
        {/each}
      </tbody>
    </table>
  </div>
</section>

{#if link}
  <Modal title={link.title} onclose={() => (link = null)}>
    <p>{link.note}</p>
    <CopyField label="Link" value={link.url} />
    <button class="primary" type="button" onclick={() => (link = null)}>Done</button>
  </Modal>
{/if}

{#if deleting}
  <Modal title="Delete {deleting.name}?" onclose={() => (deleting = null)}>
    <p>
      The account, its sessions and tokens, and its rules are removed. Hosts it co-owns stay with
      their other owners.
    </p>
    {#if conflict}
      <p class="error" role="alert">{conflict}</p>
      <label>
        Successor
        <select bind:value={successor}>
          <option value={null}>Choose a user</option>
          {#each users.filter((user) => user.id !== deleting?.id && !user.disabled) as user (user.id)}
            <option value={user.id}>{user.name} ({user.email})</option>
          {/each}
        </select>
      </label>
    {/if}
    <div class="buttons">
      <button type="button" onclick={() => (deleting = null)}>Cancel</button>
      <button
        class="primary"
        type="button"
        disabled={conflict !== '' && successor === null}
        onclick={confirmDelete}
      >
        Delete user
      </button>
    </div>
  </Modal>
{/if}

<style>
  .create {
    display: flex;
    flex-wrap: wrap;
    gap: 0.5rem 0.8rem;
    align-items: center;
    margin-bottom: 1rem;
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: 0.35rem;
    justify-content: flex-end;
  }
  .buttons {
    display: flex;
    gap: 0.5rem;
    justify-content: flex-end;
    margin-top: 1rem;
  }
  .error {
    padding: 0.4rem 0;
    text-align: left;
  }
  label {
    display: flex;
    align-items: center;
    gap: 0.4rem;
  }
</style>
