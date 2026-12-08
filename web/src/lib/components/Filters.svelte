<script lang="ts">
  import { goto } from '$app/navigation';
  import { page } from '$app/state';
  import { withParam } from '#lib/query.ts';
  import { driftClasses } from '#lib/format.ts';
  import { relations, type FilterField } from '#lib/filters.ts';
  import type { Ecosystem } from '#lib/api/types.gen.ts';

  let {
    fields,
    searchLabel,
    environments = [],
    ecosystems = [],
  }: {
    fields: FilterField[];
    /** What the name search looks for, e.g. "hosts"; shown only when `fields` has `q`. */
    searchLabel: string;
    environments?: string[];
    ecosystems?: Ecosystem[];
  } = $props();

  const SEARCH_DELAY_MS = 250;
  let search: ReturnType<typeof setTimeout>;

  // Typing replaces its history entry so the back button skips the keystrokes; a choice gets its own.
  function change(field: FilterField, value: string, delay = 0) {
    clearTimeout(search);
    search = setTimeout(() => {
      goto(withParam(page.url.search, field, value), { replace: field === 'q', reset: false });
    }, delay);
  }
</script>

{#if fields.includes('q')}
  <input
    type="search"
    placeholder="Search by name"
    aria-label="Search {searchLabel} by name"
    value={page.url.searchParams.get('q') ?? ''}
    oninput={(e) => change('q', e.currentTarget.value, SEARCH_DELAY_MS)}
  />
{/if}

{#snippet select(field: FilterField, label: string, options: { value: string; text: string }[])}
  {#if fields.includes(field)}
    <label>
      <span class="muted">{label}</span>
      <select
        value={page.url.searchParams.get(field) ?? ''}
        onchange={(e) => change(field, e.currentTarget.value)}
      >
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
  relations.map((name) => ({ value: name, text: name })),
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
