<script lang="ts">
  import { page } from '$app/state';
  import { get } from '#lib/api/client.ts';
  import type { PackagePage } from '#lib/api/types.gen.ts';
  import DriftBadge from '#lib/components/DriftBadge.svelte';
  import DriftBar from '#lib/components/DriftBar.svelte';
  import Filters from '#lib/components/Filters.svelte';
  import { formatCount, packageHref } from '#lib/format.ts';
  import { readFilters } from '#lib/filters.ts';

  let { data } = $props();

  let packages = $derived(data.first.packages);
  let nextCursor = $derived(data.first.next_cursor);
  let loading = $state(false);
  let loadError = $state('');

  async function loadMore() {
    loading = true;
    loadError = '';
    try {
      const more = await get<PackagePage>('/packages', {
        ...readFilters(page.url.searchParams),
        cursor: nextCursor ?? '',
      });
      packages = [...packages, ...more.packages];
      nextCursor = more.next_cursor;
    } catch (caught) {
      loadError = caught instanceof Error ? caught.message : 'Could not load more packages.';
    } finally {
      loading = false;
    }
  }

  const ecosystemLabels = $derived(new Map(data.ecosystems.map((e) => [e.id, e.label])));
</script>

<svelte:head><title>Packages · Priscus</title></svelte:head>

<h1>Packages</h1>

<div class="toolbar">
  <Filters
    fields={['q', 'environment', 'access', 'ecosystem', 'drift']}
    searchLabel="packages"
    environments={data.environments}
    ecosystems={data.ecosystems}
  />
</div>

{#if packages.length === 0}
  <p class="empty card">No packages match.</p>
{:else}
  <div class="table-wrap">
    <table>
      <thead>
        <tr>
          <th>Package</th>
          <th>Ecosystem</th>
          <th class="num">Hosts</th>
          <th>Drift</th>
          <th class="spread">Spread</th>
        </tr>
      </thead>
      <tbody>
        {#each packages as row (row.ecosystem + '/' + row.name)}
          <tr>
            <td><a href={packageHref(row.ecosystem, row.name)}>{row.name}</a></td>
            <td>{ecosystemLabels.get(row.ecosystem) ?? row.ecosystem}</td>
            <td class="num">{formatCount(row.hosts)}</td>
            <td><DriftBadge drift={row.worst_drift} /></td>
            <td class="spread"><DriftBar counts={row.counts} /></td>
          </tr>
        {/each}
      </tbody>
    </table>
  </div>
  {#if loadError}<p class="error" role="alert">{loadError}</p>{/if}
  {#if nextCursor}
    <p class="more"><button onclick={loadMore} disabled={loading}>Load more</button></p>
  {/if}
{/if}

<style>
  .spread {
    width: 25%;
  }
  .more {
    text-align: center;
  }
</style>
