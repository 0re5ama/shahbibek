<script lang="ts">
  import { onMount } from 'svelte';

  let status = $state<'loading' | 'ready' | 'error'>('loading');
  let signingOut = $state(false);
  let logoutError = $state(false);

  onMount(() => {
    void fetch('/api/dashboard', { cache: 'no-store' }).then((response) => {
      if (response.status === 401) location.replace('/');
      else status = response.ok ? 'ready' : 'error';
    }).catch(() => { status = 'error'; });
  });

  async function logout() {
    signingOut = true;
    logoutError = false;
    try {
      const response = await fetch('/api/logout', { method: 'POST' });
      if (response.ok || response.status === 401) {
        location.replace('/');
        return;
      }
      logoutError = true;
    } catch {
      logoutError = true;
    } finally {
      signingOut = false;
    }
  }
</script>

<a class="sr-only focus:not-sr-only" href="#content">Skip to content</a>
<div class="mx-auto grid min-h-dvh max-w-6xl md:grid-cols-[15rem_1fr]">
  <header class="flex flex-wrap items-center justify-between gap-4 border-b border-slate-800 px-6 py-5 md:flex-col md:items-stretch md:justify-start md:border-r md:border-b-0 md:py-10">
    <a class="font-serif text-xl text-white" href="/dashboard/">Bibek</a>
    <nav aria-label="Main" class="md:mt-8">
      <a href="/dashboard/" aria-current="page" class="block rounded-md bg-slate-800 px-3 py-2 text-sm font-medium text-white">Overview</a>
    </nav>
    <button type="button" class="rounded-md px-3 py-2 text-left text-sm text-slate-300 hover:bg-slate-800 disabled:opacity-60 md:mt-auto" onclick={logout} disabled={signingOut}>
      {signingOut ? 'Signing out…' : 'Sign out'}
    </button>
    {#if logoutError}<p role="alert" class="text-sm text-rose-300">Could not sign out. Please try again.</p>{/if}
  </header>
  <main id="content" class="px-6 py-10 md:px-12 md:py-16">
    <h1 class="font-serif text-4xl text-white">Overview</h1>
    {#if status === 'loading'}
      <p class="mt-5 text-slate-300" role="status">Checking your session…</p>
    {:else if status === 'error'}
      <p class="mt-5 text-rose-300" role="alert">Could not load the dashboard. Reload to try again.</p>
    {:else}
      <p class="mt-5 text-slate-300">Welcome, Bibek.</p>
    {/if}
  </main>
</div>
