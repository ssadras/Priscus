<script lang="ts">
  import { page } from '$app/state';
  import SetPassword from '#lib/components/SetPassword.svelte';
</script>

<svelte:head><title>Reset your password · Priscus</title></svelte:head>

<main class="card">
  <h1>Priscus</h1>
  <p>Choose a new password. You are signed out everywhere else.</p>
  <SetPassword endpoint="/auth/reset/confirm" token={page.params.token ?? ''} />
</main>

<style>
  main {
    max-width: 24rem;
    margin: 6rem auto;
  }
</style>
