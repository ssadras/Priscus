<script lang="ts">
  import DriftBar from '#lib/components/DriftBar.svelte';
  import Filters from '#lib/components/Filters.svelte';
  import RelativeTime from '#lib/components/RelativeTime.svelte';
  import { behind, formatCount, total } from '#lib/format.ts';

  let { data } = $props();
</script>

<svelte:head><title>Hosts · Priscus</title></svelte:head>

<h1>Hosts</h1>

<div class="toolbar">
  <Filters
    fields={['q', 'environment', 'access', 'ecosystem', 'drift']}
    searchLabel="hosts"
    environments={data.environments}
    ecosystems={data.ecosystems}
  />
  <span class="muted">{formatCount(data.hosts.length)} hosts</span>
</div>

{#if data.hosts.length === 0}
  <p class="empty card">No hosts match. Enroll a host with <code>priscus-server host add</code>.</p>
{:else}
  <div class="table-wrap">
    <table>
      <thead>
        <tr>
          <th>Host</th>
          <th>Environment</th>
          <th>Access</th>
          <th class="drift">Drift</th>
          <th class="num">Behind</th>
          <th>Last report</th>
        </tr>
      </thead>
      <tbody>
        {#each data.hosts as host (host.id)}
          <tr>
            <td>
              <a href="/hosts/{host.id}">{host.name}</a>
              {#if host.reboot_required}<span class="tag warn">reboot</span>{/if}
            </td>
            <td>{host.environment ?? '—'}</td>
            <td><span class="tag">{host.relation}</span></td>
            <td class="drift"><DriftBar counts={host.counts} /></td>
            <td class="num">
              {formatCount(behind(host.counts))} / {formatCount(total(host.counts))}
            </td>
            <td>
              <RelativeTime at={host.last_report_at} />
              {#if host.stale}<span class="tag warn">stale</span>{/if}
            </td>
          </tr>
        {/each}
      </tbody>
    </table>
  </div>
{/if}

<style>
  .drift {
    width: 28%;
  }
</style>
