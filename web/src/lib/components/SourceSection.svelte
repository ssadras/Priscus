<script lang="ts">
  import type { Host, HostSource, InstalledPackage } from '#lib/api/types.gen.ts';
  import { formatCount } from '#lib/format.ts';
  import DriftBar from './DriftBar.svelte';
  import PackageTable from './PackageTable.svelte';

  let {
    host,
    source,
    label,
    packages,
    forceOpen,
  }: {
    host: Host;
    source: HostSource;
    label: string;
    packages: InstalledPackage[];
    forceOpen: boolean;
  } = $props();

  let open = $state(false);
  const expanded = $derived(open || forceOpen);
  const title = $derived(source.app ?? source.container ?? source.location);
</script>

<section class="card">
  <button class="head" aria-expanded={expanded} onclick={() => (open = !expanded)}>
    <span class="chevron">{expanded ? '▾' : '▸'}</span>
    <span class="tag">{label}</span>
    <strong>{title}</strong>
    <span class="muted where">{title === source.location ? '' : source.location}</span>
    <span class="bar"><DriftBar counts={source.counts} /></span>
    <span class="muted">
      {formatCount(packages.length)} / {formatCount(source.packages.length)}
    </span>
  </button>
  {#if source.error}<p class="error">{source.error}</p>{/if}
  {#if expanded}
    {#if packages.length === 0}
      <p class="muted none">No packages match.</p>
    {:else}
      <PackageTable {packages} {source} {host} />
    {/if}
  {/if}
</section>

<style>
  section {
    padding: 0;
    overflow-x: auto;
  }
  .head {
    display: flex;
    align-items: center;
    gap: 0.7rem;
    width: 100%;
    padding: 0.6rem 0.9rem;
    border: 0;
    background: none;
    text-align: left;
  }
  .where {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .bar {
    width: 10rem;
  }
  .chevron {
    width: 1ch;
    color: var(--muted);
  }
  .error {
    margin: 0;
    padding: 0.4rem 0.9rem;
    text-align: left;
  }
  .none {
    margin: 0;
    padding: 0.6rem 0.9rem;
  }
</style>
