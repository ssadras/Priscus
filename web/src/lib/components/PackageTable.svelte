<script lang="ts">
  import type { InstalledPackage } from '#lib/api/types.gen.ts';
  import { versionGap } from '#lib/format.ts';
  import DriftBadge from './DriftBadge.svelte';
  import RelativeTime from './RelativeTime.svelte';

  let { packages }: { packages: InstalledPackage[] } = $props();
</script>

<table>
  <thead>
    <tr>
      <th>Package</th>
      <th>Installed</th>
      <th>Gap</th>
      <th>Drift</th>
      <th class="num">Behind</th>
      <th>Rule</th>
    </tr>
  </thead>
  <tbody>
    {#each packages as row (row.installed_id)}
      <tr class:uncounted={!row.counted}>
        <td>{row.name}</td>
        <td class="mono">{row.version}</td>
        <td class="mono">{versionGap(row)}</td>
        <td><DriftBadge drift={row.drift} /></td>
        <td class="num">
          {#if row.releases_behind}
            <span title="releases behind">{row.releases_behind}</span>
            {#if row.behind_since}<span class="muted">
                · <RelativeTime at={row.behind_since} />
              </span>{/if}
          {/if}
        </td>
        <td>
          {#if row.rule}<span class="tag">{row.rule.effect}</span>{/if}
        </td>
      </tr>
    {/each}
  </tbody>
</table>

<style>
  .uncounted {
    opacity: 0.6;
  }
</style>
