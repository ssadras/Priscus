<script lang="ts">
  import { goto } from '$app/navigation';
  import { ApiError, send } from '#lib/api/client.ts';
  import { describe, passwordProblem } from '#lib/accounts.ts';
  import type { NewPassword, User } from '#lib/api/types.gen.ts';

  let { endpoint, token }: { endpoint: string; token: string } = $props();

  let password = $state('');
  let confirmation = $state('');
  let error = $state('');
  let submitting = $state(false);

  async function submit(event: SubmitEvent) {
    event.preventDefault();
    error = passwordProblem(password, confirmation) ?? '';
    if (error) return;
    submitting = true;
    try {
      const request: NewPassword = { token, password };
      await send<User>('POST', endpoint, request);
      await goto('/', { invalidateAll: true });
    } catch (caught) {
      error =
        caught instanceof ApiError && caught.status === 404
          ? 'This link is invalid or has expired. Ask an administrator for a new one.'
          : describe(caught);
    } finally {
      submitting = false;
    }
  }
</script>

<form onsubmit={submit}>
  <label>
    New password
    <input type="password" bind:value={password} autocomplete="new-password" required />
  </label>
  <label>
    Repeat the password
    <input type="password" bind:value={confirmation} autocomplete="new-password" required />
  </label>
  {#if error}<p class="error" role="alert">{error}</p>{/if}
  <button class="primary" disabled={submitting}>Set password and continue</button>
</form>

<style>
  form {
    display: flex;
    flex-direction: column;
    gap: 0.9rem;
  }
  label {
    display: flex;
    flex-direction: column;
    gap: 0.25rem;
  }
  .error {
    margin: 0;
    padding: 0;
    text-align: left;
  }
</style>
