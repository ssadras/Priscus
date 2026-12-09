<script lang="ts">
  import { goto } from '$app/navigation';
  import { page } from '$app/state';
  import { send } from '#lib/api/client.ts';
  import RelativeTime from '#lib/components/RelativeTime.svelte';
  import { formatCount } from '#lib/format.ts';

  let { data, children } = $props();

  const links = [
    { href: '/', label: 'Overview' },
    { href: '/hosts', label: 'Hosts' },
    { href: '/packages', label: 'Packages' },
    { href: '/rules', label: 'Rules' },
    { href: '/alerts', label: 'Alerts' },
  ];

  function isCurrent(href: string): boolean {
    const path = page.url.pathname;
    return href === '/' ? path === '/' : path === href || path.startsWith(`${href}/`);
  }

  let menuOpen = $state(false);

  $effect(() => {
    void page.url.pathname;
    menuOpen = false;
  });

  async function logout() {
    await send('POST', '/auth/logout');
    await goto('/login', { invalidateAll: true });
  }
</script>

<header>
  <a class="brand" href="/">Priscus</a>
  <nav aria-label="Main">
    {#each links as { href, label } (href)}
      <a {href} aria-current={isCurrent(href) ? 'page' : undefined}>{label}</a>
    {/each}
  </nav>
  <details class="user" bind:open={menuOpen}>
    <summary>{data.user.name}</summary>
    <div class="menu card">
      <span class="muted">{data.user.email}</span>
      <a href="/settings">Settings</a>
      <a href="/settings/hosts">Hosts settings</a>
      {#if data.user.is_admin}<a href="/admin">Admin</a>{/if}
      <button onclick={logout}>Log out</button>
    </div>
  </details>
</header>

<main>{@render children()}</main>

<footer class="muted">
  {#if data.status?.resolver}
    <span>
      Resolver ran <RelativeTime at={data.status.resolver.finished_at} />,
      {formatCount(data.status.resolver.checked)} checked,
      {formatCount(data.status.resolver.errors)} failed
    </span>
  {:else if data.status}
    <span>Resolver has not finished a run yet</span>
  {:else}
    <span>Resolver status unavailable</span>
  {/if}
  {#if data.status && data.status.upstream_errors > 0}
    <span class="tag warn">
      {formatCount(data.status.upstream_errors)} packages without upstream data
    </span>
  {/if}
  <!-- AGPL-3.0 §13: anyone using the dashboard over a network is offered its source. -->
  <a class="source" href="https://github.com/ssadras/Priscus">Source code</a>
</footer>

<style>
  header {
    display: flex;
    align-items: center;
    gap: 1.5rem;
    padding: 0 1.25rem;
    height: 3rem;
    background: var(--surface);
    border-bottom: 1px solid var(--border);
  }
  .brand {
    font-weight: 700;
    color: var(--text);
    letter-spacing: 0.01em;
  }
  nav {
    display: flex;
    flex: 1;
    gap: 0.25rem;
  }
  nav a {
    padding: 0.3rem 0.7rem;
    border-radius: 6px;
    color: var(--muted);
  }
  nav a:hover {
    background: var(--surface-muted);
    text-decoration: none;
  }
  nav a[aria-current='page'] {
    background: var(--surface-muted);
    color: var(--text);
    font-weight: 600;
  }
  .user {
    position: relative;
  }
  summary {
    cursor: pointer;
    padding: 0.3rem 0.5rem;
    border-radius: 6px;
  }
  summary:hover {
    background: var(--surface-muted);
  }
  .menu {
    position: absolute;
    right: 0;
    z-index: 1;
    display: flex;
    flex-direction: column;
    gap: 0.6rem;
    min-width: 14rem;
    margin-top: 0.3rem;
  }
  main {
    max-width: 80rem;
    margin: 0 auto;
    padding: 1.25rem;
    min-height: calc(100vh - 6rem);
  }
  footer {
    display: flex;
    gap: 1rem;
    padding: 0.8rem 1.25rem;
    border-top: 1px solid var(--border);
    font-size: 0.8rem;
  }
  .source {
    margin-left: auto;
  }
</style>
