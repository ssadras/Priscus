<script lang="ts">
  import type { Drift } from '#lib/api/types.gen.ts';

  let { drift }: { drift: Drift } = $props();
</script>

<span class="badge {drift}">{drift}</span>

<style>
  .badge {
    display: inline-block;
    min-width: 4.2rem;
    padding: 0 0.45rem;
    border-radius: 4px;
    font-size: 0.78rem;
    font-weight: 600;
    text-align: center;
  }
  .major {
    background: var(--drift-major-bg);
    color: var(--drift-major-text);
  }
  .minor {
    background: var(--drift-minor-bg);
    color: var(--drift-minor-text);
  }
  .patch {
    background: var(--drift-patch-bg);
    color: var(--drift-patch-text);
  }
  .current {
    background: var(--drift-current-bg);
    color: var(--drift-current-text);
  }
  .unknown {
    background: var(--drift-unknown-bg);
    color: var(--drift-unknown-text);
  }
</style>
