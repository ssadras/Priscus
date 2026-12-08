<script lang="ts">
  import { page } from '$app/state';
</script>

<main class="card">
  <h1>{page.status === 404 ? 'Not found' : 'Something went wrong'}</h1>
  <p class="error">{page.error?.message}</p>
  <p><a href="/">Back to the overview</a></p>
</main>

<style>
  main {
    max-width: 32rem;
    margin: 4rem auto;
  }
</style>
