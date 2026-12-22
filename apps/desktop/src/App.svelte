<script lang="ts">
  import { inApp } from "./lib/api";
  import Workspace from "./lib/Workspace.svelte";
</script>

{#if inApp}
  <Workspace />
{:else}
  <main>
    <h1>This page only works in the HarborTerm window</h1>
    <p>
      A browser cannot reach the app. Close this tab and use the window that opened by itself after
      <code>npm run tauri dev</code>.
    </p>
  </main>
{/if}

<style>
  main {
    padding: 10vh 24px;
    text-align: center;
  }

  h1 {
    margin: 0 0 6px;
    font-size: 22px;
  }

  p {
    margin: 0;
    color: var(--ink-soft);
  }
</style>