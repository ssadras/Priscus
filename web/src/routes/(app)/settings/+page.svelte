<script lang="ts">
  import AccountForm from '#lib/components/AccountForm.svelte';
  import ApiTokens from '#lib/components/ApiTokens.svelte';

  let { data } = $props();
</script>

<svelte:head><title>Settings · Priscus</title></svelte:head>

<h1>Settings</h1>

<div class="stack">
  <AccountForm user={data.user} />
  <ApiTokens tokens={data.tokens} />
</div>

<style>
  .stack {
    display: flex;
    flex-direction: column;
    gap: 1rem;
    max-width: 44rem;
  }
</style>
