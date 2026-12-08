<script lang="ts">
  import { goto } from '$app/navigation';
  import { page } from '$app/state';
  import { ApiError, send } from '#lib/api/client.ts';
  import type { LoginRequest, User } from '#lib/api/types.gen.ts';

  let email = $state('');
  let password = $state('');
  let error = $state('');
  let submitting = $state(false);

  function destination(): string {
    const next = page.url.searchParams.get('next') ?? '/';
    return next.startsWith('/') && !next.startsWith('//') ? next : '/';
  }

  async function login(event: SubmitEvent) {
    event.preventDefault();
    submitting = true;
    error = '';
    try {
      const request: LoginRequest = { email, password };
      await send<User>('POST', '/auth/login', request);
      await goto(destination(), { invalidateAll: true });
    } catch (caught) {
      error =
        caught instanceof ApiError && caught.code === 'unauthorized'
          ? 'Wrong email or password.'
          : caught instanceof Error
            ? caught.message
            : 'Login failed.';
    } finally {
      submitting = false;
    }
  }
</script>

<svelte:head><title>Log in · Priscus</title></svelte:head>

<main class="card">
  <h1>Priscus</h1>
  <form onsubmit={login}>
    <label>
      Email
      <input type="email" bind:value={email} autocomplete="username" required />
    </label>
    <label>
      Password
      <input type="password" bind:value={password} autocomplete="current-password" required />
    </label>
    {#if error}<p class="error" role="alert">{error}</p>{/if}
    <button class="primary" disabled={submitting}>Log in</button>
  </form>
</main>

<style>
  main {
    max-width: 22rem;
    margin: 6rem auto;
  }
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
