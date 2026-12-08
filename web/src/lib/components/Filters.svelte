<script lang="ts">
  import { goto } from '$app/navigation';
  import { page } from '$app/state';
  import { withParam } from '#lib/query.ts';
  import { driftClasses } from '#lib/format.ts';
  import type { Ecosystem, Relation } from '#lib/api/types.gen.ts';

  type Field = 'environment' | 'access' | 'ecosystem' | 'drift';

  let {
    fields,
    environments = [],
    ecosystems = [],
  }: { fields: Field[]; environments?: string[]; ecosystems?: Ecosystem[] } = $props();

  const accesses: Relation[] = ['mine', 'co-owned', 'public'];

  function change(field: Field, event: Event) {
    const { value } = event.currentTarget as HTMLSelectElement;
    goto(withParam(page.url.search, field, value), { replace: true, reset: false });
  }
</script>

{#snippet select(field: Field, label: string, options: { value: string; text: string }[])}
  {#if fields.includes(field)}
    <label>
      <span class="muted">{label}</span>
      <select value={page.url.searchParams.get(field) ?? ''} onchange={(e) => change(field, e)}>
        <option value="">All</option>
        {#each options as { value, text } (value)}
          <option {value}>{text}</option>
        {/each}
      </select>
    </label>
  {/if}
{/snippet}

{@render select(
  'environment',
  'Environment',
  environments.map((name) => ({ value: name, text: name })),
)}
{@render select(
  'access',
  'Access',
  accesses.map((name) => ({ value: name, text: name })),
)}
{@render select(
  'ecosystem',
  'Ecosystem',
  ecosystems.map(({ id, label }) => ({ value: id, text: label })),
)}
{@render select(
  'drift',
  'Drift',
  driftClasses.map((name) => ({ value: name, text: name })),
)}

<style>
  label {
    display: flex;
    align-items: center;
    gap: 0.4rem;
  }
</style>
