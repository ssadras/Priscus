<script lang="ts">
  import OrphanHosts from '#lib/components/OrphanHosts.svelte';
  import UserAdmin from '#lib/components/UserAdmin.svelte';

  let { data } = $props();
</script>

<svelte:head><title>Admin · Priscus</title></svelte:head>

<h1>Admin</h1>

<div class="stack">
  <UserAdmin users={data.users} selfId={data.user.id} />
  <OrphanHosts hosts={data.orphans} />
</div>

<style>
  .stack {
    display: flex;
    flex-direction: column;
    gap: 1rem;
  }
</style>
