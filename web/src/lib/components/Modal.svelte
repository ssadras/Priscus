<script lang="ts">
  import type { Snippet } from 'svelte';

  let { title, onclose, children }: { title: string; onclose: () => void; children: Snippet } =
    $props();

  let dialog = $state<HTMLDialogElement>();

  $effect(() => dialog?.showModal());
</script>

<dialog bind:this={dialog} {onclose} aria-label={title}>
  <h2>{title}</h2>
  {@render children()}
</dialog>

<style>
  dialog {
    width: min(40rem, calc(100vw - 2rem));
    padding: 1.25rem;
    color: var(--text);
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: 8px;
  }
  dialog::backdrop {
    background: rgb(0 0 0 / 0.45);
  }
  h2 {
    font-size: 1.1rem;
  }
</style>
