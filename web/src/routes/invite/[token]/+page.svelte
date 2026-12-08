<script lang="ts">
  import { page } from '$app/state';
  import SetPassword from '#lib/components/SetPassword.svelte';

  let { data } = $props();
</script>

<svelte:head><title>Accept your invitation · Priscus</title></svelte:head>

<main class="card">
  <h1>Priscus</h1>
  {#if data.invite}
    <p>Welcome, {data.invite.name}. Choose a password for {data.invite.email}.</p>
    <SetPassword endpoint="/auth/invite/accept" token={page.params.token ?? ''} />
  {:else}
    <p class="error">
      This invitation is invalid or has expired. Ask an administrator for a new one.
    </p>
  {/if}
</main>

<style>
  main {
    max-width: 24rem;
    margin: 6rem auto;
  }
</style>
