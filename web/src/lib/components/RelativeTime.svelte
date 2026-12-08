<script lang="ts">
  import { absoluteTime, relativeTime } from '#lib/format.ts';

  let { at }: { at: string | null } = $props();
</script>

{#if at}
  <time datetime={at} title={absoluteTime(at)}>{relativeTime(at)}</time>
{:else}
  <span class="muted">never</span>
{/if}
