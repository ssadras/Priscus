<script lang="ts">
  import DriftBar from '#lib/components/DriftBar.svelte';
  import Filters from '#lib/components/Filters.svelte';
  import RelativeTime from '#lib/components/RelativeTime.svelte';
  import { behind, driftClasses, formatCount, packageHref, total } from '#lib/format.ts';

  let { data } = $props();
  const overview = $derived(data.overview);
</script>

<svelte:head><title>Overview · Priscus</title></svelte:head>

<h1>Overview</h1>

<div class="toolbar">
  <Filters
    fields={['q', 'environment', 'access', 'ecosystem', 'drift']}
    searchLabel="hosts"
    environments={data.environments}
    ecosystems={data.ecosystems}
  />
</div>

{#if overview.host_count === 0}
  <p class="empty card">
    No hosts to show. Enroll a host with <code>priscus-server host add</code>, or relax the filters.
  </p>
{:else}
  <section class="card totals">
    <h2>
      {formatCount(behind(overview.totals))} of {formatCount(total(overview.totals))} packages behind
      on {formatCount(overview.host_count)}
      {overview.host_count === 1 ? 'host' : 'hosts'}
    </h2>
    <DriftBar counts={overview.totals} large />
    <dl>
      {#each driftClasses as drift (drift)}
        <div class={drift}>
          <dt>{drift}</dt>
          <dd>{formatCount(overview.totals[drift])}</dd>
        </div>
      {/each}
    </dl>
  </section>

  <div class="grid">
    <section class="card">
      <h2>Worst hosts</h2>
      {#if overview.worst_hosts.length === 0}
        <p class="muted">Every host is up to date.</p>
      {:else}
        <table>
          <tbody>
            {#each overview.worst_hosts as host (host.id)}
              <tr>
                <td><a href="/hosts/{host.id}">{host.name}</a></td>
                <td class="bar"><DriftBar counts={host.counts} /></td>
                <td class="num">{formatCount(behind(host.counts))} behind</td>
              </tr>
            {/each}
          </tbody>
        </table>
      {/if}
    </section>

    <section class="card">
      <h2>Stale hosts</h2>
      {#if overview.stale_hosts.length === 0}
        <p class="muted">Every host reported recently.</p>
      {:else}
        <table>
          <tbody>
            {#each overview.stale_hosts as host (host.id)}
              <tr>
                <td><a href="/hosts/{host.id}">{host.name}</a></td>
                <td class="num muted">last report <RelativeTime at={host.last_report_at} /></td>
              </tr>
            {/each}
          </tbody>
        </table>
      {/if}
    </section>
  </div>

  <section class="card changes">
    <h2>Recent changes</h2>
    {#if overview.recent_changes.length === 0}
      <p class="muted">No changes recorded yet.</p>
    {:else}
      <table>
        <tbody>
          {#each overview.recent_changes as change, index (index)}
            <tr>
              <td class="muted"><RelativeTime at={change.at} /></td>
              <td><a href="/hosts/{change.host_id}">{change.host_name}</a></td>
              <td>
                {#if change.package}
                  <a href={packageHref(change.ecosystem, change.package)}>{change.package}</a>
                {:else}
                  <span class="muted">{change.source}</span>
                {/if}
              </td>
              <td>{change.kind.replace('_', ' ')}</td>
              <td class="mono muted">
                {#if change.from_version}{change.from_version}{/if}
                {#if change.from_version && change.to_version}→{/if}
                {#if change.to_version}{change.to_version}{/if}
              </td>
            </tr>
          {/each}
        </tbody>
      </table>
    {/if}
  </section>
{/if}

<style>
  .totals,
  .grid {
    margin-bottom: 1rem;
  }
  dl {
    display: flex;
    flex-wrap: wrap;
    gap: 0.5rem 1.5rem;
    margin: 0.8rem 0 0;
  }
  dl div {
    display: flex;
    gap: 0.4rem;
    align-items: baseline;
  }
  dt {
    color: var(--muted);
  }
  dt::before {
    content: '';
    display: inline-block;
    width: 0.7rem;
    height: 0.7rem;
    margin-right: 0.35rem;
    border-radius: 2px;
    background: var(--swatch);
  }
  .major {
    --swatch: var(--drift-major-fill);
  }
  .minor {
    --swatch: var(--drift-minor-fill);
  }
  .patch {
    --swatch: var(--drift-patch-fill);
  }
  .current {
    --swatch: var(--drift-current-fill);
  }
  .unknown {
    --swatch: var(--drift-unknown-fill);
  }
  dd {
    margin: 0;
    font-weight: 600;
    font-variant-numeric: tabular-nums;
  }
  .bar {
    width: 40%;
  }
</style>
