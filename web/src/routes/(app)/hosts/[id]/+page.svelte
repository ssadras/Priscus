<script lang="ts">
  import DriftBar from '#lib/components/DriftBar.svelte';
  import RelativeTime from '#lib/components/RelativeTime.svelte';
  import SourceSection from '#lib/components/SourceSection.svelte';
  import type { Drift, HostSource } from '#lib/api/types.gen.ts';
  import { ageInDays, driftClasses } from '#lib/format.ts';
  import { filterPackages, sortPackages, type SortKey } from '#lib/package-list.ts';

  const STALE_APT_LISTS_DAYS = 7;

  let { data } = $props();
  const host = $derived(data.packages.host);

  let text = $state('');
  let drift = $state<Drift | ''>('');
  let sort = $state<SortKey>('drift');
  let countedOnly = $state(false);

  const filtering = $derived(text.trim() !== '' || drift !== '' || countedOnly);
  const ecosystemLabels = $derived(new Map(data.ecosystems.map((e) => [e.id, e.label])));

  const groups = $derived.by(() => {
    const sources = data.packages.sources.map((source) => ({
      source,
      packages: sortPackages(filterPackages(source.packages, { text, drift, countedOnly }), sort),
    }));
    const isSystem = (source: HostSource) => source.kind === 'system' && !source.container;
    return [
      { title: 'System', sources: sources.filter(({ source }) => isSystem(source)) },
      {
        title: 'Applications',
        sources: sources.filter(({ source }) => !isSystem(source) && !source.container),
      },
      { title: 'Containers', sources: sources.filter(({ source }) => source.container) },
    ].filter((group) => group.sources.length > 0);
  });

  const owners = $derived(host.owners.map((owner) => owner.name).join(', '));
  const aptListsAge = $derived(
    host.apt_lists_updated_at ? ageInDays(host.apt_lists_updated_at) : null,
  );
  const os = $derived([host.os_name, host.os_version].filter(Boolean).join(' '));
</script>

<svelte:head><title>{host.name} · Priscus</title></svelte:head>

<p class="muted crumbs"><a href="/hosts">Hosts</a> /</p>
<h1>
  {host.name}
  {#if host.stale}<span class="tag warn">stale</span>{/if}
  {#if host.reboot_required}<span class="tag warn">reboot required</span>{/if}
</h1>

<section class="card facts">
  <dl>
    <div>
      <dt>Environment</dt>
      <dd>{host.environment ?? '—'}</dd>
    </div>
    <div>
      <dt>Access</dt>
      <dd>{host.access} ({host.relation})</dd>
    </div>
    <div>
      <dt>Owners</dt>
      <dd>{owners}</dd>
    </div>
    <div>
      <dt>Last report</dt>
      <dd><RelativeTime at={host.last_report_at} /></dd>
    </div>
    <div>
      <dt>OS</dt>
      <dd>{os || '—'}</dd>
    </div>
    <div>
      <dt>Kernel</dt>
      <dd>
        {host.kernel_running ?? '—'}
        {#if host.kernel_latest && host.kernel_latest !== host.kernel_running}
          <span class="muted">(newest installed {host.kernel_latest})</span>
        {/if}
      </dd>
    </div>
    <div>
      <dt>Agent</dt>
      <dd>{host.agent_version ?? '—'} {host.arch ?? ''}</dd>
    </div>
  </dl>
  <DriftBar counts={host.counts} large />
  {#if aptListsAge !== null && aptListsAge > STALE_APT_LISTS_DAYS}
    <p><span class="tag warn">apt package lists are {aptListsAge} days old</span></p>
  {/if}
  {#if host.errors.length > 0}
    <ul class="errors">
      {#each host.errors as error, index (index)}
        <li class="error">{error.scope}: {error.message}</li>
      {/each}
    </ul>
  {/if}
</section>

<div class="toolbar">
  <input
    type="search"
    placeholder="Filter packages"
    aria-label="Filter packages"
    bind:value={text}
  />
  <label>
    <span class="muted">Drift</span>
    <select bind:value={drift}>
      <option value="">All</option>
      {#each driftClasses as name (name)}<option value={name}>{name}</option>{/each}
    </select>
  </label>
  <label>
    <span class="muted">Sort</span>
    <select bind:value={sort}>
      <option value="drift">Drift</option>
      <option value="name">Name</option>
      <option value="behind">Releases behind</option>
    </select>
  </label>
  <label><input type="checkbox" bind:checked={countedOnly} /> Counted only</label>
</div>

{#if data.packages.sources.length === 0}
  <p class="empty card">This host has not reported any sources yet.</p>
{:else}
  {#each groups as { title, sources } (title)}
    <h2>{title}</h2>
    <div class="sources">
      {#each sources as { source, packages } (source.id)}
        <SourceSection
          {host}
          {source}
          label={ecosystemLabels.get(source.ecosystem) ?? source.ecosystem}
          {packages}
          forceOpen={filtering && packages.length > 0}
        />
      {/each}
    </div>
  {/each}
  {#if filtering && groups.every( (group) => group.sources.every(({ packages }) => packages.length === 0) )}
    <p class="empty card">No packages match the filter.</p>
  {/if}
{/if}

<style>
  .crumbs {
    margin: 0;
  }
  h1 {
    display: flex;
    align-items: center;
    gap: 0.6rem;
  }
  h2 {
    margin-top: 1.4rem;
  }
  .facts {
    display: flex;
    flex-direction: column;
    gap: 0.9rem;
    margin-bottom: 1rem;
  }
  dl {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(14rem, 1fr));
    gap: 0.6rem 1.5rem;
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
  .errors {
    margin: 0;
    padding-left: 1.2rem;
  }
  .errors li {
    padding: 0;
    text-align: left;
  }
  .sources {
    display: flex;
    flex-direction: column;
    gap: 0.6rem;
  }
  label {
    display: flex;
    align-items: center;
    gap: 0.4rem;
  }
</style>
