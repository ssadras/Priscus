<script lang="ts">
  import EnrollForm from '#lib/components/EnrollForm.svelte';
  import HostSettings from '#lib/components/HostSettings.svelte';

  let { data } = $props();

  let enrolling = $state(false);
</script>

<svelte:head><title>Hosts settings · Priscus</title></svelte:head>

<div class="toolbar">
  <h1>Hosts settings</h1>
  <button class="primary" type="button" onclick={() => (enrolling = true)}>Enroll host</button>
</div>

{#if data.owned.length === 0}
  <p class="empty card">You do not own any host yet.</p>
{:else}
  <div class="hosts">
    {#each data.owned as host (host.id)}
      <HostSettings {host} />
    {/each}
  </div>
{/if}

{#if enrolling}
  <EnrollForm
    self={{ id: data.user.id, name: data.user.name }}
    onclose={() => (enrolling = false)}
  />
{/if}

<style>
  .toolbar h1 {
    flex: 1;
    margin: 0;
  }
  .hosts {
    display: flex;
    flex-direction: column;
    gap: 1rem;
  }
</style>
