<script lang="ts">
  import DriftBadge from '#lib/components/DriftBadge.svelte';
  import RelativeTime from '#lib/components/RelativeTime.svelte';
  import { versionGap } from '#lib/format.ts';

  let { data } = $props();
  const detail = $derived(data.detail);
  const upstream = $derived(detail.upstream);
  const ecosystem = $derived(
    data.ecosystems.find((e) => e.id === detail.ecosystem)?.label ?? detail.ecosystem,
  );
</script>

<svelte:head><title>{detail.name} · Priscus</title></svelte:head>

<p class="muted crumbs"><a href="/packages">Packages</a> /</p>
<h1>{detail.name} <span class="tag">{ecosystem}</span></h1>

<section class="card upstream">
  <h2>Upstream</h2>
  {#if upstream === null}
    <p class="muted">No upstream lookup has run for this package yet.</p>
  {:else if upstream.status === 'not_found'}
    <p class="muted">The registry does not know this package.</p>
  {:else}
    <dl>
      <div>
        <dt>Latest</dt>
        <dd class="mono">{upstream.latest ?? '—'}</dd>
      </div>
      {#if upstream.latest_tag}
        <div>
          <dt>Tag</dt>
          <dd class="mono">{upstream.latest_tag}</dd>
        </div>
      {/if}
      <div>
        <dt>Released</dt>
        <dd><RelativeTime at={upstream.latest_released_at} /></dd>
      </div>
      <div>
        <dt>Checked</dt>
        <dd><RelativeTime at={upstream.checked_at} /></dd>
      </div>
    </dl>
    {#if upstream.status === 'error'}
      <p class="error">
        The last lookup failed{upstream.error ? `: ${upstream.error}` : ''}.
        {#if upstream.ok_at}Showing data from <RelativeTime at={upstream.ok_at} />.{/if}
      </p>
    {/if}
  {/if}
</section>

<h2>Deployments</h2>
{#if detail.rows.length === 0}
  <p class="empty card">No visible host has this package installed.</p>
{:else}
  <div class="table-wrap">
    <table>
      <thead>
        <tr>
          <th>Host</th>
          <th>Source</th>
          <th>Installed</th>
          <th>Gap</th>
          <th>Drift</th>
          <th class="num">Behind</th>
        </tr>
      </thead>
      <tbody>
        {#each detail.rows as row, index (index)}
          <tr class:uncounted={!row.counted}>
            <td><a href="/hosts/{row.host_id}">{row.host_name}</a></td>
            <td class="muted">{row.source}</td>
            <td class="mono">{row.version}</td>
            <td class="mono">{versionGap(row)}</td>
            <td><DriftBadge drift={row.drift} /></td>
            <td class="num">{row.releases_behind ?? ''}</td>
          </tr>
        {/each}
      </tbody>
    </table>
  </div>
{/if}

<style>
  .crumbs {
    margin: 0;
  }
  .upstream {
    margin-bottom: 1.4rem;
  }
  h1 {
    display: flex;
    align-items: center;
    gap: 0.6rem;
  }
  dl {
    display: flex;
    flex-wrap: wrap;
    gap: 0.6rem 2.5rem;
    margin: 0;
  }
  dt {
    font-size: 0.78rem;
    text-transform: uppercase;
    color: var(--muted);
  }
  dd {
    margin: 0;
  }
  .error {
    margin: 0.6rem 0 0;
    padding: 0;
    text-align: left;
  }
  .uncounted {
    opacity: 0.6;
  }
</style>
