<script lang="ts">
  import type { Counts } from '#lib/api/types.gen.ts';
  import { driftClasses, total } from '#lib/format.ts';

  let { counts, large = false }: { counts: Counts; large?: boolean } = $props();

  const segments = $derived.by(() => {
    const sum = total(counts);
    let start = 0;
    return driftClasses.map((drift) => {
      const width = sum === 0 ? 0 : (counts[drift] / sum) * 100;
      const segment = { drift, start, width };
      start += width;
      return segment;
    });
  });
  const label = $derived(
    driftClasses
      .filter((drift) => counts[drift] > 0)
      .map((drift) => `${counts[drift]} ${drift}`)
      .join(', ') || 'no packages',
  );
</script>

<svg class:large viewBox="0 0 100 1" preserveAspectRatio="none" role="img" aria-label={label}>
  <title>{label}</title>
  <rect class="track" width="100" height="1" />
  {#each segments as { drift, start, width } (drift)}
    {#if width > 0}
      <rect class={drift} x={start} {width} height="1" />
    {/if}
  {/each}
</svg>

<style>
  svg {
    display: block;
    width: 100%;
    min-width: 5rem;
    height: 0.6rem;
    border-radius: 3px;
    overflow: hidden;
  }
  svg.large {
    height: 1.4rem;
    border-radius: 5px;
  }
  .track {
    fill: var(--surface-muted);
  }
  .major {
    fill: var(--drift-major-fill);
  }
  .minor {
    fill: var(--drift-minor-fill);
  }
  .patch {
    fill: var(--drift-patch-fill);
  }
  .current {
    fill: var(--drift-current-fill);
  }
  .unknown {
    fill: var(--drift-unknown-fill);
  }
</style>
