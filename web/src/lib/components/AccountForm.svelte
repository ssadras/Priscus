<script lang="ts">
  import { untrack } from 'svelte';
  import { invalidateAll } from '$app/navigation';
  import { send } from '#lib/api/client.ts';
  import { describe, passwordProblem, timeZones } from '#lib/accounts.ts';
  import type { ProfileChanges, User } from '#lib/api/types.gen.ts';

  let { user }: { user: User } = $props();

  // The form starts from the saved profile, then the inputs own their values.
  let name = $state(untrack(() => user.name));
  let timeZone = $state(untrack(() => user.time_zone));
  let currentPassword = $state('');
  let newPassword = $state('');
  let confirmation = $state('');
  let profileMessage = $state('');
  let passwordMessage = $state('');
  let passwordFailed = $state(false);

  const zones = untrack(() => timeZones(user.time_zone));

  async function saveProfile(event: SubmitEvent) {
    event.preventDefault();
    try {
      const changes: ProfileChanges = { name, time_zone: timeZone };
      await send('PATCH', '/me', changes);
      await invalidateAll();
      profileMessage = 'Saved.';
    } catch (caught) {
      profileMessage = describe(caught);
    }
  }

  async function changePassword(event: SubmitEvent) {
    event.preventDefault();
    const problem = passwordProblem(newPassword, confirmation);
    if (problem) {
      passwordFailed = true;
      passwordMessage = problem;
      return;
    }
    try {
      const changes: ProfileChanges = {
        password: newPassword,
        current_password: currentPassword,
      };
      await send('PATCH', '/me', changes);
      currentPassword = newPassword = confirmation = '';
      passwordFailed = false;
      passwordMessage = 'Password changed. Your other sessions were signed out.';
    } catch (caught) {
      passwordFailed = true;
      passwordMessage = describe(caught);
    }
  }
</script>

<section class="card">
  <h2>Account</h2>
  <form onsubmit={saveProfile}>
    <label>
      Email
      <input type="email" value={user.email} disabled />
    </label>
    <label>
      Name
      <input type="text" bind:value={name} required />
    </label>
    <label>
      Time zone
      <select bind:value={timeZone}>
        {#each zones as zone (zone)}
          <option>{zone}</option>
        {/each}
      </select>
    </label>
    {#if profileMessage}<p class="muted" role="status">{profileMessage}</p>{/if}
    <button class="primary">Save</button>
  </form>
</section>

<section class="card">
  <h2>Password</h2>
  <form onsubmit={changePassword}>
    <label>
      Current password
      <input
        type="password"
        bind:value={currentPassword}
        autocomplete="current-password"
        required
      />
    </label>
    <label>
      New password
      <input type="password" bind:value={newPassword} autocomplete="new-password" required />
    </label>
    <label>
      Repeat the new password
      <input type="password" bind:value={confirmation} autocomplete="new-password" required />
    </label>
    {#if passwordMessage}
      <p class={passwordFailed ? 'error' : 'muted'} role="status">{passwordMessage}</p>
    {/if}
    <button class="primary">Change password</button>
  </form>
</section>

<style>
  form {
    display: flex;
    flex-direction: column;
    gap: 0.9rem;
    align-items: flex-start;
  }
  label {
    display: flex;
    flex-direction: column;
    gap: 0.25rem;
  }
  p {
    margin: 0;
    padding: 0;
  }
</style>
