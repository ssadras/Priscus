<script lang="ts">
  import type { Host, HostSource, InstalledPackage } from '#lib/api/types.gen.ts';
  import { versionGap } from '#lib/format.ts';
  import { describeEffect, type RuleTarget } from '#lib/rules.ts';
  import DriftBadge from './DriftBadge.svelte';
  import RelativeTime from './RelativeTime.svelte';
  import RuleDialog from './RuleDialog.svelte';

  let { packages, source, host }: { packages: InstalledPackage[]; source: HostSource; host: Host } =
    $props();

  const canSetRules = $derived(host.relation !== 'public');
  let ruleTarget = $state<RuleTarget | null>(null);

  function openRule(row: InstalledPackage) {
    ruleTarget = {
      ecosystem: source.ecosystem,
      name: row.name,
      version: row.version,
      latest: row.latest,
      hostId: host.id,
      hostName: host.name,
      environment: host.environment,
      sourceId: source.id,
    };
  }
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
          {#if row.rule}
            <span class="tag" title={row.rule.reason ?? undefined}>
              {describeEffect(row.rule.effect)}
            </span>
          {/if}
          {#if canSetRules}
            <button class="small" aria-label="Rule for {row.name}" onclick={() => openRule(row)}>
              Rule
            </button>
          {/if}
        </td>
      </tr>
    {/each}
  </tbody>
</table>

{#if ruleTarget}
  <RuleDialog target={ruleTarget} onclose={() => (ruleTarget = null)} />
{/if}

<style>
  .uncounted {
    opacity: 0.6;
  }
  .small {
    padding: 0 0.5rem;
    font-size: 0.8rem;
  }
</style>
