<script lang="ts">
  import { goto, invalidateAll } from '$app/navigation';
  import { page } from '$app/state';
  import { send } from '#lib/api/client.ts';
  import RelativeTime from '#lib/components/RelativeTime.svelte';
  import { formatCount, packageHref } from '#lib/format.ts';
  import { withParam } from '#lib/query.ts';
  import {
    describeEffect,
    describeScope,
    filterRules,
    ruleKinds,
    type RuleKind,
  } from '#lib/rules.ts';

  let { data } = $props();

  const kind = $derived.by((): RuleKind | '' => {
    const asked = page.url.searchParams.get('kind');
    return ruleKinds.find((known) => known === asked) ?? '';
  });
  const text = $derived(page.url.searchParams.get('q') ?? '');
  const rules = $derived(filterRules(data.rules, { kind, text }));

  let search: ReturnType<typeof setTimeout>;
  let failure = $state('');

  function change(field: 'kind' | 'q', value: string, delay = 0) {
    clearTimeout(search);
    search = setTimeout(() => {
      goto(withParam(page.url.search, field, value), { replace: true, reset: false });
    }, delay);
  }

  async function remove(id: number) {
    failure = '';
    try {
      await send('DELETE', `/rules/${id}`);
      await invalidateAll();
    } catch (caught) {
      failure = caught instanceof Error ? caught.message : 'Could not delete the rule.';
    }
  }
</script>

<svelte:head><title>Rules · Priscus</title></svelte:head>

<h1>Rules</h1>

<div class="toolbar">
  <input
    type="search"
    placeholder="Search by package"
    aria-label="Search rules by package"
    value={text}
    oninput={(e) => change('q', e.currentTarget.value, 250)}
  />
  <label>
    <span class="muted">Kind</span>
    <select value={kind} onchange={(e) => change('kind', e.currentTarget.value)}>
      <option value="">All</option>
      {#each ruleKinds as name (name)}<option value={name}>{name}</option>{/each}
    </select>
  </label>
</div>

{#if failure}<p class="error" role="alert">{failure}</p>{/if}

{#if rules.length === 0}
  <p class="empty card">No rules match.</p>
{:else}
  <div class="table-wrap">
    <table>
      <thead>
        <tr>
          <th>Package</th>
          <th>Effect</th>
          <th>Scope</th>
          <th>Author</th>
          <th>Created</th>
          <th>Reason</th>
          <th class="num">Affects</th>
          <th></th>
        </tr>
      </thead>
      <tbody>
        {#each rules as rule (rule.id)}
          {@const scope = describeScope(rule.scope)}
          <tr class:inactive={rule.affects === 0}>
            <td><a href={packageHref(rule.ecosystem, rule.package)}>{rule.package}</a></td>
            <td><span class="tag">{describeEffect(rule.effect)}</span></td>
            <td>
              {#if scope.href}<a href={scope.href}>{scope.text}</a>{:else}{scope.text}{/if}
            </td>
            <td>{rule.author.name}</td>
            <td><RelativeTime at={rule.created_at} /></td>
            <td class="muted">{rule.reason ?? ''}</td>
            <td class="num">{formatCount(rule.affects)}</td>
            <td>
              {#if rule.can_edit}
                <button
                  class="small"
                  aria-label="Delete rule for {rule.package}"
                  onclick={() => remove(rule.id)}
                >
                  Delete
                </button>
              {/if}
            </td>
          </tr>
        {/each}
      </tbody>
    </table>
  </div>
{/if}

<style>
  label {
    display: flex;
    align-items: center;
    gap: 0.4rem;
  }
  .inactive {
    opacity: 0.6;
  }
  .small {
    padding: 0 0.5rem;
    font-size: 0.8rem;
  }
</style>
