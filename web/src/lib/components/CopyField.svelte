<script lang="ts">
  let { label, value }: { label: string; value: string } = $props();

  let status = $state<'idle' | 'copied' | 'failed'>('idle');

  async function copy() {
    try {
      await navigator.clipboard.writeText(value);
      status = 'copied';
    } catch {
      // Browsers refuse the clipboard on plain HTTP; the text stays selectable.
      status = 'failed';
    }
  }
</script>

<div class="field">
  <span class="muted">{label}</span>
  <div class="row">
    <code>{value}</code>
    <button type="button" onclick={copy}>
      {status === 'copied' ? 'Copied' : status === 'failed' ? 'Copy failed' : 'Copy'}
    </button>
  </div>
</div>

<style>
  .field {
    display: flex;
    flex-direction: column;
    gap: 0.25rem;
    margin-bottom: 0.8rem;
  }
  .row {
    display: flex;
    gap: 0.5rem;
    align-items: flex-start;
  }
  code {
    flex: 1;
    padding: 0.4rem 0.6rem;
    background: var(--surface-muted);
    border-radius: 6px;
    overflow-wrap: anywhere;
    user-select: all;
  }
</style>
